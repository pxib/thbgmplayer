use super::settings::library_settings_path;
use super::{
    single_line_galley, track_time, CachedRowText, SearchIndex, SearchResults, TouhouPlayerApp,
};
use crate::bgm;
use crate::collections;
use crate::music_room::TitleLanguage;
use crate::player::{archive_playlist, directory_playlist, PlaylistEntry, Soundtrack};
use crate::search::BrowseFilter;
use serde::{Deserialize, Serialize};
use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc};

type DurationUpdate = (usize, Option<f64>);

#[derive(Default)]
pub(super) struct SidebarCache {
    key: Option<(bool, bool, bool, crate::music_room::TitleLanguage)>,
    rows: Vec<SidebarRow>,
}

enum SidebarRow {
    Header(bgm::GameCategory),
    Game { index: usize, label: String },
}

impl SidebarCache {
    pub(super) fn invalidate(&mut self) {
        self.key = None;
        self.rows.clear();
    }
}

#[derive(Default)]
pub(super) struct TrackListCache {
    key: Option<TrackListCacheKey>,
    header_label: Option<String>,
    rows: Vec<TrackListRow>,
}

struct TrackListCacheKey {
    playlist_ptr: usize,
    playlist_len: usize,
    music_room_ptr: usize,
    title_language: TitleLanguage,
    soundtrack: Option<Soundtrack>,
    header_path: Option<PathBuf>,
}

struct TrackListRow {
    text: CachedRowText,
    pc98_hover: Option<String>,
}

impl TrackListCache {
    pub(super) fn invalidate(&mut self) {
        self.key = None;
        self.header_label = None;
        self.rows.clear();
    }

    fn matches(
        &self,
        playlist_ptr: usize,
        playlist_len: usize,
        music_room_ptr: usize,
        title_language: TitleLanguage,
        soundtrack: Option<Soundtrack>,
        header_path: Option<&Path>,
    ) -> bool {
        self.key.as_ref().is_some_and(|key| {
            key.playlist_ptr == playlist_ptr
                && key.playlist_len == playlist_len
                && key.music_room_ptr == music_room_ptr
                && key.title_language == title_language
                && key.soundtrack == soundtrack
                && key.header_path.as_deref() == header_path
        })
    }
}

pub(super) struct PendingDurations {
    pub(super) receiver: mpsc::Receiver<DurationUpdate>,
    _keep_alive: Arc<()>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct GameSelection {
    pub(super) path: PathBuf,
    pub(super) index_path: Option<PathBuf>,
    pub(super) track: usize,
    pub(super) soundtrack: Option<Soundtrack>,
}

pub(super) struct OpenedGame {
    pub(super) selection: GameSelection,
    pub(super) folder: Option<PathBuf>,
    pub(super) playlist: Arc<[PlaylistEntry]>,
    pub(super) durations: Vec<String>,
    pub(super) midi_archive: Option<PathBuf>,
    pub(super) wav_soundtrack: Option<PathBuf>,
    pub(super) paired_soundtracks: Option<Arc<[PlaylistEntry]>>,
}

pub(super) enum GameLoadKind {
    Open,
    Restore(GameSelection),
    Refresh {
        selection: GameSelection,
        previous: Option<PlaylistEntry>,
    },
}

pub(super) struct PendingGame {
    pub(super) receiver: mpsc::Receiver<Result<(OpenedGame, bool), String>>,
    pub(super) kind: GameLoadKind,
}

impl OpenedGame {
    pub(super) fn new(
        mut selection: GameSelection,
        folder: Option<PathBuf>,
        mut playlist: Arc<[PlaylistEntry]>,
    ) -> Self {
        let has_soundtrack = |soundtrack| {
            playlist
                .iter()
                .any(|entry| entry.soundtrack() == Some(soundtrack))
        };
        let pair = Soundtrack::PAIRS
            .into_iter()
            .find(|pair| pair.iter().copied().all(has_soundtrack));
        let paired_soundtracks = if let Some(pair) = pair {
            let soundtrack = selection
                .soundtrack
                .filter(|soundtrack| pair.contains(soundtrack))
                .unwrap_or(pair[0]);
            let all = Arc::clone(&playlist);
            playlist = all
                .iter()
                .filter(|entry| entry.soundtrack() == Some(soundtrack))
                .cloned()
                .collect();
            selection.soundtrack = Some(soundtrack);
            selection.track = if selection.track < playlist.len() {
                selection.track
            } else {
                0
            };
            Some(all)
        } else {
            selection.soundtrack = None;
            None
        };
        let durations = playlist
            .iter()
            .map(|entry| {
                entry
                    .duration()
                    .map_or_else(|| "--:--".to_owned(), track_time)
            })
            .collect();
        let midi_archive = playlist.first().and_then(|entry| {
            let (game, _) = entry.original_key()?;
            if !matches!(game.as_str(), "th06" | "th07" | "th08" | "th09")
                || crate::new_classic::is_index(entry.path())
            {
                return None;
            }
            if matches!(entry, PlaylistEntry::Archive { track, .. } if track.is_touhou_midi()) {
                Some(entry.path().to_owned())
            } else {
                bgm::midi_archive(folder.as_deref()?)
            }
        });
        let wav_soundtrack = midi_archive.as_ref().and_then(|midi| {
            let folder = folder.as_ref()?;
            if !matches!(playlist.first(), Some(PlaylistEntry::Archive { track, .. }) if track.is_touhou_midi()) {
                return Some(selection.path.clone());
            }
            let trial_bgm = folder.join("thbgm_tr.dat");
            if midi.file_stem().is_some_and(|stem| stem.to_string_lossy().to_ascii_lowercase().ends_with("_tr")) && trial_bgm.is_file() {
                return Some(trial_bgm);
            }
            if folder.join("bgm/th06_01.wav").is_file() || folder.join("th06_01.wav").is_file() {
                return Some(folder.clone());
            }
            bgm::find_bgm_archive(folder).ok().flatten().filter(|path| path != midi)
        });
        Self {
            selection,
            folder,
            playlist,
            durations,
            midi_archive,
            wav_soundtrack,
            paired_soundtracks,
        }
    }

