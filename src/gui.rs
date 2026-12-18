use crate::arrangements::Catalog;
use crate::bgm;
use crate::character_themes;
use crate::collections::{self, Collections, CustomPlaylist, SavedTrack};
#[cfg(windows)]
use crate::discord_presence::{Activity, DiscordPresence};
use crate::export_dialog::ExportDialog;
use crate::music_context::{self, ImperishableRoute};
use crate::music_room::{MusicRoom, TitleLanguage};
use crate::playback::{
    Command, FadeOut, LoopCount, PlaybackMode, PlaybackSettings, PlaybackSnapshot, Transport,
};
use crate::player::{archive_playlist, directory_playlist, PlaylistEntry, Soundtrack};
use crate::pmd::{self, Renderer};
use crate::search::{library_queue, BrowseFilter, TrackIndex};
use crate::themes;
use std::collections::HashSet;
use std::error::Error;
use std::hash::{BuildHasher, RandomState};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc};
use std::time::Duration;

#[cfg(windows)]
mod software;

type DurationUpdate = (usize, Option<f64>);
type LibraryShuffleResult = Result<(Vec<PlaylistEntry>, usize), String>;

struct PendingDurations {
    receiver: mpsc::Receiver<DurationUpdate>,
    _keep_alive: Arc<()>,
}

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
    spinoffs: HashSet<PathBuf>,
    hide_main_games: bool,
    hide_spinoffs: bool,
    search_query: String,
    browse_filter: BrowseFilter,
    this_game_only: bool,
    search_index: SearchIndex,
    open_game_search_index: Option<TrackIndex>,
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
    status: String,
}

