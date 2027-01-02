#[cfg(windows)]
use super::pick_folder;
use super::{GameSelection, SearchIndex, SearchResults, TouhouPlayerApp};
use crate::collections;
use crate::music_room::{MusicRoom, TitleLanguage};
use crate::playback::{Command, FadeOut, LoopCount, PlaybackMode, PlaybackSettings};
use crate::player::Soundtrack;
use crate::pmd::Renderer;
use serde::{Deserialize, Serialize};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc};

pub(super) struct OutputDeviceChange {
    pub(super) device: Option<String>,
    pub(super) result: mpsc::Receiver<Result<(), String>>,
}

pub(super) fn library_settings_path() -> std::io::Result<PathBuf> {
    Ok(collections::config_dir()?.join("library-folder.txt"))
}

pub(super) fn player_settings_path() -> std::io::Result<PathBuf> {
    Ok(collections::config_dir()?.join("player-settings.json"))
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct PlayerSettings {
    pub(super) volume: u8,
    pub(super) selection: Option<GameSelection>,
    pub(super) playback_mode: PlaybackMode,
    pub(super) playback_settings: PlaybackSettings,
    pub(super) output_device: Option<String>,
    pub(super) title_language: TitleLanguage,
    pub(super) translation_folder: String,
    pub(super) export_folder: String,
    #[cfg(windows)]
    pub(super) minimize_to_tray: bool,
    #[cfg(windows)]
    pub(super) discord_enabled: bool,
}

impl Default for PlayerSettings {
    fn default() -> Self {
        Self {
            volume: 25,
            selection: None,
            playback_mode: PlaybackMode::default(),
            playback_settings: PlaybackSettings::default(),
            output_device: None,
            title_language: TitleLanguage::default(),
            translation_folder: String::new(),
            export_folder: String::new(),
            #[cfg(windows)]
            minimize_to_tray: false,
            #[cfg(windows)]
            discord_enabled: false,
        }
    }
}

impl PlayerSettings {
    pub(super) fn load(path: &Path) -> Option<Self> {
        match std::fs::read_to_string(path) {
            Ok(contents) => serde_json::from_str::<Self>(&contents).ok().map(|mut s| {
                s.volume = s.volume.min(100);
                s
            }),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let legacy = path.with_extension("txt");
                std::fs::read_to_string(legacy)
                    .ok()
                    .and_then(|contents| Self::decode(&contents))
            }
            Err(_) => None,
        }
    }

    pub(super) fn decode(contents: &str) -> Option<Self> {
        let (contents, export_folder) = contents
            .rsplit_once("\nexport-folder=")
            .map_or((contents, String::new()), |(contents, folder)| {
                (contents, folder.to_owned())
            });
        let mut fields = contents.splitn(5, '\n');
        let mut header = fields.next()?.split('\t');
        let volume_and_mode = header.next()?;
        let (volume, mode) = volume_and_mode
            .split_once(' ')
            .unwrap_or((volume_and_mode, ""));
        let loops = match header.next() {
            Some("infinite") => LoopCount::Infinite,
            Some(value) => value.parse().map_or(LoopCount::ByMode, LoopCount::Finite),
            None => LoopCount::ByMode,
        };
        let fade = match header.next() {
            Some(value) if value.starts_with("custom=") => value[7..]
                .parse::<f64>()
                .ok()
                .filter(|seconds| seconds.is_finite() && *seconds > 0.0)
                .map_or(FadeOut::Disabled, FadeOut::Custom),
            Some(value) => value
                .parse::<u8>()
                .ok()
                .filter(|seconds| FadeOut::PRESETS.contains(seconds))
                .map_or(FadeOut::Disabled, FadeOut::Preset),
            None => FadeOut::Disabled,
        };
        let output_device = header
            .next()
            .filter(|name| !name.is_empty())
            .map(str::to_owned);
        let flags = header.collect::<Vec<_>>();
        let title_language = flags
            .iter()
            .find_map(|field| field.strip_prefix("titles="))
            .and_then(|label| {
                TitleLanguage::ALL
                    .into_iter()
                    .find(|value| value.label() == label)
            })
            .unwrap_or_default();
        let translation_folder = flags
            .iter()
            .find_map(|field| field.strip_prefix("music-patch="))
            .and_then(|value| serde_json::from_str(value).ok())
            .unwrap_or_default();
        let volume = volume.parse::<u8>().ok()?.min(100);
        let playback_mode = PlaybackMode::ALL
            .into_iter()
            .find(|option| option.label() == mode)
            .unwrap_or_default();
        let track = fields.next()?.parse().ok()?;
        let index_bytes = fields.next()?.parse::<usize>().ok()?;
        let paths = fields.next()?;
        let index = paths.get(..index_bytes)?;
        let path = paths.get(index_bytes..)?;
        let selection = (!path.is_empty()).then(|| GameSelection {
            path: PathBuf::from(path),
            index_path: (!index.is_empty()).then(|| PathBuf::from(index)),
            track,
            soundtrack: flags
                .iter()
                .find_map(|flag| flag.strip_prefix("soundtrack="))
                .and_then(|key| {
                    Soundtrack::PAIRS
                        .into_iter()
                        .flatten()
                        .find(|soundtrack| soundtrack.key() == key)
                }),
        });
        Some(Self {
            volume,
            selection,
            playback_mode,
            playback_settings: PlaybackSettings {
                loops,
                fade,
                pc98_renderer: if flags.contains(&"pc98=pmdwin") {
                    Renderer::PmdWin
                } else {
                    Renderer::Ym2608
                },
            },
            output_device,
            title_language,
            translation_folder,
            export_folder,
            #[cfg(windows)]
            discord_enabled: flags.contains(&"discord"),
            #[cfg(windows)]
            minimize_to_tray: flags.contains(&"tray"),
        })
    }

    #[cfg(test)]
    pub(super) fn encode(&self) -> String {
        let (track, index, path) = if let Some(selection) = &self.selection {
            (
                selection.track,
                selection
                    .index_path
                    .as_deref()
                    .map(Path::to_string_lossy)
                    .unwrap_or_default(),
                selection.path.to_string_lossy(),
            )
        } else {
            (0, Default::default(), Default::default())
        };
        let loops = match self.playback_settings.loops {
            LoopCount::ByMode => "default".to_owned(),
            LoopCount::Infinite => "infinite".to_owned(),
            LoopCount::Finite(count) => count.to_string(),
        };
        let fade = match self.playback_settings.fade {
            FadeOut::Disabled => "0".to_owned(),
            FadeOut::Preset(seconds) => seconds.to_string(),
            FadeOut::Custom(seconds) => format!("custom={seconds}"),
        };
        #[cfg(windows)]
        let discord = if self.discord_enabled {
            "\tdiscord"
        } else {
            ""
        };
        #[cfg(not(windows))]
        let discord = "";
        #[cfg(windows)]
        let tray = if self.minimize_to_tray { "\ttray" } else { "" };
        #[cfg(not(windows))]
        let tray = "";
        let renderer = match self.playback_settings.pc98_renderer {
            Renderer::Ym2608 => "ym2608",
            Renderer::PmdWin => "pmdwin",
        };
        let titles = self.title_language.label();
        let soundtrack = self
            .selection
            .as_ref()
            .and_then(|selection| selection.soundtrack)
            .map_or_else(String::new, |soundtrack| {
                format!("\tsoundtrack={}", soundtrack.key())
            });
        let music_patch = serde_json::Value::String(self.translation_folder.clone());
        format!(
            "{} {}\t{loops}\t{fade}\t{}\tpc98={renderer}\ttitles={titles}\tmusic-patch={music_patch}{discord}{tray}{soundtrack}\n{track}\n{}\n{index}{path}\nexport-folder={}",
            self.volume,
            self.playback_mode.label(),
            self.output_device.as_deref().unwrap_or(""),
            index.len(),
            self.export_folder
        )
    }

    pub(super) fn save(&self, path: &Path) -> std::io::Result<()> {
        let json = serde_json::to_string_pretty(self)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
        collections::atomic_write(path, json.as_bytes())
    }
}

