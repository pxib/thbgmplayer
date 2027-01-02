use crate::arrangements::Catalog;
use crate::bgm;
use crate::character_themes;
use crate::collections::{self, Collections};
#[cfg(windows)]
use crate::discord_presence::{Activity, DiscordPresence};
use crate::export_dialog::ExportDialog;
use crate::music_room::{MusicRoom, TitleLanguage};
use crate::playback::{Command, PlaybackMode, PlaybackSettings, PlaybackSnapshot, Transport};
#[cfg(test)]
use crate::playback::{FadeOut, LoopCount};
use crate::player::PlaylistEntry;
#[cfg(test)]
use crate::player::Soundtrack;
use crate::pmd::{self, Renderer};
use crate::search::{library_queue, BrowseFilter};
use collections_ui::CollectionView;
#[cfg(test)]
use library::GameLoadKind;
use library::{GameSelection, OpenedGame, PendingDurations, PendingGame, SidebarCache, TrackListCache};
use search_ui::{SearchIndex, SearchResults};
use settings::{
    library_settings_path, player_settings_path, OutputDeviceChange, PlayerSettings,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc};
use std::time::Duration;

mod collections_ui;
mod library;
mod modals;
mod search_ui;
mod settings;
#[cfg(windows)]
mod software;

type LibraryShuffleResult = Result<(Vec<PlaylistEntry>, usize), String>;

struct PendingLibraryShuffle {
    receiver: mpsc::Receiver<LibraryShuffleResult>,
    _keep_alive: Arc<()>,
}

#[derive(Default)]
struct TouhouPlayerApp {
    ctx: egui::Context,
    #[cfg(windows)]
    window: Option<windows::Win32::Foundation::HWND>,
    #[cfg(windows)]
    minimize_to_tray: bool,
    transport: Option<Transport>,
    playback: PlaybackSnapshot,
    #[cfg(windows)]
    discord_enabled: bool,
    #[cfg(windows)]
    discord_presence: Option<DiscordPresence>,
    volume_percent: u8,
    library_input: String,
    library_status: String,
    settings_open: bool,
    pmdwin_available: bool,
    settings_library_input: String,
    games: Vec<PathBuf>,
    game_categories: HashMap<PathBuf, bgm::GameCategory>,
    sidebar_cache: SidebarCache,
    track_list_cache: TrackListCache,
    hide_main_games: bool,
    hide_spinoffs: bool,
    games_descending: bool,
    search_query: String,
    browse_filter: BrowseFilter,
    this_game_only: bool,
    search_index: SearchIndex,
    open_game_search_index: Option<crate::search::TrackIndex>,
    search_results: SearchResults,
    collections: Collections,
    collection_view: Option<CollectionView>,
    collection_entries: Vec<Option<usize>>,
    collection_queue: Arc<[PlaylistEntry]>,
    collection_name: Option<String>,
    collection_error: Option<String>,
    music_commentary: Option<PlaylistEntry>,
    music_room: Arc<MusicRoom>,
    title_language: TitleLanguage,
    translation_folder: String,
    translation_input: String,
    translation_warnings: Vec<String>,
    arrangement_track: Option<PlaylistEntry>,
    related_track: Option<PlaylistEntry>,
    arrangements: Catalog,
    arrangement_warning: Option<String>,
    export_dialog: ExportDialog,
    loaded_game: Option<PathBuf>,
    loaded_input: Option<GameSelection>,
    midi_archive: Option<PathBuf>,
    wav_soundtrack: Option<PathBuf>,
    paired_soundtracks: Option<Arc<[PlaylistEntry]>>,
    open_game_dialog: bool,
    input_path: String,
    index_path: String,
    pending_game: Option<PendingGame>,
    playlist: Arc<[PlaylistEntry]>,
    selected_tracks: HashSet<usize>,
    track_selection_anchor: Option<usize>,
    track_durations: Vec<String>,
    duration_updates: Option<PendingDurations>,
    duration_scan_lock: Arc<parking_lot::Mutex<()>>,
    current_index: usize,
    playback_mode: PlaybackMode,
    library_shuffle_pending: Option<PendingLibraryShuffle>,
    playback_settings: PlaybackSettings,
    output_device: Option<String>,
    output_devices: Vec<String>,
    output_devices_refresh: Option<mpsc::Receiver<Vec<String>>>,
    output_device_change: Option<OutputDeviceChange>,
    reveal_selection: bool,
    seek_preview: Option<f64>,
    seek_bar_pixels: f32,
    status: String,
}

impl TouhouPlayerApp {
    fn send_playback(&mut self, command: Command) -> Result<(), String> {
        if self.transport.is_none() {
            self.transport = Some(
                Transport::new(
                    self.ctx.clone(),
                    self.volume_percent,
                    self.playback_mode,
                    self.playback_settings,
                    self.output_device.clone(),
                    #[cfg(windows)]
                    self.window,
                )
                .map_err(|error| error.to_string())?,
            );
        }
        let result = self.transport.as_ref().unwrap().send(command);
        self.sync_playback();
        result
    }

    fn sync_playback(&mut self) {
        let Some(state) = self
            .transport
            .as_ref()
            .and_then(|transport| transport.snapshot_after(self.playback.revision))
        else {
            return;
        };
        let changed_track = state.playing.as_ref().is_some_and(|playing| {
            self.playback.playing.as_ref().is_none_or(|previous| {
                previous.index != playing.index || !Arc::ptr_eq(&previous.entries, &playing.entries)
            })
        });
        if let Some(playing) = state.playing.as_ref().filter(|_| changed_track) {
            self.seek_preview = None;
            let entry = &playing.entries[playing.index];
            let selected = if Arc::ptr_eq(&self.playlist, &playing.entries) {
                Some(playing.index)
            } else {
                self.playlist.iter().position(|candidate| {
                    candidate.path() == entry.path() && candidate.filename() == entry.filename()
                })
            };
            if let Some(selected) = selected {
                if selected != self.current_index {
                    self.select_track(selected);
                    self.save_settings();
                }
            }
        }
        if let Some(notice) = &state.notice {
            self.status.clone_from(notice);
        }
        #[cfg(windows)]
        let presence_changed = changed_track
            || self.playback.active != state.active
            || self.playback.paused != state.paused;
        self.playback = state;
        #[cfg(windows)]
        if presence_changed {
            self.sync_discord_presence();
        }
    }

    #[cfg(windows)]
    fn sync_discord_presence(&mut self) {
        if !self.discord_enabled {
            self.discord_presence = None;
            return;
        }
        let activity = self
            .playback
            .playing
            .as_ref()
            .filter(|_| self.playback.active && !self.playback.paused)
            .map(|playing| {
                let entry = &playing.entries[playing.index];
                let game = match entry {
                    PlaylistEntry::Pc98 { .. } => Some(
                        bgm::game_label_in_language(
                            entry.path(),
                            self.title_language == TitleLanguage::Japanese,
                        )
                        .into_owned(),
                    ),
                    PlaylistEntry::Archive { .. } => crate::new_classic::game_folder(entry.path())
                        .map(|folder| bgm::game_label_in_language(folder, self.title_language == TitleLanguage::Japanese).into_owned())
                        .or_else(|| {
                            entry
                                .path()
                                .parent()
                                .and_then(Path::file_name)
                                .map(|name| name.to_string_lossy().into_owned())
                        }),
                    PlaylistEntry::File { .. } => self
                        .games
                        .iter()
                        .filter(|game| entry.path().starts_with(game))
                        .max_by_key(|game| game.as_os_str().len())
                        .map(|game| bgm::game_label_in_language(game, self.title_language == TitleLanguage::Japanese).into_owned()),
                };
                let image_key = Self::discord_image_key(entry);
                let progress = self
                    .playback
                    .timeline
                    .as_ref()
                    .and_then(crate::player::Timeline::finite_progress);
                let language = match self.title_language {
                    TitleLanguage::English => TitleLanguage::English,
                    TitleLanguage::Japanese | TitleLanguage::Both => TitleLanguage::Japanese,
                };
                let title = self.music_room.display_title(entry, language);
                Activity::new(
                    title.as_ref(),
                    game.as_deref(),
                    image_key.as_deref(),
                    progress,
                )
            });
        if self.discord_presence.is_none() && activity.is_some() {
            match DiscordPresence::start() {
                Ok(presence) => self.discord_presence = Some(presence),
                Err(error) => {
                    self.status = format!("Could not start Discord Rich Presence: {error}")
                }
            }
        }
        if let Some(presence) = &self.discord_presence {
            presence.update(activity);
        }
    }

    #[cfg(windows)]
    fn discord_image_key(entry: &PlaylistEntry) -> Option<String> {
        if let PlaylistEntry::Pc98 { path, .. } = entry {
            return crate::pc98::game_number(path).map(|number| format!("th{number:02}"));
        }
        if let PlaylistEntry::Archive { path, track, .. } = entry {
            if crate::new_classic::is_index(path) {
                return Some(
                    if track.name.starts_with("bgm2/") {
                        "th06"
                    } else {
                        "th06nc"
                    }
                    .to_owned(),
                );
            }
        }
        let candidates = entry.filename().into_iter().chain(
            entry
                .path()
                .components()
                .filter_map(|part| part.as_os_str().to_str()),
        );
        for candidate in candidates {
            let lower = candidate.to_ascii_lowercase();
            let Some(digits) = lower.strip_prefix("th").map(|rest| {
                rest.chars()
                    .take_while(char::is_ascii_digit)
                    .collect::<String>()
            }) else {
                continue;
            };
            if !digits.is_empty() {
                return Some(format!("th{digits}"));
            }
        }
        None
    }