struct OutputDeviceChange {
    device: Option<String>,
    result: mpsc::Receiver<Result<(), String>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CollectionView {
    Favourites,
    Playlist(usize),
}

enum TrackAction {
    Favourite,
    AddTo(usize),
    Commentary,
    FanArrangements,
    RelatedVersions,
    Export,
}

#[derive(Default)]
enum SearchIndex {
    #[default]
    Idle,
    Loading {
        receiver: mpsc::Receiver<TrackIndex>,
        _keep_alive: Arc<()>,
    },
    Ready(TrackIndex),
    Failed(String),
}

#[derive(Default)]
struct SearchResults {
    query: String,
    filter: BrowseFilter,
    this_game_only: bool,
    rows: Vec<(usize, usize)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct GameSelection {
    path: PathBuf,
    index_path: Option<PathBuf>,
    track: usize,
    soundtrack: Option<Soundtrack>,
}

struct OpenedGame {
    selection: GameSelection,
    folder: Option<PathBuf>,
    playlist: Arc<[PlaylistEntry]>,
    durations: Vec<String>,
    midi_archive: Option<PathBuf>,
    wav_soundtrack: Option<PathBuf>,
    paired_soundtracks: Option<Arc<[PlaylistEntry]>>,
}

struct PendingGame {
    receiver: mpsc::Receiver<Result<OpenedGame, String>>,
    restore: Option<GameSelection>,
}

impl OpenedGame {
    fn new(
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
    fn open(input: &str, index: &str, track: usize) -> Result<Self, Box<dyn Error>> {
        Self::open_soundtrack(input, index, track, None, false)
    }

    fn open_soundtrack(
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
    fn set_playlist(&mut self, game: OpenedGame) {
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

    fn update_track_durations(&mut self) {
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

    fn load_input(&mut self, restore: Option<GameSelection>) {
        self.pending_game = None;
        self.status.clear();
        let track = restore.as_ref().map_or(0, |selection| selection.track);
        let soundtrack = restore.as_ref().and_then(|selection| selection.soundtrack);
        let restoring = restore.is_some();
        let input = self.input_path.clone();
        let index = self.index_path.clone();
        let ctx = self.ctx.clone();
        let (sender, receiver) = mpsc::channel();
        match std::thread::Builder::new()
            .name("open-game".to_owned())
            .spawn(move || {
                let result =
                    OpenedGame::open_soundtrack(&input, &index, track, soundtrack, restoring)
                        .map_err(|error| error.to_string());
                let _ = sender.send(result);
                ctx.request_repaint();
            }) {
            Ok(_) => self.pending_game = Some(PendingGame { receiver, restore }),
            Err(error) => {
                self.finish_game_load(
                    Err(format!("Could not start loading the game: {error}")),
                    restore,
                );
            }
        }
        self.ctx.request_repaint();
    }

    fn update_game_load(&mut self) {
        let Some(pending) = &self.pending_game else {
            return;
        };
        let result = match pending.receiver.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err("The game loader stopped.".to_owned()),
        };
        let pending = self.pending_game.take().unwrap();
        self.finish_game_load(result, pending.restore);
    }

    fn finish_game_load(
        &mut self,
        result: Result<OpenedGame, String>,
        restore: Option<GameSelection>,
    ) {
        if let Some(selection) = restore {
            self.finish_restore(result, selection);
            return;
        }
        match result {
            Ok(game) => {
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
        }
    }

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
                    PlaylistEntry::Pc98 { .. } => crate::pc98::image_label(entry.path()),
                    PlaylistEntry::Archive { .. } => crate::new_classic::game_folder(entry.path())
                        .map(|folder| bgm::game_label(folder).into_owned())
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
                        .map(|game| bgm::game_label(game).into_owned()),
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
        if let Err(error) = self.send_playback(Command::Mode(mode)) {
            self.status = error;
            return;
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

    fn playback_options(&mut self, ui: &mut egui::Ui) {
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
            match self.send_playback(Command::Settings(settings)) {
                Ok(()) => {
                    self.playback_settings = settings;
                    self.save_settings();
                    #[cfg(windows)]
                    self.sync_discord_presence();
                }
                Err(error) => self.status = error,
            }
        }
    }

    fn select_track(&mut self, index: usize) {
        self.current_index = index;
        if let Some(selection) = &mut self.loaded_input {
            selection.track = index;
        }
        self.reveal_selection = true;
    }

    fn save_settings(&mut self) {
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

    fn restore_selection(&mut self, selection: GameSelection) -> bool {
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

    fn set_input_selection(&mut self, selection: &GameSelection) {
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

    fn refresh_library(&mut self) {
        self.pending_game = None;
        self.reload_music_room();
        if !self.library_input.trim().is_empty() {
            self.scan_library(true);
        }
        if let Some(selection) = self.loaded_input.clone() {
            let previous = self.playlist.get(self.current_index).cloned();
            let moved = !self.restore_selection(selection.clone())
                && self.moved_selection(&selection).is_some_and(|moved| {
                    if self.restore_selection(moved) {
                        true
                    } else {
                        self.restore_selection(selection);
                        false
                    }
                });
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

    fn scan_library(&mut self, remember: bool) {
        self.games.clear();
        self.spinoffs.clear();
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
                self.spinoffs = scan.spinoffs;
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
                        .and_then(|file| std::fs::write(file, folder.to_string_lossy().as_bytes()))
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

    fn refresh_output_devices(&mut self, ctx: &egui::Context) {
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

    fn update_output_devices(&mut self) {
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

    fn select_output_device(&mut self, device: Option<String>) {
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

    fn output_device_dropdown(&mut self, ui: &mut egui::Ui) {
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

    fn reload_music_room(&mut self) {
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
        #[cfg(windows)]
        self.sync_discord_presence();
    }

    fn music_room_settings(&mut self, ui: &mut egui::Ui) {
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

    fn title<'a>(&'a self, entry: &'a PlaylistEntry) -> std::borrow::Cow<'a, str> {
        self.music_room.display_title(entry, self.title_language)
    }

    fn settings_window(&mut self, ctx: &egui::Context) {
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

    fn library_panel(&mut self, ctx: &egui::Context) {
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
                let visible = |folder: &&PathBuf| match (self.hide_main_games, self.hide_spinoffs) {
                    (false, false) => true,
                    (true, false) => self.spinoffs.contains(*folder),
                    (false, true) => !self.spinoffs.contains(*folder),
                    (true, true) => false,
                };
                let row_height = ui.spacing().interact_size.y.max(
                    ui.text_style_height(&egui::TextStyle::Button)
                        + 2.0 * ui.spacing().button_padding.y,
                );
                let game_count = self.games.iter().filter(visible).count();
                let font = egui::TextStyle::Button.resolve(ui.style());
                egui::ScrollArea::vertical()
                    .id_source("library_games")
                    .show_rows(ui, row_height, game_count, |ui, rows| {
                        for folder in self
                            .games
                            .iter()
                            .filter(visible)
                            .skip(rows.start)
                            .take(rows.len())
                        {
                            let label = egui::text::LayoutJob::simple_singleline(
                                bgm::game_label(folder).into_owned(),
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
                            let response = ui.selectable_label(active, label).on_hover_ui(|ui| {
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

    fn collection_sidebar(&mut self, ui: &mut egui::Ui) {
        let toggle_create = ui
            .horizontal(|ui| {
                ui.heading("Playlists");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.button("+").on_hover_text("Create a playlist").clicked()
                })
                .inner
            })
            .inner;
        if toggle_create {
            self.collection_name = self.collection_name.is_none().then(String::new);
        }
        if let Some(draft) = &mut self.collection_name {
            let field = ui.add(
                egui::TextEdit::singleline(draft)
                    .hint_text("New playlist name")
                    .desired_width(f32::INFINITY),
            );
            if toggle_create {
                field.request_focus();
            }
            let name = draft.trim();
            let (create, cancel) = ui
                .horizontal(|ui| {
                    (
                        ui.add_enabled(!name.is_empty(), egui::Button::new("Create"))
                            .clicked(),
                        ui.button("Cancel").clicked(),
                    )
                })
                .inner;
            if cancel || ui.input(|input| input.key_pressed(egui::Key::Escape)) {
                self.collection_name = None;
            } else if !name.is_empty()
                && (create
                    || (field.lost_focus()
                        && ui.input(|input| input.key_pressed(egui::Key::Enter))))
            {
                if self
                    .collections
                    .playlists
                    .iter()
                    .any(|playlist| playlist.name.eq_ignore_ascii_case(name))
                {
                    self.status = "A playlist with that name already exists.".to_owned();
                    field.request_focus();
                } else {
                    let mut updated = self.collections.clone();
                    let index = updated.playlists.len();
                    updated.playlists.push(CustomPlaylist {
                        name: name.replace('\0', ""),
                        tracks: Vec::new(),
                    });
                    if self.save_collections(updated) {
                        self.collection_name = None;
                        self.open_collection(CollectionView::Playlist(index));
                    }
                }
            }
        }
        if ui
            .selectable_label(
                self.collection_view == Some(CollectionView::Favourites),
                "Favourites",
            )
            .clicked()
        {
            self.open_collection(CollectionView::Favourites);
        }
        let mut selected = None;
        egui::ScrollArea::vertical()
            .id_source("custom_playlists")
            .max_height(130.0)
            .show(ui, |ui| {
                for (index, playlist) in self.collections.playlists.iter().enumerate() {
                    let view = CollectionView::Playlist(index);
                    if ui
                        .selectable_label(self.collection_view == Some(view), &playlist.name)
                        .clicked()
                    {
                        selected = Some(view);
                    }
                }
            });
        if let Some(view) = selected {
            self.open_collection(view);
        }
        if let Some(error) = &self.collection_error {
            ui.label(error);
        }
    }

    fn open_collection(&mut self, view: CollectionView) {
        self.search_query.clear();
        self.browse_filter = BrowseFilter::All;
        self.collection_view = Some(view);
        self.resolve_collection();
    }

    fn close_collection(&mut self) {
        if self.collection_view.take().is_some() {
            self.collection_entries = Vec::new();
            self.collection_queue = Arc::from([]);
        }
    }

    fn collection_tracks(collections: &Collections, view: CollectionView) -> &[SavedTrack] {
        match view {
            CollectionView::Favourites => &collections.favourites,
            CollectionView::Playlist(index) => &collections.playlists[index].tracks,
        }
    }

    fn resolve_collection(&mut self) {
        if let Some(view) = self.collection_view {
            let tracks = Self::collection_tracks(&self.collections, view);
            let mut queue = Vec::new();
            self.collection_entries = collections::resolve_tracks(tracks, &self.games)
                .into_iter()
                .map(|entry| {
                    entry.map(|entry| {
                        let index = queue.len();
                        queue.push(entry);
                        index
                    })
                })
                .collect();
            self.collection_queue = queue.into();
        }
    }

    fn save_collections(&mut self, updated: Collections) -> bool {
        if self.collection_error.is_some() {
            self.status =
                "Could not edit playlists because the saved collections could not be read."
                    .to_owned();
            return false;
        }
        match collections::settings_path().and_then(|path| updated.save(&path)) {
            Ok(()) => {
                self.collections = updated;
                self.status.clear();
                true
            }
            Err(error) => {
                self.status = format!("Could not save playlists: {error}");
                false
            }
        }
    }

    fn track_menu(&self, response: &egui::Response, entry: &PlaylistEntry) -> Option<TrackAction> {
        let mut action = None;
        response.context_menu(|ui| {
            action = self.track_details_menu(ui, entry);
            let favourite = self
                .collections
                .favourites
                .iter()
                .any(|saved| saved.matches(entry, &self.games));
            let label = if favourite {
                "Remove from Favourites"
            } else {
                "Add to Favourites"
            };
            if ui.button(label).clicked() {
                action = Some(TrackAction::Favourite);
                ui.close_menu();
            }
            if !self.collections.playlists.is_empty() {
                ui.menu_button("Add to playlist", |ui| {
                    for (index, playlist) in self.collections.playlists.iter().enumerate() {
                        let exists = playlist
                            .tracks
                            .iter()
                            .any(|saved| saved.matches(entry, &self.games));
                        if ui
                            .add_enabled(!exists, egui::Button::new(&playlist.name))
                            .clicked()
                        {
                            action = Some(TrackAction::AddTo(index));
                            ui.close_menu();
                        }
                    }
                });
            }
        });
        action
    }

    fn track_details_menu(&self, ui: &mut egui::Ui, entry: &PlaylistEntry) -> Option<TrackAction> {
        if ui.button("Copy name").clicked() {
            ui.output_mut(|output| output.copied_text = self.title(entry).into_owned());
            ui.close_menu();
            return None;
        }
        if let Some(filename) = entry.filename() {
            if ui.button("Copy file name").clicked() {
                ui.output_mut(|output| output.copied_text = filename.to_owned());
                ui.close_menu();
                return None;
            }
        }
        ui.separator();
        if entry
            .original_key()
            .is_some_and(|(game, track)| themes::version_for((&game, &track)).is_some())
            && ui.button("Related Versions").clicked()
        {
            ui.close_menu();
            return Some(TrackAction::RelatedVersions);
        }
        if self.arrangements.for_track(entry).len() > 0 && ui.button("Fan Arrangements").clicked() {
            ui.close_menu();
            return Some(TrackAction::FanArrangements);
        }
        if (entry.commentary().is_some() || self.music_room.english_commentary(entry).is_some())
            && ui.button("View music commentary").clicked()
        {
            ui.close_menu();
            return Some(TrackAction::Commentary);
        }
        if ui
            .add_enabled(
                !self.export_dialog.busy(),
                egui::Button::new("Export track…"),
            )
            .clicked()
        {
            ui.close_menu();
            return Some(TrackAction::Export);
        }
        None
    }

    fn edit_track(
        &mut self,
        entry: &PlaylistEntry,
        game: Option<&Path>,
        index: Option<&Path>,
        action: TrackAction,
    ) {
        let mut updated;
        match action {
            TrackAction::Favourite => {
                updated = self.collections.clone();
                if let Some(position) = updated
                    .favourites
                    .iter()
                    .position(|saved| saved.matches(entry, &self.games))
                {
                    updated.favourites.remove(position);
                } else {
                    updated.favourites.push(SavedTrack::new(entry, game, index));
                }
            }
            TrackAction::AddTo(playlist) => {
                updated = self.collections.clone();
                updated.playlists[playlist]
                    .tracks
                    .push(SavedTrack::new(entry, game, index));
            }
            TrackAction::Commentary => {
                self.open_commentary(entry);
                return;
            }
            TrackAction::FanArrangements => {
                self.arrangement_track = Some(entry.clone());
                return;
            }
            TrackAction::RelatedVersions => {
                self.related_track = Some(entry.clone());
                return;
            }
            TrackAction::Export => {
                self.export_dialog.open(Arc::from([entry.clone()]));
                return;
            }
        }
        if self.save_collections(updated) {
            self.resolve_collection();
        }
    }

    fn open_commentary(&mut self, entry: &PlaylistEntry) {
        self.music_commentary = Some(entry.clone());
    }

    fn commentary_window(&mut self, ctx: &egui::Context) {
        let Some(entry) = &self.music_commentary else {
            return;
        };
        let mut open = true;
        egui::Window::new("Music commentary")
            .open(&mut open)
            .default_width(480.0)
            .show(ctx, |ui| {
                ui.heading(self.title(entry).as_ref());
                egui::ScrollArea::vertical()
                    .max_height(360.0)
                    .show(ui, |ui| {
                        let japanese = entry.commentary().map(AsRef::as_ref);
                        let english = self.music_room.english_commentary(entry);
                        let sections = if self.title_language == TitleLanguage::English {
                            [("English", english), ("Japanese", japanese)]
                        } else {
                            [("Japanese", japanese), ("English", english)]
                        };
                        for (language, text) in sections {
                            if let Some(text) = text {
                                ui.label(egui::RichText::new(language).strong());
                                ui.add(egui::Label::new(text).wrap(true).selectable(true));
                                ui.add_space(8.0);
                            }
                        }
                        if english.is_none() {
                            ui.weak("English commentary unavailable.");
                        }
                    });
            });
        if !open {
            self.music_commentary = None;
        }
    }

    fn collection_panel(&mut self, ui: &mut egui::Ui, view: CollectionView) {
        let tracks = Self::collection_tracks(&self.collections, view);
        let mut remove_playlist = false;
        let mut back_to_game = false;
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), ui.spacing().interact_size.y),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                ui.menu_button("…", |ui| {
                    if ui
                        .add_enabled(
                            !self.collection_queue.is_empty() && !self.export_dialog.busy(),
                            egui::Button::new("Export available tracks…"),
                        )
                        .clicked()
                    {
                        self.export_dialog.open(Arc::clone(&self.collection_queue));
                        ui.close_menu();
                    }
                    if matches!(view, CollectionView::Playlist(_))
                        && ui.button("Delete playlist").clicked()
                    {
                        remove_playlist = true;
                        ui.close_menu();
                    }
                })
                .response
                .on_hover_text("Playlist actions");
                if self.loaded_input.is_some() && ui.button("Back to game").clicked() {
                    back_to_game = true;
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    let name = match view {
                        CollectionView::Favourites => "Favourites",
                        CollectionView::Playlist(index) => &self.collections.playlists[index].name,
                    };
                    ui.add(egui::Label::new(egui::RichText::new(name).heading()).truncate(true));
                });
            },
        );
        if back_to_game {
            self.close_collection();
            return;
        }
        if tracks.is_empty() {
            ui.label("Right-click a track in a game or search result to add it here.");
        }
        let mut clicked = None;
        let mut remove_track = None;
        let mut reorder = None;
        let mut details = None;
        let font = egui::TextStyle::Button.resolve(ui.style());
        let actions_width = ui
            .painter()
            .layout_no_wrap("…".to_owned(), font.clone(), egui::Color32::PLACEHOLDER)
            .size()
            .x
            + 4.0 * ui.spacing().button_padding.x
            + ui.spacing().item_spacing.x;
        let row_height = ui.spacing().interact_size.y.max(
            ui.text_style_height(&egui::TextStyle::Button) + 2.0 * ui.spacing().button_padding.y,
        );
        egui::ScrollArea::vertical()
            .id_source("collection_tracks")
            .show_rows(ui, row_height, tracks.len(), |ui, rows| {
                for row in rows {
                    let saved = &tracks[row];
                    let queue_index = self.collection_entries[row];
                    let entry = queue_index.map(|index| &self.collection_queue[index]);
                    ui.horizontal(|ui| {
                        let game = match entry {
                            Some(PlaylistEntry::Pc98 { path, .. }) => path.as_path(),
                            _ => saved.location(),
                        };
                        let game_name = bgm::game_label(game);
                        let title = entry.map_or_else(
                            || saved.title.clone(),
                            |entry| {
                                let title = self.title(entry);
                                if entry.filename() == Some(title.as_ref())
                                    && !matches!(
                                        entry,
                                        PlaylistEntry::Archive {
                                            alternate: Some(_),
                                            ..
                                        }
                                    )
                                {
                                    saved.title.clone()
                                } else {
                                    title.into_owned()
                                }
                            },
                        );
                        let mut label = track_title_layout(ui, entry, title, &font);
                        let availability = if entry.is_some() {
                            ""
                        } else {
                            " (unavailable)"
                        };
                        label.append(
                            &format!(" · {game_name}{availability}"),
                            0.0,
                            egui::TextFormat::simple(font.clone(), egui::Color32::PLACEHOLDER),
                        );
                        let label =
                            single_line_galley(ui, label, ui.available_width() - actions_width);
                        let mut response = ui
                            .add_enabled(entry.is_some(), egui::Button::new(Arc::clone(&label)))
                            .on_disabled_hover_text(
                                "Restore the installation and refresh the library.",
                            );
                        if label.elided {
                            response = response.on_hover_text(label.text());
                        }
                        if response.clicked() {
                            clicked = queue_index;
                        }
                        if let Some(entry) = entry {
                            response.context_menu(|ui| {
                                if let Some(action) = self.track_details_menu(ui, entry) {
                                    details = Some((row, action));
                                }
                            });
                        }
                        ui.menu_button("…", |ui| {
                            if let Some(action) =
                                entry.and_then(|entry| self.track_details_menu(ui, entry))
                            {
                                details = Some((row, action));
                            }
                            if matches!(view, CollectionView::Playlist(_)) {
                                for (label, target) in [
                                    ("Move up", row.checked_sub(1)),
                                    ("Move down", (row + 1 < tracks.len()).then_some(row + 1)),
                                ] {
                                    if let Some(target) = target {
                                        if ui.button(label).clicked() {
                                            reorder = Some((row, target));
                                            ui.close_menu();
                                        }
                                    }
                                }
                            }
                            if ui.button("Remove track").clicked() {
                                remove_track = Some(row);
                                ui.close_menu();
                            }
                        });
                    });
                }
            });
        if let Some((row, action)) = details {
            if let Some(index) = self.collection_entries[row] {
                let entry = self.collection_queue[index].clone();
                self.edit_track(&entry, None, None, action);
            }
        }
        if let Some(index) = clicked {
            self.play_track(Arc::clone(&self.collection_queue), index);
        }
        if remove_playlist || remove_track.is_some() || reorder.is_some() {
            let mut updated = self.collections.clone();
            if let (true, CollectionView::Playlist(index)) = (remove_playlist, view) {
                updated.playlists.remove(index);
                if self.save_collections(updated) {
                    self.open_collection(CollectionView::Favourites);
                }
            } else {
                let tracks = match view {
                    CollectionView::Favourites => &mut updated.favourites,
                    CollectionView::Playlist(index) => &mut updated.playlists[index].tracks,
                };
                if let Some(row) = remove_track {
                    tracks.remove(row);
                }
                if let Some((row, target)) = reorder {
                    tracks.swap(row, target);
                }
                if self.save_collections(updated) {
                    self.resolve_collection();
                }
            }
        }
    }

    fn track_list(&mut self, ui: &mut egui::Ui) {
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
                if let Some(path) = self.loaded_game.as_deref().or_else(|| {
                    self.loaded_input
                        .as_ref()
                        .map(|selection| selection.path.as_path())
                }) {
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(
                            egui::Label::new(egui::RichText::new(bgm::game_label(path)).heading())
                                .truncate(true),
                        );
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
                        let title = self.title(entry);
                        let title = self
                            .loaded_input
                            .as_ref()
                            .and_then(|selection| selection.soundtrack)
                            .and_then(|soundtrack| title.strip_suffix(soundtrack.title_suffix()))
                            .unwrap_or(&title);
                        let title = track_title_layout(
                            ui,
                            Some(entry),
                            format!("{}. {}", index + 1, title),
                            &font,
                        );
                        let title = single_line_galley(ui, title, title_width);
                        let selected = self.selected_tracks.contains(&index)
                            || (self.selected_tracks.is_empty() && index == self.current_index);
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
                        match entry {
                            PlaylistEntry::Pc98 { score, .. } if score.title.is_some() => {
                                response = response.on_hover_text(format!(
                                    "{}\n{}",
                                    self.title(entry),
                                    score.name
                                ));
                            }
                            _ if title.elided => response = response.on_hover_text(title.text()),
                            _ => {}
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

    fn start_search_index(&mut self, ctx: &egui::Context) {
        let folders = self.games.clone();
        let music_room = Arc::clone(&self.music_room);
        let ctx = ctx.clone();
        let (sender, receiver) = mpsc::channel();
        let keep_alive = Arc::new(());
        let pending = Arc::downgrade(&keep_alive);
        let launched = std::thread::Builder::new()
            .name("library-search".to_owned())
            .spawn(move || {
                if let Some(index) =
                    TrackIndex::build(folders, &music_room, || pending.strong_count() != 0)
                {
                    if sender.send(index).is_ok() {
                        ctx.request_repaint();
                    }
                }
            });
        self.search_index = match launched {
            Ok(_) => SearchIndex::Loading {
                receiver,
                _keep_alive: keep_alive,
            },
            Err(error) => SearchIndex::Failed(error.to_string()),
        };
    }

    fn poll_search_index(&mut self) {
        if let SearchIndex::Loading { receiver, .. } = &self.search_index {
            match receiver.try_recv() {
                Ok(index) => self.search_index = SearchIndex::Ready(index),
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.search_index =
                        SearchIndex::Failed("The indexing worker stopped.".to_owned());
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
    }

    fn searches_open_game(&self) -> bool {
        self.this_game_only || self.games.is_empty()
    }

    fn search_panel(&mut self, ui: &mut egui::Ui) {
        let search_hint = if self.searches_open_game() {
            "Search this game"
        } else {
            "Search by title, character, or filename"
        };
        ui.horizontal(|ui| {
            ui.add_enabled(
                !matches!(self.browse_filter, BrowseFilter::Route(_)),
                egui::TextEdit::singleline(&mut self.search_query)
                    .hint_text(search_hint)
                    .desired_width((ui.available_width() - 56.0).max(100.0)),
            );
            if ui
                .add_enabled(
                    !self.search_query.is_empty() || self.browse_filter != BrowseFilter::All,
                    egui::Button::new("Clear"),
                )
                .clicked()
            {
                self.search_query.clear();
                self.browse_filter = BrowseFilter::All;
            }
        });
        self.advanced_search_controls(ui);
        if self.search_query.trim().is_empty() && self.browse_filter == BrowseFilter::All {
            self.search_results = SearchResults::default();
            if let Some(view) = self.collection_view {
                self.collection_panel(ui, view);
            } else {
                self.track_list(ui);
            }
            return;
        }
        let this_game_only = self.searches_open_game();
        let index = if this_game_only {
            if self.playlist.is_empty() {
                ui.label("Open a game to search its tracks.");
                return;
            }
            if self.open_game_search_index.is_none() {
                let folder = self
                    .loaded_game
                    .clone()
                    .unwrap_or_else(|| self.playlist[0].path().to_owned());
                self.open_game_search_index = Some(TrackIndex::for_game(
                    folder,
                    Arc::clone(&self.playlist),
                    &self.music_room,
                ));
                // The character picker can use this index on the next frame.
                ui.ctx().request_repaint();
            }
            self.open_game_search_index.as_ref().unwrap()
        } else {
            if matches!(self.search_index, SearchIndex::Idle) {
                self.start_search_index(ui.ctx());
            }
            self.poll_search_index();
            match &self.search_index {
                SearchIndex::Ready(index) => index,
                SearchIndex::Failed(error) => {
                    ui.label(format!("Could not index library: {error}"));
                    return;
                }
                _ => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Indexing library…");
                    });
                    return;
                }
            }
        };
        let query = self.search_query.trim();
        let filter = self.browse_filter;
        let changed = self.search_results.query != query
            || self.search_results.filter != filter
            || self.search_results.this_game_only != this_game_only;
        if changed {
            self.search_results.query = query.to_owned();
            self.search_results.filter = filter;
            self.search_results.this_game_only = this_game_only;
            self.search_results.rows = if filter == BrowseFilter::All {
                index.matches(query)
            } else {
                index.browse(query, filter)
            };
        }
        let results = &self.search_results.rows;
        let mut browse_play = None;
        if let BrowseFilter::Route(route) = filter {
            let complete = results.len() == route.numbers().len();
            if ui
                .add_enabled(complete, egui::Button::new("Play route"))
                .clicked()
            {
                browse_play = Some((0, PlaybackMode::Sequential));
            }
            if !complete {
                ui.label("Open a full copy of Imperishable Night to play this route.");
            }
        } else if filter != BrowseFilter::All
            && !results.is_empty()
            && ui.button("Shuffle results").clicked()
        {
            let start = RandomState::new().hash_one(results.len()) as usize % results.len();
            browse_play = Some((start, PlaybackMode::Shuffle));
        }
        if results.is_empty() {
            ui.label("No matching tracks.");
        } else {
            ui.label(format!(
                "{} matching {}",
                results.len(),
                if results.len() == 1 {
                    "track"
                } else {
                    "tracks"
                }
            ));
        }
        if index.unavailable_games > 0 {
            ui.label(format!(
                "Could not load tracks from {} of {} games.",
                index.unavailable_games,
                self.games.len()
            ));
        }
        let mut clicked = None;
        let mut edit = None;
        let mut scroll = egui::ScrollArea::vertical().id_source("search_results");
        if changed {
            scroll = scroll.vertical_scroll_offset(0.0);
        }
        ui.with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| {
            let font = egui::TextStyle::Button.resolve(ui.style());
            let row_height = (2.0 * ui.text_style_height(&egui::TextStyle::Button)
                + 2.0 * ui.spacing().button_padding.y)
                .max(ui.spacing().interact_size.y);
            scroll.show_rows(ui, row_height, results.len(), |ui, rows| {
                for row in rows {
                    let (game_index, track) = results[row];
                    let game = index.game(game_index);
                    let entry = &game.entries[track];
                    let game_info = match game.role(track).filter(|_| filter != BrowseFilter::All) {
                        Some(role) => format!("\n{} · {}", game.name, role.label()),
                        None => match entry.filename() {
                            Some(filename) if filename != entry.name() => {
                                format!("\n{} · {filename}", game.name)
                            }
                            _ => format!("\n{}", game.name),
                        },
                    };
                    let selected = if filter == BrowseFilter::All {
                        (this_game_only || self.loaded_game.as_ref() == Some(&game.folder))
                            && track == self.current_index
                            && self.playlist.get(track).is_some_and(|current| {
                                current.path() == entry.path()
                                    && current.filename() == entry.filename()
                            })
                    } else {
                        self.playback.playing.as_ref().is_some_and(|playing| {
                            let playing = &playing.entries[playing.index];
                            playing.path() == entry.path() && playing.filename() == entry.filename()
                        })
                    };
                    let mut label =
                        track_title_layout(ui, Some(entry), self.title(entry).into_owned(), &font);
                    label.append(
                        &game_info,
                        0.0,
                        egui::TextFormat::simple(font.clone(), egui::Color32::PLACEHOLDER),
                    );
                    label.wrap.max_width =
                        (ui.available_width() - 2.0 * ui.spacing().button_padding.x).max(0.0);
                    label.wrap.max_rows = 2;
                    label.wrap.break_anywhere = true;
                    let label = ui.painter().layout_job(label);
                    let mut response = ui.selectable_label(selected, Arc::clone(&label));
                    if label.elided {
                        response = response.on_hover_text(label.text());
                    }
                    if response.clicked() {
                        if filter == BrowseFilter::All {
                            clicked = Some((game.folder.clone(), Arc::clone(&game.entries), track));
                        } else {
                            browse_play = Some((row, PlaybackMode::Sequential));
                        }
                    }
                    if let Some(action) = self.track_menu(&response, entry) {
                        edit = Some((entry.clone(), game.folder.clone(), action));
                    }
                }
            });
        });
        if let Some((start, mode)) = browse_play {
            let entries = results
                .iter()
                .map(|&(game, track)| index.game(game).entries[track].clone())
                .collect::<Vec<_>>();
            self.play_search_queue(entries.into(), start, mode);
        }
        if let Some((folder, entries, track)) = clicked {
            if this_game_only {
                self.close_collection();
                self.select_track(track);
                if self.playback_mode == PlaybackMode::ShuffleLibrary {
                    self.play_search_queue(entries, track, PlaybackMode::Shuffle);
                } else {
                    self.play_track(entries, track);
                }
                self.save_settings();
            } else {
                self.play_indexed_track(folder, entries, track);
            }
            ui.ctx().request_repaint();
        }
        if let Some((entry, game, action)) = edit {
            if this_game_only {
                let game = self.loaded_game.clone();
                let index = self
                    .loaded_input
                    .as_ref()
                    .and_then(|selection| selection.index_path.clone());
                self.edit_track(&entry, game.as_deref(), index.as_deref(), action);
            } else {
                self.edit_track(&entry, Some(&game), None, action);
            }
        }
    }

    fn play_search_queue(
        &mut self,
        entries: Arc<[PlaylistEntry]>,
        track: usize,
        mode: PlaybackMode,
    ) {
        self.seek_preview = None;
        self.library_shuffle_pending = None;
        self.status.clear();
        self.handle_playback(Command::StartInMode(entries, track, mode));
    }

    fn advanced_search_controls(&mut self, ui: &mut egui::Ui) {
        let heading = if self.this_game_only || self.browse_filter != BrowseFilter::All {
            "Advanced search (active)"
        } else {
            "Advanced search"
        };
        egui::CollapsingHeader::new(heading)
            .id_source("advanced_search")
            .show(ui, |ui| {
                ui.checkbox(&mut self.this_game_only, "This game only");
                self.browse_controls(ui);
            });
    }

    fn browse_controls(&mut self, ui: &mut egui::Ui) {
        use BrowseFilter::{All, Boss, Character, ExtraBoss, Route, Stage};

        let index = if self.searches_open_game() {
            self.open_game_search_index.as_ref()
        } else if let SearchIndex::Ready(index) = &self.search_index {
            Some(index)
        } else {
            None
        };
        ui.horizontal_wrapped(|ui| {
            ui.label("Filter");
            egui::ComboBox::from_id_source("theme_filter")
                .selected_text(self.browse_filter.label())
                .show_ui(ui, |ui| {
                    for option in [
                        All,
                        Stage(None),
                        Boss(None),
                        ExtraBoss,
                        Character(None),
                        Route(ImperishableRoute::default()),
                    ] {
                        if ui
                            .selectable_label(
                                self.browse_filter.label() == option.label(),
                                option.label(),
                            )
                            .clicked()
                        {
                            self.browse_filter = option;
                        }
                    }
                });
            match &mut self.browse_filter {
                Stage(stage) | Boss(stage) => {
                    egui::ComboBox::from_id_source("theme_stage")
                        .selected_text(stage.map_or("Any stage", music_context::stage_label))
                        .show_ui(ui, |ui| {
                            ui.selectable_value(stage, None, "Any stage");
                            for number in 1..=music_context::PHANTASM {
                                ui.selectable_value(
                                    stage,
                                    Some(number),
                                    music_context::stage_label(number),
                                );
                            }
                        });
                }
                Character(character) => {
                    if let Some(index) = index {
                        egui::ComboBox::from_id_source("theme_character")
                            .selected_text(character.unwrap_or("Any character"))
                            .show_ui(ui, |ui| {
                                ui.selectable_value(character, None, "Any character");
                                for name in index.characters() {
                                    ui.selectable_value(character, Some(name), name);
                                }
                            });
                    }
                }
                Route(route) => {
                    egui::ComboBox::from_id_source("th08_stage_four")
                        .selected_text(if route.powerful {
                            "Stage 4 · Powerful"
                        } else {
                            "Stage 4 · Uncanny"
                        })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut route.powerful, false, "Uncanny · Reimu");
                            ui.selectable_value(&mut route.powerful, true, "Powerful · Marisa");
                        });
                    egui::ComboBox::from_id_source("th08_final")
                        .selected_text(if route.final_b { "Final B" } else { "Final A" })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut route.final_b, false, "Final A · Eirin");
                            ui.selectable_value(&mut route.final_b, true, "Final B · Kaguya");
                        });
                }
                _ => {}
            }
        });
    }

    fn play_indexed_track(&mut self, folder: PathBuf, entries: Arc<[PlaylistEntry]>, track: usize) {
        self.close_collection();
        self.index_path.clear();
        let path = match entries.get(track) {
            Some(PlaylistEntry::Archive { path, track, .. }) if track.is_touhou_midi() => {
                path.to_path_buf()
            }
            _ => folder.clone(),
        };
        let soundtrack = entries.get(track).and_then(PlaylistEntry::soundtrack);
        let track = if soundtrack.is_some() {
            entries[..track]
                .iter()
                .filter(|entry| entry.soundtrack() == soundtrack)
                .count()
        } else {
            track
        };
        self.set_playlist(OpenedGame::new(
            GameSelection {
                path,
                index_path: None,
                track,
                soundtrack,
            },
            Some(folder),
            entries,
        ));
        self.play_track(Arc::clone(&self.playlist), self.current_index);
        self.save_settings();
    }

    fn related_versions_window(&mut self, ctx: &egui::Context) {
        let Some((game, track)) = self
            .related_track
            .as_ref()
            .and_then(PlaylistEntry::original_key)
        else {
            return;
        };
        let Some(family) = themes::family((&game, &track)) else {
            return;
        };
        if !self.games.is_empty() && matches!(self.search_index, SearchIndex::Idle) {
            self.start_search_index(ctx);
        }
        self.poll_search_index();

        let entry = self.related_track.as_ref().unwrap();
        let library = match &self.search_index {
            SearchIndex::Ready(index) => Some(index),
            _ => None,
        };
        let mut open = true;
        let mut clicked = None;
        let mut local_versions = Vec::new();
        for (index, candidate) in self.playlist.iter().enumerate() {
            if let Some((game, track)) = candidate.original_key() {
                if let Some(version) = family
                    .iter()
                    .find(|version| version.key == (&game[..], &track[..]))
                {
                    local_versions.push((index, version.key));
                }
            }
        }
        egui::Window::new("Related Versions")
            .open(&mut open)
            .default_width(480.0)
            .show(ctx, |ui| {
                ui.heading(self.title(entry).as_ref());
                match &self.search_index {
                    SearchIndex::Loading { .. } => {
                        ui.label("Indexing library…");
                    }
                    SearchIndex::Failed(error) => {
                        ui.label(format!("Could not index library: {error}"));
                    }
                    _ => {}
                }
                egui::ScrollArea::vertical()
                    .max_height(360.0)
                    .show(ui, |ui| {
                        for version in family {
                            let mut seen = HashSet::from([(entry.path(), entry.filename())]);
                            let mut found = version.key == (game.as_str(), track.as_str())
                                && themes::edition(entry).is_none();
                            let local = local_versions.iter().filter_map(|&(index, key)| {
                                (key == version.key).then_some((&self.playlist, index, None))
                            });
                            let indexed = library
                                .into_iter()
                                .flat_map(|library| library.versions(version))
                                .map(|(game, index)| {
                                    (&game.entries, index, Some(game.folder.as_path()))
                                });
                            for (entries, index, folder) in local.chain(indexed) {
                                let candidate = &entries[index];
                                if !seen.insert((candidate.path(), candidate.filename())) {
                                    continue;
                                }
                                found = true;
                                let kind = themes::edition(candidate).unwrap_or(version.kind);
                                let title = format!(
                                    "{} · {} · {kind}",
                                    self.title(candidate),
                                    version.key.0.to_ascii_uppercase()
                                );
                                if ui
                                    .button(title)
                                    .on_hover_text(candidate.path().display().to_string())
                                    .clicked()
                                {
                                    clicked = Some((
                                        folder.map(Path::to_path_buf),
                                        Arc::clone(entries),
                                        index,
                                    ));
                                }
                            }
                            if !found && !matches!(self.search_index, SearchIndex::Loading { .. }) {
                                ui.label(
                                    egui::RichText::new(format!(
                                        "{} · {} · {} · Unavailable",
                                        version.title,
                                        version.key.0.to_ascii_uppercase(),
                                        version.kind
                                    ))
                                    .weak(),
                                );
                            }
                        }
                        let mut seen = HashSet::new();
                        for version in family {
                            let (game, track) = version.key;
                            for arrangement in self
                                .arrangements
                                .for_key(Some((game.to_owned(), track.to_owned())))
                            {
                                if seen.insert(std::ptr::from_ref(arrangement)) {
                                    ui.separator();
                                    ui.label(format!("{} · Fan arrangement", arrangement.title));
                                    ui.label(&arrangement.artist);
                                    if let Some(url) = arrangement.source_url() {
                                        ui.hyperlink_to("Source", url);
                                    }
                                }
                            }
                        }
                    });
            });
        if let Some((folder, entries, track)) = clicked {
            self.search_query.clear();
            self.browse_filter = BrowseFilter::All;
            if let Some(folder) = folder {
                self.play_indexed_track(folder, entries, track);
            } else {
                self.close_collection();
                self.play_track(entries, track);
            }
            open = false;
        }
        if !open {
            self.related_track = None;
        }
    }

    fn arrangement_window(&mut self, ctx: &egui::Context) {
        let Some(entry) = &self.arrangement_track else {
            return;
        };
        let mut open = true;
        egui::Window::new("Fan Arrangements")
            .open(&mut open)
            .default_width(480.0)
            .show(ctx, |ui| {
                let font = egui::TextStyle::Heading.resolve(ui.style());
                ui.label(track_title_layout(
                    ui,
                    Some(entry),
                    self.title(entry).into_owned(),
                    &font,
                ));
                egui::ScrollArea::vertical()
                    .max_height(360.0)
                    .show(ui, |ui| {
                        for arrangement in self.arrangements.for_track(entry) {
                            ui.label(egui::RichText::new(&arrangement.title).strong());
                            ui.label(&arrangement.artist);
                            if let Some(release) = &arrangement.release {
                                ui.label(release);
                            }
                            if let Some(url) = arrangement.source_url() {
                                ui.hyperlink_to("Source", url);
                            }
                            ui.add_space(4.0);
                        }
                    });
            });
        if !open {
            self.arrangement_track = None;
        }
    }

    fn open_game_window(&mut self, ctx: &egui::Context) {
        let mut open = self.open_game_dialog;
        let mut load = false;
        egui::Window::new("Open Game Folder")
            .open(&mut open)
            .default_width(430.0)
            .collapsible(false)
            .show(ctx, |ui| {
                ui.label("Game folder or file path");
                let field = ui.add(
                    egui::TextEdit::singleline(&mut self.input_path)
                        .hint_text("Folder, executable, BGM archive, disk image, or audio file")
                        .desired_width(f32::INFINITY),
                );
                let enter = ui.input(|input| input.key_pressed(egui::Key::Enter));
                load |= field.lost_focus() && enter;

                egui::CollapsingHeader::new("Advanced")
                    .default_open(!self.index_path.is_empty())
                    .show(ui, |ui| {
                        ui.label("Track index override");
                        let field = ui.add(
                            egui::TextEdit::singleline(&mut self.index_path)
                                .hint_text("Optional .fmt file path")
                                .desired_width(f32::INFINITY),
                        );
                        load |= field.lost_focus() && enter;
                    });

                ui.horizontal(|ui| {
                    #[cfg(windows)]
                    if ui.button("Browse folders…").clicked() {
                        match pick_folder(self.window) {
                            Ok(Some(path)) => {
                                let path = path.to_string_lossy();
                                if path != self.input_path.trim() {
                                    self.index_path.clear();
                                }
                                self.input_path = path.into_owned();
                            }
                            Ok(None) => {}
                            Err(error) => self.status = error.to_string(),
                        }
                    }
                    load |= ui
                        .add_enabled(
                            !self.input_path.trim().is_empty(),
                            egui::Button::new("Load"),
                        )
                        .clicked();
                });
                if !self.status.is_empty() {
                    ui.label(&self.status);
                }
            });
        self.open_game_dialog = open;
        if open && load {
            self.load_input(None);
        }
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
                ui.label(track_title_layout(ui, Some(entry), title, &font));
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
                if volume.changed() {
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
            // periodic updates for the seek bar and elapsed time.
            let focused_interval = if cfg!(windows) { 125 } else { 50 };
            match viewport {
                (Some(true), _) => {}
                (_, false) => ctx.request_repaint_after(Duration::from_millis(250)),
                (_, true) => ctx.request_repaint_after(Duration::from_millis(focused_interval)),
            }
        }
    }
}

fn track_title_layout(
    ui: &egui::Ui,
    entry: Option<&PlaylistEntry>,
    title: String,
    font: &egui::FontId,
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
            egui::TextFormat::simple(font.clone(), ui.visuals().weak_text_color()),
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

fn pc98_renderer_options(ui: &mut egui::Ui, renderer: &mut Renderer, available: bool) {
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

fn library_settings_path() -> std::io::Result<PathBuf> {
    Ok(std::env::current_exe()?.with_file_name("library-folder.txt"))
}

fn player_settings_path() -> std::io::Result<PathBuf> {
    Ok(std::env::current_exe()?.with_file_name("player-settings.txt"))
}

struct PlayerSettings {
    volume: u8,
    selection: Option<GameSelection>,
    playback_mode: PlaybackMode,
    playback_settings: PlaybackSettings,
    output_device: Option<String>,
    title_language: TitleLanguage,
    translation_folder: String,
    export_folder: String,
    #[cfg(windows)]
    minimize_to_tray: bool,
    #[cfg(windows)]
    discord_enabled: bool,
}

impl PlayerSettings {
    fn decode(contents: &str) -> Option<Self> {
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

    fn encode(&self) -> String {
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
        // The byte length keeps the path fields unambiguous, even with embedded newlines.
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

    fn save(&self, path: &Path) -> std::io::Result<()> {
        let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
        std::fs::write(&temporary, self.encode())?;
        std::fs::rename(temporary, path)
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
            .and_then(std::fs::read_to_string)
            .ok()
            .and_then(|contents| PlayerSettings::decode(&contents));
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
                restore: None,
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
        app.finish_game_load(result, pending.restore);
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
        app.refresh_library();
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
}
