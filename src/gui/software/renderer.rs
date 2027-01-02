use egui::epaint::{ClippedPrimitive, ImageDelta, Primitive, Vertex};
use egui::{Color32, ImageData, Pos2, TextureFilter, TextureId};
use std::collections::HashMap;
use std::ops::Range;

pub(super) fn changed_rows(
    previous: &[ClippedPrimitive],
    current: &[ClippedPrimitive],
    scale: f32,
    height: usize,
) -> Range<usize> {
    let mut rows = height..0;
    if previous.len() != current.len() {
        // Opening a tooltip or menu can add a mesh anywhere in paint order.
        // Only the region occupied by the unmatched meshes needs repainting.
        let same = |(a, b): (&ClippedPrimitive, &ClippedPrimitive)| {
            a.clip_rect == b.clip_rect
                && matches!((&a.primitive, &b.primitive), (Primitive::Mesh(a), Primitive::Mesh(b)) if a == b)
        };
        let prefix = previous
            .iter()
            .zip(current)
            .take_while(|&pair| same(pair))
            .count();
        let previous = &previous[prefix..];
        let current = &current[prefix..];
        let suffix = previous
            .iter()
            .rev()
            .zip(current.iter().rev())
            .take_while(|&pair| same(pair))
            .count();
        for item in previous[..previous.len() - suffix]
            .iter()
            .chain(&current[..current.len() - suffix])
        {
            let Primitive::Mesh(mesh) = &item.primitive else {
                return 0..height;
            };
            include_mesh_rows(&mut rows, mesh, item.clip_rect, scale, height);
        }
        return rows.start.min(rows.end)..rows.end;
    }
    for (before, after) in previous.iter().zip(current) {
        let (Primitive::Mesh(old), Primitive::Mesh(new)) = (&before.primitive, &after.primitive)
        else {
            return 0..height;
        };
        if before.clip_rect != after.clip_rect || old.texture_id != new.texture_id {
            include_mesh_rows(&mut rows, old, before.clip_rect, scale, height);
            include_mesh_rows(&mut rows, new, after.clip_rect, scale, height);
            continue;
        }
        if old == new {
            continue;
        }
        // Adjacent shapes with the same clip and texture share an egui mesh.
        // Compare the referenced vertices so moved ranges can still match.
        let old_triangles = old.indices.as_chunks::<3>().0;
        let new_triangles = new.indices.as_chunks::<3>().0;
        let same = |(a, b): (&[u32; 3], &[u32; 3])| {
            a.iter()
                .zip(b)
                .all(|(&a, &b)| old.vertices[a as usize] == new.vertices[b as usize])
        };
        let start = old_triangles
            .iter()
            .zip(new_triangles)
            .take_while(|&pair| same(pair))
            .count();
        let end = old_triangles[start..]
            .iter()
            .rev()
            .zip(new_triangles[start..].iter().rev())
            .take_while(|&pair| same(pair))
            .count();
        let clip_top = ((before.clip_rect.min.y * scale).round() as usize).min(height);
        let clip_bottom = ((before.clip_rect.max.y * scale).round() as usize).min(height);
        for (mesh, triangles) in [(old, old_triangles), (new, new_triangles)] {
            for triangle in &triangles[start..triangles.len() - end] {
                let mut min_y = f32::INFINITY;
                let mut max_y = f32::NEG_INFINITY;
                for &index in triangle {
                    let y = mesh.vertices[index as usize].pos.y * scale;
                    min_y = min_y.min(y);
                    max_y = max_y.max(y);
                }
                let top = (min_y.floor().max(0.0) as usize).max(clip_top).min(height);
                let bottom = (max_y.ceil().max(0.0) as usize).min(clip_bottom).min(height);
                if top < bottom {
                    rows.start = rows.start.min(top);
                    rows.end = rows.end.max(bottom);
                }
            }
        }
    }
    rows.start.min(rows.end)..rows.end
}

