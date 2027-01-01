#[cfg(windows)]
use super::pick_folder;
use super::{track_title_layout, SearchIndex, TouhouPlayerApp};
use crate::music_room::TitleLanguage;
use crate::player::PlaylistEntry;
use crate::search::BrowseFilter;
use crate::themes;
use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

impl TouhouPlayerApp {
    pub(super) fn open_commentary(&mut self, entry: &PlaylistEntry) {
        self.music_commentary = Some(entry.clone());
    }

    pub(super) fn commentary_window(&mut self, ctx: &egui::Context) {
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

    pub(super) fn related_versions_window(&mut self, ctx: &egui::Context) {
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

    pub(super) fn arrangement_window(&mut self, ctx: &egui::Context) {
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
                    false,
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

    pub(super) fn open_game_window(&mut self, ctx: &egui::Context) {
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
