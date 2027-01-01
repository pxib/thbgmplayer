#![cfg_attr(windows, windows_subsystem = "windows")]

mod archive_vorbis;
mod arrangements;
mod bgm;
mod character_themes;
mod collections;
#[cfg(windows)]
mod discord_presence;
mod export;
mod export_dialog;
mod game_data;
mod gui;
mod malice_eater;
mod mdrv;
#[cfg(windows)]
mod media_controls;
mod music_context;
mod music_room;
mod new_classic;
mod pc98;
mod pcm_cache;
mod playback;
mod player;
mod pmd;
mod search;
mod seihou;
mod tasofro;
mod themes;

use std::process::ExitCode;

fn main() -> ExitCode {
    match gui::run_gui() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            show_error(&error.to_string());
            ExitCode::FAILURE
        }
    }
}

#[cfg(windows)]
fn show_error(message: &str) {
    use windows::core::{w, PCWSTR};
    use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};

    let message: Vec<u16> = message.encode_utf16().chain([0]).collect();
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(message.as_ptr()),
            w!("Touhou BGM Player"),
            MB_OK | MB_ICONERROR,
        );
    }
}

#[cfg(not(windows))]
fn show_error(message: &str) {
    eprintln!("Error: {message}");
}
