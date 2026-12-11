use super::WindowMessage;
use std::io;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Shell::{
    DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass, Shell_NotifyIconW, NIF_ICON,
    NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_SETFOCUS, NIM_SETVERSION, NINF_KEY,
    NIN_SELECT, NOTIFYICONDATAW, NOTIFYICON_VERSION_4,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, PostMessageW, RegisterWindowMessageW, SendMessageW,
    SetForegroundWindow, TrackPopupMenu, HICON, ICON_SMALL, MF_GRAYED, MF_SEPARATOR, MF_STRING,
    SIZE_MINIMIZED, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP, WM_CONTEXTMENU,
    WM_GETICON, WM_LBUTTONUP, WM_NULL, WM_SIZE,
};
use winit::event_loop::EventLoopProxy;

const TRAY_CALLBACK: u32 = WM_APP + 1;
const SUBCLASS_ID: usize = 1;
const RESTORE: usize = 1;
const QUIT: usize = 2;
const TOGGLE_PLAY: usize = 3;
const PREVIOUS: usize = 4;
const NEXT: usize = 5;
const STOP: usize = 6;
const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;

pub(super) enum Event {
    Minimized,
    Activate,
    Menu { x: i32, y: i32 },
    TaskbarCreated,
}

struct Messages {
    proxy: EventLoopProxy<WindowMessage>,
    taskbar_created: u32,
}

pub(super) struct Tray {
    window: HWND,
    _messages: Box<Messages>,
    registered: bool,
}

impl Tray {
    pub(super) fn new(window: HWND, proxy: EventLoopProxy<WindowMessage>) -> io::Result<Self> {
        let messages = Box::new(Messages {
            proxy,
            taskbar_created: unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) },
        });
        // The box has a stable address. Drop removes the subclass before freeing it.
        let data = (&*messages as *const Messages) as usize;
        if !unsafe { SetWindowSubclass(window, Some(window_proc), SUBCLASS_ID, data) }.as_bool() {
            return Err(io::Error::other("Could not monitor Windows tray events"));
        }
        Ok(Self {
            window,
            _messages: messages,
            registered: false,
        })
    }

    pub(super) fn add_icon(&mut self) -> io::Result<()> {
        let mut data = self.icon_data();
        let mut tooltip = [0; 128];
        for (unit, character) in tooltip.iter_mut().zip("Touhou BGM Player".encode_utf16()) {
            *unit = character;
        }
        data.szTip = tooltip;
        data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP;
        // The window owns this icon. Windows copies it when the tray icon is added.
        let icon = HICON(
            unsafe {
                SendMessageW(
                    self.window,
                    WM_GETICON,
                    WPARAM(ICON_SMALL as usize),
                    LPARAM(0),
                )
            }
            .0,
        );
        data.hIcon = icon;
        if icon.is_invalid() {
            return Err(io::Error::other("Could not get the player window icon"));
        }
        if !unsafe { Shell_NotifyIconW(NIM_ADD, &data) }.as_bool() {
            return Err(io::Error::other(
                "Could not add the player to the Windows tray",
            ));
        }
        self.registered = true;
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        if !unsafe { Shell_NotifyIconW(NIM_SETVERSION, &data) }.as_bool() {
            self.remove_icon();
            return Err(io::Error::other(
                "Could not initialize the Windows tray icon",
            ));
        }
        Ok(())
    }

    pub(super) fn is_active(&self) -> bool {
        self.registered
    }

    pub(super) fn remove_icon(&mut self) {
        if self.registered {
            unsafe { Shell_NotifyIconW(NIM_DELETE, &self.icon_data()) };
            self.registered = false;
        }
    }

    pub(super) fn menu(
        &self,
        x: i32,
        y: i32,
        playback: PlaybackMenu,
    ) -> windows::core::Result<Option<MenuAction>> {
        let menu = unsafe { CreatePopupMenu()? };
        let command: windows::core::Result<usize> = (|| unsafe {
            AppendMenuW(menu, MF_STRING, RESTORE, w!("Restore"))?;
            AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null())?;
            let play_label = HSTRING::from(playback.play_label);
            for (id, label, enabled) in [
                (
                    TOGGLE_PLAY,
                    PCWSTR(play_label.as_ptr()),
                    playback.can_toggle_play,
                ),
                (PREVIOUS, w!("Previous"), playback.can_go_previous),
                (NEXT, w!("Next"), playback.can_go_next),
                (STOP, w!("Stop"), playback.can_stop),
            ] {
                let flags = if enabled {
                    MF_STRING
                } else {
                    MF_STRING | MF_GRAYED
                };
                AppendMenuW(menu, flags, id, label)?;
            }
            AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null())?;
            AppendMenuW(menu, MF_STRING, QUIT, w!("Quit"))?;
            // Give the menu focus so it dismisses when the user clicks away.
            let _ = SetForegroundWindow(self.window);
            let command = TrackPopupMenu(
                menu,
                TPM_NONOTIFY | TPM_RETURNCMD | TPM_RIGHTBUTTON,
                x,
                y,
                0,
                self.window,
                None,
            );
            let _ = PostMessageW(self.window, WM_NULL, WPARAM(0), LPARAM(0));
            Ok(command.0 as usize)
        })();
        let _ = unsafe { DestroyMenu(menu) };
        let action = match command? {
            RESTORE => Some(MenuAction::Restore),
            TOGGLE_PLAY => Some(MenuAction::TogglePlay),
            PREVIOUS => Some(MenuAction::Previous),
            NEXT => Some(MenuAction::Next),
            STOP => Some(MenuAction::Stop),
            QUIT => Some(MenuAction::Quit),
            _ => None,
        };
        if !matches!(action, Some(MenuAction::Restore | MenuAction::Quit)) {
            unsafe { Shell_NotifyIconW(NIM_SETFOCUS, &self.icon_data()) };
        }
        Ok(action)
    }

    fn icon_data(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.window,
            uID: 1,
            uCallbackMessage: TRAY_CALLBACK,
            ..Default::default()
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.remove_icon();
        unsafe { RemoveWindowSubclass(self.window, Some(window_proc), SUBCLASS_ID) };
    }
}