    #[cfg(test)]
    pub(super) fn open(input: &str, index: &str, track: usize) -> Result<Self, Box<dyn Error>> {
        Self::open_soundtrack(input, index, track, None, false)
    }

    pub(super) fn open_soundtrack(
        input: &str,
        index: &str,
        track: usize,
        soundtrack: Option<Soundtrack>,
        restore: bool,
    ) -> Result<Self, Box<dyn Error>> {
        let input = input.trim();
        if input.is_empty() {
            return Err(
                "Choose a game folder, BGM archive, PC-98 disk image, or audio file.".into(),
            );
        }
        let path = crate::pc98::japanese_source(&std::path::absolute(input)?)?;
        path.metadata().map_err(|error| {
            format!(
                "Could not open {}: {error}. Check the path or refresh the library.",
                path.display()
            )
        })?;
        let index = index.trim();
        let index_path = (!index.is_empty())
            .then(|| std::path::absolute(index))
            .transpose()?;
        let archive = bgm::find_bgm_archive(&path)?;
        let playlist = if let Some(archive) = &archive {
            archive_playlist(archive, index_path.as_deref())?
        } else if path.is_dir() {
            let entries = directory_playlist(&path);
            if entries.is_empty() {
                return Err("No supported BGM archive or audio files found in this folder.".into());
            }
            entries
        } else if path.is_file() && PlaylistEntry::is_audio_file(&path) {
            vec![PlaylistEntry::file(path.clone())]
        } else {
            return Err(
                "No supported BGM archive, PC-98 disk image, or audio file found at this path."
                    .into(),
            );
        };
        if playlist.is_empty() {
            return Err("The track index contains no playable tracks.".into());
        }

        let folder = archive
            .as_deref()
            .and_then(|path| {
                if crate::pc98::is_image(path) {
                    Some(path)
                } else {
                    crate::new_classic::game_folder(path).or_else(|| path.parent())
                }
            })
            .or_else(|| path.is_dir().then_some(path.as_path()))
            .and_then(|folder| std::path::absolute(folder).ok());
        let (track, soundtrack) = if restore && soundtrack.is_none() {
            let soundtrack = playlist.get(track).and_then(PlaylistEntry::soundtrack);
            let track = if soundtrack.is_some() {
                playlist[..track]
                    .iter()
                    .filter(|entry| entry.soundtrack() == soundtrack)
                    .count()
            } else {
                track
            };
            (track, soundtrack)
        } else {
            (track, soundtrack)
        };
        let selection = GameSelection {
            path,
            index_path,
            track: if track < playlist.len() { track } else { 0 },
            soundtrack,
        };
        Ok(Self::new(selection, folder, playlist.into()))
    }
}

impl TouhouPlayerApp {
    pub(super) fn set_playlist(&mut self, game: OpenedGame) {
        let OpenedGame {
            selection,
            folder,
            playlist,
            durations,
            midi_archive,
            wav_soundtrack,
            paired_soundtracks,
        } = game;
        self.pending_game = None;
        self.duration_updates = None;
        self.open_game_search_index = None;
        if self.search_results.this_game_only {
            self.search_results = SearchResults::default();
        }
        self.input_path = selection.path.to_string_lossy().into_owned();
        self.loaded_game = folder;
        self.midi_archive = midi_archive;
        self.wav_soundtrack = wav_soundtrack;
        self.paired_soundtracks = paired_soundtracks;
        self.selected_tracks.clear();
        self.track_selection_anchor = None;
        self.current_index = selection.track;
        self.reveal_selection = true;
        self.loaded_input = Some(selection);
        self.track_durations = durations;
        self.playlist = playlist;
        self.track_list_cache.invalidate();
        self.status = if self.playlist.is_empty() {
            "No audio files found.".to_owned()
        } else {
            String::new()
        };
        if let Some(PlaylistEntry::Pc98 { .. }) = self.playlist.first() {
            let entries = Arc::downgrade(&self.playlist);
            let scan_lock = Arc::clone(&self.duration_scan_lock);
            let keep_alive = Arc::new(());
            let pending = Arc::downgrade(&keep_alive);
            let (sender, receiver) = mpsc::channel();
            let ctx = self.ctx.clone();
            match std::thread::Builder::new()
                .name("pc98-durations".to_owned())
                .spawn(move || {
                    // A replaced scan can finish its current probe before the next starts.
                    let _scan = scan_lock.lock();
                    if pending.strong_count() == 0 {
                        return;
                    }
                    let Some(entries) = entries.upgrade() else {
                        return;
                    };
                    for (index, entry) in entries.iter().enumerate() {
                        if pending.strong_count() == 0 {
                            break;
                        }
                        if let PlaylistEntry::Pc98 { score, .. } = entry {
                            let timing = crate::pmd::timing(score).ok();
                            if sender
                                .send((index, timing.map(|timing| timing.seconds())))
                                .is_err()
                            {
                                break;
                            }
                            ctx.request_repaint();
                        }
                    }
                    drop(sender);
                    ctx.request_repaint();
                }) {
                Ok(_) => {
                    self.duration_updates = Some(PendingDurations {
                        receiver,
                        _keep_alive: keep_alive,
                    });
                }
                Err(error) => self.status = format!("Could not read PC-98 durations: {error}"),
            }
        }
    }

