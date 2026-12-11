use egui::epaint::{ClippedPrimitive, ImageDelta, Primitive, Vertex};
use egui::{Color32, ImageData, Pos2, TextureFilter, TextureId};
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct Painter {
    textures: HashMap<TextureId, Texture>,
}

impl Painter {
    pub fn update_texture(&mut self, id: TextureId, delta: ImageDelta) {
        let [width, height] = delta.image.size();
        let linear = delta.options.magnification == TextureFilter::Linear;
        let pixels = match delta.image {
            ImageData::Color(image) => std::sync::Arc::unwrap_or_clone(image).pixels,
            ImageData::Font(image) => image.srgba_pixels(None).collect(),
        };
        if let Some([x, y]) = delta.pos {
            let Some(texture) = self.textures.get_mut(&id) else {
                return;
            };
            texture.linear = linear;
            for (row, source) in pixels.chunks_exact(width).enumerate() {
                let start = (y + row) * texture.width + x;
                texture.pixels[start..start + width].copy_from_slice(source);
            }
        } else {
            self.textures.insert(
                id,
                Texture {
                    width,
                    height,
                    pixels,
                    linear,
                },
            );
        }
    }

    pub fn free_texture(&mut self, id: TextureId) {
        self.textures.remove(&id);
    }

    pub fn paint(&self, meshes: &[ClippedPrimitive], scale: f32, width: usize, pixels: &mut [u32]) {
        pixels.fill(0x000c0c0c);
        let height = pixels.len() / width;
        for ClippedPrimitive {
            clip_rect,
            primitive,
        } in meshes
        {
            let Primitive::Mesh(mesh) = primitive else {
                continue;
            };
            let Some(texture) = self.textures.get(&mesh.texture_id) else {
                continue;
            };
            let clip = Bounds {
                left: ((clip_rect.min.x * scale).round() as usize).min(width),
                top: ((clip_rect.min.y * scale).round() as usize).min(height),
                right: ((clip_rect.max.x * scale).round() as usize).min(width),
                bottom: ((clip_rect.max.y * scale).round() as usize).min(height),
            };
            for indices in mesh.indices.as_chunks::<3>().0 {
                let vertices = indices.map(|index| mesh.vertices[index as usize]);
                if let Some(triangle) = Triangle::new(vertices, scale, clip) {
                    triangle.paint(texture, width, pixels);
                }
            }
        }
    }
}

struct Texture {
    width: usize,
    height: usize,
    pixels: Vec<Color32>,
    linear: bool,
}

impl Texture {
    fn sample(&self, uv: Pos2) -> [f32; 4] {
        let x = (uv.x * self.width as f32 - 0.5).clamp(0.0, (self.width - 1) as f32);
        let y = (uv.y * self.height as f32 - 0.5).clamp(0.0, (self.height - 1) as f32);
        if !self.linear {
            return rgba(self.pixels[y.round() as usize * self.width + x.round() as usize]);
        }
        let left = x as usize;
        let top = y as usize;
        let right = (left + 1).min(self.width - 1);
        let bottom = (top + 1).min(self.height - 1);
        let top_left = rgba(self.pixels[top * self.width + left]);
        let top_right = rgba(self.pixels[top * self.width + right]);
        let bottom_left = rgba(self.pixels[bottom * self.width + left]);
        let bottom_right = rgba(self.pixels[bottom * self.width + right]);
        let x = x.fract();
        let y = y.fract();
        std::array::from_fn(|i| {
            let top = top_left[i] + x * (top_right[i] - top_left[i]);
            let bottom = bottom_left[i] + x * (bottom_right[i] - bottom_left[i]);
            top + y * (bottom - top)
        })
    }
}

#[derive(Clone, Copy)]
struct Bounds {
    left: usize,
    top: usize,
    right: usize,
    bottom: usize,
}

#[derive(Clone, Copy)]
struct Edge {
    x: f32,
    y: f32,
    constant: f32,
    includes_boundary: bool,
}

