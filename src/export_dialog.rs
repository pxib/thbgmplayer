use crate::export::{Event, Format, Job, Options, Report};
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
    state: State,
    close_after_export: bool,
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
            state: State::Closed,
            close_after_export: false,
        }
    }
}

impl ExportDialog {
    pub fn busy(&self) -> bool {
        matches!(self.state, State::Running(_))
    }

    pub fn open(&mut self, entries: Arc<[PlaylistEntry]>) {
        if !entries.is_empty() && !self.busy() {
            self.entries = entries;
            self.state = State::Setup;
        }
    }

    fn finish(&mut self, report: Report) {
        self.entries = Arc::default();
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
        let mut window = egui::Window::new("Export audio").default_width(420.0);
        if !self.busy() {
            window = window.open(&mut open);
        }
        window.show(ctx, |ui| match &mut self.state {
            State::Setup => self.setup(
                ui,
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
                ctx.request_repaint_after(Duration::from_millis(100));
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
        }
    }

    fn setup(
        &mut self,
        ui: &mut egui::Ui,
        #[cfg(windows)] owner: Option<windows::Win32::Foundation::HWND>,
    ) {
        if self.entries.len() == 1 {
            ui.label(self.entries[0].name());
        } else {
            ui.label(format!("{} tracks", self.entries.len()));
        }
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
                egui::ComboBox::from_id_source("audio_export_bitrate")
                    .selected_text(format!("{} kbps", self.bitrate))
                    .show_ui(ui, |ui| {
                        for bitrate in [128, 192, 256, 320] {
                            ui.selectable_value(
                                &mut self.bitrate,
                                bitrate,
                                format!("{bitrate} kbps"),
                            );
                        }
                    });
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
        if !matches!(self.state, State::Setup) {
            return;
        }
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
                format: self.format,
                bitrate: self.bitrate,
                passes,
                fade_seconds,
            });
        if ui
            .add_enabled(
                options.is_some() && !self.folder.trim().is_empty(),
                egui::Button::new("Export"),
            )
            .clicked()
        {
            let folder = PathBuf::from(self.folder.trim());
            match Job::start(
                Arc::clone(&self.entries),
                folder,
                options.unwrap(),
                ui.ctx().clone(),
            ) {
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
                format: Format::Wav,
                bitrate: 192,
                passes: NonZeroU32::MIN,
                fade_seconds: 0.0,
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