    fn play_track(&mut self, entries: Arc<[PlaylistEntry]>, index: usize) {
        self.seek_preview = None;
        self.status.clear();
        if self.playback_mode == PlaybackMode::ShuffleLibrary && !self.games.is_empty() {
            let selected = entries[index].clone();
            if let SearchIndex::Ready(track_index) = &self.search_index {
                let library_entries = track_index.all_entries();
                if let Some(target) = library_entries.iter().position(|entry| {
                    entry.path() == selected.path() && entry.filename() == selected.filename()
                }) {
                    self.handle_playback(Command::Start(library_entries.into(), target));
                    return;
                }
            }
            let folders = self.games.clone();
            let ctx = self.ctx.clone();
            let (sender, receiver) = mpsc::channel();
            let keep_alive = Arc::new(());
            let pending = Arc::downgrade(&keep_alive);
            let launched = std::thread::Builder::new()
                .name("library-shuffle".to_owned())
                .spawn(move || {
                    let result = library_queue(folders, || pending.strong_count() != 0)
                        .filter(|entries| !entries.is_empty())
                        .ok_or_else(|| "No playable tracks were found in the library.".to_owned())
                        .and_then(|entries| {
                            let index = entries
                                .iter()
                                .position(|entry| {
                                    entry.path() == selected.path()
                                        && entry.filename() == selected.filename()
                                })
                                .ok_or_else(|| {
                                    "The selected track is not part of the configured library."
                                        .to_owned()
                                })?;
                            Ok((entries, index))
                        });
                    let _ = sender.send(result);
                    ctx.request_repaint();
                });
            match launched {
                Ok(_) => {
                    self.library_shuffle_pending = Some(PendingLibraryShuffle {
                        receiver,
                        _keep_alive: keep_alive,
                    });
                    self.status = "Preparing shuffle across your library…".to_owned();
                }
                Err(error) => self.status = format!("Could not start library shuffle: {error}"),
            }
            return;
        }
        self.handle_playback(Command::Start(entries, index));
    }

    fn update_library_shuffle(&mut self) {
        let Some(pending) = &self.library_shuffle_pending else {
            return;
        };
        match pending.receiver.try_recv() {
            Ok(Ok((entries, index))) => {
                self.library_shuffle_pending = None;
                self.status.clear();
                self.handle_playback(Command::Start(entries.into(), index));
            }
            Ok(Err(error)) => {
                self.library_shuffle_pending = None;
                self.status = error;
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                self.library_shuffle_pending = None;
                self.status = "The library shuffle worker stopped.".to_owned();
            }
            Err(mpsc::TryRecvError::Empty) => {}
        }
    }

    fn handle_playback(&mut self, command: Command) {
        if let Err(error) = self.send_playback(command) {
            self.status = error;
        }
    }

    fn browsed_queue(&self) -> (&Arc<[PlaylistEntry]>, usize) {
        if self.collection_view.is_some() {
            (&self.collection_queue, 0)
        } else {
            (&self.playlist, self.current_index)
        }
    }

    fn play_button_label(&self) -> &'static str {
        match (self.playback.active, self.playback.paused) {
            (true, true) => "Resume",
            (true, false) => "Pause",
            (false, _) => "Play",
        }
    }

    fn can_toggle_play(&self) -> bool {
        self.playback.active || !self.browsed_queue().0.is_empty()
    }

    fn toggle_play(&mut self) {
        if self.playback.active {
            let command = if self.playback.paused {
                Command::Resume
            } else {
                Command::Pause
            };
            self.handle_playback(command);
        } else {
            let (entries, index) = self.browsed_queue();
            if !entries.is_empty() {
                self.play_track(Arc::clone(entries), index);
            }
        }
    }

    fn stop(&mut self) {
        if self.transport.is_some() {
            self.handle_playback(Command::Stop);
        }
        self.seek_preview = None;
    }

    fn neighbor_available(&self, forward: bool) -> bool {
        if let Some(queue) = &self.playback.playing {
            return if forward { queue.next } else { queue.previous };
        }
        let (entries, index) = self.browsed_queue();
        if forward {
            index + 1 < entries.len()
        } else {
            index > 0
        }
    }

    fn step(&mut self, forward: bool) {
        if self.playback.playing.is_some() {
            self.handle_playback(Command::Step(forward));
        } else if self.neighbor_available(forward) {
            let (entries, index) = self.browsed_queue();
            let target = if forward { index + 1 } else { index - 1 };
            self.play_track(Arc::clone(entries), target);
        }
    }

    fn keyboard_shortcuts(&mut self, ctx: &egui::Context) {
        let pressed = |modifiers, key| {
            ctx.input_mut(|input| {
                input.events.iter().any(|event| {
                    matches!(event, egui::Event::Key {
                    key: event_key, pressed: true, repeat: false, modifiers: event_modifiers, ..
                } if *event_key == key && event_modifiers.matches_exact(modifiers))
                }) && input.consume_key(modifiers, key)
            })
        };
        if pressed(egui::Modifiers::NONE, egui::Key::F5) {
            self.refresh_library();
        }
        let editing = ctx
            .memory(|memory| memory.focused())
            .is_some_and(|id| egui::TextEdit::load_state(ctx, id).is_some());
        if editing {
            return;
        }
        if pressed(egui::Modifiers::NONE, egui::Key::Space) {
            self.toggle_play();
        }
        if pressed(egui::Modifiers::NONE, egui::Key::S) {
            self.stop();
        }
        let command = egui::Modifiers::COMMAND;
        if pressed(command, egui::Key::ArrowLeft) {
            self.step(false);
        }
        if pressed(command, egui::Key::ArrowRight) {
            self.step(true);
        }
    }

    fn change_playback_mode(&mut self, mode: PlaybackMode) {
        if self.transport.is_some() {
            if let Err(error) = self.send_playback(Command::Mode(mode)) {
                self.status = error;
                return;
            }
        }
        self.playback_mode = mode;
        self.library_shuffle_pending = None;
        self.save_settings();
    }

    fn current_playback_mode(&self) -> PlaybackMode {
        self.playback
            .playing
            .as_ref()
            .map_or(self.playback_mode, |playing| playing.mode)
    }

    fn select_track(&mut self, index: usize) {
        self.current_index = index;
        if let Some(selection) = &mut self.loaded_input {
            selection.track = index;
        }
        self.reveal_selection = true;
    }

    fn seek_bar(&mut self, ui: &mut egui::Ui) {
        let can_seek = self.playback.active;
        let timeline = self.playback.timeline.as_ref();
        let elapsed = timeline.map_or(0.0, |timeline| timeline.position());
        let duration = timeline
            .and_then(|timeline| timeline.duration())
            .filter(|&duration| duration > 0.0);
        let loop_start = timeline.and_then(|timeline| timeline.loop_start());
        let seek_limit = timeline
            .and_then(|timeline| timeline.seek_limit())
            .unwrap_or(0.0);
        let buffering = duration.is_some_and(|duration| seek_limit < duration);
        if duration.is_none() {
            self.seek_preview = None;
        }
        let mut time = self.seek_preview.unwrap_or(elapsed);
        let response = ui
            .scope(|ui| {
                ui.spacing_mut().slider_width = ui.available_width();
                let slider =
                    egui::Slider::new(&mut time, 0.0..=duration.unwrap_or(elapsed.max(1.0)))
                        .show_value(false);
                ui.add_enabled(can_seek && duration.is_some() && seek_limit > 0.0, slider)
            })
            .inner
            .on_hover_text(if buffering {
                "Seek within the buffered audio"
            } else {
                "Seek through the track"
            });
        let rail_points = (response.rect.width() - response.rect.height() * 0.8).max(1.0);
        self.seek_bar_pixels = rail_points * ui.ctx().pixels_per_point();
        if let (Some(start), Some(duration)) = (loop_start.filter(|&start| start > 0.0), duration) {
            let rect = response
                .rect
                .shrink2(egui::vec2(response.rect.height() * 0.4, 0.0));
            let x = egui::lerp(rect.x_range(), (start / duration) as f32);
            ui.painter().line_segment(
                [
                    egui::pos2(x, rect.top() + 1.0),
                    egui::pos2(x, rect.top() + 5.0),
                ],
                egui::Stroke::new(2.0_f32, ui.visuals().selection.stroke.color),
            );
        }
        if let Some(duration) = duration.filter(|_| buffering) {
            let rect = response
                .rect
                .shrink2(egui::vec2(response.rect.height() * 0.4, 0.0));
            let x = egui::lerp(rect.x_range(), (seek_limit / duration) as f32);
            ui.painter().line_segment(
                [
                    egui::pos2(rect.left(), rect.bottom() - 2.0),
                    egui::pos2(x, rect.bottom() - 2.0),
                ],
                egui::Stroke::new(1.0_f32, ui.visuals().weak_text_color()),
            );
        }
        let mut seek_to = None;
        if response.dragged() {
            time = time.min(seek_limit);
            self.seek_preview = Some(time);
        } else if response.changed() || response.drag_stopped() {
            seek_to = Some(time.min(seek_limit));
        }
        ui.horizontal(|ui| {
            let total = duration.map_or_else(|| "--:--".to_owned(), track_time);
            ui.label(format!("{} / {total}", track_time(time)));
            if let Some(start) = loop_start.filter(|_| can_seek) {
                let label = if start == 0.0 {
                    "Loops from the beginning".to_owned()
                } else if start < 1.0 {
                    format!("Loop starts at 0:{start:06.3}")
                } else {
                    format!("Loop starts at {}", track_time(start))
                };
                if ui
                    .add_enabled(start <= seek_limit, egui::Link::new(label))
                    .on_hover_text("Jump to loop start")
                    .clicked()
                {
                    seek_to = Some(start);
                }
            }
        });
        if let Some(seconds) = seek_to {
            self.seek_preview = None;
            self.handle_playback(Command::Seek(seconds));
        }
    }

    fn title<'a>(&'a self, entry: &'a PlaylistEntry) -> std::borrow::Cow<'a, str> {
        self.music_room.display_title(entry, self.title_language)
    }

}

