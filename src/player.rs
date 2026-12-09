use rodio::{Decoder, OutputStream, Sink, Source};
use std::fs::File;
use std::io::BufReader;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use walkdir::WalkDir;

#[derive(Clone, Debug)]
pub struct PlayerState {
    pub is_playing: bool,
    pub current_file: Option<String>,
    pub playlist: Vec<PathBuf>,
    pub current_index: usize,
}

pub struct Player {
    pub state: Arc<Mutex<PlayerState>>,
    sink: Option<Sink>,
    _stream: Option<OutputStream>,
}

impl Player {
    pub fn new() -> Result<Self, Box<dyn std::error::Error>> {
        let (stream, stream_handle) = OutputStream::try_default()?;
        let sink = Sink::try_new(&stream_handle)?;

        Ok(Player {
            state: Arc::new(Mutex::new(PlayerState {
                is_playing: false,
                current_file: None,
                playlist: Vec::new(),
                current_index: 0,
            })),
            sink: Some(sink),
            _stream: Some(stream),
        })
    }

    pub fn load_directory(&self, path: &PathBuf) {
        let mut files: Vec<_> = WalkDir::new(path)
            .into_iter()
            .filter_map(|e| e.ok())
            .filter(|e| {
                e.path()
                    .extension()
                    .map(|ext| {
                        matches!(
                            ext.to_str().unwrap_or(""),
                            "mp3" | "wav" | "flac" | "ogg"
                        )
                    })
                    .unwrap_or(false)
            })
            .map(|e| e.path().to_path_buf())
            .collect();

        files.sort();

        let mut state = self.state.lock().unwrap();
        state.playlist = files;
        state.current_index = 0;
    }

    pub fn play(&mut self, path: &PathBuf) -> Result<(), Box<dyn std::error::Error>> {
        if let Some(ref sink) = self.sink {
            sink.stop();
        }

        let file = BufReader::new(File::open(path)?);
        let source = Decoder::new(file)?;
        let _duration_ms = source.total_duration().map(|d| d.as_millis() as u32);

        if let Some(ref sink) = self.sink {
            sink.append(source);
            sink.play();
        }

        let mut state = self.state.lock().unwrap();
        state.is_playing = true;
        state.current_file = Some(path.display().to_string());

        Ok(())
    }

    pub fn pause(&mut self) {
        if let Some(ref sink) = self.sink {
            sink.pause();
        }
        let mut state = self.state.lock().unwrap();
        state.is_playing = false;
    }

    #[allow(dead_code)]
    pub fn resume(&mut self) {
        if let Some(ref sink) = self.sink {
            sink.play();
        }
        let mut state = self.state.lock().unwrap();
        state.is_playing = true;
    }

    pub fn stop(&mut self) {
        if let Some(ref sink) = self.sink {
            sink.stop();
        }
        let mut state = self.state.lock().unwrap();
        state.is_playing = false;
        state.current_file = None;
    }

    pub fn next(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        let mut state = self.state.lock().unwrap();
        if state.current_index + 1 < state.playlist.len() {
            state.current_index += 1;
            let path = state.playlist[state.current_index].clone();
            drop(state);
            self.play(&path)?;
        }
        Ok(())
    }

    pub fn previous(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        let mut state = self.state.lock().unwrap();
        if state.current_index > 0 {
            state.current_index -= 1;
            let path = state.playlist[state.current_index].clone();
            drop(state);
            self.play(&path)?;
        }
        Ok(())
    }
}
