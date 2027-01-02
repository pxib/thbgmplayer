use crate::export::{Event, Format, Job, Options, Report, Tags};
use crate::music_room::{MusicRoom, TitleLanguage};
use crate::player::PlaylistEntry;
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::sync::{mpsc, Arc};
use std::time::Duration;

pub struct ExportDialog {
    entries: Arc<[PlaylistEntry]>,
    folder: String,
    format: Format,
    bitrate: u16,
    loops: String,
    fade: String,
    tagging: bool,
    tags: Vec<Tags>,
    tag_index: usize,
    tag_language: TitleLanguage,
    tab: SetupTab,
    state: State,
    close_after_export: bool,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum SetupTab {
    #[default]
    Export,
    Tagging,
}

#[derive(Default)]
enum State {
    #[default]
    Closed,
    Setup,
    Running(Running),
    Finished(Report),
}

struct Running {
    job: Job,
    index: usize,
    name: String,
    fraction: Option<f32>,
    conflict: Option<(PathBuf, mpsc::Sender<bool>)>,
    cancelling: bool,
}

impl Default for ExportDialog {
    fn default() -> Self {
        Self {
            entries: Arc::default(),
            folder: String::new(),
            format: Format::default(),
            bitrate: 192,
            loops: "1".into(),
            fade: "0".into(),
            tagging: true,
            tags: Vec::new(),
            tag_index: 0,
            tag_language: TitleLanguage::default(),
            tab: SetupTab::default(),
            state: State::Closed,
            close_after_export: false,
        }
    }
}

impl ExportDialog {
    pub fn set_folder(&mut self, folder: String) {
        self.folder = folder;
    }

    pub fn folder(&self) -> &str {
        &self.folder
    }

    pub fn busy(&self) -> bool {
        matches!(self.state, State::Running(_))
    }

    pub fn open(&mut self, entries: Arc<[PlaylistEntry]>) {
        if !entries.is_empty() && !self.busy() {
            self.entries = entries;
            self.tags.clear();
            self.tag_index = 0;
            self.tab = SetupTab::Export;
            self.state = State::Setup;
        }
    }

    fn finish(&mut self, report: Report) {
        self.entries = Arc::default();
        self.tags.clear();
        self.state = State::Finished(report);
    }

    fn poll(&mut self) {
        let State::Running(running) = &mut self.state else {
            return;
        };
        loop {
            match running.job.events.try_recv() {
                Ok(Event::Progress {
                    index,
                    name,
                    fraction,
                }) => {
                    running.index = index;
                    running.name = name;
                    running.fraction = fraction;
                }
                Ok(Event::Conflict(path, reply)) => running.conflict = Some((path, reply)),
                Ok(Event::Finished(report)) => {
                    self.finish(report);
                    return;
                }
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.finish(Report {
                        errors: vec!["The export worker stopped unexpectedly.".into()],
                        ..Report::default()
                    });
                    return;
                }
            }
        }
    }

