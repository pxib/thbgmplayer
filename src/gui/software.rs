use super::{add_japanese_font, hwnd, viewport, TouhouPlayerApp};
use egui::ViewportId;
use egui_winit::accesskit_winit::ActionRequestEvent;
use std::error::Error;
use std::io;
use std::time::Instant;
use windows::core::PCWSTR;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{
    GetDC, ReleaseDC, StretchDIBits, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, SRCCOPY,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use winit::event::{Event, WindowEvent};
use winit::event_loop::{ControlFlow, EventLoopBuilder};
use winit::window::{Theme, Window};

mod renderer;
mod tray;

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
    let window = egui_winit::create_window(&ctx, &event_loop, &viewport())?;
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
    let mut pixels = Vec::new();
    let mut repaint_at: Option<Instant> = None;
    let mut render_error = None;
    window.request_redraw();

    event_loop.run(|event, target| {
        let mut closing = false;
        match event {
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
                        pixels = Vec::new();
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
                let due = repaint_at.is_some_and(|at| at <= Instant::now());
                if due {
                    repaint_at = None;
                }
                target
                    .set_control_flow(repaint_at.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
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
        if let Err(error) = paint(&window, handle, &mut pixels, &mut painter, &ctx, output) {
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
    pixels: &mut Vec<u32>,
    painter: &mut renderer::Painter,
    ctx: &egui::Context,
    output: egui::FullOutput,
) -> io::Result<()> {
    for (id, delta) in output.textures_delta.set {
        painter.update_texture(id, delta);
    }
    let size = window.inner_size();
    if size.width != 0
        && size.height != 0
        && window.is_visible() == Some(true)
        && window.is_minimized() != Some(true)
    {
        let area = size.width as usize * size.height as usize;
        if pixels.capacity() / 2 > area {
            *pixels = Vec::new();
        }
        pixels.resize(area, 0);
        let meshes = ctx.tessellate(output.shapes, output.pixels_per_point);
        painter.paint(
            &meshes,
            output.pixels_per_point,
            size.width as usize,
            pixels,
        );
        window.pre_present_notify();
        present(handle, size.width as i32, size.height as i32, pixels)?;
    } else {
        *pixels = Vec::new();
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
