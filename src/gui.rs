use crate::player::Player;
use eframe::egui;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

pub struct TouhouPlayerApp {
    player: Arc<Mutex<Player>>,
    directory_path: String,
    status_message: String,
}

impl TouhouPlayerApp {
    pub fn new(_cc: &eframe::CreationContext<'_>) -> Self {
        let player = match Player::new() {
            Ok(p) => Arc::new(Mutex::new(p)),
            Err(e) => {
                eprintln!("Failed to initialize player: {}", e);
                std::process::exit(1);
            }
        };

        Self {
            player,
            directory_path: String::from("."),
            status_message: String::from("Ready"),
        }
    }
}

impl eframe::App for TouhouPlayerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("🎵 Touhou BGM Player");
            ui.separator();

            // Directory selection
            ui.horizontal(|ui| {
                ui.label("Directory:");
                ui.text_edit_singleline(&mut self.directory_path);
                if ui.button("Load").clicked() {
                    let path = PathBuf::from(&self.directory_path);
                    if path.exists() {
                        let player = self.player.lock().unwrap();
                        player.load_directory(&path);
                        self.status_message = format!("Loaded directory: {}", self.directory_path);
                    } else {
                        self.status_message = "Directory not found!".to_string();
                    }
                }
            });

            ui.separator();

            // Current playing info
            let player = self.player.lock().unwrap();
            let state = player.state.lock().unwrap();
            
            ui.group(|ui| {
                ui.label("Now Playing:");
                if let Some(ref file) = state.current_file {
                    ui.label(file);
                } else {
                    ui.label("No file playing");
                }
                ui.label(format!("Track {} of {}", 
                    if state.playlist.is_empty() { 0 } else { state.current_index + 1 },
                    state.playlist.len()
                ));
            });

            drop(state);
            drop(player);

            ui.separator();

            // Playback controls
            ui.horizontal(|ui| {
                if ui.button("⏮ Previous").clicked() {
                    let mut player = self.player.lock().unwrap();
                    if let Err(e) = player.previous() {
                        self.status_message = format!("Error: {}", e);
                    }
                }

                let player = self.player.lock().unwrap();
                let is_playing = player.state.lock().unwrap().is_playing;
                drop(player);

                if is_playing {
                    if ui.button("⏸ Pause").clicked() {
                        let mut player = self.player.lock().unwrap();
                        player.pause();
                        self.status_message = "Paused".to_string();
                    }
                } else {
                    if ui.button("▶ Play").clicked() {
                        let mut player = self.player.lock().unwrap();
                        let state = player.state.lock().unwrap();
                        if !state.playlist.is_empty() {
                            let path = state.playlist[state.current_index].clone();
                            drop(state);
                            if let Err(e) = player.play(&path) {
                                self.status_message = format!("Error: {}", e);
                            } else {
                                self.status_message = "Playing".to_string();
                            }
                        } else {
                            self.status_message = "No playlist loaded".to_string();
                        }
                    }
                }

                if ui.button("⏹ Stop").clicked() {
                    let mut player = self.player.lock().unwrap();
                    player.stop();
                    self.status_message = "Stopped".to_string();
                }

                if ui.button("⏭ Next").clicked() {
                    let mut player = self.player.lock().unwrap();
                    if let Err(e) = player.next() {
                        self.status_message = format!("Error: {}", e);
                    }
                }
            });

            ui.separator();

            // Playlist — snapshot state so we can release the lock before mutating
            let (playlist_names, current_index): (Vec<(usize, String, PathBuf)>, usize) = {
                let player = self.player.lock().unwrap();
                let state = player.state.lock().unwrap();
                let names = state
                    .playlist
                    .iter()
                    .enumerate()
                    .map(|(i, p)| {
                        let name = p
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("Unknown")
                            .to_string();
                        (i, name, p.clone())
                    })
                    .collect();
                (names, state.current_index)
            };

            let mut clicked_track: Option<(usize, PathBuf)> = None;

            ui.group(|ui| {
                ui.label("Playlist:");
                egui::ScrollArea::vertical()
                    .max_height(300.0)
                    .show(ui, |ui| {
                        for (i, name, path) in &playlist_names {
                            let is_current = *i == current_index;
                            let label = if is_current {
                                format!("▶ {}", name)
                            } else {
                                format!("  {}", name)
                            };
                            if ui.selectable_label(is_current, label).clicked() {
                                clicked_track = Some((*i, path.clone()));
                            }
                        }
                    });
            });

            if let Some((i, path)) = clicked_track {
                let mut player = self.player.lock().unwrap();
                player.state.lock().unwrap().current_index = i;
                if let Err(e) = player.play(&path) {
                    self.status_message = format!("Error: {}", e);
                }
            }

            ui.separator();

            // Status bar
            ui.label(&self.status_message);
        });
    }
}

pub fn run_gui() -> Result<(), eframe::Error> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([600.0, 500.0])
            .with_title("Touhou BGM Player"),
        ..Default::default()
    };

    eframe::run_native(
        "Touhou BGM Player",
        options,
        Box::new(|cc| Box::new(TouhouPlayerApp::new(cc))),
    )
}
