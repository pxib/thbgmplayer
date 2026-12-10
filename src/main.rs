mod bgm;
mod collections;
mod game_data;
mod gui;
#[cfg(windows)]
mod media_controls;
mod pc98;
mod playback;
mod player;
mod pmd;
mod search;

use clap::{Parser, Subcommand};
use player::{archive_playlist, directory_playlist, Player, PlaylistEntry};
use std::error::Error;
use std::io;
use std::path::PathBuf;

#[derive(Parser)]
#[command(about = "Play Touhou BGM archives and audio files")]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    /// Open the desktop player (default)
    Gui {
        /// Open a game folder, game executable, BGM archive, or PC-98 disk image
        path: Option<PathBuf>,
        /// Scan and remember this Touhou collection folder
        #[arg(long)]
        library: Option<PathBuf>,
    },
    /// List tracks in an archive, PC-98 disk image, or audio folder
    List {
        #[arg(default_value = ".")]
        path: PathBuf,
        /// Override the .fmt file next to the archive
        #[arg(long)]
        fmt: Option<PathBuf>,
    },
    /// Play an audio file or one track from an archive or PC-98 disk image
    Play {
        file: PathBuf,
        /// Track number within an archive or disk image, starting at 1
        #[arg(long)]
        track: Option<usize>,
        /// Override the .fmt file next to the archive
        #[arg(long)]
        fmt: Option<PathBuf>,
        /// Play the selected track once
        #[arg(long)]
        once: bool,
    },
    /// Play all tracks in an audio folder or PC-98 disk image sequentially
    PlayAll {
        #[arg(default_value = ".")]
        path: PathBuf,
    },
}

fn input_error(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

fn run(command: Commands) -> Result<(), Box<dyn Error>> {
    match command {
        Commands::Gui { path, library } => gui::run_gui(path, library)?,
        Commands::List { path, fmt } => {
            let archive = bgm::find_bgm_archive(&path)?;
            let entries = if archive.is_some() || fmt.is_some() {
                archive_playlist(archive.as_deref().unwrap_or(&path), fmt.as_deref())?
            } else {
                directory_playlist(&path)
            };
            if entries.is_empty() {
                println!("No audio files found in {}", path.display());
            }
            for (i, entry) in entries.iter().enumerate() {
                match entry {
                    PlaylistEntry::File { path, title: None } => {
                        println!("{}. {}", i + 1, path.display())
                    }
                    archive => println!("{}. {}", i + 1, archive.name()),
                }
            }
        }
        Commands::Play {
            file,
            track,
            fmt,
            once,
        } => {
            let archive = bgm::find_bgm_archive(&file)?;
            let entry = if archive.is_some() || fmt.is_some() {
                let entries =
                    archive_playlist(archive.as_deref().unwrap_or(&file), fmt.as_deref())?;
                let number = track.unwrap_or(1);
                number
                    .checked_sub(1)
                    .and_then(|index| entries.get(index))
                    .cloned()
                    .ok_or_else(|| {
                        input_error(&format!(
                            "Track number must be between 1 and {}",
                            entries.len()
                        ))
                    })?
            } else {
                if track.is_some() {
                    return Err(
                        input_error("--track requires a BGM archive or PC-98 disk image").into(),
                    );
                }
                PlaylistEntry::file(file)
            };
            let mut player = Player::new()?;
            player.play(
                &entry,
                !once
                    && matches!(
                        entry,
                        PlaylistEntry::Archive { .. } | PlaylistEntry::Pc98 { .. }
                    ),
            )?;
            println!("Playing {}. Press Ctrl+C to stop.", entry.name());
            player.wait();
        }
        Commands::PlayAll { path } => {
            let entries = if pc98::is_image(&path) {
                archive_playlist(&path, None)?
            } else {
                directory_playlist(&path)
            };
            if entries.is_empty() {
                println!("No audio files found in {}", path.display());
                return Ok(());
            }
            let mut player = Player::new()?;
            for entry in entries {
                player.play(&entry, false)?;
                println!("Playing {}. Press Ctrl+C to stop.", entry.name());
                player.wait();
            }
        }
    }
    Ok(())
}

fn main() -> std::process::ExitCode {
    match run(Cli::parse().command.unwrap_or(Commands::Gui {
        path: None,
        library: None,
    })) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Error: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}