    pub fn show(
        &mut self,
        ctx: &egui::Context,
        room: &MusicRoom,
        language: TitleLanguage,
        pc98_renderer: crate::pmd::Renderer,
        #[cfg(windows)] owner: Option<windows::Win32::Foundation::HWND>,
    ) {
        self.poll();
        if let State::Running(running) = &mut self.state {
            if ctx.input(|input| input.viewport().close_requested()) {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                running.cancel();
                self.close_after_export = true;
            }
        } else if self.close_after_export {
            self.close_after_export = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if matches!(self.state, State::Closed) {
            return;
        }
        let mut open = true;
        let mut window = egui::Window::new("Export audio")
            .default_width(420.0)
            .vscroll(matches!(self.state, State::Setup));
        if !self.busy() {
            window = window.open(&mut open);
        }
        window.show(ctx, |ui| match &mut self.state {
            State::Setup => self.setup(
                ui,
                room,
                language,
                pc98_renderer,
                #[cfg(windows)]
                owner,
            ),
            State::Running(running) => {
                let count = self.entries.len();
                ui.label(format!("Track {} of {count}", running.index + 1));
                ui.label(&running.name);
                let overall =
                    (running.index as f32 + running.fraction.unwrap_or(0.0)) / count as f32;
                ui.add(egui::ProgressBar::new(overall).show_percentage());
                if running.cancelling {
                    ui.label("Cancelling…");
                } else if let Some((path, _)) = &running.conflict {
                    ui.label("This file already exists. Replace it?");
                    ui.label(path.display().to_string());
                    ui.horizontal(|ui| {
                        let skip = ui.button("Skip file").clicked();
                        let replace = ui.button("Replace file").clicked();
                        if skip || replace {
                            if let Some((_, reply)) = running.conflict.take() {
                                let _ = reply.send(replace);
                            }
                        }
                    });
                } else if running.fraction.is_none() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Preparing audio…");
                    });
                }
                if ui
                    .add_enabled(!running.cancelling, egui::Button::new("Cancel export"))
                    .clicked()
                {
                    running.cancel();
                }
                if ctx.input(|input| input.viewport().minimized) != Some(true) {
                    ctx.request_repaint_after(Duration::from_millis(100));
                }
            }
            State::Finished(report) => {
                if report.cancelled {
                    ui.label("Export cancelled.");
                }
                ui.label(format!(
                    "{} exported, {} skipped, {} failed",
                    report.written,
                    report.skipped,
                    report.errors.len()
                ));
                egui::ScrollArea::vertical()
                    .max_height(160.0)
                    .show(ui, |ui| {
                        for error in &report.errors {
                            ui.label(error);
                        }
                    });
                if ui.button("Close").clicked() {
                    self.state = State::Closed;
                }
            }
            State::Closed => {}
        });
        if !open {
            self.state = State::Closed;
        }
        if matches!(self.state, State::Closed) {
            self.entries = Arc::default();
            self.tags.clear();
        }
    }

    fn setup(
        &mut self,
        ui: &mut egui::Ui,
        room: &MusicRoom,
        language: TitleLanguage,
        pc98_renderer: crate::pmd::Renderer,
        #[cfg(windows)] owner: Option<windows::Win32::Foundation::HWND>,
    ) {
        if self.entries.len() == 1 {
            ui.label(self.entries[0].name());
        } else {
            ui.label(format!("{} tracks", self.entries.len()));
        }
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.tab, SetupTab::Export, "Export");
            ui.selectable_value(&mut self.tab, SetupTab::Tagging, "Tagging");
        });
        ui.separator();
        match self.tab {
            SetupTab::Export => self.export_settings(
                ui,
                #[cfg(windows)]
                owner,
            ),
            SetupTab::Tagging => {
                self.initialize_tags(room, language);
                ui.checkbox(&mut self.tagging, "Write audio tags");
                if self.tagging {
                    self.tag_settings(ui, room);
                }
            }
        }
        if !matches!(self.state, State::Setup) {
            return;
        }
        ui.separator();
        let passes = self.loops.trim().parse::<NonZeroU32>();
        let fade = self
            .fade
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|seconds| seconds.is_finite() && *seconds >= 0.0)
            .ok_or("Enter a finite duration of zero seconds or more.");
        if passes.is_err() {
            ui.label("Enter a positive whole number for the loop count.");
        }
        if let Err(error) = fade {
            ui.label(error);
        }
        let options = passes
            .ok()
            .zip(fade.ok())
            .map(|(passes, fade_seconds)| Options {
                pc98_renderer,
                format: self.format,
                bitrate: self.bitrate,
                passes,
                fade_seconds,
                tags: Arc::default(),
            });
        if self.tab == SetupTab::Tagging && self.folder.trim().is_empty() {
            ui.label("Choose an output folder on the Export tab.");
        }
        if ui
            .add_enabled(
                options.is_some() && !self.folder.trim().is_empty(),
                egui::Button::new("Export"),
            )
            .clicked()
        {
            let folder = PathBuf::from(self.folder.trim());
            let mut options = options.unwrap();
            if self.tagging {
                self.initialize_tags(room, language);
                options.tags = Arc::from(std::mem::take(&mut self.tags));
            }
            match Job::start(Arc::clone(&self.entries), folder, options, ui.ctx().clone()) {
                Ok(job) => {
                    self.state = State::Running(Running {
                        job,
                        index: 0,
                        name: self.entries[0].name().to_owned(),
                        fraction: None,
                        conflict: None,
                        cancelling: false,
                    });
                }
                Err(error) => self.finish(Report {
                    errors: vec![error.to_string()],
                    ..Report::default()
                }),
            };
        }
    }

    fn export_settings(
        &mut self,
        ui: &mut egui::Ui,
        #[cfg(windows)] owner: Option<windows::Win32::Foundation::HWND>,
    ) {
        egui::Grid::new("audio_export_settings").show(ui, |ui| {
            ui.label("Format");
            egui::ComboBox::from_id_source("audio_export_format")
                .selected_text(self.format.label())
                .show_ui(ui, |ui| {
                    for format in [
                        Format::Wav,
                        Format::Flac,
                        Format::Mp3,
                        Format::Ogg,
                        Format::Opus,
                        Format::Aac,
                        Format::Aiff,
                        Format::Alac,
                        Format::WavPack,
                    ] {
                        ui.selectable_value(&mut self.format, format, format.label());
                    }
                });
            ui.end_row();
            if self.format.has_bitrate() {
                ui.label(format!("{} bitrate", self.format.label()));
                ui.add(
                    egui::Slider::new(&mut self.bitrate, 2..=320)
                        .suffix(" kbps")
                        .step_by(1.0),
                );
                ui.end_row();
            }
            ui.label("Loop count")
                .on_hover_text("A count of 1 includes the intro and one loop pass.");
            ui.add(egui::TextEdit::singleline(&mut self.loops).desired_width(70.0));
            ui.end_row();
            ui.label("Fade-out (seconds)")
                .on_hover_text("The fade ends on the last frame. Enter 0 to disable it.");
            ui.add(egui::TextEdit::singleline(&mut self.fade).desired_width(70.0));
            ui.end_row();
            ui.label("Output folder");
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.folder).desired_width(230.0));
                #[cfg(windows)]
                if ui.button("Browse…").clicked() {
                    match crate::gui::pick_folder(owner) {
                        Ok(Some(path)) => self.folder = path.to_string_lossy().into_owned(),
                        Ok(None) => {}
                        Err(error) => {
                            self.finish(Report {
                                errors: vec![error.to_string()],
                                ..Report::default()
                            });
                        }
                    }
                }
            });
            ui.end_row();
        });
    }

    fn initialize_tags(&mut self, room: &MusicRoom, language: TitleLanguage) {
        if self.tags.is_empty() {
            self.tag_language = language;
            self.tags = self
                .entries
                .iter()
                .map(|entry| automatic_tags(entry, room, language))
                .collect();
        }
    }

    fn tag_settings(&mut self, ui: &mut egui::Ui, room: &MusicRoom) {
        ui.horizontal(|ui| {
            ui.label("Auto-fill language");
            egui::ComboBox::from_id_source("export_tag_language")
                .selected_text(self.tag_language.label())
                .show_ui(ui, |ui| {
                    for language in TitleLanguage::ALL {
                        ui.selectable_value(&mut self.tag_language, language, language.label());
                    }
                });
            if ui
                .button("Auto-fill tags")
                .on_hover_text(
                    "Replace all tag edits using Music Room data in the selected language.",
                )
                .clicked()
            {
                self.tags = self
                    .entries
                    .iter()
                    .map(|entry| automatic_tags(entry, room, self.tag_language))
                    .collect();
            }
        });
        if self.tags.len() > 1 {
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(self.tag_index > 0, egui::Button::new("Previous"))
                    .clicked()
                {
                    self.tag_index -= 1;
                }
                let mut number = self.tag_index + 1;
                ui.add(egui::DragValue::new(&mut number).clamp_range(1..=self.tags.len()));
                self.tag_index = number - 1;
                ui.label(format!("of {}", self.tags.len()));
                if ui
                    .add_enabled(
                        self.tag_index + 1 < self.tags.len(),
                        egui::Button::new("Next"),
                    )
                    .clicked()
                {
                    self.tag_index += 1;
                }
            });
            ui.label(self.entries[self.tag_index].name());
        }
        let tags = &mut self.tags[self.tag_index];
        for (label, value) in [
            ("Title", &mut tags.title),
            ("Artist", &mut tags.artist),
            ("Album", &mut tags.album),
            ("Track number", &mut tags.track),
            ("Genre", &mut tags.genre),
        ] {
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(
                    egui::vec2(100.0, ui.spacing().interact_size.y),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.set_min_width(100.0);
                        ui.label(label);
                    },
                );
                ui.add(egui::TextEdit::singleline(value).desired_width(f32::INFINITY));
            });
        }
        ui.label("Comment");
        egui::ScrollArea::vertical()
            .id_source(("export_tag_comment", self.tag_index))
            .max_height(100.0)
            .auto_shrink([false, true])
            .drag_to_scroll(false)
            .show(ui, |ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut tags.comment)
                        .desired_width(f32::INFINITY)
                        .desired_rows(3),
                );
            });
        if self.tags.len() > 1
            && ui
                .button("Apply artist, album and genre to all tracks")
                .clicked()
        {
            let selected = self.tags[self.tag_index].clone();
            for tags in &mut self.tags {
                tags.artist.clone_from(&selected.artist);
                tags.album.clone_from(&selected.album);
                tags.genre.clone_from(&selected.genre);
            }
        }
    }
}