impl TouhouPlayerApp {
    fn update(&mut self, ctx: &egui::Context) {
        self.update_game_load();
        self.update_output_devices();
        self.update_library_shuffle();
        self.sync_playback();
        self.update_track_durations();
        self.keyboard_shortcuts(ctx);
        let dropped_paths: Vec<PathBuf> = ctx.input(|input| {
            input
                .raw
                .dropped_files
                .iter()
                .filter_map(|file| file.path.clone())
                .collect()
        });
        let (index_files, inputs): (Vec<_>, Vec<_>) = dropped_paths.into_iter().partition(|path| {
            path.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("fmt"))
        });
        if let Some(index) = index_files.first() {
            self.index_path = index.to_string_lossy().into_owned();
        }
        if let Some(input) = inputs.first() {
            self.input_path = input.to_string_lossy().into_owned();
            if index_files.is_empty() {
                self.index_path.clear();
            }
        }
        if !inputs.is_empty() || (!index_files.is_empty() && !self.input_path.is_empty()) {
            self.load_input(None);
        }

        self.library_panel(ctx);
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.horizontal(|ui| {
                if ui.button("Open Game Folder…").clicked() {
                    self.open_game_dialog = true;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Settings").clicked() && !self.settings_open {
                        self.settings_library_input.clone_from(&self.library_input);
                        self.translation_input.clone_from(&self.translation_folder);
                        self.pmdwin_available = pmd::pmdwin_available();
                        self.settings_open = true;
                    }
                });
            });

            ui.separator();
            let active = self.playback.active;
            let paused = self.playback.paused;
            let playing = self.playback.playing.as_ref().filter(|_| active);
            if let Some(playing) = playing {
                let entry = &playing.entries[playing.index];
                let status = if paused { "Paused" } else { "Playing" };
                let title = format!("{status}  {}", self.title(entry));
                let font = egui::TextStyle::Body.resolve(ui.style());
                ui.label(track_title_layout(ui, Some(entry), title, &font, false));
            } else {
                ui.label("Idle");
            }
            self.seek_bar(ui);

            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(
                        self.neighbor_available(false),
                        egui::Button::new("Previous"),
                    )
                    .on_hover_text(if cfg!(target_os = "macos") {
                        "Command+Left"
                    } else {
                        "Ctrl+Left"
                    })
                    .clicked()
                {
                    self.step(false);
                }

                if ui
                    .add_enabled(
                        self.can_toggle_play(),
                        egui::Button::new(self.play_button_label()),
                    )
                    .on_hover_text("Space")
                    .clicked()
                {
                    self.toggle_play();
                }

                if ui
                    .add_enabled(self.playback.playing.is_some(), egui::Button::new("Stop"))
                    .on_hover_text("S")
                    .clicked()
                {
                    self.stop();
                }
                if ui
                    .add_enabled(self.neighbor_available(true), egui::Button::new("Next"))
                    .on_hover_text(if cfg!(target_os = "macos") {
                        "Command+Right"
                    } else {
                        "Ctrl+Right"
                    })
                    .clicked()
                {
                    self.step(true);
                }
                let current_mode = self.current_playback_mode();
                let mut mode = current_mode;
                egui::ComboBox::from_id_source("playback_mode")
                    .selected_text(mode.label())
                    .show_ui(ui, |ui| {
                        for option in PlaybackMode::ALL {
                            ui.selectable_value(&mut mode, option, option.label());
                        }
                    });
                if mode != current_mode {
                    self.change_playback_mode(mode);
                }

                let volume = ui.add(
                    egui::Slider::new(&mut self.volume_percent, 0..=100)
                        .text("Volume")
                        .suffix("%"),
                );
                if volume.changed() && self.transport.is_some() {
                    self.handle_playback(Command::Volume(self.volume_percent));
                }
                if (volume.changed() && !volume.dragged()) || volume.drag_stopped() {
                    self.save_settings();
                }
                if let Some(mut enabled) = self.playback.spirit_world.filter(|_| active) {
                    if ui.checkbox(&mut enabled, "Spirit World").changed() {
                        self.handle_playback(Command::SpiritWorld(enabled));
                    }
                }
            });

            if self.pending_game.is_some() {
                ui.label("Loading game…");
            }
            if !self.status.is_empty() {
                ui.label(&self.status);
            }
            if let Some(warning) = &self.arrangement_warning {
                ui.label(warning);
            }
            ui.separator();
            self.search_panel(ui);
        });
        self.settings_window(ctx);
        self.open_game_window(ctx);
        self.commentary_window(ctx);
        self.arrangement_window(ctx);
        self.related_versions_window(ctx);
        self.export_dialog.show(
            ctx,
            &self.music_room,
            self.title_language,
            self.playback_settings.pc98_renderer,
            #[cfg(windows)]
            self.window,
        );
        if self.playback.active
            && (!self.playback.paused
                || self
                    .playback
                    .timeline
                    .as_ref()
                    .is_some_and(|timeline| timeline.is_measuring()))
        {
            let viewport = ctx.input(|input| (input.viewport().minimized, input.focused));
            // Playback advances independently. The Windows CPU renderer only needs
            // repaints when the displayed second or seek-handle pixel advances.
            if viewport.0 != Some(true) {
                let timeline = self.playback.timeline.as_ref();
                let elapsed = timeline.map_or(0.0, |timeline| timeline.position());
                let duration = timeline
                    .and_then(|timeline| timeline.duration())
                    .filter(|&duration| duration > 0.0);
                let seek_limit = timeline
                    .and_then(|timeline| timeline.seek_limit())
                    .unwrap_or(0.0);
                let buffering = duration.is_some_and(|duration| seek_limit < duration);
                let measuring = timeline.is_some_and(|timeline| timeline.is_measuring());
                let delay = playback_repaint_delay(
                    elapsed,
                    duration,
                    buffering,
                    measuring,
                    self.seek_bar_pixels,
                    viewport.1,
                );
                ctx.request_repaint_after(delay);
            }
        }
    }
}

fn playback_repaint_delay(
    elapsed: f64,
    duration: Option<f64>,
    buffering: bool,
    measuring: bool,
    seek_bar_pixels: f32,
    focused: bool,
) -> Duration {
    let min_ms = if !focused {
        250
    } else if cfg!(windows) {
        125
    } else {
        50
    };
    let min_delay = Duration::from_millis(min_ms);
    if buffering || measuring {
        return min_delay;
    }
    let elapsed = if elapsed.is_finite() {
        elapsed.max(0.0)
    } else {
        0.0
    };
    let next_second = (elapsed.floor() + 1.0) - elapsed;
    let mut delay_secs = next_second;
    if let Some(duration) = duration.filter(|&d| d > 0.0 && d.is_finite()) {
        if seek_bar_pixels > 0.0 {
            let pixels = f64::from(seek_bar_pixels);
            let px = (elapsed / duration) * pixels;
            let next_px = ((px.floor() + 1.0) - px) * (duration / pixels);
            delay_secs = delay_secs.min(next_px);
        }
        if elapsed < duration {
            delay_secs = delay_secs.min(duration - elapsed);
        }
    }
    Duration::from_secs_f64(delay_secs.clamp(0.0, 1.0)).max(min_delay)
}

pub(super) struct CachedRowText {
    text: String,
    title_end: usize,
    subtitle_end: usize,
    midi_end: usize,
}

impl CachedRowText {
    pub(super) fn new(
        title: &str,
        entry: Option<&PlaylistEntry>,
        trailing: Option<&str>,
    ) -> Self {
        let subtitle = entry.and_then(character_themes::subtitle);
        let is_midi =
            matches!(entry, Some(PlaylistEntry::Archive { track, .. }) if track.is_touhou_midi());
        let capacity = title.len()
            + subtitle.as_ref().map_or(0, |s| 4 + s.len())
            + if is_midi { 8 } else { 0 }
            + trailing.map_or(0, str::len);
        let mut text = String::with_capacity(capacity);
        text.push_str(title);
        let title_end = text.len();
        if let Some(theme) = subtitle {
            text.push_str(" · ");
            text.push_str(&theme);
        }
        let subtitle_end = text.len();
        if is_midi {
            text.push_str(" · MIDI");
        }
        let midi_end = text.len();
        if let Some(trailing) = trailing {
            text.push_str(trailing);
        }
        Self {
            text,
            title_end,
            subtitle_end,
            midi_end,
        }
    }

    pub(super) fn layout_job(
        &self,
        ui: &egui::Ui,
        font: &egui::FontId,
        selected: bool,
    ) -> egui::text::LayoutJob {
        let mut sections = Vec::with_capacity(4);
        sections.push(egui::text::LayoutSection {
            leading_space: 0.0,
            byte_range: 0..self.title_end,
            format: egui::TextFormat::simple(font.clone(), egui::Color32::PLACEHOLDER),
        });
        if self.subtitle_end > self.title_end {
            sections.push(egui::text::LayoutSection {
                leading_space: 0.0,
                byte_range: self.title_end..self.subtitle_end,
                format: egui::TextFormat::simple(
                    font.clone(),
                    if selected {
                        egui::Color32::WHITE
                    } else {
                        ui.visuals().weak_text_color()
                    },
                ),
            });
        }
        if self.midi_end > self.subtitle_end {
            sections.push(egui::text::LayoutSection {
                leading_space: 0.0,
                byte_range: self.subtitle_end..self.midi_end,
                format: egui::TextFormat::simple(font.clone(), ui.visuals().weak_text_color()),
            });
        }
        if self.text.len() > self.midi_end {
            sections.push(egui::text::LayoutSection {
                leading_space: 0.0,
                byte_range: self.midi_end..self.text.len(),
                format: egui::TextFormat::simple(font.clone(), egui::Color32::PLACEHOLDER),
            });
        }
        egui::text::LayoutJob {
            text: self.text.clone(),
            sections,
            break_on_newline: true,
            ..Default::default()
        }
    }
}

