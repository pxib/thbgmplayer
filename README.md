# Touhou BGM Player

A command-line music player for Touhou background music written in Rust.

## Features

- Play individual audio files (MP3, WAV, FLAC, OGG)
- List all BGM files in a directory
- Play all files in a directory sequentially

## Installation

```bash
cargo build --release
```

## Usage

### List available BGM files
```bash
cargo run -- list /path/to/bgm/files
```

### Play a specific file
```bash
cargo run -- play /path/to/bgm/file.mp3
```

### Play all files in a directory
```bash
cargo run -- play-all /path/to/bgm/files
```

## Controls

- Press `Ctrl+C` to stop playback

## Requirements

- Rust 1.70 or later
- Audio output device
