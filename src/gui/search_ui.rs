use super::{CachedRowText, GameSelection, OpenedGame, TouhouPlayerApp};
use crate::music_context::{self, ImperishableRoute};
use crate::playback::{Command, PlaybackMode};
use crate::player::PlaylistEntry;
use crate::search::{BrowseFilter, TrackIndex};
use std::hash::{BuildHasher, RandomState};
use std::path::PathBuf;
use std::sync::{mpsc, Arc};

#[derive(Default)]
pub(super) enum SearchIndex {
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
pub(super) struct SearchResults {
    pub(super) query: String,
    pub(super) filter: BrowseFilter,
    pub(super) this_game_only: bool,
    pub(super) rows: Vec<(usize, usize)>,
    pub(super) title_language: crate::music_room::TitleLanguage,
    pub(super) music_room_ptr: usize,
    pub(super) labels: Vec<Option<CachedRowText>>,
}

impl TouhouPlayerApp {
    pub(super) fn start_search_index(&mut self, ctx: &egui::Context) {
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

    pub(super) fn poll_search_index(&mut self) {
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

    pub(super) fn searches_open_game(&self) -> bool {
        self.this_game_only || self.games.is_empty()
    }

    pub(super) fn search_panel(&mut self, ui: &mut egui::Ui) {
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
        let music_room_ptr = Arc::as_ptr(&self.music_room) as usize;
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
            self.search_results.title_language = self.title_language;
            self.search_results.music_room_ptr = music_room_ptr;
            self.search_results.labels = (0..self.search_results.rows.len()).map(|_| None).collect();
        } else if self.search_results.title_language != self.title_language
            || self.search_results.music_room_ptr != music_room_ptr
            || self.search_results.labels.len() != self.search_results.rows.len()
        {
            self.search_results.title_language = self.title_language;
            self.search_results.music_room_ptr = music_room_ptr;
            self.search_results.labels = (0..self.search_results.rows.len()).map(|_| None).collect();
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
        let mut labels = std::mem::take(&mut self.search_results.labels);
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
                    let cached = labels[row].get_or_insert_with(|| {
                        let game_info =
                            match game.role(track).filter(|_| filter != BrowseFilter::All) {
                                Some(role) => format!("\n{} · {}", game.name, role.label()),
                                None => match entry.filename() {
                                    Some(filename) if filename != entry.name() => {
                                        format!("\n{} · {filename}", game.name)
                                    }
                                    _ => format!("\n{}", game.name),
                                },
                            };
                        CachedRowText::new(&self.title(entry), Some(entry), Some(&game_info))
                    });
                    let mut label = cached.layout_job(ui, &font, selected);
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
        self.search_results.labels = labels;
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
                                for &name in index.characters() {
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

    pub(super) fn play_indexed_track(
        &mut self,
        folder: PathBuf,
        entries: Arc<[PlaylistEntry]>,
        track: usize,
    ) {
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
}