fn track_title_layout(
    ui: &egui::Ui,
    entry: Option<&PlaylistEntry>,
    title: String,
    font: &egui::FontId,
    selected: bool,
) -> egui::text::LayoutJob {
    let mut label = egui::text::LayoutJob::simple(
        title,
        font.clone(),
        egui::Color32::PLACEHOLDER,
        f32::INFINITY,
    );
    if let Some(theme) = entry.and_then(character_themes::subtitle) {
        label.append(
            &format!(" · {theme}"),
            0.0,
            egui::TextFormat::simple(
                font.clone(),
                if selected {
                    egui::Color32::WHITE
                } else {
                    ui.visuals().weak_text_color()
                },
            ),
        );
    }
    if matches!(entry, Some(PlaylistEntry::Archive { track, .. }) if track.is_touhou_midi()) {
        label.append(
            " · MIDI",
            0.0,
            egui::TextFormat::simple(font.clone(), ui.visuals().weak_text_color()),
        );
    }
    label
}

fn single_line_galley(
    ui: &egui::Ui,
    mut label: egui::text::LayoutJob,
    width: f32,
) -> Arc<egui::Galley> {
    label.wrap.max_width = width.max(0.0);
    label.wrap.max_rows = 1;
    label.wrap.break_anywhere = true;
    label.break_on_newline = false;
    ui.painter().layout_job(label)
}

fn track_time(seconds: f64) -> String {
    let seconds = seconds as u64;
    let minutes = seconds / 60;
    if minutes < 60 {
        format!("{minutes}:{:02}", seconds % 60)
    } else {
        format!("{}:{:02}:{:02}", minutes / 60, minutes % 60, seconds % 60)
    }
}

#[cfg(windows)]
fn hwnd(
    window: &impl raw_window_handle::HasWindowHandle,
) -> Option<windows::Win32::Foundation::HWND> {
    match window.window_handle().ok()?.as_raw() {
        raw_window_handle::RawWindowHandle::Win32(handle) => {
            Some(windows::Win32::Foundation::HWND(handle.hwnd.get()))
        }
        _ => None,
    }
}

#[cfg(windows)]
pub(crate) fn pick_folder(
    owner: Option<windows::Win32::Foundation::HWND>,
) -> windows::core::Result<Option<PathBuf>> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    use windows::Win32::{
        Foundation::ERROR_CANCELLED,
        System::Com::{
            CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
            COINIT_APARTMENTTHREADED,
        },
        UI::Shell::{
            FileOpenDialog, IFileOpenDialog, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS,
            SIGDN_FILESYSPATH,
        },
    };

    struct ComApartment;
    impl Drop for ComApartment {
        fn drop(&mut self) {
            // Balances the successful initialization on this thread.
            unsafe { CoUninitialize() }
        }
    }
    let owner = owner.unwrap_or_default();

    // The dialog and its result stay on this thread. Its path is copied before
    // freeing the COM-allocated string.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let _apartment = ComApartment;
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetOptions(dialog.GetOptions()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)?;
        match dialog.Show(owner) {
            Err(error) if error.code() == ERROR_CANCELLED.to_hresult() => return Ok(None),
            result => result?,
        }
        let name = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let path = PathBuf::from(OsString::from_wide(name.as_wide()));
        CoTaskMemFree(Some(name.0.cast()));
        Ok(Some(path))
    }
}

fn viewport() -> egui::ViewportBuilder {
    // Keep a single compact multi-resolution ICO in the executable and decode
    // its largest entry for egui's window icon.
    let ico = include_bytes!("icon/app.ico");
    let entry_count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    let largest = (0..entry_count)
        .map(|index| {
            let entry = 6 + index * 16;
            let width = if ico[entry] == 0 {
                256
            } else {
                ico[entry] as u32
            };
            let size = u32::from_le_bytes(ico[entry + 8..entry + 12].try_into().unwrap()) as usize;
            let offset =
                u32::from_le_bytes(ico[entry + 12..entry + 16].try_into().unwrap()) as usize;
            (width, offset, size)
        })
        .max_by_key(|(width, _, _)| *width)
        .expect("application ICO must contain at least one image");
    let icon = image::load_from_memory(&ico[largest.1..largest.1 + largest.2])
        .expect("application ICO's largest image must be valid")
        .into_rgba8();
    let (width, height) = icon.dimensions();
    egui::ViewportBuilder::default()
        .with_inner_size([900.0, 620.0])
        .with_title("Touhou BGM Player")
        .with_icon(egui::IconData {
            rgba: icon.into_raw(),
            width,
            height,
        })
}

#[cfg(windows)]
pub use software::run as run_gui;

#[cfg(not(windows))]
impl eframe::App for TouhouPlayerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.update(ctx);
    }
}

#[cfg(not(windows))]
pub fn run_gui() -> Result<(), eframe::Error> {
    let options = eframe::NativeOptions {
        viewport: viewport(),
        ..Default::default()
    };
    eframe::run_native(
        "Touhou BGM Player",
        options,
        Box::new(|cc| Box::new(TouhouPlayerApp::new(&cc.egui_ctx))),
    )
}

impl TouhouPlayerApp {
    fn new(
        ctx: &egui::Context,
        #[cfg(windows)] window: Option<windows::Win32::Foundation::HWND>,
    ) -> Self {
        let settings = player_settings_path()
            .ok()
            .and_then(|path| PlayerSettings::load(&path));
        let output_device = settings
            .as_ref()
            .and_then(|settings| settings.output_device.clone());
        let (arrangements, arrangement_warning) = Catalog::load();
        let mut app = Self {
            ctx: ctx.clone(),
            #[cfg(windows)]
            window,
            #[cfg(windows)]
            minimize_to_tray: settings
                .as_ref()
                .is_some_and(|settings| settings.minimize_to_tray),
            #[cfg(windows)]
            discord_enabled: settings
                .as_ref()
                .is_some_and(|settings| settings.discord_enabled),
            arrangements,
            arrangement_warning,
            volume_percent: settings.as_ref().map_or(25, |settings| settings.volume),
            playback_mode: settings
                .as_ref()
                .map_or_else(PlaybackMode::default, |settings| settings.playback_mode),
            playback_settings: settings
                .as_ref()
                .map_or_else(PlaybackSettings::default, |settings| {
                    settings.playback_settings
                }),
            output_device,
            title_language: settings
                .as_ref()
                .map_or(TitleLanguage::default(), |settings| settings.title_language),
            translation_folder: settings
                .as_ref()
                .map_or_else(String::new, |settings| settings.translation_folder.clone()),
            ..Self::default()
        };
        if let Some(settings) = &settings {
            app.export_dialog.set_folder(settings.export_folder.clone());
        }
        if app.playback_settings.pc98_renderer == Renderer::PmdWin && !pmd::pmdwin_available() {
            app.playback_settings.pc98_renderer = Renderer::Ym2608;
        }
        app.reload_music_room();
        match collections::settings_path().and_then(|path| Collections::load(&path)) {
            Ok(collections) => app.collections = collections,
            Err(error) => app.collection_error = Some(format!("Could not load playlists: {error}")),
        }
        if let Ok(saved) = library_settings_path().and_then(std::fs::read_to_string) {
            app.library_input = saved;
            app.scan_library(false);
        }
        if let Some(selection) = settings.and_then(|settings| settings.selection) {
            app.loaded_input = Some(selection.clone());
            app.set_input_selection(&selection);
            app.load_input(Some(selection));
        }
        app
    }
}

