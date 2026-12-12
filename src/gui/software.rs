use super::{add_japanese_font, hwnd, viewport, TouhouPlayerApp};
use egui::{epaint::ClippedPrimitive, ViewportId};
use egui_winit::accesskit_winit::ActionRequestEvent;
use std::error::Error;
use std::io;
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{
    GetDC, ReleaseDC, StretchDIBits, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, SRCCOPY,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use winit::dpi::PhysicalSize;
use winit::event::{Event, StartCause, WindowEvent};
use winit::event_loop::{ControlFlow, EventLoopBuilder};
use winit::window::{Theme, Window};

mod renderer;
mod tray;

const SOFTWARE_REPAINT_INTERVAL: Duration = Duration::from_millis(33);

#[derive(Default)]
struct Frame {
    pixels: Vec<u32>,
    scene: Option<Scene>,
}

struct Scene {
    size: PhysicalSize<u32>,
    pixels_per_point: f32,
    meshes: Vec<ClippedPrimitive>,
}

enum WindowMessage {
    Repaint(Instant),
    Accessibility(ActionRequestEvent),
    Tray(tray::Event),
}

impl From<ActionRequestEvent> for WindowMessage {
    fn from(request: ActionRequestEvent) -> Self {
        Self::Accessibility(request)
    }
}

pub fn run() -> Result<(), Box<dyn Error>> {
    let event_loop = EventLoopBuilder::<WindowMessage>::with_user_event().build()?;
    let ctx = egui::Context::default();
    let window = egui_winit::create_window(&ctx, &event_loop, &viewport().with_visible(false))?;
    let handle =
        hwnd(&window).ok_or_else(|| io::Error::other("Could not get the player window"))?;
    apply_theme(&ctx, window.theme().unwrap_or(Theme::Dark));
    let mut input = egui_winit::State::new(
        ctx.clone(),
        ViewportId::ROOT,
        &window,
        Some(window.scale_factor() as f32),
        Some(4096),
    );

    let proxy = event_loop.create_proxy();
    let mut tray = tray::Tray::new(handle, proxy.clone());
    let repaint = proxy.clone();
    ctx.set_request_repaint_callback(move |request| {
        if let Some(at) = Instant::now().checked_add(request.delay) {
            let _ = repaint.send_event(WindowMessage::Repaint(at));
        }
    });
    let accessible_ctx = ctx.clone();
    input.init_accesskit(&window, proxy, move || {
        accessible_ctx.enable_accesskit();
        accessible_ctx.request_repaint();
        accessible_ctx.accesskit_placeholder_tree_update()
    });

    add_japanese_font(&ctx);
    let mut app = TouhouPlayerApp::new(&ctx, Some(handle));
    if let Err(error) = &tray {
        app.status = error.to_string();
    }
    let mut painter = renderer::Painter::default();
    let mut frame = Frame::default();
    let mut repaint_at: Option<Instant> = None;
    let mut next_scheduled_frame = Instant::now();
    let mut render_error = None;
    event_loop.run(|event, target| {
        let show_window = matches!(event, Event::NewEvents(StartCause::Init));
        let mut closing = false;
        match event {
            Event::NewEvents(StartCause::Init) => {}
            Event::WindowEvent { window_id, event } if window_id == window.id() => {
                let response = input.on_window_event(&window, &event);
                match event {
                    WindowEvent::CloseRequested => closing = true,
                    WindowEvent::RedrawRequested => {}
                    WindowEvent::Destroyed => {
                        target.exit();
                        return;
                    }
                    WindowEvent::ThemeChanged(theme) => {
                        apply_theme(&ctx, theme);
                        window.request_redraw();
                        return;
                    }
                    WindowEvent::CursorMoved { .. }
                        if !response.consumed && !ctx.input(|i| i.pointer.any_down()) =>
                    {
                        use egui::Event::PointerMoved;

                        // Keep the latest hover position without merging across clicks or scrolls.
                        let events = &mut input.egui_input_mut().events;
                        if matches!(events.as_slice(), [.., PointerMoved(_), PointerMoved(_)]) {
                            events.remove(events.len() - 2);
                        }
                        let now = Instant::now();
                        repaint_at = Some(repaint_at.map_or(now, |current| current.min(now)));
                        return;
                    }
                    _ => {
                        if response.repaint {
                            window.request_redraw();
                        }
                        return;
                    }
                }
            }
            Event::UserEvent(WindowMessage::Repaint(at)) => {
                repaint_at = Some(repaint_at.map_or(at, |current| current.min(at)));
                return;
            }
            Event::UserEvent(WindowMessage::Accessibility(event))
                if event.window_id == window.id() =>
            {
                input.on_accesskit_action_request(event.request);
                window.request_redraw();
                return;
            }
            Event::UserEvent(WindowMessage::Tray(event)) => {
                let Ok(tray) = &mut tray else { return };
                match event {
                    tray::Event::Minimized if window.is_minimized() == Some(true) => {
                        frame = Frame::default();
                        if app.minimize_to_tray && !tray.is_active() {
                            match tray.add_icon() {
                                Ok(()) => window.set_visible(false),
                                Err(error) => app.status = error.to_string(),
                            }
                        }
                    }
                    tray::Event::Activate if tray.is_active() => restore_from_tray(&window, tray),
                    tray::Event::Menu { x, y } if tray.is_active() => {
                        app.sync_playback();
                        let play_label = app.play_button_label();
                        let action = tray.menu(
                            x,
                            y,
                            tray::PlaybackMenu {
                                play_label,
                                can_toggle_play: app.can_toggle_play(),
                                can_go_previous: app.neighbor_available(false),
                                can_go_next: app.neighbor_available(true),
                                can_stop: app.playback.playing.is_some(),
                            },
                        );
                        app.sync_playback();
                        use tray::MenuAction::*;
                        match action {
                            Ok(Some(Restore)) => restore_from_tray(&window, tray),
                            Ok(Some(TogglePlay)) if app.play_button_label() == play_label => {
                                app.toggle_play();
                            }
                            Ok(Some(Previous)) => app.step(false),
                            Ok(Some(Next)) => app.step(true),
                            Ok(Some(Stop)) => app.stop(),
                            Ok(Some(Quit)) => closing = true,
                            Ok(_) => {}
                            Err(error) => {
                                app.status = format!("Could not open the tray menu: {error}");
                                restore_from_tray(&window, tray);
                            }
                        }
                    }
                    tray::Event::TaskbarCreated if tray.is_active() => {
                        tray.remove_icon();
                        if let Err(error) = tray.add_icon() {
                            app.status = error.to_string();
                            restore_from_tray(&window, tray);
                        }
                    }
                    _ => {}
                }
                if !closing {
                    return;
                }
            }
            Event::AboutToWait => {
                // Hover and egui's follow-up repaints share the same frame budget.
                let scheduled = repaint_at.map(|at| at.max(next_scheduled_frame));
                let due = scheduled.is_some_and(|at| at <= Instant::now());
                if due {
                    repaint_at = None;
                }
                target.set_control_flow(match scheduled {
                    Some(at) if !due => ControlFlow::WaitUntil(at),
                    _ => ControlFlow::Wait,
                });
                if !due {
                    return;
                }
                if window.is_visible() == Some(true) && window.is_minimized() != Some(true) {
                    window.request_redraw();
                    return;
                }
                // A minimized window may never get a redraw event. Still let
                // the app receive updates, including completion of a cancelled export.
            }
            _ => return,
        }

        next_scheduled_frame = Instant::now() + SOFTWARE_REPAINT_INTERVAL;
        let mut raw = input.take_egui_input(&window);
        let viewport = raw.viewports.entry(ViewportId::ROOT).or_default();
        egui_winit::update_viewport_info(viewport, &ctx, &window);
        if closing {
            viewport.events.push(egui::ViewportEvent::Close);
        }
        let mut output = ctx.run(raw, |ctx| app.update(ctx));
        if let Some(link) = output.platform_output.open_url.take() {
            if let Err(error) = open_link(handle, &link.url) {
                app.status = format!("Could not open the link: {error}");
                ctx.request_repaint();
            }
        }
        input.handle_platform_output(&window, std::mem::take(&mut output.platform_output));
        if let Some(root) = output.viewport_output.remove(&ViewportId::ROOT) {
            use egui::ViewportCommand::{CancelClose, Close};
            if (closing || root.commands.contains(&Close)) && !root.commands.contains(&CancelClose)
            {
                target.exit();
                return;
            }
            let mut screenshot_requested = false;
            egui_winit::process_viewport_commands(
                &ctx,
                &mut egui::ViewportInfo::default(),
                root.commands,
                &window,
                window.has_focus(),
                &mut screenshot_requested,
            );
        }
        if let Err(error) = paint(
            &window,
            handle,
            &mut frame,
            &mut painter,
            &ctx,
            output,
            show_window,
        ) {
            render_error = Some(error);
            target.exit();
        }
    })?;
    render_error.map_or(Ok(()), |error| Err(error.into()))
}

fn restore_from_tray(window: &Window, tray: &mut tray::Tray) {
    window.set_visible(true);
    window.set_minimized(false);
    window.focus_window();
    window.request_redraw();
    tray.remove_icon();
}

fn open_link(window: HWND, url: &str) -> io::Result<()> {
    if !(url.starts_with("https://") || url.starts_with("http://"))
        || url.chars().any(char::is_control)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Expected an HTTP or HTTPS link",
        ));
    }
    let url: Vec<_> = url.encode_utf16().chain([0]).collect();
    // Hand the URL directly to the system's registered browser.
    let result = unsafe {
        ShellExecuteW(
            window,
            PCWSTR::null(),
            PCWSTR(url.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    if result.0 <= 32 {
        return Err(io::Error::other(format!(
            "Windows shell error {}",
            result.0
        )));
    }
    Ok(())
}

fn apply_theme(ctx: &egui::Context, theme: Theme) {
    let visuals = match theme {
        Theme::Light => egui::Visuals::light(),
        Theme::Dark => egui::Visuals::dark(),
    };
    ctx.set_visuals(visuals);
}

fn paint(
    window: &Window,
    handle: HWND,
    frame: &mut Frame,
    painter: &mut renderer::Painter,
    ctx: &egui::Context,
    output: egui::FullOutput,
    show_window: bool,
) -> io::Result<()> {
    let textures_changed = !output.textures_delta.set.is_empty();
    for (id, delta) in output.textures_delta.set {
        painter.update_texture(id, delta);
    }
    let size = window.inner_size();
    let drawable = size.width != 0
        && size.height != 0
        && (show_window
            || (window.is_visible() == Some(true) && window.is_minimized() != Some(true)));
    if drawable {
        let scene = Scene {
            size,
            pixels_per_point: output.pixels_per_point,
            meshes: ctx.tessellate(output.shapes, output.pixels_per_point),
        };
        let width = size.width as usize;
        let height = size.height as usize;
        let area = width * height;
        if frame.pixels.capacity() / 2 > area {
            frame.pixels = Vec::new();
        }
        frame.pixels.resize(area, 0);
        let previous = frame.scene.as_ref().filter(|previous| {
            !textures_changed
                && previous.size == scene.size
                && previous.pixels_per_point == scene.pixels_per_point
        });
        let rows = previous.map_or(0..height, |previous| {
            renderer::changed_rows(
                &previous.meshes,
                &scene.meshes,
                scene.pixels_per_point,
                height,
            )
        });
        painter.paint(
            &scene.meshes,
            scene.pixels_per_point,
            width,
            &mut frame.pixels,
            rows,
        );
        frame.scene = Some(scene);
    } else {
        *frame = Frame::default();
    }
    if show_window {
        // Prepare the first frame offscreen, then show the window for the GDI blit.
        window.set_visible(true);
        window.request_redraw();
    }
    if drawable {
        // Windows may be asking us to restore exposed pixels from the cached frame.
        window.pre_present_notify();
        present(handle, size.width as i32, size.height as i32, &frame.pixels)?;
    }
    if !output.textures_delta.free.is_empty() {
        frame.scene = None;
    }
    for id in output.textures_delta.free {
        painter.free_texture(id);
    }
    Ok(())
}

fn present(handle: HWND, width: i32, height: i32, pixels: &[u32]) -> io::Result<()> {
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height, // top-down, in the same order as the renderer
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    // The DC is borrowed and released on this thread. GDI reads the bitmap
    // synchronously using the dimensions and stride specified above.
    let lines = unsafe {
        let dc = GetDC(handle);
        if dc.is_invalid() {
            return Err(io::Error::last_os_error());
        }
        let lines = StretchDIBits(
            dc,
            0,
            0,
            width,
            height,
            0,
            0,
            width,
            height,
            Some(pixels.as_ptr().cast()),
            &info,
            DIB_RGB_COLORS,
            SRCCOPY,
        );
        ReleaseDC(handle, dc);
        lines
    };
    if lines == -1 {
        return Err(io::Error::other("Could not draw the player window"));
    }
    Ok(())
}