fn automatic_tags(entry: &PlaylistEntry, room: &MusicRoom, language: TitleLanguage) -> Tags {
    let japanese = entry.commentary().map(|text| text.as_ref()).unwrap_or("");
    let english = room.english_commentary(entry).unwrap_or(japanese);
    let comment = match language {
        TitleLanguage::Japanese => japanese.to_owned(),
        TitleLanguage::English => english.to_owned(),
        TitleLanguage::Both if japanese != english && !japanese.is_empty() => {
            format!("{japanese}\n\n{english}")
        }
        TitleLanguage::Both => english.to_owned(),
    };
    let mut tags = Tags {
        title: {
            let title = room.display_title(entry, language);
            if entry.filename() == Some(title.as_ref()) {
                std::path::Path::new(title.as_ref())
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .unwrap_or(title.as_ref())
                    .to_owned()
            } else {
                title.into_owned()
            }
        },
        comment,
        ..Tags::default()
    };
    if let Some((game, track)) = entry.original_key() {
        tags.album = match game.as_str() {
            "th01" => "Touhou 1 - Highly Responsive to Prayers",
            "th02" => "Touhou 2 - Story of Eastern Wonderland",
            "th03" => "Touhou 3 - Phantasmagoria of Dim.Dream",
            "th04" => "Touhou 4 - Lotus Land Story",
            "th05" => "Touhou 5 - Mystic Square",
            "th06" => "Touhou 6 - Embodiment of Scarlet Devil",
            "th07" => "Touhou 7 - Perfect Cherry Blossom",
            "th08" => "Touhou 8 - Imperishable Night",
            "th09" => "Touhou 9 - Phantasmagoria of Flower View",
            "th095" => "Touhou 9.5 - Shoot the Bullet",
            "th10" => "Touhou 10 - Mountain of Faith",
            "th11" => "Touhou 11 - Subterranean Animism",
            "th12" => "Touhou 12 - Undefined Fantastic Object",
            "th125" => "Touhou 12.5 - Double Spoiler",
            "th128" => "Touhou 12.8 - Great Fairy Wars",
            "th13" => "Touhou 13 - Ten Desires",
            "th14" => "Touhou 14 - Double Dealing Character",
            "th143" => "Touhou 14.3 - Impossible Spell Card",
            "th15" => "Touhou 15 - Legacy of Lunatic Kingdom",
            "th16" => "Touhou 16 - Hidden Star in Four Seasons",
            "th165" => "Touhou 16.5 - Violet Detector",
            "th17" => "Touhou 17 - Wily Beast and Weakest Creature",
            "th18" => "Touhou 18 - Unconnected Marketeers",
            "th185" => "Touhou 18.5 - 100th Black Market",
            "th19" => "Touhou 19 - Unfinished Dream of All Living Ghost",
            "th20" => "Touhou 20 - Fossilized Wonders",
            "th075" => "Touhou 7.5 - Immaterial and Missing Power",
            "th105" => "Touhou 10.5 - Scarlet Weather Rhapsody",
            "th123" => "Touhou 12.3 - Hisoutensoku",
            "th135" => "Touhou 13.5 - Hopeless Masquerade",
            "th145" => "Touhou 14.5 - Urban Legend in Limbo",
            "th155" => "Touhou 15.5 - Antinomy of Common Flowers",
            "th175" => "Touhou 17.5 - Sunken Fossil World",
            "alcostg" => "Uwabami Breakers",
            "sh01" => "Shuusou Gyoku",
            "sh02" => "Kioh Gyoku",
            "sh03" => "Banshiryuu",
            "malice_eater" => "雪晶石 -Malice Eater-",
            _ => game.as_str(),
        }
        .to_owned();
        let new_classic = crate::new_classic::is_index(entry.path());
        if new_classic {
            tags.album = if entry
                .filename()
                .is_some_and(|name| name.starts_with("bgm2/"))
            {
                "Touhou 6 - New Classic (Classic)"
            } else {
                "Touhou 6 - New Classic"
            }
            .into();
        } else if game == "malice_eater" {
            tags.artist = "Mimaki SiON".into();
        } else if game.len() == 4 && game.starts_with("th")
            || matches!(
                game.as_str(),
                "th095" | "th125" | "th128" | "th143" | "th165" | "th185" | "sh01" | "sh02"
            )
        {
            tags.artist = "ZUN".into();
        }
        let numbered_stem = if new_classic {
            entry
                .filename()
                .and_then(|name| std::path::Path::new(name).file_stem())
                .and_then(|stem| stem.to_str())
                .unwrap_or(&track)
        } else {
            &track
        };
        if let Some(number) = numbered_stem
            .rsplit_once('_')
            .and_then(|(_, value)| value.parse::<u32>().ok())
        {
            tags.track = number.to_string();
        } else if let PlaylistEntry::Archive { track, .. } = entry {
            if let Some(number) = track.music_room_number {
                tags.track = number.to_string();
            }
        }
        tags.genre = "Game Soundtrack".into();
    }
    tags
}

