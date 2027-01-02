use super::{single_line_galley, track_title_layout, TouhouPlayerApp};
use crate::bgm;
use crate::collections::{self, Collections, CustomPlaylist, SavedTrack};
use crate::player::PlaylistEntry;
use crate::search::BrowseFilter;
use crate::themes;
use std::path::Path;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CollectionView {
    Favourites,
    Playlist(usize),
}

pub(super) enum TrackAction {
    Favourite,
    AddTo(usize),
    Commentary,
    FanArrangements,
    RelatedVersions,
    Export,
}

impl TouhouPlayerApp {
    pub(super) fn collection_sidebar(&mut self, ui: &mut egui::Ui) {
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

    pub(super) fn open_collection(&mut self, view: CollectionView) {
        self.search_query.clear();
        self.browse_filter = BrowseFilter::All;
        self.collection_view = Some(view);
        self.resolve_collection();
    }

    pub(super) fn close_collection(&mut self) {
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

    pub(super) fn resolve_collection(&mut self) {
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

    pub(super) fn track_menu(
        &self,
        response: &egui::Response,
        entry: &PlaylistEntry,
    ) -> Option<TrackAction> {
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

    pub(super) fn track_details_menu(
        &self,
        ui: &mut egui::Ui,
        entry: &PlaylistEntry,
    ) -> Option<TrackAction> {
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
            .music_room_key()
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

    pub(super) fn edit_track(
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

    pub(super) fn collection_panel(&mut self, ui: &mut egui::Ui, view: CollectionView) {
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
                        let game_name = bgm::game_label_in_language(
                            game,
                            self.title_language == crate::music_room::TitleLanguage::Japanese,
                        );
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
                        let mut label = track_title_layout(ui, entry, title, &font, false);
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
}