    pub(super) fn update_track_durations(&mut self) {
        let Some(updates) = &self.duration_updates else {
            return;
        };
        loop {
            match updates.receiver.try_recv() {
                Ok((index, Some(seconds))) => self.track_durations[index] = track_time(seconds),
                Ok((_, None)) => {}
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.duration_updates = None;
                    return;
                }
            }
        }
    }

    pub(super) fn load_input(&mut self, restore: Option<GameSelection>) {
        self.pending_game = None;
        self.status.clear();
        let track = restore.as_ref().map_or(0, |selection| selection.track);
        let soundtrack = restore.as_ref().and_then(|selection| selection.soundtrack);
        let restoring = restore.is_some();
        let kind = restore.map_or(GameLoadKind::Open, GameLoadKind::Restore);
        let input = self.input_path.clone();
        let index = self.index_path.clone();
        let ctx = self.ctx.clone();
        let (sender, receiver) = mpsc::channel();
        match std::thread::Builder::new()
            .name("open-game".to_owned())
            .spawn(move || {
                let result =
                    OpenedGame::open_soundtrack(&input, &index, track, soundtrack, restoring)
                        .map(|game| (game, false))
                        .map_err(|error| error.to_string());
                let _ = sender.send(result);
                ctx.request_repaint();
            }) {
            Ok(_) => self.pending_game = Some(PendingGame { receiver, kind }),
            Err(error) => {
                self.finish_game_load(
                    Err(format!("Could not start loading the game: {error}")),
                    kind,
                );
            }
        }
        self.ctx.request_repaint();
    }

    fn load_refresh(
        &mut self,
        selection: GameSelection,
        moved_candidate: Option<GameSelection>,
        previous: Option<PlaylistEntry>,
    ) {
        self.pending_game = None;
        self.status.clear();
        let worker_selection = selection.clone();
        let ctx = self.ctx.clone();
        let (sender, receiver) = mpsc::channel();
        let kind = GameLoadKind::Refresh {
            selection,
            previous,
        };
        match std::thread::Builder::new()
            .name("open-game".to_owned())
            .spawn(move || {
                let open = |sel: &GameSelection| {
                    let input = sel.path.to_string_lossy();
                    let index = sel
                        .index_path
                        .as_deref()
                        .map(Path::to_string_lossy)
                        .unwrap_or_default();
                    OpenedGame::open_soundtrack(&input, &index, sel.track, sel.soundtrack, true)
                        .map_err(|error| error.to_string())
                };
                let result = match open(&worker_selection) {
                    Ok(game) => Ok((game, false)),
                    Err(original_error) => match moved_candidate {
                        Some(moved) => match open(&moved) {
                            Ok(game) => Ok((game, true)),
                            Err(_) => Err(original_error),
                        },
                        None => Err(original_error),
                    },
                };
                let _ = sender.send(result);
                ctx.request_repaint();
            }) {
            Ok(_) => self.pending_game = Some(PendingGame { receiver, kind }),
            Err(error) => {
                self.finish_game_load(
                    Err(format!("Could not start refreshing the game: {error}")),
                    kind,
                );
            }
        }
        self.ctx.request_repaint();
    }