impl Edge {
    fn new(from: Pos2, to: Pos2) -> Self {
        let delta = to - from;
        Self {
            x: -delta.y,
            y: delta.x,
            constant: from.x * to.y - from.y * to.x,
            // Use the top-left rule so adjoining triangles blend each pixel once.
            includes_boundary: delta.y < 0.0 || (delta.y == 0.0 && delta.x > 0.0),
        }
    }

    fn at(self, x: f32, y: f32) -> f32 {
        self.x * x + self.y * y + self.constant
    }

    fn contains(self, distance: f32) -> bool {
        distance > 0.0 || (distance == 0.0 && self.includes_boundary)
    }

    fn clip_span(self, y: f32, start: &mut usize, end: &mut usize) {
        let at_first_pixel = self.at(0.5, y);
        if self.x == 0.0 {
            if !self.contains(at_first_pixel) {
                *end = 0;
            }
            return;
        }
        let crossing = -at_first_pixel / self.x;
        let boundary = if (self.x > 0.0) == self.includes_boundary {
            crossing.ceil()
        } else {
            crossing.floor() + 1.0
        } as usize;
        if self.x > 0.0 {
            *start = (*start).max(boundary);
        } else {
            *end = (*end).min(boundary);
        }
    }
}

struct Triangle {
    vertices: [Vertex; 3],
    edges: [Edge; 3],
    bounds: Bounds,
    inverse_area: f32,
}

impl Triangle {
    fn new(mut vertices: [Vertex; 3], scale: f32, clip: Bounds) -> Option<Self> {
        let [a, b, c] = vertices.map(|v| Pos2::new(v.pos.x * scale, v.pos.y * scale));
        let bounds = Bounds {
            left: (a.x.min(b.x).min(c.x).floor() as usize).max(clip.left),
            top: (a.y.min(b.y).min(c.y).floor() as usize).max(clip.top),
            right: (a.x.max(b.x).max(c.x).ceil() as usize).min(clip.right),
            bottom: (a.y.max(b.y).max(c.y).ceil() as usize).min(clip.bottom),
        };
        if bounds.left >= bounds.right || bounds.top >= bounds.bottom {
            return None;
        }
        // Local coordinates keep edge equations precise on large and scaled displays.
        let origin = egui::vec2(bounds.left as f32, bounds.top as f32);
        let [a, b, c] = [a, b, c].map(|position| position - origin);
        let area = Edge::new(a, b).at(c.x, c.y);
        if area == 0.0 {
            return None;
        }
        let (b, c) = if area > 0.0 {
            (b, c)
        } else {
            vertices.swap(1, 2);
            (c, b)
        };
        Some(Self {
            vertices,
            edges: [Edge::new(b, c), Edge::new(c, a), Edge::new(a, b)],
            bounds,
            inverse_area: area.abs().recip(),
        })
    }

    fn paint(&self, texture: &Texture, width: usize, pixels: &mut [u32]) {
        let [a, b, c] = self.vertices;
        let uniform_color = (a.color == b.color && a.color == c.color).then(|| rgba(a.color));
        let uniform_texel = (a.uv == b.uv && a.uv == c.uv).then(|| texture.sample(a.uv));
        let bounds = self.bounds;
        let rows = pixels
            .chunks_exact_mut(width)
            .take(bounds.bottom)
            .skip(bounds.top);
        if let (Some(color), Some(texel)) = (uniform_color, uniform_texel) {
            let color = modulate(color, texel);
            for (y, row) in rows.enumerate() {
                let row = &mut row[bounds.left..bounds.right];
                let mut start = 0;
                let mut end = row.len();
                for edge in self.edges {
                    edge.clip_span(y as f32 + 0.5, &mut start, &mut end);
                }
                if start >= end {
                    continue;
                }
                if color[3] == 255.0 {
                    row[start..end].fill(pack(color));
                } else {
                    for pixel in &mut row[start..end] {
                        *pixel = blend(*pixel, color);
                    }
                }
            }
            return;
        }

        let colors = self.vertices.map(|vertex| rgba(vertex.color));
        for (y, row) in rows.enumerate() {
            for (x, pixel) in row[bounds.left..bounds.right].iter_mut().enumerate() {
                let weights = self
                    .edges
                    .map(|edge| edge.at(x as f32 + 0.5, y as f32 + 0.5));
                if !self
                    .edges
                    .iter()
                    .zip(weights)
                    .all(|(edge, weight)| edge.contains(weight))
                {
                    continue;
                }
                let [wa, wb, wc] = weights.map(|weight| weight * self.inverse_area);
                let color = uniform_color.unwrap_or_else(|| {
                    std::array::from_fn(|i| {
                        wa * colors[0][i] + wb * colors[1][i] + wc * colors[2][i]
                    })
                });
                let texel = uniform_texel.unwrap_or_else(|| {
                    texture.sample(Pos2::new(
                        wa * a.uv.x + wb * b.uv.x + wc * c.uv.x,
                        wa * a.uv.y + wb * b.uv.y + wc * c.uv.y,
                    ))
                });
                *pixel = blend(*pixel, modulate(color, texel));
            }
        }
    }
}