#[cfg(windows)]
fn add_japanese_font(ctx: &egui::Context) {
    use std::fs::{File, OpenOptions};
    use std::os::windows::fs::OpenOptionsExt;
    use std::sync::OnceLock;
    use windows::Win32::Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ};

    struct Font {
        bytes: memmap2::Mmap,
        _file: File,
    }

    // Keep the mapping alive for egui and fault in only the needed font pages.
    static FONT: OnceLock<Option<Font>> = OnceLock::new();
    let Some(font) = FONT.get_or_init(|| {
        let directory = PathBuf::from(std::env::var_os("WINDIR")?).join("Fonts");
        ["meiryo.ttc", "YuGothM.ttc", "NotoSansJP-VF.ttf"]
            .iter()
            .find_map(|name| {
                let file = OpenOptions::new()
                    .read(true)
                    .share_mode((FILE_SHARE_READ | FILE_SHARE_DELETE).0)
                    .open(directory.join(name))
                    .ok()?;
                // The retained handle denies in-place writes. Replacement keeps
                // this handle and its mapping on the original file.
                let bytes = unsafe { memmap2::Mmap::map(&file) }.ok()?;
                Some(Font { bytes, _file: file })
            })
    }) else {
        return;
    };
    let mut fonts = egui::FontDefinitions::default();
    let name = "Japanese".to_owned();
    fonts
        .font_data
        .insert(name.clone(), egui::FontData::from_static(&font.bytes));
    if let Some(fallbacks) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
        fallbacks.push(name);
    }
    ctx.set_fonts(fonts);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collections::SavedTrack;
    use crate::gui::settings::pc98_renderer_options;
    use crate::music_context::ImperishableRoute;
    use crate::search::TrackIndex;
    use std::num::NonZeroU32;

    fn load(app: &mut TouhouPlayerApp) {
        app.set_playlist(OpenedGame::open(&app.input_path, &app.index_path, 0).unwrap());
    }

    #[test]
    fn pending_game_load_keeps_rendering_and_discards_replaced_results() {
        let ctx = egui::Context::default();
        let (old_sender, receiver) = mpsc::channel();
        let mut app = TouhouPlayerApp {
            ctx: ctx.clone(),
            pending_game: Some(PendingGame {
                receiver,
                kind: GameLoadKind::Open,
            }),
            ..Default::default()
        };
        let frame = ctx.run(Default::default(), |ctx| app.update(ctx));
        assert!(frame.shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == "Loading game…")
        }));

        let selection = GameSelection {
            path: PathBuf::from("missing-th06-test-folder"),
            index_path: None,
            track: 5,
            soundtrack: None,
        };
        app.set_input_selection(&selection);
        app.load_input(Some(selection.clone()));
        assert!(old_sender.send(Err("Stale result".to_owned())).is_err());
        let result = app
            .pending_game
            .as_ref()
            .unwrap()
            .receiver
            .recv_timeout(Duration::from_secs(2))
            .unwrap();
        assert!(result.is_err());
        let pending = app.pending_game.take().unwrap();
        app.finish_game_load(result, pending.kind);
        assert_eq!(app.loaded_input.as_ref(), Some(&selection));
        assert!(app.status.contains("Could not open"));
    }

    #[test]
    fn pc98_soundtrack_selection_filters_both_score_naming_schemes() {
        use crate::pc98::Score;
        let path = PathBuf::from("th04j.hdi");
        let entries: Arc<[PlaylistEntry]> = ["OP.M", "OP.M2", "ST01.M26", "ST01.M86"]
            .into_iter()
            .map(|name| PlaylistEntry::Pc98 {
                path: path.clone(),
                score: Score {
                    name: name.into(),
                    title: None,
                    commentary: None,
                    data: Arc::default(),
                    preview: Arc::default(),
                },
            })
            .collect();
        let game = OpenedGame::new(
            GameSelection {
                path: path.clone(),
                index_path: None,
                track: 0,
                soundtrack: None,
            },
            Some(path.clone()),
            entries,
        );
        assert_eq!(game.selection.soundtrack, Some(Soundtrack::Fm86));
        assert_eq!(game.playlist.len(), 2);
        assert_eq!(game.playlist[0].filename(), Some("OP.M2"));
        assert_eq!(game.playlist[1].filename(), Some("ST01.M86"));
        let mut selection = game.selection;
        selection.soundtrack = Some(Soundtrack::Fm26k);
        selection.track = 1;
        let game = OpenedGame::new(selection, Some(path), game.paired_soundtracks.unwrap());
        assert_eq!(game.selection.soundtrack, Some(Soundtrack::Fm26k));
        assert_eq!(game.playlist.len(), 2);
        assert_eq!(game.playlist[0].filename(), Some("OP.M"));
        assert_eq!(
            game.playlist[game.selection.track].filename(),
            Some("ST01.M26")
        );
        assert_eq!(game.durations.len(), 2);
    }

    #[test]
    fn new_classic_soundtrack_selection_filters_the_two_music_banks() {
        let folder = PathBuf::from("th06nc");
        let index = folder.join("data/th06MD.dat");
        let entries: Arc<[PlaylistEntry]> = [
            "bgm/th06_01.opus",
            "bgm/th06_02.opus",
            "bgm2/th06_01.opus",
            "bgm2/th06_02.opus",
        ]
        .into_iter()
        .map(|name| PlaylistEntry::Archive {
            path: Arc::from(index.as_path()),
            track: Arc::new(bgm::Track::wave(name.into(), 0, 400, 2, 100, None).unwrap()),
            alternate: None,
        })
        .collect();
        let game = OpenedGame::new(
            GameSelection {
                path: folder.clone(),
                index_path: None,
                track: 0,
                soundtrack: None,
            },
            Some(folder.clone()),
            Arc::clone(&entries),
        );
        assert_eq!(game.selection.soundtrack, Some(Soundtrack::NewClassic));
        assert_eq!(game.playlist.len(), 2);
        assert_eq!(game.playlist[0].filename(), Some("bgm/th06_01.opus"));
        let mut selection = game.selection;
        selection.soundtrack = Some(Soundtrack::Classic);
        selection.track = 1;
        let game = OpenedGame::new(
            selection,
            Some(folder.clone()),
            game.paired_soundtracks.unwrap(),
        );
        assert_eq!(game.selection.soundtrack, Some(Soundtrack::Classic));
        assert_eq!(game.playlist.len(), 2);
        assert_eq!(
            game.playlist[game.selection.track].filename(),
            Some("bgm2/th06_02.opus")
        );
        assert_eq!(game.durations.len(), 2);
        let search = TrackIndex::for_game(folder, entries, &MusicRoom::default());
        assert_eq!(search.matches("th06_01.opus").len(), 2);
    }

    #[test]
    fn replacing_a_queued_duration_scan_releases_its_playlist() {
        let mut app = TouhouPlayerApp::default();
        let scan_lock = Arc::clone(&app.duration_scan_lock);
        let scan = scan_lock.lock();
        for seconds in [10, 20] {
            let path = PathBuf::from(format!("{seconds}.hdi"));
            let previous = (!app.playlist.is_empty()).then(|| Arc::downgrade(&app.playlist));
            let score = crate::pc98::Score {
                name: "song.mdt".into(),
                title: None,
                commentary: None,
                data: Arc::default(),
                preview: Arc::new(std::sync::OnceLock::from(crate::pmd::Timing {
                    frames: u64::from(crate::pmd::RATE) * seconds,
                    loop_frame: None,
                })),
            };
            app.set_playlist(OpenedGame::new(
                GameSelection {
                    path: path.clone(),
                    index_path: None,
                    track: 0,
                    soundtrack: None,
                },
                Some(path.clone()),
                Arc::from([PlaylistEntry::Pc98 { path, score }]),
            ));
            assert!(previous.is_none_or(|playlist| playlist.upgrade().is_none()));
        }
        drop(scan);
        let updates = app.duration_updates.as_ref().unwrap();
        assert_eq!(
            updates
                .receiver
                .recv_timeout(Duration::from_secs(2))
                .unwrap(),
            (0, Some(20.0))
        );
    }

    #[test]
    #[ignore = "requires the PC-98 collection"]
    fn shows_pc98_track_durations_without_starting_playback() {
        let root = PathBuf::from(std::env::var_os("THBGM_TEST_PC98").unwrap()).join("GAMES");
        let mut app = TouhouPlayerApp::default();
        let games = bgm::scan_library(&root).unwrap().games;
        assert_eq!(games.len(), 5);
        for (game, path) in (1..=5).zip(games) {
            assert!(
                path.ends_with(format!("th0{game}j.hdi")),
                "{}",
                path.display()
            );
            let start = std::time::Instant::now();
            let english = path.with_file_name(format!("th0{game}e.hdi"));
            app.input_path = english.to_string_lossy().into_owned();
            load(&mut app);
            assert_eq!(app.loaded_game.as_deref(), Some(path.as_path()));
            let mut old_entry = app.playlist[0].clone();
            if let PlaylistEntry::Pc98 { path, .. } = &mut old_entry {
                *path = english.clone();
            }
            let saved = SavedTrack::new(&old_entry, Some(&english), None);
            let resolved = collections::resolve_tracks(std::slice::from_ref(&saved), &app.games);
            let resolved = resolved[0].as_ref().unwrap();
            assert_eq!(resolved.path(), path);
            assert!(saved.matches(resolved, &app.games));
            while app.duration_updates.is_some() && start.elapsed() < Duration::from_secs(15) {
                app.update_track_durations();
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(app.status, "", "{}", path.display());
            let unknown: Vec<_> = app
                .playlist
                .iter()
                .zip(&app.track_durations)
                .filter(|(_, duration)| *duration == "--:--")
                .map(|(entry, _)| entry.name())
                .collect();
            assert!(unknown.is_empty(), "{}: {unknown:?}", path.display());
            assert!(
                app.playlist.iter().all(|entry| matches!(entry,
                    PlaylistEntry::Pc98 { score, .. } if score.title.is_some()
                )),
                "{}",
                path.display()
            );
            if crate::pc98::game_number(&path) == Some(4) {
                let bad_apple = app
                    .playlist
                    .iter()
                    .find(|entry| entry.filename() == Some("ST02.M86"))
                    .unwrap();
                assert_eq!(bad_apple.name(), "Bad Apple!! [FM 86]");
            }
            let label = bgm::game_label(&path);
            assert!(label.starts_with(&format!(
                "Touhou {} - ",
                crate::pc98::game_number(&path).unwrap()
            )));
            assert!(!label.contains(" ("));
            assert!(!app.playback.active);
            println!(
                "{}: {} durations in {:?}",
                path.display(),
                app.track_durations.len(),
                start.elapsed()
            );
        }
    }

    #[test]
    fn playlist_keeps_durations_aligned_when_track_titles_are_truncated() {
        let title = "A long track title with both an original name and a translation.wav";
        let mut app = TouhouPlayerApp {
            playlist: vec![
                PlaylistEntry::file(PathBuf::from(title)),
                PlaylistEntry::File {
                    path: "th06_15.wav".into(),
                    title: Some(title.to_owned()),
                    commentary: None,
                },
            ]
            .into(),
            track_durations: vec!["2:59".to_owned(), "1:02:03".to_owned()],
            ..TouhouPlayerApp::default()
        };
        let ctx = egui::Context::default();
        for (width, elided) in [(220.0, true), (650.0, false)] {
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 150.0),
                    )),
                    ..egui::RawInput::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| app.track_list(ui));
                },
            );
            let find_text = |label: &str| {
                output
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) if text.galley.text() == label => Some(text),
                        _ => None,
                    })
                    .unwrap()
            };
            let long_title = find_text(&format!("1. {title}"));
            let themed_title = find_text(&format!("2. {title} · Flandre Scarlet’s theme"));
            let right_edge = |text: &egui::epaint::TextShape| text.pos.x + text.galley.size().x;
            let duration_edge = right_edge(find_text("2:59"));
            assert_eq!(long_title.galley.elided, elided);
            assert!(right_edge(long_title) < find_text("2:59").pos.x);
            assert!(right_edge(themed_title) < find_text("1:02:03").pos.x);
            assert_eq!(themed_title.galley.elided, elided);
            let sections = &themed_title.galley.job.sections;
            assert_eq!(sections[0].format.color, egui::Color32::PLACEHOLDER);
            assert_eq!(
                sections[1].format.color,
                ctx.style().visuals.weak_text_color()
            );
            assert!((right_edge(find_text("1:02:03")) - duration_edge).abs() < 1.0);
            assert!((right_edge(find_text("Duration")) - duration_edge).abs() < 1.0);
            assert!(duration_edge > width - 20.0);
        }
    }

    #[test]
    fn playlist_reveals_a_selection_outside_the_rendered_rows() {
        let mut app = TouhouPlayerApp {
            playlist: (1..=500)
                .map(|track| PlaylistEntry::file(format!("Track {track}.wav").into()))
                .collect(),
            track_durations: vec!["--:--".to_owned(); 500],
            current_index: 499,
            reveal_selection: true,
            ..TouhouPlayerApp::default()
        };
        let ctx = egui::Context::default();
        for frame in 0..30 {
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(400.0, 200.0),
                    )),
                    time: Some(f64::from(frame) / 60.0),
                    ..egui::RawInput::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| app.track_list(ui));
                },
            );
            if output.shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::Shape::Text(text)
                    if text.galley.text() == "500. Track 500.wav")
            }) {
                return;
            }
        }
        panic!("Track 500 did not scroll into view");
    }

    #[test]
    fn opens_track_details_from_the_context_menu() {
        let commentary = "　曲の解説です。\n\n　次の段落。";
        let mut app = TouhouPlayerApp {
            arrangements: Catalog::load().0,
            playlist: vec![PlaylistEntry::File {
                path: PathBuf::from("th06_05.wav"),
                title: Some("Track".to_owned()),
                commentary: Some(Arc::from(commentary)),
            }]
            .into(),
            track_durations: vec!["0:30".to_owned()],
            ..TouhouPlayerApp::default()
        };
        let frame = |app: &mut TouhouPlayerApp, ctx: &egui::Context, events| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(650.0, 480.0),
                    )),
                    events,
                    ..egui::RawInput::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| app.track_list(ui));
                    app.commentary_window(ctx);
                    app.arrangement_window(ctx);
                    app.related_versions_window(ctx);
                },
            )
        };
        let text_position = |output: &egui::FullOutput, label| {
            output.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == label => {
                    Some(text.pos + egui::vec2(5.0, 5.0))
                }
                _ => None,
            })
        };
        let pointer = |pos, button, pressed| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        for (action, content) in [
            ("View music commentary", commentary),
            ("Fan Arrangements", "Cirno's Perfect Math Class"),
            (
                "Related Versions",
                "Cirno's Perfect Math Class · Fan arrangement",
            ),
        ] {
            app.music_commentary = None;
            app.arrangement_track = None;
            app.related_track = None;
            let ctx = egui::Context::default();
            let mut frame = |events| frame(&mut app, &ctx, events);
            let row = text_position(&frame(vec![]), "1. Track · Cirno’s theme").unwrap();
            let _ = frame(vec![egui::Event::PointerMoved(row)]);
            let _ = frame(pointer(row, egui::PointerButton::Secondary, true));
            let _ = frame(pointer(row, egui::PointerButton::Secondary, false));
            let option = text_position(&frame(vec![]), action).unwrap();
            let _ = frame(pointer(option, egui::PointerButton::Primary, true));
            let _ = frame(pointer(option, egui::PointerButton::Primary, false));
            assert!(text_position(&frame(vec![]), content).is_some());
        }
        assert!(!app.playback.active);
    }

    #[test]
    fn copies_song_names_from_the_track_context_menu() {
        let mut app = TouhouPlayerApp {
            playlist: Arc::from([PlaylistEntry::File {
                path: PathBuf::from("music").join("th06_05.wav"),
                title: Some("Music Room title".to_owned()),
                commentary: None,
            }]),
            track_durations: vec!["0:30".to_owned()],
            ..TouhouPlayerApp::default()
        };
        for (action, expected) in [
            ("Copy name", "Music Room title"),
            ("Copy file name", "th06_05.wav"),
        ] {
            let ctx = egui::Context::default();
            let mut frame = |events| {
                ctx.run(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(650.0, 480.0),
                        )),
                        events,
                        ..egui::RawInput::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| app.track_list(ui));
                    },
                )
            };
            let text_position = |output: &egui::FullOutput, label| {
                output.shapes.iter().find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == label => {
                        Some(text.pos + egui::vec2(5.0, 5.0))
                    }
                    _ => None,
                })
            };
            let pointer = |pos, button, pressed| {
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ]
            };
            let row = text_position(&frame(vec![]), "1. Music Room title · Cirno’s theme").unwrap();
            let _ = frame(vec![egui::Event::PointerMoved(row)]);
            let _ = frame(pointer(row, egui::PointerButton::Secondary, true));
            let _ = frame(pointer(row, egui::PointerButton::Secondary, false));
            let menu = frame(vec![]);
            let option = text_position(&menu, action).unwrap();
            let _ = frame(pointer(option, egui::PointerButton::Primary, true));
            let copied = frame(pointer(option, egui::PointerButton::Primary, false));
            assert_eq!(copied.platform_output.copied_text, expected);
        }
        assert!(!app.playback.active);
    }

    #[test]
    fn refresh_reopens_a_moved_installation_and_resolves_saved_tracks() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("thbgm-refresh-{}-{unique}", std::process::id()));
        let old = root.join("old").join("Game");
        let new = root.join("new").join("Game");
        std::fs::create_dir_all(old.join("bgm")).unwrap();
        let path = old.join("bgm").join("th06_01.wav");
        let mut wav = hound::WavWriter::create(
            &path,
            hound::WavSpec {
                channels: 1,
                sample_rate: 44100,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )
        .unwrap();
        wav.write_sample(0i16).unwrap();
        wav.finalize().unwrap();
        let mut app = TouhouPlayerApp {
            input_path: old.to_string_lossy().into_owned(),
            library_input: root.to_string_lossy().into_owned(),
            ..TouhouPlayerApp::default()
        };
        load(&mut app);
        app.collections
            .favourites
            .push(SavedTrack::new(&app.playlist[0], Some(&old), None));
        app.open_collection(CollectionView::Favourites);
        assert_eq!(app.collection_queue[0].path(), path);

        std::fs::create_dir_all(new.parent().unwrap()).unwrap();
        std::fs::rename(&old, &new).unwrap();
        std::fs::create_dir(&old).unwrap();
        let unsupported = root.join("Unsupported");
        std::fs::create_dir(&unsupported).unwrap();
        std::fs::write(unsupported.join("thbgm.dat"), [0; 16]).unwrap();
        let finish_pending_game = |app: &mut TouhouPlayerApp| {
            let pending = app.pending_game.take().expect("refresh should load asynchronously");
            let result = pending
                .receiver
                .recv_timeout(Duration::from_secs(5))
                .expect("refresh worker should finish");
            app.finish_game_load(result, pending.kind);
        };
        app.refresh_library();
        finish_pending_game(&mut app);
        assert_eq!(app.games, std::slice::from_ref(&new));
        assert_eq!(app.loaded_game.as_deref(), Some(new.as_path()));
        assert_eq!(
            app.collection_queue[0].path(),
            new.join("bgm").join("th06_01.wav")
        );
        assert!(app.library_status.contains("unsupported"));
        assert_eq!(app.collections.favourites.len(), 1);

        std::fs::remove_file(new.join("bgm").join("th06_01.wav")).unwrap();
        app.refresh_library();
        finish_pending_game(&mut app);
        assert!(app.collection_entries[0].is_none());
        assert!(app.collection_queue.is_empty());
        assert_eq!(app.collections.favourites.len(), 1);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn keyboard_shortcuts_respect_text_focus() {
        let mut app = TouhouPlayerApp {
            seek_preview: Some(1.0),
            ..TouhouPlayerApp::default()
        };
        let ctx = egui::Context::default();
        let mut field = String::new();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let response = ui.text_edit_singleline(&mut field);
                response.request_focus();
            });
        });
        let input = || egui::RawInput {
            events: vec![egui::Event::Key {
                key: egui::Key::S,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..egui::RawInput::default()
        };
        let _ = ctx.run(input(), |ctx| app.keyboard_shortcuts(ctx));
        assert_eq!(app.seek_preview, Some(1.0));
        // A fresh context has no focused text field and no held key from the previous frame.
        let ctx = egui::Context::default();
        let _ = ctx.run(input(), |ctx| app.keyboard_shortcuts(ctx));
        assert_eq!(app.seek_preview, None);
    }

    #[test]
    fn pc98_renderer_requires_a_compatible_dll() {
        let ctx = egui::Context::default();
        let draw = |selection: &mut Renderer, available, events| {
            ctx.run(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        pc98_renderer_options(ui, selection, available);
                    });
                },
            )
        };
        let mut selection = Renderer::PmdWin;
        let frame = draw(&mut selection, false, vec![]);
        assert_eq!(selection, Renderer::Ym2608);
        let pos = frame
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == "PMDWin" => {
                    Some(text.pos + text.galley.size() / 2.0)
                }
                _ => None,
            })
            .expect("PMDWin should remain visible");
        for available in [false, true] {
            draw(
                &mut selection,
                available,
                vec![egui::Event::PointerMoved(pos)],
            );
            for pressed in [true, false] {
                draw(
                    &mut selection,
                    available,
                    vec![egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    }],
                );
            }
            assert_eq!(selection == Renderer::PmdWin, available);
        }
    }

    #[test]
    fn saved_settings_round_trip_volume_game_index_path_and_track() {
        let mut settings = PlayerSettings {
            volume: 37,
            export_folder: "Music/Exports".to_owned(),
            playback_mode: PlaybackMode::Shuffle,
            playback_settings: PlaybackSettings {
                loops: LoopCount::Finite(NonZeroU32::new(3).unwrap()),
                fade: FadeOut::Custom(2.5),
                pc98_renderer: Renderer::PmdWin,
            },
            output_device: Some("Speakers".to_owned()),
            title_language: TitleLanguage::Both,
            translation_folder: "東方/thpatch/lang_en".to_owned(),
            #[cfg(windows)]
            discord_enabled: true,
            #[cfg(windows)]
            minimize_to_tray: true,
            selection: Some(GameSelection {
                path: PathBuf::from("東方/thbgm.dat"),
                index_path: Some(PathBuf::from("曲目/thbgm.fmt")),
                track: 5,
                soundtrack: None,
            }),
        };
        let restored = PlayerSettings::decode(&settings.encode()).unwrap();
        assert_eq!(restored.volume, 37);
        assert_eq!(restored.selection, settings.selection);
        assert_eq!(restored.playback_mode, PlaybackMode::Shuffle);
        assert_eq!(restored.playback_settings, settings.playback_settings);
        let legacy = PlayerSettings::decode("25\n0\n0\n").unwrap();
        assert_eq!(legacy.playback_settings.pc98_renderer, Renderer::Ym2608);
        assert_eq!(restored.output_device, settings.output_device);
        assert_eq!(restored.title_language, TitleLanguage::Both);
        assert_eq!(restored.translation_folder, settings.translation_folder);
        assert_eq!(restored.export_folder, settings.export_folder);
        for soundtrack in Soundtrack::PAIRS.into_iter().flatten() {
            settings.selection.as_mut().unwrap().soundtrack = Some(soundtrack);
            assert_eq!(
                PlayerSettings::decode(&settings.encode())
                    .unwrap()
                    .selection,
                settings.selection
            );
        }
        #[cfg(windows)]
        {
            assert!(restored.discord_enabled);
            assert!(restored.minimize_to_tray);
            let legacy = PlayerSettings::decode(&settings.encode().replace("\ttray", "")).unwrap();
            assert!(legacy.discord_enabled);
            assert!(!legacy.minimize_to_tray);
            assert!(
                !PlayerSettings::decode("25\n0\n0\n")
                    .unwrap()
                    .discord_enabled
            );
        }
        assert_eq!(
            PlayerSettings::decode("25\n0\n0\n").unwrap().playback_mode,
            PlaybackMode::Loop
        );

        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("thbgm-cfg-{}-{id}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let json_path = dir.join("player-settings.json");
        let txt_path = dir.join("player-settings.txt");
        std::fs::write(&txt_path, settings.encode()).unwrap();
        let migrated = PlayerSettings::load(&json_path).unwrap();
        assert_eq!(migrated, settings);
        settings.save(&json_path).unwrap();
        let reloaded = PlayerSettings::load(&json_path).unwrap();
        assert_eq!(reloaded, settings);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn advanced_search_uses_the_open_game_and_refreshes_when_it_changes() {
        let ctx = egui::Context::default();
        let render = |app: &mut TouhouPlayerApp| {
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| app.search_panel(ui));
            });
        };
        let game = PathBuf::from("th06");
        let other = PathBuf::from("th09");
        let entries: Arc<[PlaylistEntry]> = ["th06_04.wav", "th06_05.wav"]
            .into_iter()
            .map(|name| PlaylistEntry::file(game.join(name)))
            .collect();
        let other_entries: Arc<[PlaylistEntry]> =
            Arc::from([PlaylistEntry::file(other.join("th09_07.wav"))]);
        let mut app = TouhouPlayerApp {
            games: vec![other.clone()],
            search_index: SearchIndex::Ready(TrackIndex::for_game(
                other.clone(),
                Arc::clone(&other_entries),
                &MusicRoom::default(),
            )),
            loaded_game: Some(game),
            playlist: entries,
            search_query: "lovestruck".to_owned(),
            ..TouhouPlayerApp::default()
        };

        render(&mut app);
        assert_eq!(app.search_results.rows, [(0, 0)]);
        app.this_game_only = true;
        render(&mut app);
        assert_eq!(app.search_results.rows, [(0, 1)]);
        app.browse_filter = BrowseFilter::Stage(None);
        render(&mut app);
        assert!(app.search_results.rows.is_empty());
        app.search_query.clear();
        render(&mut app);
        assert_eq!(app.search_results.rows, [(0, 0)]);

        app.set_playlist(OpenedGame::new(
            GameSelection {
                path: other.clone(),
                index_path: None,
                track: 0,
                soundtrack: None,
            },
            Some(other),
            other_entries,
        ));
        render(&mut app);
        assert!(app.search_results.rows.is_empty());
        app.games.clear();
        app.this_game_only = false;
        app.browse_filter = BrowseFilter::All;
        app.search_query = "lovestruck".to_owned();
        render(&mut app);
        assert_eq!(app.search_results.rows, [(0, 0)]);
    }

    #[test]
    #[ignore = "requires THBGM_TEST_COLLECTION with Touhou 6 and 7"]
    fn early_windows_soundtrack_selector_and_search_resolve_midi() {
        let root = PathBuf::from(std::env::var_os("THBGM_TEST_COLLECTION").unwrap());
        let folder = std::fs::read_dir(&root)
            .unwrap()
            .flatten()
            .find(|entry| entry.file_name().to_string_lossy().starts_with("Touhou 7 "))
            .unwrap()
            .path();
        let wav = OpenedGame::open(&folder.to_string_lossy(), "", 0).unwrap();
        assert_eq!(wav.playlist[0].filename(), Some("th07_01.wav"));
        let archive = wav.midi_archive.unwrap();
        let midi = OpenedGame::open(&archive.to_string_lossy(), "", 0).unwrap();
        assert_eq!(midi.playlist[0].filename(), Some("th07_01.mid"));
        assert_eq!(midi.folder.as_ref(), Some(&folder));
        let wav_path = midi.wav_soundtrack.unwrap();
        assert_eq!(
            OpenedGame::open(&wav_path.to_string_lossy(), "", 0)
                .unwrap()
                .playlist[0]
                .filename(),
            Some("th07_01.wav")
        );
        let index =
            TrackIndex::build(vec![folder.clone()], &MusicRoom::default(), || true).unwrap();
        let results = index.matches("th07_01.mid");
        assert_eq!(results.len(), 1);
        let (game, track) = results[0];
        assert_eq!(index.game(game).entries[track].path(), archive);
        let saved = SavedTrack::new(&midi.playlist[0], Some(&folder), None);
        assert_eq!(
            collections::resolve_tracks(&[saved], &[folder])[0]
                .as_ref()
                .unwrap()
                .filename(),
            Some("th07_01.mid")
        );
        for (game_folder, filename, count) in [
            ("Touhou 8 - Imperishable Night", "th08_01.mid", 21),
            ("Touhou 9 - Phantasmagoria of Flower View", "th09_00.mid", 7),
        ] {
            let folder = root.join(game_folder);
            let wav = OpenedGame::open(&folder.to_string_lossy(), "", 0).unwrap();
            let archive = wav.midi_archive.unwrap();
            let midi = OpenedGame::open(&archive.to_string_lossy(), "", 0).unwrap();
            assert_eq!(midi.playlist.len(), count);
            assert_eq!(midi.playlist[0].filename(), Some(filename));
            let index =
                TrackIndex::build(vec![folder.clone()], &MusicRoom::default(), || true).unwrap();
            assert_eq!(index.matches(filename).len(), 1);
            if count == 21 {
                let index = TrackIndex::for_game(folder, midi.playlist, &MusicRoom::default());
                let route = ImperishableRoute::default();
                let entries: Vec<_> = index
                    .browse("", BrowseFilter::Route(route))
                    .into_iter()
                    .map(|(game, track)| index.game(game).entries[track].filename().unwrap())
                    .collect();
                assert_eq!(entries.len(), route.numbers().len());
                assert_eq!(entries[0], "th08_00.mid");
                assert!(entries.contains(&"th08_13b.mid"));
            }
        }
    }

    #[test]
    #[ignore = "requires the THBGM_TEST_COLLECTION folder and an audio device"]
    fn library_search_can_start_a_track_from_another_game() {
        let root = PathBuf::from(std::env::var_os("THBGM_TEST_COLLECTION").unwrap());
        let mut app = TouhouPlayerApp {
            input_path: root
                .join("Touhou 8 - Imperishable Night")
                .to_string_lossy()
                .into_owned(),
            games: bgm::scan_library(&root).unwrap().games,
            search_query: "th19_90.wav".to_owned(),
            ..TouhouPlayerApp::default()
        };
        load(&mut app);
        app.send_playback(Command::Start(Arc::clone(&app.playlist), 0))
            .unwrap();
        let ctx = egui::Context::default();
        app.start_search_index(&ctx);
        let SearchIndex::Loading { receiver, .. } = &app.search_index else {
            panic!("Could not start the search worker");
        };
        let index = receiver.recv_timeout(Duration::from_secs(15)).unwrap();
        println!(
            "Indexed {} WAV tracks from {} games.",
            index.matches(".wav").len(),
            app.games.len()
        );
        assert_eq!(index.unavailable_games, 0);
        assert_eq!(index.matches("th19_90.wav").len(), 1);
        assert!(!index.matches("永夜").is_empty());
        app.search_index = SearchIndex::Ready(index);

        let frame = |app: &mut TouhouPlayerApp, events| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(650.0, 240.0),
                    )),
                    events,
                    ..egui::RawInput::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| app.search_panel(ui));
                },
            )
        };
        let current = app.playback.timeline.clone().unwrap();
        let results = frame(&mut app, Vec::new());
        assert!(current.shares_position_with(app.playback.timeline.as_ref().unwrap()));
        let point = results
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text)
                    if text
                        .galley
                        .text()
                        .starts_with("Pre-Battle Conversation Theme 1\n") =>
                {
                    Some(text.pos + egui::vec2(10.0, 5.0))
                }
                _ => None,
            })
            .expect("The search result includes the track title");
        for pressed in [true, false] {
            let _ = frame(
                &mut app,
                vec![
                    egui::Event::PointerMoved(point),
                    egui::Event::PointerButton {
                        pos: point,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
        let playing = app.playback.playing.as_ref().unwrap();
        assert_eq!(
            playing.entries[playing.index].filename(),
            Some("th19_90.wav")
        );
        assert_eq!(app.current_index, playing.index);
        assert!(app
            .loaded_game
            .unwrap()
            .ends_with("Touhou 19 ~ Unfinished Dream of All Living Ghost"));
    }

    #[test]
    #[ignore = "requires the THBGM_TEST_COLLECTION folder and an audio device"]
    fn browsing_another_game_keeps_the_current_track_and_timeline() {
        let root = PathBuf::from(std::env::var_os("THBGM_TEST_COLLECTION").unwrap());
        let mut app = TouhouPlayerApp {
            input_path: root
                .join("Touhou 8 - Imperishable Night")
                .to_string_lossy()
                .into_owned(),
            ..TouhouPlayerApp::default()
        };
        load(&mut app);
        let first_playlist = Arc::clone(&app.playlist);
        app.send_playback(Command::Start(Arc::clone(&first_playlist), 1))
            .unwrap();
        assert!(app.playback.active);
        app.send_playback(Command::Pause).unwrap();
        app.send_playback(Command::Seek(10.0)).unwrap();

        app.input_path = root
            .join("Touhou 9 - Phantasmagoria of Flower View")
            .to_string_lossy()
            .into_owned();
        load(&mut app);

        assert!(app.playback.active);
        assert!(app.playback.paused);
        assert_eq!(app.playback.timeline.as_ref().unwrap().position(), 10.0);
        let playing = app.playback.playing.as_ref().unwrap();
        assert!(Arc::ptr_eq(&playing.entries, &first_playlist));
        assert_eq!(playing.index, 1);
        assert!(!Arc::ptr_eq(&app.playlist, &first_playlist));
        assert_eq!(app.current_index, 0);
        app.send_playback(Command::Resume).unwrap();

        let timeline = app.playback.timeline.clone().unwrap();
        app.input_path = root
            .join("Touhou 8 - Imperishable Night")
            .to_string_lossy()
            .into_owned();
        load(&mut app);
        assert!(app.playback.active);
        assert!(!app.playback.paused);
        assert!(timeline.shares_position_with(app.playback.timeline.as_ref().unwrap()));

        let mut reopened = TouhouPlayerApp::default();
        let selection = GameSelection {
            path: root.join("Touhou 9 - Phantasmagoria of Flower View"),
            index_path: None,
            track: 5,
            soundtrack: None,
        };
        reopened.restore_selection(selection.clone());
        assert_eq!(reopened.loaded_input, Some(selection));
        assert_eq!(reopened.current_index, 5);
        assert!(reopened.playback.playing.is_none());
    }

    #[test]
    fn changing_playback_mode_while_idle_does_not_spawn_transport() {
        let mut app = TouhouPlayerApp::default();
        app.change_playback_mode(PlaybackMode::Shuffle);
        assert!(app.transport.is_none());
        assert_eq!(app.playback_mode, PlaybackMode::Shuffle);
    }

    #[test]
    fn playback_repaint_delay_tracks_second_and_pixel_boundaries() {
        let min_focused = Duration::from_millis(if cfg!(windows) { 125 } else { 50 });

        let long = playback_repaint_delay(0.0, Some(200.0), false, false, 600.0, true);
        assert!((long.as_secs_f64() - (1.0 / 3.0)).abs() < 1e-6);

        let short = playback_repaint_delay(0.0, Some(4.0), false, false, 600.0, true);
        assert_eq!(short, min_focused);

        let near_second = playback_repaint_delay(10.8, Some(200.0), false, false, 600.0, true);
        assert!((near_second.as_secs_f64() - 0.2).abs() < 1e-6);

        assert_eq!(
            playback_repaint_delay(0.0, Some(200.0), true, false, 600.0, true),
            min_focused
        );
        assert_eq!(
            playback_repaint_delay(0.0, Some(200.0), false, true, 600.0, true),
            min_focused
        );
        assert_eq!(
            playback_repaint_delay(5.0, None, false, false, 600.0, true),
            Duration::from_millis(1000)
        );
        assert_eq!(
            playback_repaint_delay(0.0, Some(4.0), false, false, 600.0, false),
            Duration::from_millis(250)
        );
    }

    #[test]
    fn track_list_cache_updates_on_language_and_selection_changes() {
        let game = PathBuf::from("th06");
        let entry = PlaylistEntry::file(game.join("th06_05.wav"));
        let mut app = TouhouPlayerApp {
            loaded_game: Some(game.clone()),
            playlist: Arc::from([entry.clone()]),
            track_durations: vec!["2:59".to_owned()],
            current_index: 1,
            title_language: TitleLanguage::English,
            ..TouhouPlayerApp::default()
        };
        let en_title = app
            .music_room
            .display_title(&entry, TitleLanguage::English)
            .into_owned();
        let jp_title = app
            .music_room
            .display_title(&entry, TitleLanguage::Japanese)
            .into_owned();
        let en_header = bgm::game_label_in_language(&game, false).into_owned();
        let jp_header = bgm::game_label_in_language(&game, true).into_owned();
        assert_ne!(en_title, jp_title);
        assert_ne!(en_header, jp_header);

        let ctx = egui::Context::default();
        let render = |app: &mut TouhouPlayerApp| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(650.0, 240.0),
                    )),
                    ..egui::RawInput::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| app.track_list(ui));
                },
            )
        };
        let find_text = |output: &egui::FullOutput, prefix: &str| {
            output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text().starts_with(prefix) => {
                        Some(text.galley.clone())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing text starting with {prefix:?}"))
        };

        let frame1 = render(&mut app);
        let row1 = find_text(&frame1, &format!("1. {en_title}"));
        assert_eq!(
            row1.job.sections[1].format.color,
            ctx.style().visuals.weak_text_color()
        );
        assert_eq!(find_text(&frame1, &en_header).text(), en_header);

        app.current_index = 0;
        let frame2 = render(&mut app);
        let row2 = find_text(&frame2, &format!("1. {en_title}"));
        assert_eq!(row2.job.sections[1].format.color, egui::Color32::WHITE);

        app.title_language = TitleLanguage::Japanese;
        let frame3 = render(&mut app);
        let _ = find_text(&frame3, &format!("1. {jp_title}"));
        assert_eq!(find_text(&frame3, &jp_header).text(), jp_header);
    }

    #[test]
    fn search_results_cache_updates_on_language_change_with_two_lines() {
        let game = PathBuf::from("th06");
        let entry = PlaylistEntry::file(game.join("th06_05.wav"));
        let entries: Arc<[PlaylistEntry]> = Arc::from([entry.clone()]);
        let music_room = Arc::new(MusicRoom::default());
        let mut app = TouhouPlayerApp {
            games: vec![game.clone()],
            music_room: Arc::clone(&music_room),
            search_index: SearchIndex::Ready(TrackIndex::for_game(game, entries, &music_room)),
            search_query: "th06_05".to_owned(),
            title_language: TitleLanguage::English,
            ..TouhouPlayerApp::default()
        };
        let en_title = app
            .music_room
            .display_title(&entry, TitleLanguage::English)
            .into_owned();
        let jp_title = app
            .music_room
            .display_title(&entry, TitleLanguage::Japanese)
            .into_owned();
        assert_ne!(en_title, jp_title);

        let ctx = egui::Context::default();
        let render = |app: &mut TouhouPlayerApp| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(650.0, 240.0),
                    )),
                    ..egui::RawInput::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| app.search_panel(ui));
                },
            )
        };
        let find_row = |output: &egui::FullOutput, prefix: &str| {
            output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text)
                        if text.galley.text().starts_with(prefix)
                            && text.galley.text().contains('\n') =>
                    {
                        Some(text.galley.clone())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing search row starting with {prefix:?}"))
        };

        let en_frame = render(&mut app);
        assert_eq!(find_row(&en_frame, &en_title).rows.len(), 2);

        app.title_language = TitleLanguage::Japanese;
        let jp_frame = render(&mut app);
        assert_eq!(find_row(&jp_frame, &jp_title).rows.len(), 2);
    }
}