    pub(super) fn update_game_load(&mut self) {
        let Some(pending) = &self.pending_game else {
            return;
        };
        let result = match pending.receiver.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err("The game loader stopped.".to_owned()),
        };
        let pending = self.pending_game.take().unwrap();
        self.finish_game_load(result, pending.kind);
    }

    pub(super) fn finish_game_load(
        &mut self,
        result: Result<(OpenedGame, bool), String>,
        kind: GameLoadKind,
    ) {
        match kind {
            GameLoadKind::Open => match result {
                Ok((game, _)) => {
                    self.set_playlist(game);
                    self.open_game_dialog = false;
                    self.close_collection();
                    if !self.searches_open_game() {
                        self.search_query.clear();
                        self.browse_filter = BrowseFilter::All;
                    }
                    self.save_settings();
                }
                Err(error) => self.status = error,
            },
            GameLoadKind::Restore(selection) => {
                self.finish_restore(result.map(|(game, _)| game), selection);
            }
            GameLoadKind::Refresh {
                selection,
                previous,
            } => match result {
                Ok((game, moved)) => {
                    self.set_input_selection(&game.selection);
                    self.set_playlist(game);
                    if let Some(previous) = previous {
                        if let Some(index) = self.playlist.iter().position(|entry| {
                            entry.filename() == previous.filename()
                                && (entry.path() == previous.path() || moved)
                        }) {
                            self.select_track(index);
                        }
                    }
                    if !self.playlist.is_empty() {
                        self.save_settings();
                    }
                }
                Err(error) => {
                    self.set_input_selection(&selection);
                    self.finish_restore(Err(error), selection);
                }
            },
        }
    }

    #[cfg(test)]
    pub(super) fn restore_selection(&mut self, selection: GameSelection) -> bool {
        self.set_input_selection(&selection);
        let result = OpenedGame::open_soundtrack(
            &self.input_path,
            &self.index_path,
            selection.track,
            selection.soundtrack,
            true,
        )
        .map_err(|error| error.to_string());
        self.finish_restore(result, selection)
    }

    pub(super) fn set_input_selection(&mut self, selection: &GameSelection) {
        self.input_path = selection.path.to_string_lossy().into_owned();
        self.index_path = selection
            .index_path
            .as_deref()
            .map(Path::to_string_lossy)
            .unwrap_or_default()
            .into_owned();
    }

    fn finish_restore(
        &mut self,
        result: Result<OpenedGame, String>,
        selection: GameSelection,
    ) -> bool {
        match result {
            Ok(game) => {
                self.set_playlist(game);
                true
            }
            Err(error) => {
                self.loaded_input = Some(selection);
                self.playlist = Arc::default();
                self.track_list_cache.invalidate();
                self.paired_soundtracks = None;
                self.open_game_search_index = None;
                self.search_results = SearchResults::default();
                self.track_durations.clear();
                self.duration_updates = None;
                self.current_index = 0;
                self.status = error;
                false
            }
        }
    }

    pub(super) fn refresh_library(&mut self) {
        self.pending_game = None;
        self.reload_music_room();
        if !self.library_input.trim().is_empty() {
            self.scan_library(true);
        }
        if let Some(selection) = self.loaded_input.clone() {
            let moved_candidate = self.moved_selection(&selection);
            let previous = self.playlist.get(self.current_index).cloned();
            self.load_refresh(selection, moved_candidate, previous);
        }
        self.resolve_collection();
    }

    fn moved_selection(&self, selection: &GameSelection) -> Option<GameSelection> {
        let old_game = self.loaded_game.as_deref().unwrap_or_else(|| {
            let path = &selection.path;
            if bgm::is_archive_path(path)
                || PlaylistEntry::is_audio_file(path)
                || path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
            {
                path.parent().unwrap_or(path)
            } else {
                path
            }
        });
        let new_game =
            collections::relocated_game(old_game, &self.games).filter(|new| *new != old_game)?;
        let path = collections::relocated_path(&selection.path, old_game, new_game)?;
        let index_path = selection.index_path.as_ref().map(|index| {
            index
                .strip_prefix(old_game)
                .map_or_else(|_| index.clone(), |relative| new_game.join(relative))
        });
        Some(GameSelection {
            path,
            index_path,
            track: selection.track,
            soundtrack: selection.soundtrack,
        })
    }

    pub(super) fn scan_library(&mut self, remember: bool) {
        self.games.clear();
        self.game_categories.clear();
        self.sidebar_cache.invalidate();
        self.search_index = SearchIndex::Idle;
        self.search_results = SearchResults::default();
        let input = self.library_input.trim();
        if input.is_empty() {
            self.library_status = "Choose the folder containing your Touhou games.".to_owned();
            return;
        }
        match std::path::absolute(input)
            .and_then(|folder| bgm::scan_library(&folder).map(|scan| (folder, scan)))
        {
            Ok((folder, scan)) => {
                self.games = scan.games;
                self.game_categories = scan.categories;
                self.sidebar_cache.invalidate();
                self.library_status = if scan.unavailable > 0 {
                    format!(
                        "Skipped {} unreadable or unsupported BGM archives.",
                        scan.unavailable
                    )
                } else if self.games.is_empty() {
                    "No Touhou BGM archives found.".to_owned()
                } else {
                    String::new()
                };
                if remember {
                    if let Err(error) = library_settings_path()
                        .and_then(|file| collections::atomic_write(&file, folder.to_string_lossy().as_bytes()))
                    {
                        self.library_status = format!("Could not save the library folder: {error}");
                    }
                }
            }
            Err(error) => {
                self.library_status = format!("Could not scan the library folder: {error}")
            }
        }
    }

    pub(super) fn library_panel(&mut self, ctx: &egui::Context) {
        egui::SidePanel::left("game_library")
            .default_width(260.0)
            .min_width(210.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.heading("Game Library");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .button("Refresh")
                            .on_hover_text("Rescan the library and reload the open game (F5)")
                            .clicked()
                        {
                            self.refresh_library();
                        }
                    });
                });
                if self.library_input.trim().is_empty() {
                    ui.label("Set a library folder in Settings.");
                } else if !self.library_status.is_empty() {
                    ui.label(&self.library_status);
                }
                ui.separator();
                self.collection_sidebar(ui);
                ui.separator();
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.hide_main_games, "Hide major games");
                    ui.checkbox(&mut self.hide_spinoffs, "Hide spinoffs");
                });
                let mut selected = None;
                let mut launch = None;
                let font = egui::TextStyle::Button.resolve(ui.style());
                let row_height = (ui.text_style_height(&egui::TextStyle::Button)
                    + 2.0 * ui.spacing().button_padding.y)
                    .max(ui.spacing().interact_size.y);
                let padding = ui.spacing().button_padding;
                let (header_rect, header_response) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), ui.spacing().interact_size.y),
                    egui::Sense::click(),
                );
                let header_response = header_response
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(if self.games_descending {
                        "Sort games ascending"
                    } else {
                        "Sort games descending"
                    });
                if header_response.clicked() {
                    self.games_descending = !self.games_descending;
                }
                let header_color = if header_response.hovered() {
                    ui.visuals().text_color()
                } else {
                    ui.visuals().weak_text_color()
                };
                let header_galley = ui.painter().layout_no_wrap(
                    "Game".to_owned(),
                    font.clone(),
                    header_color,
                );
                let text_pos = egui::pos2(
                    header_rect.left() + padding.x,
                    header_rect.center().y - header_galley.size().y / 2.0,
                );
                let arrow_center = egui::pos2(
                    text_pos.x + header_galley.size().x + 8.0,
                    header_rect.center().y,
                );
                ui.painter().galley(text_pos, header_galley, header_color);
                let arrow = if self.games_descending {
                    vec![
                        arrow_center + egui::vec2(-3.5, -2.0),
                        arrow_center + egui::vec2(3.5, -2.0),
                        arrow_center + egui::vec2(0.0, 2.5),
                    ]
                } else {
                    vec![
                        arrow_center + egui::vec2(0.0, -2.5),
                        arrow_center + egui::vec2(3.5, 2.0),
                        arrow_center + egui::vec2(-3.5, 2.0),
                    ]
                };
                ui.painter().add(egui::Shape::convex_polygon(
                    arrow,
                    header_color,
                    egui::Stroke::NONE,
                ));
                let cache_key = (
                    self.hide_main_games,
                    self.hide_spinoffs,
                    self.games_descending,
                    self.title_language,
                );
                if self.sidebar_cache.key != Some(cache_key) {
                    let japanese = self.title_language == crate::music_room::TitleLanguage::Japanese;
                    let mut groups: [Vec<usize>; bgm::GameCategory::ALL.len()] = Default::default();
                    for (index, folder) in self.games.iter().enumerate() {
                        let category = self
                            .game_categories
                            .get(folder)
                            .copied()
                            .unwrap_or(bgm::GameCategory::Major);
                        let is_spinoff = category != bgm::GameCategory::Major;
                        let visible = match (self.hide_main_games, self.hide_spinoffs) {
                            (false, false) => true,
                            (true, false) => is_spinoff,
                            (false, true) => !is_spinoff,
                            (true, true) => false,
                        };
                        if !visible {
                            continue;
                        }
                        if let Some(group_index) =
                            bgm::GameCategory::ALL.iter().position(|&c| c == category)
                        {
                            groups[group_index].push(index);
                        }
                    }
                    self.sidebar_cache.rows.clear();
                    for (category, mut group) in bgm::GameCategory::ALL.into_iter().zip(groups) {
                        if group.is_empty() {
                            continue;
                        }
                        if self.games_descending {
                            group.reverse();
                        }
                        self.sidebar_cache.rows.push(SidebarRow::Header(category));
                        for index in group {
                            let label =
                                bgm::game_label_in_language(&self.games[index], japanese)
                                    .into_owned();
                            self.sidebar_cache
                                .rows
                                .push(SidebarRow::Game { index, label });
                        }
                    }
                    self.sidebar_cache.key = Some(cache_key);
                }
                let row_count = self.sidebar_cache.rows.len();
                let category_font =
                    egui::FontId::new((font.size * 0.92).max(11.0), font.family.clone());
                ui.with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| {
                    ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
                    egui::ScrollArea::vertical()
                        .id_source("library_games")
                        .auto_shrink([false, false])
                        .show_rows(ui, row_height, row_count, |ui, rows| {
                            for row in &self.sidebar_cache.rows[rows] {
                                match row {
                                    SidebarRow::Header(category) => {
                                        let (rect, _) = ui.allocate_exact_size(
                                            egui::vec2(ui.available_width(), row_height),
                                            egui::Sense::hover(),
                                        );
                                        let text_color = ui.visuals().strong_text_color();
                                        let galley = ui.painter().layout_no_wrap(
                                            category.label().to_owned(),
                                            category_font.clone(),
                                            text_color,
                                        );
                                        let pos = egui::pos2(
                                            rect.left() + padding.x,
                                            rect.center().y - galley.size().y / 2.0,
                                        );
                                        ui.painter().galley(pos, galley, text_color);
                                        let line_y = rect.bottom() - 1.5;
                                        ui.painter().line_segment(
                                            [
                                                egui::pos2(rect.left() + padding.x, line_y),
                                                egui::pos2(rect.right() - padding.x, line_y),
                                            ],
                                            ui.visuals().widgets.noninteractive.bg_stroke,
                                        );
                                    }
                                    SidebarRow::Game { index, label } => {
                                        let folder = &self.games[*index];
                                        let label = egui::text::LayoutJob::simple_singleline(
                                            label.clone(),
                                            font.clone(),
                                            egui::Color32::PLACEHOLDER,
                                        );
                                        let label = single_line_galley(
                                            ui,
                                            label,
                                            ui.available_width() - 2.0 * ui.spacing().button_padding.x,
                                        );
                                        let active = self.collection_view.is_none()
                                            && self.loaded_game.as_deref() == Some(folder.as_path());
                                        let response = ui
                                            .selectable_label(active, label)
                                            .on_hover_ui(|ui| {
                                                ui.label(folder.to_string_lossy());
                                            });
                                        if response.clicked() {
                                            selected = Some(folder.clone());
                                        }
                                        response.context_menu(|ui| {
                                            if ui
                                                .add_enabled(
                                                    !crate::pc98::is_image(folder),
                                                    egui::Button::new("Launch Game"),
                                                )
                                                .on_disabled_hover_text(
                                                    "PC-98 disk images require an emulator.",
                                                )
                                                .clicked()
                                            {
                                                launch = Some(folder.clone());
                                                ui.close_menu();
                                            }
                                        });
                                    }
                                }
                            }
                        });
                });
                if let Some(folder) = selected {
                    self.input_path = folder.to_string_lossy().into_owned();
                    self.index_path.clear();
                    self.load_input(None);
                }
                if let Some(folder) = launch {
                    self.status = match bgm::game_executable(&folder) {
                        Ok(Some(executable)) => {
                            match std::process::Command::new(&executable)
                                .current_dir(&folder)
                                .spawn()
                            {
                                Ok(_) => String::new(),
                                Err(error) => {
                                    format!("Could not launch {}: {error}", executable.display())
                                }
                            }
                        }
                        Ok(None) => format!(
                            "Could not identify a game executable in {}.",
                            folder.display()
                        ),
                        Err(error) => format!("Could not launch {}: {error}", folder.display()),
                    };
                }
            });
    }

    pub(super) fn track_list(&mut self, ui: &mut egui::Ui) {
        if self.playlist.is_empty() {
            return;
        }
        if let Some(all) = self.paired_soundtracks.clone() {
            if let Some(mut selection) = self.loaded_input.clone() {
                let current = selection.soundtrack;
                let pair = Soundtrack::PAIRS
                    .into_iter()
                    .find(|pair| current.is_some_and(|soundtrack| pair.contains(&soundtrack)));
                ui.horizontal(|ui| {
                    ui.label("Soundtrack");
                    for soundtrack in pair.into_iter().flatten() {
                        ui.selectable_value(
                            &mut selection.soundtrack,
                            Some(soundtrack),
                            soundtrack.label(),
                        );
                    }
                });
                if selection.soundtrack != current {
                    selection.track = 0;
                    self.set_playlist(OpenedGame::new(selection, self.loaded_game.clone(), all));
                    self.save_settings();
                }
            }
        }
        if let Some(midi) = &self.midi_archive {
            let is_midi = matches!(self.playlist.first(), Some(PlaylistEntry::Archive { track, .. }) if track.is_touhou_midi());
            let mut choice = None;
            ui.horizontal(|ui| {
                ui.label("Soundtrack");
                if ui
                    .add_enabled(
                        self.wav_soundtrack.is_some(),
                        egui::SelectableLabel::new(!is_midi, "WAV"),
                    )
                    .clicked()
                    && is_midi
                {
                    choice = self.wav_soundtrack.clone();
                }
                if ui.selectable_label(is_midi, "MIDI").clicked() && !is_midi {
                    choice = Some(midi.clone());
                }
            });
            if let Some(path) = choice {
                self.input_path = path.to_string_lossy().into_owned();
                self.index_path.clear();
                self.load_input(None);
            }
        }
        let playlist_ptr = Arc::as_ptr(&self.playlist) as *const () as usize;
        let playlist_len = self.playlist.len();
        let music_room_ptr = Arc::as_ptr(&self.music_room) as usize;
        let soundtrack = self
            .loaded_input
            .as_ref()
            .and_then(|selection| selection.soundtrack);
        let header_path = self.loaded_game.as_deref().or_else(|| {
            self.loaded_input
                .as_ref()
                .map(|selection| selection.path.as_path())
        });
        if !self.track_list_cache.matches(
            playlist_ptr,
            playlist_len,
            music_room_ptr,
            self.title_language,
            soundtrack,
            header_path,
        ) {
            let japanese = self.title_language == TitleLanguage::Japanese;
            self.track_list_cache.header_label =
                header_path.map(|path| bgm::game_label_in_language(path, japanese).into_owned());
            self.track_list_cache.rows.clear();
            self.track_list_cache.rows.reserve(playlist_len);
            for (index, entry) in self.playlist.iter().enumerate() {
                let raw_title = self.title(entry);
                let display = soundtrack
                    .and_then(|soundtrack| raw_title.strip_suffix(soundtrack.title_suffix()))
                    .unwrap_or(&raw_title);
                let numbered = format!("{}. {}", index + 1, display);
                let pc98_hover = match entry {
                    PlaylistEntry::Pc98 { score, .. } if score.title.is_some() => {
                        Some(format!("{raw_title}\n{}", score.name))
                    }
                    _ => None,
                };
                self.track_list_cache.rows.push(TrackListRow {
                    text: CachedRowText::new(&numbered, Some(entry), None),
                    pc98_hover,
                });
            }
            self.track_list_cache.key = Some(TrackListCacheKey {
                playlist_ptr,
                playlist_len,
                music_room_ptr,
                title_language: self.title_language,
                soundtrack,
                header_path: header_path.map(Path::to_path_buf),
            });
        }
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), ui.spacing().interact_size.y),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                ui.menu_button("…", |ui| {
                    if self.selected_tracks.len() > 1
                        && ui
                            .add_enabled(
                                !self.export_dialog.busy(),
                                egui::Button::new(format!(
                                    "Export {} selected tracks…",
                                    self.selected_tracks.len()
                                )),
                            )
                            .clicked()
                    {
                        let mut indices: Vec<_> = self.selected_tracks.iter().copied().collect();
                        indices.sort_unstable();
                        let entries: Vec<_> = indices
                            .into_iter()
                            .filter_map(|i| self.playlist.get(i).cloned())
                            .collect();
                        self.export_dialog.open(Arc::from(entries));
                        ui.close_menu();
                    }
                    if ui
                        .add_enabled(
                            !self.export_dialog.busy(),
                            egui::Button::new("Export all tracks…"),
                        )
                        .clicked()
                    {
                        self.export_dialog.open(Arc::clone(&self.playlist));
                        ui.close_menu();
                    }
                })
                .response
                .on_hover_text("Game actions");
                if let Some(label) = self.track_list_cache.header_label.as_deref() {
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(egui::Label::new(egui::RichText::new(label).heading()).truncate(true));
                    });
                }
            },
        );

        let mut clicked_track = None;
        let mut edit = None;
        ui.with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| {
            ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
            let font = egui::TextStyle::Button.resolve(ui.style());
            let padding = ui.spacing().button_padding;
            let row_height = (ui.text_style_height(&egui::TextStyle::Button) + 2.0 * padding.y)
                .max(ui.spacing().interact_size.y);
            let (header, _) = ui.allocate_exact_size(
                egui::vec2(ui.available_width(), row_height),
                egui::Sense::hover(),
            );
            let list = egui::ScrollArea::vertical()
                .id_source("playlist_tracks")
                .auto_shrink([false, false])
                .show_rows(ui, row_height, self.playlist.len(), |ui, rows| {
                    if self.reveal_selection {
                        let first_row = ui.max_rect().left_top();
                        let stride = row_height + ui.spacing().item_spacing.y;
                        let offset = self.current_index as f32 - rows.start as f32;
                        ui.scroll_to_rect(
                            egui::Rect::from_min_size(
                                first_row + egui::vec2(0.0, offset * stride),
                                egui::vec2(0.0, row_height),
                            ),
                            None,
                        );
                    }
                    for index in rows {
                        let entry = &self.playlist[index];
                        let duration = ui.painter().layout_no_wrap(
                            self.track_durations[index].clone(),
                            font.clone(),
                            egui::Color32::PLACEHOLDER,
                        );
                        let title_width = ui.available_width()
                            - 2.0 * padding.x
                            - duration.size().x
                            - ui.spacing().item_spacing.x;
                        let row = &self.track_list_cache.rows[index];
                        let selected = self.selected_tracks.contains(&index)
                            || (self.selected_tracks.is_empty() && index == self.current_index);
                        let title = single_line_galley(
                            ui,
                            row.text.layout_job(ui, &font, selected),
                            title_width,
                        );
                        let mut response = ui.selectable_label(selected, Arc::clone(&title));
                        let color = ui
                            .style()
                            .interact_selectable(&response, selected)
                            .text_color();
                        ui.painter().galley(
                            response.rect.right_center()
                                - egui::vec2(
                                    padding.x + duration.size().x,
                                    duration.size().y / 2.0,
                                ),
                            duration,
                            color,
                        );
                        if let Some(hover) = row.pc98_hover.as_deref() {
                            response = response.on_hover_text(hover);
                        } else if title.elided {
                            response = response.on_hover_text(title.text());
                        }
                        if response.clicked() {
                            let modifiers = ui.input(|input| input.modifiers);
                            if modifiers.shift {
                                let anchor =
                                    self.track_selection_anchor.unwrap_or(self.current_index);
                                self.selected_tracks.clear();
                                for selected_index in anchor.min(index)..=anchor.max(index) {
                                    self.selected_tracks.insert(selected_index);
                                }
                                self.track_selection_anchor = Some(anchor);
                            } else if modifiers.command || modifiers.ctrl {
                                if !self.selected_tracks.remove(&index) {
                                    self.selected_tracks.insert(index);
                                }
                                self.track_selection_anchor = Some(index);
                            } else {
                                self.selected_tracks.clear();
                                self.track_selection_anchor = Some(index);
                                clicked_track = Some(index);
                            }
                        }
                        if let Some(action) = self.track_menu(&response, entry) {
                            edit = Some((entry.clone(), action));
                        }
                    }
                });
            ui.painter().text(
                egui::pos2(list.inner_rect.right() - padding.x, header.center().y),
                egui::Align2::RIGHT_CENTER,
                "Duration",
                font,
                ui.visuals().weak_text_color(),
            );
        });

        self.reveal_selection = false;
        if let Some(index) = clicked_track {
            self.select_track(index);
            self.play_track(Arc::clone(&self.playlist), index);
            self.save_settings();
        }
        if let Some((entry, action)) = edit {
            let game = self.loaded_game.clone();
            let index = self
                .loaded_input
                .as_ref()
                .and_then(|input| input.index_path.clone());
            self.edit_track(&entry, game.as_deref(), index.as_deref(), action);
        }
    }
}