fn rgba(color: Color32) -> [f32; 4] {
    color.to_array().map(f32::from)
}

fn modulate(color: [f32; 4], texel: [f32; 4]) -> [f32; 4] {
    std::array::from_fn(|i| color[i] * texel[i] / 255.0)
}

fn pack([red, green, blue, _]: [f32; 4]) -> u32 {
    (red.round() as u8 as u32) << 16 | (green.round() as u8 as u32) << 8 | blue.round() as u8 as u32
}

fn blend(pixel: u32, [red, green, blue, alpha]: [f32; 4]) -> u32 {
    let remain = 1.0 - alpha / 255.0;
    pack([
        red + remain * ((pixel >> 16) & 255) as f32,
        green + remain * ((pixel >> 8) & 255) as f32,
        blue + remain * (pixel & 255) as f32,
        alpha,
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, ColorImage, Rect, TextureOptions};

    #[test]
    fn blends_clipped_triangles_once_along_shared_edges() {
        let mut painter = Painter::default();
        let texture = TextureId::Managed(0);
        painter.update_texture(
            texture,
            ImageDelta::full(
                ColorImage::new([1, 1], Color32::WHITE),
                TextureOptions::LINEAR,
            ),
        );
        let mut mesh = egui::Mesh::with_texture(texture);
        mesh.add_colored_rect(
            Rect::from_min_max(pos2(0.0, 0.0), pos2(3.0, 3.0)),
            Color32::from_rgba_premultiplied(128, 0, 0, 128),
        );
        let draw = ClippedPrimitive {
            clip_rect: Rect::from_min_max(pos2(0.0, 0.0), pos2(2.0, 2.0)),
            primitive: Primitive::Mesh(mesh),
        };
        let mut pixels = [0; 9];
        painter.paint(&[draw], 1.0, 3, &mut pixels);
        assert_eq!(
            pixels,
            [
                0x860606, 0x860606, 0x0c0c0c, 0x860606, 0x860606, 0x0c0c0c, 0x0c0c0c, 0x0c0c0c,
                0x0c0c0c,
            ]
        );
    }

    #[test]
    fn samples_partial_texture_updates_with_linear_filtering() {
        let mut painter = Painter::default();
        let id = TextureId::Managed(0);
        painter.update_texture(
            id,
            ImageDelta::full(
                ColorImage::new([2, 1], Color32::BLACK),
                TextureOptions::LINEAR,
            ),
        );
        painter.update_texture(
            id,
            ImageDelta::partial(
                [1, 0],
                ColorImage::new([1, 1], Color32::WHITE),
                TextureOptions::LINEAR,
            ),
        );
        let texture = &painter.textures[&id];
        assert_eq!(texture.sample(pos2(0.5, 0.5)), [127.5, 127.5, 127.5, 255.0]);
        painter.free_texture(id);
        assert!(!painter.textures.contains_key(&id));
    }
}