fn include_mesh_rows(
    rows: &mut Range<usize>,
    mesh: &egui::Mesh,
    clip: egui::Rect,
    scale: f32,
    height: usize,
) {
    let bounds = mesh.calc_bounds();
    let top = ((bounds.min.y * scale).floor() as usize).max((clip.min.y * scale).round() as usize);
    let bottom = ((bounds.max.y * scale).ceil() as usize)
        .min((clip.max.y * scale).round() as usize)
        .min(height);
    if top < bottom {
        rows.start = rows.start.min(top);
        rows.end = rows.end.max(bottom);
    }
}

#[derive(Default)]
pub(super) struct Painter {
    textures: HashMap<TextureId, Texture>,
}

impl Painter {
    pub fn update_texture(&mut self, id: TextureId, delta: ImageDelta) {
        let [width, height] = delta.image.size();
        let linear = delta.options.magnification == TextureFilter::Linear;
        if let Some([x, y]) = delta.pos {
            let Some(texture) = self.textures.get_mut(&id) else {
                return;
            };
            texture.linear = linear;
            texture.update([x, y], delta.image);
        } else {
            let pixels = match delta.image {
                ImageData::Color(image) => {
                    Texels::Color(std::sync::Arc::unwrap_or_clone(image).pixels)
                }
                ImageData::Font(image) => {
                    Texels::Font(image.srgba_pixels(None).map(|pixel| pixel.a()).collect())
                }
            };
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

    pub fn paint_strips(
        &self,
        meshes: &[ClippedPrimitive],
        scale: f32,
        width: usize,
        pixels: &mut [u32],
        rows: Range<usize>,
        clear: u32,
        mut present: impl FnMut(usize, &[u32]) -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        let strip_height = pixels.len() / width;
        for top in (rows.start..rows.end).step_by(strip_height) {
            let bottom = (top + strip_height).min(rows.end);
            let strip = &mut pixels[..(bottom - top) * width];
            self.paint(meshes, scale, width, strip, top..bottom, clear);
            present(top, strip)?;
        }
        Ok(())
    }

    fn paint(
        &self,
        meshes: &[ClippedPrimitive],
        scale: f32,
        width: usize,
        pixels: &mut [u32],
        rows: Range<usize>,
        clear: u32,
    ) {
        if rows.is_empty() {
            return;
        }
        debug_assert_eq!(pixels.len(), rows.len() * width);
        pixels.fill(clear);
        let height = rows.end;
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
            if rows.end <= clip.top || rows.start >= clip.bottom {
                continue;
            }
            for indices in mesh.indices.as_chunks::<3>().0 {
                let vertices = indices.map(|index| mesh.vertices[index as usize]);
                if let Some(triangle) = Triangle::new(vertices, scale, clip, &rows) {
                    triangle.paint(texture, width, pixels, &rows);
                }
            }
        }
    }
}

struct Texture {
    width: usize,
    height: usize,
    pixels: Texels,
    linear: bool,
}

enum Texels {
    Color(Vec<Color32>),
    // egui's premultiplied font pixels store the same value in all four channels.
    Font(Vec<u8>),
}

impl Texels {
    fn rgba(&self, index: usize) -> [f32; 4] {
        match self {
            Self::Color(pixels) => rgba(pixels[index]),
            Self::Font(pixels) => [f32::from(pixels[index]); 4],
        }
    }
}

impl Texture {
    fn update(&mut self, [x, y]: [usize; 2], image: ImageData) {
        let [width, height] = image.size();
        if matches!(&image, ImageData::Color(_)) {
            if let Texels::Font(pixels) = &self.pixels {
                self.pixels = Texels::Color(
                    pixels
                        .iter()
                        .map(|&a| Color32::from_rgba_premultiplied(a, a, a, a))
                        .collect(),
                );
            }
        }
        let start = y * self.width;
        let columns = x..x + width;
        match (&mut self.pixels, image) {
            (Texels::Font(pixels), ImageData::Font(image)) => {
                let mut source = image.srgba_pixels(None);
                for row in pixels[start..].chunks_exact_mut(self.width).take(height) {
                    for (pixel, color) in row[columns.clone()].iter_mut().zip(source.by_ref()) {
                        *pixel = color.a();
                    }
                }
            }
            (Texels::Color(pixels), ImageData::Color(image)) => {
                for (row, source) in pixels[start..]
                    .chunks_exact_mut(self.width)
                    .zip(image.pixels.chunks_exact(width))
                {
                    row[columns.clone()].copy_from_slice(source);
                }
            }
            (Texels::Color(pixels), ImageData::Font(image)) => {
                let mut source = image.srgba_pixels(None);
                for row in pixels[start..].chunks_exact_mut(self.width).take(height) {
                    for (pixel, color) in row[columns.clone()].iter_mut().zip(source.by_ref()) {
                        *pixel = color;
                    }
                }
            }
            (Texels::Font(_), ImageData::Color(_)) => unreachable!(),
        }
    }