pub(super) fn pc98_renderer_options(ui: &mut egui::Ui, renderer: &mut Renderer, available: bool) {
    if !available {
        *renderer = Renderer::Ym2608;
    }
    ui.horizontal_wrapped(|ui| {
        ui.label("PC-98 Renderer")
            .on_hover_text("Changing the renderer restarts the current Touhou 2–5 track and applies to new exports.");
        ui.radio_value(renderer, Renderer::Ym2608, "YM2608");
        ui.add_enabled_ui(available, |ui| {
            ui.radio_value(renderer, Renderer::PmdWin, "PMDWin")
                .on_disabled_hover_text(if cfg!(windows) {
                    "Place a compatible PMDWin.dll beside the player or set THBGM_PMDWIN_DLL, then reopen Settings."
                } else {
                    "PMDWin requires Windows."
                });
        });
    });
}

impl TouhouPlayerApp {
    pub(super) fn save_settings(&mut self) {
        let settings = PlayerSettings {
            volume: self.volume_percent,
            selection: self.loaded_input.clone(),
            playback_mode: self.playback_mode,
            playback_settings: self.playback_settings,
            output_device: self.output_device.clone(),
            title_language: self.title_language,
            translation_folder: self.translation_folder.clone(),
            export_folder: self.export_dialog.folder().to_owned(),
            #[cfg(windows)]
            minimize_to_tray: self.minimize_to_tray,
            #[cfg(windows)]
            discord_enabled: self.discord_enabled,
        };
        if let Err(error) = player_settings_path().and_then(|path| settings.save(&path)) {
            self.status = format!("Could not save player settings: {error}");
        }
    }

