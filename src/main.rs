mod gui;
mod player;

use clap::{Parser, Subcommand};
use player::Player;
use std::path::PathBuf;
use walkdir::WalkDir;

#[derive(Parser)]
#[command(name = "Touhou BGM Player")]
#[command(about = "Play Touhou background music files", long_about = None)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    /// Open the GUI player (default)
    Gui,
    /// List all available BGM files
    List {
        #[arg(default_value = ".")]
        path: PathBuf,
    },
    /// Play a single BGM file
    Play {
        file: PathBuf,
    },
    /// Play all BGM files in a directory
    PlayAll {
        #[arg(default_value = ".")]
        path: PathBuf,
    },
}

fn list_bgm_files(path: &PathBuf) {
    let mut files: Vec<_> = WalkDir::new(path)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.path()
                .extension()
                .map(|ext| matches!(ext.to_str().unwrap_or(""), "mp3" | "wav" | "flac" | "ogg"))
                .unwrap_or(false)
        })
        .collect();

    files.sort_by_key(|e| e.path().to_path_buf());

    if files.is_empty() {
        println!("No BGM files found in {}", path.display());
        return;
    }

    println!("Found {} BGM files:\n", files.len());
    for (i, entry) in files.iter().enumerate() {
        println!("{}. {}", i + 1, entry.path().display());
    }
}

fn play_file(path: &PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    if !path.exists() {
        eprintln!("File not found: {}", path.display());
        return Ok(());
    }
    println!("Playing: {}", path.display());
    let mut player = Player::new()?;
    player.play(path)?;
    println!("Press Ctrl+C to stop...");
    std::thread::sleep(std::time::Duration::from_secs(u64::MAX));
    Ok(())
}

fn play_all_in_directory(path: &PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    let mut player = Player::new()?;
    player.load_directory(path);

    let state = player.state.lock().unwrap();
    if state.playlist.is_empty() {
        println!("No BGM files found in {}", path.display());
        return Ok(());
    }
    let count = state.playlist.len();
    let first = state.playlist[0].clone();
    drop(state);

    println!("Playing {} files. Press Ctrl+C to stop...\n", count);
    player.play(&first)?;

    std::thread::sleep(std::time::Duration::from_secs(u64::MAX));
    Ok(())
}

fn main() {
    let cli = Cli::parse();

    match cli.command.unwrap_or(Commands::Gui) {
        Commands::Gui => {
            if let Err(e) = gui::run_gui() {
                eprintln!("GUI error: {}", e);
            }
        }
        Commands::List { path } => list_bgm_files(&path),
        Commands::Play { file } => {
            if let Err(e) = play_file(&file) {
                eprintln!("Error: {}", e);
            }
        }
        Commands::PlayAll { path } => {
            if let Err(e) = play_all_in_directory(&path) {
                eprintln!("Error: {}", e);
            }
        }
    }
}