pub(super) enum MenuAction {
    Restore,
    TogglePlay,
    Previous,
    Next,
    Stop,
    Quit,
}

pub(super) struct PlaybackMenu {
    pub play_label: &'static str,
    pub can_toggle_play: bool,
    pub can_go_previous: bool,
    pub can_go_next: bool,
    pub can_stop: bool,
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    data: usize,
) -> LRESULT {
    // Only post events from the subclass. Window changes run in the event loop,
    // after winit has processed the native size change.
    let messages = unsafe { &*(data as *const Messages) };
    let event = match message {
        TRAY_CALLBACK => {
            let event = match lparam.0 as u16 as u32 {
                WM_LBUTTONUP | NIN_SELECT | NIN_KEYSELECT => Some(Event::Activate),
                WM_CONTEXTMENU => Some(Event::Menu {
                    x: wparam.0 as i16 as i32,
                    y: (wparam.0 >> 16) as i16 as i32,
                }),
                _ => None,
            };
            if let Some(event) = event {
                let _ = messages.proxy.send_event(WindowMessage::Tray(event));
            }
            return LRESULT(0);
        }
        WM_SIZE if wparam.0 == SIZE_MINIMIZED as usize => Some(Event::Minimized),
        message if message != 0 && message == messages.taskbar_created => {
            Some(Event::TaskbarCreated)
        }
        _ => None,
    };
    if let Some(event) = event {
        let _ = messages.proxy.send_event(WindowMessage::Tray(event));
    }
    unsafe { DefSubclassProc(window, message, wparam, lparam) }
}