    pub(super) fn playback_options(&mut self, ui: &mut egui::Ui) {
        let mut settings = self.playback_settings;
        pc98_renderer_options(ui, &mut settings.pc98_renderer, self.pmdwin_available);
        ui.horizontal_wrapped(|ui| {
            ui.add_enabled_ui(self.current_playback_mode() != PlaybackMode::Once, |ui| {
                ui.label("Loop count");
                let count = match settings.loops {
                    LoopCount::ByMode => "By playback mode",
                    LoopCount::Infinite => "Infinite",
                    LoopCount::Finite(_) => "Custom",
                };
                egui::ComboBox::from_id_source("loop_count")
                    .selected_text(count)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut settings.loops,
                            LoopCount::ByMode,
                            "By playback mode",
                        );
                        ui.selectable_value(&mut settings.loops, LoopCount::Infinite, "Infinite");
                        if ui
                            .selectable_label(
                                matches!(settings.loops, LoopCount::Finite(_)),
                                "Custom",
                            )
                            .clicked()
                            && !matches!(settings.loops, LoopCount::Finite(_))
                        {
                            settings.loops = LoopCount::Finite(NonZeroU32::new(2).unwrap());
                        }
                    });
                if let LoopCount::Finite(count) = settings.loops {
                    let mut value = count.get();
                    ui.add(
                        egui::DragValue::new(&mut value)
                            .clamp_range(1..=u32::MAX)
                            .speed(0.0)
                            .custom_parser(|value| {
                                value
                                    .parse::<NonZeroU32>()
                                    .ok()
                                    .map(|count| f64::from(count.get()))
                            })
                            .update_while_editing(false),
                    )
                    .on_hover_text("Click to enter the number of passes through the loop section");
                    settings.loops = LoopCount::Finite(NonZeroU32::new(value).unwrap());
                }
            });
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Fade-out");
            let fade = match settings.fade {
                FadeOut::Disabled => "Disabled".to_owned(),
                FadeOut::Preset(seconds) => format!("{seconds} seconds"),
                FadeOut::Custom(_) => "Custom".to_owned(),
            };
            egui::ComboBox::from_id_source("fade_out")
                .selected_text(fade)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut settings.fade, FadeOut::Disabled, "Disabled");
                    for seconds in FadeOut::PRESETS {
                        ui.selectable_value(
                            &mut settings.fade,
                            FadeOut::Preset(seconds),
                            format!("{seconds} seconds"),
                        );
                    }
                    if ui
                        .selectable_label(matches!(settings.fade, FadeOut::Custom(_)), "Custom")
                        .clicked()
                        && !matches!(settings.fade, FadeOut::Custom(_))
                    {
                        settings.fade = FadeOut::Custom(2.0);
                    }
                })
                .response
                .on_hover_text("Applied at the end of finite playback");
            if let FadeOut::Custom(mut seconds) = settings.fade {
                ui.add(
                    egui::DragValue::new(&mut seconds)
                        .clamp_range(0.001..=f64::MAX)
                        .speed(0.0)
                        .max_decimals(3)
                        .custom_parser(|value| {
                            value
                                .parse::<f64>()
                                .ok()
                                .filter(|seconds| seconds.is_finite() && *seconds > 0.0)
                        })
                        .suffix(" s")
                        .update_while_editing(false),
                )
                .on_hover_text("Click to enter a duration in seconds");
                settings.fade = FadeOut::Custom(seconds);
            }
        });
        if settings != self.playback_settings {
            if self.transport.is_some() {
                if let Err(error) = self.send_playback(Command::Settings(settings)) {
                    self.status = error;
                    return;
                }
            }
            self.playback_settings = settings;
            self.save_settings();
            #[cfg(windows)]
            self.sync_discord_presence();
        }
    }

    pub(super) fn refresh_output_devices(&mut self, ctx: &egui::Context) {
        if self.output_devices_refresh.is_some() {
            return;
        }
        let (sender, receiver) = mpsc::channel();
        let repaint = ctx.clone();
        match std::thread::Builder::new()
            .name("output-devices".to_owned())
            .spawn(move || {
                let _ = sender.send(crate::player::Player::output_devices());
                repaint.request_repaint();
            }) {
            Ok(_) => {
                self.output_devices_refresh = Some(receiver);
                ctx.request_repaint();
            }
            Err(error) => self.status = format!("Could not refresh audio output devices: {error}"),
        }
    }

    pub(super) fn update_output_devices(&mut self) {
        if let Some(receiver) = &self.output_devices_refresh {
            match receiver.try_recv() {
                Ok(devices) => {
                    self.output_devices = devices;
                    self.output_devices_refresh = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.status = "Could not refresh audio output devices.".to_owned();
                    self.output_devices_refresh = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }

        if let Some(change) = &self.output_device_change {
            let result = match change.result.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Disconnected) => Err("The playback thread stopped.".into()),
                Err(mpsc::TryRecvError::Empty) => return,
            };
            let change = self.output_device_change.take().unwrap();
            match result {
                Ok(()) => {
                    self.output_device = change.device;
                    self.save_settings();
                }
                Err(error) => self.status = error,
            }
        }
    }

    pub(super) fn select_output_device(&mut self, device: Option<String>) {
        if let Some(transport) = &self.transport {
            match transport.send_async(Command::OutputDevice(device.clone())) {
                Ok(result) => {
                    self.output_device_change = Some(OutputDeviceChange { device, result })
                }
                Err(error) => self.status = error,
            }
        } else {
            self.output_device = device;
            self.save_settings();
        }
    }

    pub(super) fn output_device_dropdown(&mut self, ui: &mut egui::Ui) {
        let changing = self.output_device_change.is_some();
        let mut selected = self.output_device.as_deref();
        let dropdown = ui
            .add_enabled_ui(!changing, |ui| {
                egui::ComboBox::from_label("Audio output device")
                    .selected_text(if changing {
                        "Switching device…"
                    } else {
                        selected.unwrap_or("System default")
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut selected, None, "System default");
                        for device in &self.output_devices {
                            ui.selectable_value(&mut selected, Some(device.as_str()), device);
                        }
                        if self.output_devices_refresh.is_some() {
                            ui.label("Refreshing devices…");
                        }
                    })
            })
            .inner;
        if selected != self.output_device.as_deref() {
            self.select_output_device(selected.map(str::to_owned));
        }
        if dropdown.response.clicked() && dropdown.inner.is_some() {
            self.refresh_output_devices(ui.ctx());
        }
    }

    pub(super) fn reload_music_room(&mut self) {
        let folder =
            (!self.translation_folder.is_empty()).then(|| Path::new(&self.translation_folder));
        let local = std::env::current_exe()
            .map(|path| path.with_file_name("music-room.local.json"))
            .unwrap_or_else(|_| PathBuf::from("music-room.local.json"));
        let (room, warnings) = MusicRoom::load(folder, &local);
        self.music_room = Arc::new(room);
        self.translation_warnings = warnings;
        self.search_index = SearchIndex::Idle;
        self.open_game_search_index = None;
        self.search_results = SearchResults::default();
        self.track_list_cache.invalidate();
        #[cfg(windows)]
        self.sync_discord_presence();
    }

    pub(super) fn music_room_settings(&mut self, ui: &mut egui::Ui) {
        ui.heading("Music Room");
        let before = self.title_language;
        egui::ComboBox::from_label("Track titles")
            .selected_text(before.label())
            .show_ui(ui, |ui| {
                for language in TitleLanguage::ALL {
                    ui.selectable_value(&mut self.title_language, language, language.label());
                }
            });
        if self.title_language != before {
            self.track_list_cache.invalidate();
            self.save_settings();
            #[cfg(windows)]
            self.sync_discord_presence();
        }

        ui.horizontal(|ui| {
            ui.hyperlink_to(
                "English translations by Touhou Patch Center contributors",
                "https://www.thpatch.net/wiki/Touhou_Patch_Center:List_of_music_themes/en",
            );
            ui.hyperlink_to(
                "CC BY-SA 4.0",
                "https://creativecommons.org/licenses/by-sa/4.0/",
            );
        });
        ui.label("English patch folder override");
        let field = ui.add(
            egui::TextEdit::singleline(&mut self.translation_input)
                .hint_text("Touhou Patch Center lang_en folder")
                .desired_width(f32::INFINITY),
        );
        let mut apply = false;
        ui.horizontal(|ui| {
            #[cfg(windows)]
            if ui.button("Choose Folder…").clicked() {
                match pick_folder(self.window) {
                    Ok(Some(path)) => {
                        self.translation_input = path.to_string_lossy().into_owned();
                        apply = true;
                    }
                    Ok(None) => {}
                    Err(error) => self.translation_warnings = vec![error.to_string()],
                }
            }
            apply |= ui.button("Load translations").clicked();
            ui.hyperlink_to(
                "Get the English patch",
                "https://www.thpatch.net/wiki/Touhou_Patch_Center:Download",
            );
        });
        if apply || (field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter))) {
            self.translation_folder = self.translation_input.trim().to_owned();
            self.reload_music_room();
            self.save_settings();
        }
        if let Some(warning) = self.translation_warnings.first() {
            ui.label(if self.translation_warnings.len() == 1 {
                warning.clone()
            } else {
                format!("{warning} (+{} more)", self.translation_warnings.len() - 1)
            })
            .on_hover_text(self.translation_warnings.join("\n"));
        } else if !self.translation_folder.is_empty() {
            let count = self.music_room.translation_count();
            ui.weak(format!("English Music Room entries loaded: {count}"));
        }
    }

    pub(super) fn settings_window(&mut self, ctx: &egui::Context) {
        let mut open = self.settings_open;
        egui::Window::new("Settings")
            .open(&mut open)
            .default_width(430.0)
            .collapsible(false)
            .vscroll(true)
            .show(ctx, |ui| {
                ui.heading("Library");
                ui.label("Library folder");
                let field = ui.add(
                    egui::TextEdit::singleline(&mut self.settings_library_input)
                        .hint_text("Folder containing your Touhou games")
                        .desired_width(f32::INFINITY),
                );
                let mut apply = false;
                ui.horizontal(|ui| {
                    #[cfg(windows)]
                    if ui.button("Choose Library Folder…").clicked() {
                        match pick_folder(self.window) {
                            Ok(Some(path)) => {
                                self.settings_library_input = path.to_string_lossy().into_owned();
                                apply = true;
                            }
                            Ok(None) => {}
                            Err(error) => self.library_status = error.to_string(),
                        }
                    }
                    let edited = self.settings_library_input.trim();
                    let can_apply = !edited.is_empty() && edited != self.library_input.trim();
                    apply |= ui
                        .add_enabled(can_apply, egui::Button::new("Apply"))
                        .clicked()
                        || (can_apply
                            && field.lost_focus()
                            && ui.input(|input| input.key_pressed(egui::Key::Enter)));
                });
                if apply {
                    self.library_input = self.settings_library_input.trim().to_owned();
                    self.refresh_library();
                }
                if !self.library_status.is_empty() {
                    ui.label(&self.library_status);
                }
                ui.separator();
                self.music_room_settings(ui);
                ui.separator();
                ui.heading("Playback");
                self.output_device_dropdown(ui);
                self.playback_options(ui);
                #[cfg(windows)]
                if ui
                    .checkbox(&mut self.discord_enabled, "Discord Rich Presence")
                    .on_hover_text("Share the playing track and game with the Discord desktop app")
                    .changed()
                {
                    self.sync_discord_presence();
                    self.save_settings();
                }
                #[cfg(windows)]
                {
                    ui.separator();
                    ui.heading("Window");
                    if ui
                        .checkbox(&mut self.minimize_to_tray, "Minimize to system tray")
                        .changed()
                    {
                        self.save_settings();
                    }
                }
            });
        self.settings_open = open;
    }
}
