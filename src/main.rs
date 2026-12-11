mod archive_vorbis;
mod arrangements;
mod bgm;
mod collections;
#[cfg(windows)]
mod discord_presence;
mod export;
mod export_dialog;
mod game_data;
mod gui;
mod mdrv;
#[cfg(windows)]
mod media_controls;
mod pc98;
mod playback;
mod player;
mod pmd;
mod search;
mod tasofro;

use clap::{Args, Parser, Subcommand};
use player::{archive_playlist, directory_playlist, PlayOptions, Player, PlaylistEntry};
use std::error::Error;
use std::io;
use std::num::NonZeroU32;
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
        #[arg(long, conflicts_with = "loop_count")]
        once: bool,
        #[command(flatten)]
        playback: PlaybackArgs,
    },
    /// Play all tracks in an audio folder or PC-98 disk image sequentially
    PlayAll {
        #[arg(default_value = ".")]
        path: PathBuf,
        #[command(flatten)]
        playback: PlaybackArgs,
    },
}

#[derive(Args)]
struct PlaybackArgs {
    /// Number of passes through the loop section, or 'infinite'
    #[arg(long, value_parser = parse_loop_count)]
    loop_count: Option<LoopCountArg>,
    /// Fade-out duration in seconds (0 disables the fade)
    #[arg(long, default_value = "0", value_parser = parse_fade)]
    fade_out: f64,
}

#[derive(Clone)]
struct LoopCountArg(Option<NonZeroU32>);

fn parse_loop_count(value: &str) -> Result<LoopCountArg, String> {
    if value.eq_ignore_ascii_case("infinite") {
        Ok(LoopCountArg(None))
    } else {
        value
            .parse::<NonZeroU32>()
            .map(|count| LoopCountArg(Some(count)))
            .map_err(|_| "Enter a positive whole number or 'infinite'.".to_owned())
    }
}

fn parse_fade(value: &str) -> Result<f64, String> {
    value
        .parse::<f64>()
        .ok()
        .filter(|seconds| seconds.is_finite() && *seconds >= 0.0)
        .ok_or_else(|| "Enter a finite duration of zero seconds or more.".to_owned())
}

impl PlaybackArgs {
    fn options(&self, default_passes: Option<NonZeroU32>) -> PlayOptions {
        let passes = self
            .loop_count
            .as_ref()
            .map_or(default_passes, |count| count.0);
        PlayOptions {
            passes,
            fade_seconds: if passes.is_some() { self.fade_out } else { 0.0 },
        }
    }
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
                    PlaylistEntry::File { path, title: None, .. } => {
                        println!("{}. {}", i + 1, path.display())
                    }
                    PlaylistEntry::Pc98 { score, .. } if score.title.is_some() => {
                        println!("{}. {} ({})", i + 1, entry.name(), score.name)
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
            playback,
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
            let catalog = arrangement_catalog();
            let mut player = Player::new()?;
            let default_passes = if once || matches!(entry, PlaylistEntry::File { .. }) {
                PlayOptions::ONCE.passes
            } else {
                None
            };
            player.play(&entry, playback.options(default_passes))?;
            print_now_playing(&entry, &catalog);
            player.wait()?;
        }
        Commands::PlayAll { path, playback } => {
            let entries = if pc98::is_image(&path) {
                archive_playlist(&path, None)?
            } else {
                directory_playlist(&path)
            };
            if entries.is_empty() {
                println!("No audio files found in {}", path.display());
                return Ok(());
            }
            let catalog = arrangement_catalog();
            let mut player = Player::new()?;
            for entry in entries {
                player.play(&entry, playback.options(PlayOptions::ONCE.passes))?;
                print_now_playing(&entry, &catalog);
                player.wait()?;
            }
        }
    }
    Ok(())
}

fn arrangement_catalog() -> arrangements::Catalog {
    let (catalog, warning) = arrangements::Catalog::load();
    if let Some(warning) = warning {
        eprintln!("{warning}");
    }
    catalog
}

fn print_now_playing(entry: &PlaylistEntry, catalog: &arrangements::Catalog) {
    println!("Playing {}. Press Ctrl+C to stop.", entry.name());
    let arrangements = catalog.for_track(entry);
    if arrangements.len() > 0 {
        println!("Fan arrangements");
        for arrangement in arrangements {
            println!("  {} — {}", arrangement.title, arrangement.artist);
            if let Some(release) = &arrangement.release {
                println!("    {release}");
            }
            if let Some(url) = arrangement.source_url() {
                println!("    {url}");
            }
        }
    }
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