    fn sample(&self, uv: Pos2) -> [f32; 4] {
        if self.width == 0 || self.height == 0 {
            return [0.0; 4];
        }
        let x = (uv.x * self.width as f32 - 0.5).clamp(0.0, (self.width - 1) as f32);
        let y = (uv.y * self.height as f32 - 0.5).clamp(0.0, (self.height - 1) as f32);
        if !self.linear {
            return self
                .pixels
                .rgba(y.round() as usize * self.width + x.round() as usize);
        }
        let left = x as usize;
        let top = y as usize;
        let right = (left + 1).min(self.width - 1);
        let bottom = (top + 1).min(self.height - 1);
        let top_left = self.pixels.rgba(top * self.width + left);
        let top_right = self.pixels.rgba(top * self.width + right);
        let bottom_left = self.pixels.rgba(bottom * self.width + left);
        let bottom_right = self.pixels.rgba(bottom * self.width + right);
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
    fn new(
        mut vertices: [Vertex; 3],
        scale: f32,
        clip: Bounds,
        rows: &Range<usize>,
    ) -> Option<Self> {
        let [a, b, c] = vertices.map(|v| Pos2::new(v.pos.x * scale, v.pos.y * scale));
        let bounds = Bounds {
            left: (a.x.min(b.x).min(c.x).floor() as usize).max(clip.left),
            top: (a.y.min(b.y).min(c.y).floor() as usize).max(clip.top),
            right: (a.x.max(b.x).max(c.x).ceil() as usize).min(clip.right),
            bottom: (a.y.max(b.y).max(c.y).ceil() as usize).min(clip.bottom),
        };
        if bounds.left >= bounds.right || bounds.top.max(rows.start) >= bounds.bottom.min(rows.end)
        {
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

    fn paint(&self, texture: &Texture, width: usize, pixels: &mut [u32], dirty: &Range<usize>) {
        let bounds = self.bounds;
        let top = bounds.top.max(dirty.start);
        let bottom = bounds.bottom.min(dirty.end);
        if top >= bottom {
            return;
        }
        let [a, b, c] = self.vertices;
        let uniform_color = (a.color == b.color && a.color == c.color).then(|| rgba(a.color));
        let uniform_texel = (a.uv == b.uv && a.uv == c.uv).then(|| texture.sample(a.uv));
        let rows = pixels
            .chunks_exact_mut(width)
            .skip(top - dirty.start)
            .take(bottom - top);
        let y_offset = top - bounds.top;
        if let (Some(color), Some(texel)) = (uniform_color, uniform_texel) {
            let color = modulate(color, texel);
            for (y, row) in rows.enumerate() {
                let row = &mut row[bounds.left..bounds.right];
                let mut start = 0;
                let mut end = row.len();
                for edge in self.edges {
                    edge.clip_span((y + y_offset) as f32 + 0.5, &mut start, &mut end);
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
                    .map(|edge| edge.at(x as f32 + 0.5, (y + y_offset) as f32 + 0.5));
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
    use egui::{pos2, ColorImage, FontImage, Rect, TextureOptions};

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
        painter.paint(&[draw], 1.0, 3, &mut pixels, 0..3, 0x000c0c0c);
        assert_eq!(
            pixels,
            [
                0x860606, 0x860606, 0x0c0c0c, 0x860606, 0x860606, 0x0c0c0c, 0x0c0c0c, 0x0c0c0c,
                0x0c0c0c,
            ]
        );
    }

    #[test]
    fn repainting_changed_rows_matches_a_full_frame() {
        let mut painter = Painter::default();
        let texture = TextureId::Managed(0);
        painter.update_texture(
            texture,
            ImageDelta::full(
                ColorImage::new([1, 1], Color32::WHITE),
                TextureOptions::LINEAR,
            ),
        );
        let bounds = Rect::from_min_max(pos2(0.0, 0.0), pos2(8.0, 8.0));
        let scene = |y| {
            let mut mesh = egui::Mesh::with_texture(texture);
            mesh.add_colored_rect(bounds, Color32::from_gray(100));
            if let Some(y) = y {
                mesh.add_colored_rect(
                    Rect::from_min_max(pos2(1.0, y), pos2(5.0, y + 1.0)),
                    Color32::from_rgba_premultiplied(128, 0, 0, 128),
                );
            }
            mesh.add_colored_rect(
                Rect::from_min_max(pos2(3.0, 0.5), pos2(6.0, 6.5)),
                Color32::from_rgba_premultiplied(0, 0, 64, 64),
            );
            mesh.vertices.last_mut().unwrap().color =
                Color32::from_rgba_premultiplied(0, 0, 96, 96);
            [ClippedPrimitive {
                clip_rect: bounds,
                primitive: Primitive::Mesh(mesh),
            }]
        };
        let mut pixels = [0; 144];
        let mut reference = [0; 144];
        let paint_strips = |scene: &[ClippedPrimitive], pixels: &mut [u32], rows: Range<usize>| {
            let mut strip = [0; 12 * 3];
            painter
                .paint_strips(scene, 1.5, 12, &mut strip, rows, 0x000c0c0c, |top, strip| {
                    let start = top * 12;
                    pixels[start..start + strip.len()].copy_from_slice(strip);
                    Ok(())
                })
                .unwrap();
        };
        let mut previous = scene(Some(1.0));
        paint_strips(&previous, &mut pixels, 0..12);
        painter.paint(&previous, 1.5, 12, &mut reference, 0..12, 0x000c0c0c);
        assert_eq!(pixels, reference);
        for y in [Some(2.5), None, None] {
            let current = scene(y);
            let rows = changed_rows(&previous, &current, 1.5, 12);
            assert!(rows.len() < 12);
            paint_strips(&current, &mut pixels, rows);
            painter.paint(&current, 1.5, 12, &mut reference, 0..12, 0x000c0c0c);
            assert_eq!(pixels, reference);
            previous = current;
        }

        // Insert a mesh between two unchanged layers, then remove it. Its
        // clipped edge rounds differently than its vertex bounds at this DPI.
        let background = previous[0].clone();
        let rect = Rect::from_min_max(pos2(1.0, 0.0), pos2(7.0, 8.0));
        let mut mesh = egui::Mesh::with_texture(texture);
        mesh.add_colored_rect(rect, Color32::from_gray(128));
        let overlay = ClippedPrimitive {
            clip_rect: Rect::from_min_max(pos2(0.0, 2.4), pos2(8.0, 4.4)),
            primitive: Primitive::Mesh(mesh),
        };
        let mut foreground = overlay.clone();
        foreground.clip_rect = Rect::from_min_max(pos2(0.0, 3.0), pos2(4.0, 6.0));
        let base = [background.clone(), foreground.clone()];
        let expanded = [background, overlay, foreground];
        paint_strips(&base, &mut pixels, 0..12);
        let mut moved = expanded.clone();
        moved[1].clip_rect = moved[1].clip_rect.translate(egui::vec2(0.0, 1.0));
        for (before, after, expected) in [
            (&base[..], &expanded[..], 4..7),
            (&expanded[..], &moved[..], 4..8),
            (&moved[..], &base[..], 5..8),
        ] {
            let rows = changed_rows(before, after, 1.5, 12);
            assert_eq!(rows, expected);
            paint_strips(after, &mut pixels, rows);
            painter.paint(after, 1.5, 12, &mut reference, 0..12, 0x000c0c0c);
            assert_eq!(pixels, reference);
        }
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

    #[test]
    fn compact_font_texture_preserves_egui_coverage_through_partial_updates() {
        let mut painter = Painter::default();
        let id = TextureId::Managed(0);
        let font = FontImage::new([2, 2]);
        painter.update_texture(id, ImageDelta::full(font, TextureOptions::LINEAR));
        let mut glyph = FontImage::new([1, 2]);
        glyph.pixels.copy_from_slice(&[0.25, 0.75]);
        let expected: Vec<_> = glyph.srgba_pixels(None).map(rgba).collect();
        painter.update_texture(
            id,
            ImageDelta::partial([1, 0], glyph, TextureOptions::LINEAR),
        );
        let texture = &painter.textures[&id];
        assert!(matches!(&texture.pixels, Texels::Font(pixels) if pixels.len() == 4));
        assert_eq!(texture.sample(pos2(0.75, 0.25)), expected[0]);
        assert_eq!(texture.sample(pos2(0.75, 0.75)), expected[1]);
        assert_eq!(
            texture.sample(pos2(0.75, 0.5)),
            [(expected[0][0] + expected[1][0]) / 2.0; 4]
        );

        painter.update_texture(
            id,
            ImageDelta::partial(
                [0, 1],
                ColorImage::new([1, 1], Color32::RED),
                TextureOptions::LINEAR,
            ),
        );
        let texture = &painter.textures[&id];
        assert_eq!(texture.sample(pos2(0.25, 0.75)), rgba(Color32::RED));
        assert_eq!(texture.sample(pos2(0.75, 0.75)), expected[1]);
    }

    #[test]
    fn changed_rows_ignores_offscreen_clipped_triangles() {
        let texture = TextureId::Managed(0);
        let clip_rect = Rect::from_min_max(pos2(0.0, 20.0), pos2(10.0, 40.0));
        let make_scene = |above_color, in_clip_color, below_color| {
            let mut mesh = egui::Mesh::with_texture(texture);
            mesh.add_colored_rect(
                Rect::from_min_max(pos2(0.0, 2.0), pos2(5.0, 8.0)),
                above_color,
            );
            mesh.add_colored_rect(
                Rect::from_min_max(pos2(0.0, 25.0), pos2(5.0, 30.0)),
                in_clip_color,
            );
            mesh.add_colored_rect(
                Rect::from_min_max(pos2(0.0, 45.0), pos2(5.0, 52.0)),
                below_color,
            );
            [ClippedPrimitive {
                clip_rect,
                primitive: Primitive::Mesh(mesh),
            }]
        };
        let base = make_scene(Color32::BLACK, Color32::BLACK, Color32::BLACK);
        let only_above = make_scene(Color32::RED, Color32::BLACK, Color32::BLACK);
        let only_below = make_scene(Color32::BLACK, Color32::BLACK, Color32::BLUE);
        let both_offscreen = make_scene(Color32::RED, Color32::BLACK, Color32::BLUE);
        let offscreen_and_visible = make_scene(Color32::RED, Color32::GREEN, Color32::BLUE);

        let r_above = changed_rows(&base, &only_above, 1.0, 60);
        assert!(r_above.is_empty(), "{r_above:?}");
        let r_below = changed_rows(&base, &only_below, 1.0, 60);
        assert!(r_below.is_empty(), "{r_below:?}");
        let r_both = changed_rows(&base, &both_offscreen, 1.0, 60);
        // Contiguous diff spans the unchanged middle triangle (25..30),
        // without expanding to the clip boundaries (20..40).
        assert_eq!(r_both, 25..30);
        assert_eq!(
            changed_rows(&base, &offscreen_and_visible, 1.0, 60),
            25..30
        );
    }

    #[test]
    fn sample_returns_transparent_for_zero_sized_texture() {
        let texture = Texture {
            width: 0,
            height: 0,
            pixels: Texels::Color(Vec::new()),
            linear: true,
        };
        assert_eq!(texture.sample(pos2(0.5, 0.5)), [0.0; 4]);
    }
}