impl Running {
    fn cancel(&mut self) {
        self.cancelling = true;
        self.job.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn switching_setup_tabs_preserves_tag_edits_and_export_settings() {
        let ctx = egui::Context::default();
        let room = MusicRoom::default();
        let mut dialog = ExportDialog::default();
        dialog.open(Arc::from([PlaylistEntry::file(PathBuf::from("track.wav"))]));
        dialog.loops = "3".into();
        let mut frame = 0;
        let mut render = |dialog: &mut ExportDialog, events| {
            frame += 1;
            ctx.run(
                egui::RawInput {
                    time: Some(f64::from(frame) / 30.0),
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(526.0, 510.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    dialog.show(
                        ctx,
                        &room,
                        TitleLanguage::English,
                        Default::default(),
                        #[cfg(windows)]
                        None,
                    );
                },
            )
        };
        let text_position = |output: &egui::FullOutput, label: &str| {
            output.shapes.iter().find_map(|shape| match &shape.shape {
                egui::epaint::Shape::Text(text) if text.galley.text() == label => {
                    Some(text.pos + text.galley.size() / 2.0)
                }
                _ => None,
            })
        };
        let click = |pos| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        render(&mut dialog, vec![]);
        let output = render(&mut dialog, vec![]);
        assert!(text_position(&output, "Output folder").is_some());
        assert!(text_position(&output, "Comment").is_none());
        let tagging_tab = text_position(&output, "Tagging").unwrap();
        render(&mut dialog, click(tagging_tab));
        assert!(dialog.tab == SetupTab::Tagging);
        dialog.tags[0].title = "Custom title".into();
        let output = render(&mut dialog, vec![]);
        assert!(text_position(&output, "Comment").is_some());
        assert!(text_position(&output, "Output folder").is_none());
        let export_tab = text_position(&output, "Export").unwrap();
        render(&mut dialog, click(export_tab));
        assert!(dialog.tab == SetupTab::Export);
        assert_eq!(dialog.loops, "3");
        let output = render(&mut dialog, vec![]);
        let tagging_tab = text_position(&output, "Tagging").unwrap();
        render(&mut dialog, click(tagging_tab));
        assert!(dialog.tab == SetupTab::Tagging);
        assert_eq!(dialog.tags[0].title, "Custom title");
    }

    #[test]
    fn long_comments_use_the_dialog_width_and_scroll() {
        let ctx = egui::Context::default();
        let room = MusicRoom::default();
        let comment = "This is a long Music Room commentary with plenty of words. ".repeat(25);
        let mut dialog = ExportDialog::default();
        dialog.open(Arc::from([PlaylistEntry::file(PathBuf::from("track.wav"))]));
        dialog.tab = SetupTab::Tagging;
        dialog.tags.push(Tags {
            title: "A long track title".into(),
            comment: comment.clone(),
            ..Tags::default()
        });
        let mut output = None;
        for frame in 0..3 {
            output = Some(ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(526.0, 510.0),
                    )),
                    time: Some(f64::from(frame) / 30.0),
                    ..Default::default()
                },
                |ctx| {
                    dialog.show(
                        ctx,
                        &room,
                        TitleLanguage::English,
                        Default::default(),
                        #[cfg(windows)]
                        None,
                    );
                },
            ));
        }
        let output = output.unwrap();
        let title = output
            .shapes
            .iter()
            .find(|shape| {
                matches!(
                    &shape.shape,
                    egui::epaint::Shape::Text(text) if text.galley.text() == "A long track title"
                )
            })
            .expect("title editor is visible");
        assert!(
            title.clip_rect.width() > 220.0,
            "title editor is too narrow"
        );
        let (clip, text) = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::epaint::Shape::Text(text) if text.galley.text() == comment => {
                    Some((shape.clip_rect, text))
                }
                _ => None,
            })
            .expect("comment editor is visible");
        assert!(text.galley.size().x > 250.0, "comment wraps too narrowly");
        assert!(
            clip.height() <= 106.0,
            "comment editor is too tall: {}",
            clip.height()
        );
    }

    #[test]
    fn finished_report_releases_the_export_playlist() {
        let entries: Arc<[_]> = (0..2048)
            .map(|index| PlaylistEntry::file(PathBuf::from(format!("track-{index}.wav"))))
            .collect();
        let playlist = Arc::downgrade(&entries);
        let minimum_bytes = std::mem::size_of_val(entries.as_ref());
        let job = Job::start(
            Arc::default(),
            std::env::temp_dir(),
            Options {
                pc98_renderer: Default::default(),
                format: Format::Wav,
                bitrate: 192,
                passes: NonZeroU32::MIN,
                fade_seconds: 0.0,
                tags: Default::default(),
            },
            egui::Context::default(),
        )
        .unwrap();
        let mut dialog = ExportDialog {
            entries,
            state: State::Running(Running {
                job,
                index: 0,
                name: String::new(),
                fraction: None,
                conflict: None,
                cancelling: false,
            }),
            ..ExportDialog::default()
        };
        let deadline = Instant::now() + Duration::from_secs(2);
        while dialog.busy() && Instant::now() < deadline {
            dialog.poll();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(matches!(dialog.state, State::Finished(_)));
        assert_eq!(
            playlist.strong_count(),
            0,
            "finished report retains at least {minimum_bytes} bytes of track entries"
        );
    }
}
