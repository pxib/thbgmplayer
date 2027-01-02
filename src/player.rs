use crate::bgm::{self, SpiritSource, Track};
use crate::{pc98, pmd};
use cpal::traits::{DeviceTrait, HostTrait};
use parking_lot::Mutex;
use rodio::{Decoder, OutputStream, OutputStreamHandle, Sink, Source};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::BufReader;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc, Weak,
};
use std::time::Duration;
use walkdir::WalkDir;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Soundtrack {
    Fm86,
    Fm26k,
    NewClassic,
    Classic,
}

impl Soundtrack {
    pub const PAIRS: [[Self; 2]; 2] =
        [[Self::Fm86, Self::Fm26k], [Self::NewClassic, Self::Classic]];

    pub fn label(self) -> &'static str {
        match self {
            Self::Fm86 => "FM 86",
            Self::Fm26k => "FM 26K",
            Self::NewClassic => "New Classic",
            Self::Classic => "Classic",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Fm86 => "fm86",
            Self::Fm26k => "fm26k",
            Self::NewClassic => "new-classic",
            Self::Classic => "classic",
        }
    }

    pub fn title_suffix(self) -> &'static str {
        match self {
            Self::Fm86 => " [FM 86]",
            Self::Fm26k => " [FM 26K]",
            Self::NewClassic => " (New Classic)",
            Self::Classic => " (Classic)",
        }
    }
}

#[derive(Clone, Debug)]
pub enum PlaylistEntry {
    File {
        path: PathBuf,
        title: Option<String>,
        commentary: Option<Arc<str>>,
    },
    Archive {
        path: Arc<Path>,
        track: Arc<Track>,
        alternate: Option<Arc<Track>>,
    },
    Pc98 {
        path: PathBuf,
        score: pc98::Score,
    },
}

impl PlaylistEntry {
    pub fn soundtrack(&self) -> Option<Soundtrack> {
        match self {
            Self::Pc98 { score, .. } => {
                match score.name.rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
                    "m2" | "m86" => Some(Soundtrack::Fm86),
                    "m" | "m26" => Some(Soundtrack::Fm26k),
                    _ => None,
                }
            }
            Self::Archive { path, track, .. } if crate::new_classic::is_index(path) => {
                match track.name.split_once('/')?.0 {
                    "bgm" => Some(Soundtrack::NewClassic),
                    "bgm2" => Some(Soundtrack::Classic),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    pub fn file(path: PathBuf) -> Self {
        let track = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("");
        let metadata = if track.to_ascii_lowercase().starts_with("th06_") {
            path.parent()
                .map(bgm::classic_music_room)
                .unwrap_or_default()
        } else {
            Default::default()
        };
        Self::file_with_music_room(path, &metadata)
    }

    fn file_with_music_room(
        path: PathBuf,
        tracks: &std::collections::HashMap<String, bgm::MusicRoomTrack>,
    ) -> Self {
        let info = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .and_then(|stem| tracks.get(&stem.to_ascii_lowercase()));
        Self::File {
            path,
            title: info.map(|info| info.title.clone()),
            commentary: info.and_then(|info| info.commentary.clone()),
        }
    }

    pub fn path(&self) -> &Path {
        match self {
            Self::File { path, .. } | Self::Pc98 { path, .. } => path,
            Self::Archive { path, .. } => path,
        }
    }

    pub fn is_audio_file(path: &Path) -> bool {
        path.extension().is_some_and(|ext| {
            ["mp3", "wav", "flac", "ogg"]
                .iter()
                .any(|format| ext.eq_ignore_ascii_case(format))
        })
    }

    pub fn name(&self) -> &str {
        match self {
            Self::File { title, .. } => title
                .as_deref()
                .or_else(|| self.filename())
                .unwrap_or("Audio file"),
            Self::Archive { track, .. } => track.title.as_deref().unwrap_or(&track.name),
            Self::Pc98 { score, .. } => score.title.as_deref().unwrap_or(&score.name),
        }
    }

    pub fn filename(&self) -> Option<&str> {
        match self {
            Self::File { path, .. } => path.file_name().and_then(|name| name.to_str()),
            Self::Archive { track, .. } => Some(&track.name),
            Self::Pc98 { score, .. } => Some(&score.name),
        }
    }

    pub fn original_key(&self) -> Option<(String, String)> {
        let mut stem = Path::new(self.filename()?)
            .file_stem()?
            .to_str()?
            .to_ascii_lowercase();
        if let Self::Pc98 { path, .. } = self {
            return Some((format!("th{:02}", pc98::game_number(path)?), stem));
        }
        if let Self::Archive { path, track, .. } = self {
            if track.is_malice_eater() {
                return Some((crate::malice_eater::GAME_CODE.to_owned(), stem));
            }
            if let Some(game) = crate::seihou::track_game(path, &stem) {
                return Some((game.to_owned(), stem));
            }
            if crate::new_classic::is_index(path) {
                // New Classic inserts a track before the two ending themes.
                match stem.as_str() {
                    "th06_16" => return Some(("th06nc".to_owned(), stem)),
                    "th06_17" => stem = "th06_16".to_owned(),
                    "th06_18" => stem = "th06_17".to_owned(),
                    _ => {}
                }
            }
            if let Some(game) = crate::tasofro::Game::from_archive(path) {
                return Some((game.code().to_owned(), stem));
            }
        }
        if stem.strip_prefix("alcostg").is_some_and(|number| {
            number.len() == 2 && number.bytes().all(|byte| byte.is_ascii_digit())
        }) {
            return Some(("alcostg".to_owned(), stem));
        }
        let (game, _) = stem.split_once('_')?;
        if game == "th12.8" {
            return Some(("th128".to_owned(), stem));
        }
        let number = game.strip_prefix("th")?;
        if number.len() < 2 || !number.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        Some((game.to_owned(), stem))
    }

    pub fn music_room_key(&self) -> Option<(String, String)> {
        let (game, stem) = self.original_key()?;
        if let Self::Archive { track, .. } = self {
            if let Some(number) = track.music_room_number.filter(|&number| number != 0) {
                if game == "th128" {
                    return Some((game, format!("th12.8_{number:02}")));
                }
                if game.starts_with("th") {
                    let track = format!("{game}_{number:02}");
                    return Some((game, track));
                }
            }
        }
        Some((game, stem))
    }

    pub fn commentary(&self) -> Option<&Arc<str>> {
        match self {
            Self::File { commentary, .. } => commentary.as_ref(),
            Self::Archive { track, .. } => track.commentary.as_ref(),
            Self::Pc98 { score, .. } => score.commentary.as_ref(),
        }
    }

    pub fn duration(&self) -> Option<f64> {
        match self {
            Self::Pc98 { .. } => None,
            Self::Archive { track, .. } => {
                Some(track.frames() as f64 / f64::from(track.sample_rate()))
            }
            Self::File { path, .. } => {
                if path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("wav"))
                {
                    if let Ok(reader) = hound::WavReader::open(path) {
                        let rate = reader.spec().sample_rate;
                        if rate != 0 {
                            return Some(f64::from(reader.duration()) / f64::from(rate));
                        }
                    }
                }
                Decoder::new(BufReader::new(File::open(path).ok()?))
                    .ok()?
                    .total_duration()
                    .map(|duration| duration.as_secs_f64())
            }
        }
    }
}

fn ten_desires_stem(name: &str) -> Option<String> {
    let (stem, extension) = name.rsplit_once('.')?;
    (stem.get(..5)?.eq_ignore_ascii_case("th13_") && extension.eq_ignore_ascii_case("wav"))
        .then(|| stem.to_ascii_lowercase())
}

pub fn archive_playlist(path: &Path, index: Option<&Path>) -> std::io::Result<Vec<PlaylistEntry>> {
    if pc98::is_image(path) {
        let path = pc98::japanese_source(path)?;
        return Ok(pc98::load_scores(&path)?
            .into_iter()
            .map(|score| PlaylistEntry::Pc98 {
                path: path.clone(),
                score,
            })
            .collect());
    }
    let tracks: Vec<_> = bgm::load_tracks(path, index)?
        .into_iter()
        .map(Arc::new)
        .collect();
    let mut names = std::collections::HashMap::new();
    if crate::tasofro::Game::from_archive(path).is_none() {
        for track in &tracks {
            if let Some(stem) = ten_desires_stem(&track.name) {
                names.insert(stem, Arc::clone(track));
            }
        }
    }
    let path: Arc<Path> = path.into();
    Ok(tracks
        .into_iter()
        .filter_map(|track| {
            let alternate = if let Some(stem) = ten_desires_stem(&track.name) {
                match stem.strip_suffix('b') {
                    Some(base) if !base.ends_with('b') && names.contains_key(base) => return None,
                    None => names.get(&format!("{stem}b")).cloned(),
                    _ => None,
                }
            } else {
                None
            };
            Some(PlaylistEntry::Archive {
                path: Arc::clone(&path),
                track,
                alternate,
            })
        })
        .collect())
}

pub fn directory_playlist(path: &Path) -> Vec<PlaylistEntry> {
    let mut files: Vec<_> = WalkDir::new(path)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_file())
        .map(|entry| entry.into_path())
        .filter(|path| PlaylistEntry::is_audio_file(path))
        .collect();
    files.sort();
    let tracks = bgm::classic_music_room(path);
    files
        .into_iter()
        .map(|path| PlaylistEntry::file_with_music_room(path, &tracks))
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlayOptions {
    pub pc98_renderer: pmd::Renderer,
    pub passes: Option<NonZeroU32>,
    pub fade_seconds: f64,
}

impl PlayOptions {
    pub const ONCE: Self = Self {
        pc98_renderer: pmd::Renderer::Ym2608,
        passes: NonZeroU32::new(1),
        fade_seconds: 0.0,
    };

    // A renderer change should only restart TH2–5.
    fn for_entry(mut self, entry: &PlaylistEntry) -> Self {
        if !matches!(entry, PlaylistEntry::Pc98 { score, .. } if !score.is_mdt()) {
            self.pc98_renderer = pmd::Renderer::default();
        }
        self
    }

    fn repeats(self) -> bool {
        self.passes.is_none_or(|passes| passes.get() > 1)
    }

    fn clamp_pass(self, pass: u64) -> u64 {
        self.passes
            .map_or(pass, |passes| pass.min(u64::from(passes.get() - 1)))
    }
}

#[derive(Clone, Copy)]
struct Segment {
    options: PlayOptions,
    pass: u64,
}

pub(crate) type SourceFinished = Arc<dyn Fn(&Arc<AtomicU64>) + Send + Sync>;

#[derive(Clone)]
struct RenderedPmd {
    renderer: pmd::Renderer,
    data: Arc<[u8]>,
    audio: Arc<pmd::Rendered>,
}

#[derive(Clone)]
struct RenderedMidi {
    path: Arc<Path>,
    track: Arc<Track>,
    audio: Arc<pmd::Rendered>,
}

#[derive(Clone)]
struct CachedSeihouVorbis {
    path: Arc<Path>,
    track: Arc<Track>,
    data: Arc<[u8]>,
}

pub struct Player {
    sink: Option<Sink>,
    playback: Option<Playback>,
    volume: f32,
    rendered_pmd: Option<RenderedPmd>,
    rendered_midi: Option<RenderedMidi>,
    cached_seihou_vorbis: Option<CachedSeihouVorbis>,
    source_finished: SourceFinished,
    stream_handle: OutputStreamHandle,
    _stream: OutputStream,
}

impl Player {
    pub fn new_with_device(
        device_name: Option<&str>,
        source_finished: SourceFinished,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let (stream, stream_handle) = if let Some(name) = device_name {
            let device = cpal::default_host()
                .output_devices()?
                .find(|device| device.name().is_ok_and(|candidate| candidate == name))
                .ok_or_else(|| format!("Output device '{name}' is unavailable"))?;
            OutputStream::try_from_device(&device)?
        } else {
            OutputStream::try_default()?
        };
        Ok(Self {
            sink: None,
            playback: None,
            volume: 1.0,
            rendered_pmd: None,
            rendered_midi: None,
            cached_seihou_vorbis: None,
            source_finished,
            stream_handle,
            _stream: stream,
        })
    }

    pub fn output_devices() -> Vec<String> {
        let mut devices: Vec<_> = cpal::default_host()
            .output_devices()
            .into_iter()
            .flatten()
            .filter_map(|device| device.name().ok())
            .collect();
        devices.sort();
        devices.dedup();
        devices
    }

    pub fn switch_output_device(
        &mut self,
        device_name: Option<&str>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let Some(playback) = &self.playback else {
            return Ok(());
        };
        let mut replacement =
            Self::new_with_device(device_name, Arc::clone(&self.source_finished))?;
        replacement.volume = self.volume;
        replacement.rendered_pmd = self.rendered_pmd.clone();
        replacement.rendered_midi = self.rendered_midi.clone();
        replacement.cached_seihou_vorbis = self.cached_seihou_vorbis.clone();
        let paused = self.is_paused();
        let (frame, pass) = playback.timeline.cursor();
        replacement.start(
            &playback.entry,
            Segment {
                pass,
                ..playback.timeline.segment
            },
            playback.timeline.seconds(frame),
            playback.spirit_world.clone(),
            true,
        )?;
        self.stop();
        *self = replacement;
        if !paused {
            self.resume();
        }
        Ok(())
    }

    pub fn play(
        &mut self,
        entry: &PlaylistEntry,
        options: PlayOptions,
    ) -> Result<(), Box<dyn std::error::Error>> {
        self.start(
            entry,
            Segment {
                options: options.for_entry(entry),
                pass: 0,
            },
            0.0,
            None,
            false,
        )
    }

    fn start(
        &mut self,
        entry: &PlaylistEntry,
        segment: Segment,
        seconds: f64,
        spirit_world: Option<Arc<AtomicBool>>,
        paused: bool,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let (sink, output) = Sink::new_idle();
        sink.set_volume(self.volume);
        sink.pause();
        let mut rendered_pmd = None;
        let mut rendered_midi = None;
        let mut cached_seihou_vorbis = None;
        let mut arrangement = None;
        let looping = segment.options.repeats();
        let source_finished = Some(&self.source_finished);
        let PreparedTrack {
            timeline,
            queued_source,
        } = match entry {
            PlaylistEntry::File { path, .. } => {
                append_file(&sink, path, seconds, segment, source_finished)?
            }
            PlaylistEntry::Archive {
                path,
                track,
                alternate,
            } => {
                let frame = frame_at(seconds, track.sample_rate()).min(track.frames());
                let bounds = (Some(track.frames()), Some(track.loop_frame().unwrap_or(0)));
                if let Some(spirit) = alternate {
                    let selected = spirit_world.unwrap_or_else(|| Arc::new(AtomicBool::new(false)));
                    let source = SpiritSource::open(
                        path,
                        track,
                        spirit,
                        Arc::clone(&selected),
                        looping,
                        frame,
                    )?;
                    arrangement = Some(selected);
                    Timeline::append(&sink, source, frame, bounds, segment, source_finished)
                } else if let Some((audio, timing)) = self.buffered_midi(path, track)? {
                    rendered_midi = Some(RenderedMidi {
                        path: path.clone(),
                        track: Arc::clone(track),
                        audio: Arc::clone(&audio),
                    });
                    Timeline::append_rendered(
                        &sink,
                        audio,
                        frame,
                        Some(timing),
                        segment,
                        source_finished,
                    )
                } else if track.is_packed_seihou_vorbis() {
                    let data = match &self.cached_seihou_vorbis {
                        Some(cached)
                            if cached.path == *path && Arc::ptr_eq(&cached.track, track) =>
                        {
                            Arc::clone(&cached.data)
                        }
                        _ => track
                            .read_packed_seihou_vorbis(path)?
                            .expect("packed Seihou Vorbis track"),
                    };
                    let source =
                        bgm::TrackSource::open_packed_seihou_vorbis(Arc::clone(&data), track, looping, frame)?;
                    cached_seihou_vorbis = Some(CachedSeihouVorbis {
                        path: path.clone(),
                        track: Arc::clone(track),
                        data,
                    });
                    Timeline::append(&sink, source, frame, bounds, segment, source_finished)
                } else {
                    let source = bgm::TrackSource::open_at(path, track, looping, frame)?;
                    Timeline::append(&sink, source, frame, bounds, segment, source_finished)
                }
            }
            PlaylistEntry::Pc98 { path, score } => {
                let renderer = segment.options.pc98_renderer;
                let audio = match &self.rendered_pmd {
                    Some(cached)
                        if cached.renderer == renderer
                            && Arc::ptr_eq(&cached.data, &score.data)
                            && cached.audio.progress.error().is_none() =>
                    {
                        Arc::clone(&cached.audio)
                    }
                    _ => {
                        let sample_dir = std::path::absolute(path)?;
                        let sample_dir = sample_dir.parent().unwrap();
                        pmd::start(renderer, score, sample_dir)?
                    }
                };
                let frame = frame_at(seconds, pmd::RATE).min(audio.progress.seek_limit());
                rendered_pmd = Some(RenderedPmd {
                    renderer,
                    data: Arc::clone(&score.data),
                    audio: Arc::clone(&audio),
                });
                Timeline::append_rendered(&sink, audio, frame, None, segment, source_finished)
            }
        };
        self.stream_handle.play_raw(output)?;
        self.stop();
        self.rendered_pmd = rendered_pmd;
        self.rendered_midi = rendered_midi;
        self.cached_seihou_vorbis = cached_seihou_vorbis;
        if !paused {
            sink.play();
        }
        self.sink = Some(sink);
        self.playback = Some(Playback {
            entry: entry.clone(),
            timeline,
            spirit_world: arrangement,
            _queued_source: queued_source,
        });
        Ok(())
    }

    fn buffered_midi(
        &self,
        path: &Arc<Path>,
        track: &Arc<Track>,
    ) -> std::io::Result<Option<(Arc<pmd::Rendered>, pmd::Timing)>> {
        if !track.is_midi() {
            return Ok(None);
        }
        let timing = pmd::Timing {
            frames: track.frames(),
            loop_frame: Some(track.loop_frame().unwrap_or(0)),
        };
        if let Some(rendered) = &self.rendered_midi {
            if rendered.path == *path
                && Arc::ptr_eq(&rendered.track, track)
                && rendered.audio.progress.error().is_none()
            {
                return Ok(Some((Arc::clone(&rendered.audio), timing)));
            }
        }
        let audio =
            pmd::buffer_source(|| bgm::TrackSource::open_at(path, track, false, 0), timing)?;
        Ok(audio.map(|audio| (audio, timing)))
    }

    pub fn timeline(&self) -> Option<&Timeline> {
        self.playback.as_ref().map(|playback| &playback.timeline)
    }

    pub fn spirit_world(&self) -> Option<bool> {
        Some(
            self.playback
                .as_ref()?
                .spirit_world
                .as_ref()?
                .load(Ordering::Relaxed),
        )
    }

    pub fn set_spirit_world(&self, enabled: bool) {
        if let Some(selected) = self
            .playback
            .as_ref()
            .and_then(|playback| playback.spirit_world.as_ref())
        {
            selected.store(enabled, Ordering::Relaxed);
        }
    }

    pub fn seek(&mut self, seconds: f64) -> Result<(), Box<dyn std::error::Error>> {
        if let Some(playback) = &self.playback {
            self.start(
                &playback.entry.clone(),
                Segment {
                    pass: playback.timeline.cursor().1,
                    ..playback.timeline.segment
                },
                seconds,
                playback.spirit_world.clone(),
                self.is_paused(),
            )?;
        }
        Ok(())
    }

    pub fn set_options(&mut self, options: PlayOptions) -> Result<(), Box<dyn std::error::Error>> {
        if let Some(playback) = &self.playback {
            let current = playback.timeline.segment.options;
            let options = options.for_entry(&playback.entry);
            if current != options && self.is_active() {
                // A fresh renderer has no buffered audio to seek into.
                let (frame, pass) = if current.pc98_renderer == options.pc98_renderer {
                    playback.timeline.cursor()
                } else {
                    (0, 0)
                };
                self.start(
                    &playback.entry.clone(),
                    Segment {
                        options,
                        pass: options.clamp_pass(pass),
                    },
                    playback.timeline.seconds(frame),
                    playback.spirit_world.clone(),
                    self.is_paused(),
                )?;
            }
        }
        Ok(())
    }

    pub fn set_volume(&mut self, volume: f32) {
        self.volume = volume;
        if let Some(sink) = &self.sink {
            sink.set_volume(volume);
        }
    }

    pub fn is_active(&self) -> bool {
        self.sink.as_ref().is_some_and(|sink| !sink.empty())
    }

    pub fn is_paused(&self) -> bool {
        self.sink.as_ref().is_some_and(Sink::is_paused)
    }

    pub fn pause(&self) {
        if let Some(sink) = &self.sink {
            sink.pause();
        }
    }

    pub fn resume(&self) {
        if let Some(sink) = &self.sink {
            sink.play();
        }
    }

    pub fn stop(&mut self) {
        if let Some(sink) = self.sink.take() {
            sink.stop();
        }
        self.playback = None;
        self.rendered_pmd = None;
        self.rendered_midi = None;
        self.cached_seihou_vorbis = None;
    }
}

struct Playback {
    entry: PlaylistEntry,
    timeline: Timeline,
    spirit_world: Option<Arc<AtomicBool>>,
    _queued_source: Arc<dyn Send + Sync>,
}

struct PreparedTrack {
    timeline: Timeline,
    queued_source: Arc<dyn Send + Sync>,
}

#[derive(Clone)]
pub struct Timeline {
    samples_read: Arc<AtomicU64>,
    channels: u16,
    sample_rate: u32,
    start_frame: u64,
    total_frames: Option<u64>,
    loop_frame: Option<u64>,
    buffered: Option<Arc<pmd::Progress>>,
    segment: Segment,
}

impl Timeline {
    pub(crate) fn has_position(&self, position: &Arc<AtomicU64>) -> bool {
        Arc::ptr_eq(&self.samples_read, position)
    }

    #[cfg(test)]
    pub(crate) fn shares_position_with(&self, other: &Self) -> bool {
        self.has_position(&other.samples_read)
    }

    fn append(
        sink: &Sink,
        source: impl Source<Item = i16> + Send + 'static,
        start_frame: u64,
        bounds: (Option<u64>, Option<u64>),
        segment: Segment,
        source_finished: Option<&SourceFinished>,
    ) -> PreparedTrack {
        let timeline = Self {
            samples_read: Arc::new(AtomicU64::new(0)),
            channels: source.channels(),
            sample_rate: source.sample_rate(),
            start_frame,
            total_frames: bounds.0,
            loop_frame: bounds.1,
            buffered: None,
            segment,
        };
        timeline.attach(sink, source, source_finished)
    }

    fn append_rendered(
        sink: &Sink,
        audio: Arc<pmd::Rendered>,
        frame: u64,
        timing: Option<pmd::Timing>,
        segment: Segment,
        source_finished: Option<&SourceFinished>,
    ) -> PreparedTrack {
        let timeline = Self {
            samples_read: Arc::new(AtomicU64::new(0)),
            channels: 2,
            sample_rate: pmd::RATE,
            start_frame: frame,
            total_frames: timing.map(|timing| timing.frames),
            loop_frame: timing.and_then(|timing| timing.loop_frame),
            buffered: Some(Arc::clone(&audio.progress)),
            segment,
        };
        let lookahead = if timing.is_none() && segment.options.passes.is_some() {
            frame_at(segment.options.fade_seconds, pmd::RATE)
        } else {
            0
        };
        let source = pmd::PmdSource::new(
            audio,
            frame,
            segment.options.repeats(),
            Arc::clone(&timeline.samples_read),
        )
        .with_lookahead(lookahead);
        timeline.attach(sink, source, source_finished)
    }

    fn attach(
        self,
        sink: &Sink,
        source: impl Source<Item = i16> + Send + 'static,
        source_finished: Option<&SourceFinished>,
    ) -> PreparedTrack {
        let initial_frame_len = source.current_frame_len();
        // The player can drop the queued decoder until the mixer pulls its first
        // sample. The mixer then owns the decoder and needs no lock for sampling.
        let queued_source = Arc::new(Mutex::new(Some(Box::new(source))));
        sink.append(TrackSource {
            timeline: self.clone(),
            source: None,
            queued_source: Some(Arc::downgrade(&queued_source)),
            initial_frame_len,
            count: 0,
            fade_frames: frame_at(self.segment.options.fade_seconds, self.sample_rate),
            schedule: self.schedule(),
            source_finished: source_finished.cloned(),
        });
        PreparedTrack {
            timeline: self,
            queued_source,
        }
    }

    fn boundaries(&self) -> (Option<u64>, Option<u64>) {
        if self.total_frames.is_some() {
            return (self.total_frames, self.loop_frame);
        }
        if let Some(audio) = &self.buffered {
            let Some(timing) = audio.timing() else {
                return (None, None);
            };
            return (Some(timing.frames), Some(timing.loop_frame.unwrap_or(0)));
        }
        (self.total_frames, self.loop_frame)
    }

    fn schedule(&self) -> Option<(u64, u64)> {
        let repeats = u64::from(self.segment.options.passes?.get() - 1);
        let (end, start) = self.boundaries();
        let (end, start) = (end?, start?);
        let length = end - start;
        let total = end.saturating_add(repeats.saturating_mul(length));
        let offset = self
            .start_frame
            .saturating_add(self.segment.pass.saturating_mul(length));
        Some((total, offset))
    }

    fn cursor(&self) -> (u64, u64) {
        let samples = self.samples_read.load(Ordering::Relaxed);
        let frame = self.start_frame + samples / u64::from(self.channels);
        match self.boundaries() {
            (Some(end), Some(start))
                if self.segment.options.repeats()
                    && end > start
                    && frame >= end
                    && samples != 0 =>
            {
                let pass = self.segment.pass + 1 + (frame - end) / (end - start);
                if self.segment.options.clamp_pass(pass) < pass {
                    (end, self.segment.options.clamp_pass(pass))
                } else {
                    (start + (frame - end) % (end - start), pass)
                }
            }
            (Some(end), _) => (frame.min(end), self.segment.pass),
            _ => (frame, self.segment.pass),
        }
    }

    pub fn position(&self) -> f64 {
        self.seconds(self.cursor().0)
    }

    pub fn duration(&self) -> Option<f64> {
        self.boundaries()
            .0
            .map(|frame| self.seconds(frame))
            .or_else(|| {
                self.buffered
                    .as_ref()?
                    .preview()
                    .map(|timing| timing.seconds())
            })
    }

    /// Elapsed and total playback time for finite playback, including repeated passes.
    pub fn finite_progress(&self) -> Option<(f64, f64)> {
        let (total, offset) = self.schedule()?;
        let elapsed_frames = offset
            .saturating_add(self.samples_read.load(Ordering::Relaxed) / u64::from(self.channels));
        Some((self.seconds(elapsed_frames.min(total)), self.seconds(total)))
    }

    pub fn loop_start(&self) -> Option<f64> {
        if !self.segment.options.repeats() {
            return None;
        }
        if self.total_frames.is_some() {
            return self.loop_frame.map(|frame| self.seconds(frame));
        }
        if let Some(audio) = &self.buffered {
            return audio
                .timing()
                .or_else(|| audio.preview())?
                .loop_frame
                .map(|frame| self.seconds(frame));
        }
        self.loop_frame.map(|frame| self.seconds(frame))
    }

    pub fn seek_limit(&self) -> Option<f64> {
        if self.total_frames.is_some() {
            return self.duration();
        }
        match &self.buffered {
            Some(audio) => Some(self.seconds(audio.seek_limit())),
            None => self.duration(),
        }
    }

    pub fn is_measuring(&self) -> bool {
        self.total_frames.is_none()
            && self
                .buffered
                .as_ref()
                .is_some_and(|audio| audio.timing().is_none())
    }

    pub fn render_error(&self) -> Option<&std::io::Error> {
        self.buffered.as_ref()?.error()
    }

    fn seconds(&self, frame: u64) -> f64 {
        frame as f64 / f64::from(self.sample_rate)
    }
}

type QueuedSource<S> = Mutex<Option<Box<S>>>;

struct TrackSource<S> {
    source: Option<Box<S>>,
    queued_source: Option<Weak<QueuedSource<S>>>,
    initial_frame_len: Option<usize>,
    timeline: Timeline,
    count: u64,
    fade_frames: u64,
    schedule: Option<(u64, u64)>,
    source_finished: Option<SourceFinished>,
}

impl<S> Drop for TrackSource<S> {
    fn drop(&mut self) {
        if let Some(notify) = &self.source_finished {
            // Rodio updates the sink's sound count before dropping an exhausted
            // source. The transport checks the identity and ignores replaced tracks.
            drop(self.source.take());
            notify(&self.timeline.samples_read);
        }
    }
}

impl<S: Iterator<Item = i16>> Iterator for TrackSource<S> {
    type Item = i16;

    fn next(&mut self) -> Option<i16> {
        let mut fade = None;
        if self.schedule.is_none()
            && self.timeline.buffered.is_some()
            && self.timeline.segment.options.passes.is_some()
        {
            self.schedule = self.timeline.schedule();
        }
        if let Some((total, offset)) = self.schedule {
            let frame = offset.saturating_add(self.count / u64::from(self.timeline.channels));
            let remaining = total.checked_sub(frame)?.checked_sub(1)?;
            fade = Some((remaining, self.fade_frames.min(total)));
        }
        if let Some(queued_source) = self.queued_source.take() {
            self.source = queued_source.upgrade()?.lock().take();
        }
        let sample = self.source.as_mut()?.next()?;
        if self.timeline.buffered.is_some() {
            // Temporary render underruns emit silence without advancing the score.
            self.count = self.timeline.samples_read.load(Ordering::Relaxed);
        } else {
            self.count += 1;
            self.timeline
                .samples_read
                .store(self.count, Ordering::Relaxed);
        }
        Some(fade.map_or(sample, |(remaining, length)| {
            fade_sample(sample, remaining, length)
        }))
    }
}

impl<S: Source<Item = i16>> Source for TrackSource<S> {
    fn current_frame_len(&self) -> Option<usize> {
        self.source
            .as_deref()
            .map_or(self.initial_frame_len, Source::current_frame_len)
    }

    fn channels(&self) -> u16 {
        self.source
            .as_deref()
            .map_or(self.timeline.channels, Source::channels)
    }

    fn sample_rate(&self) -> u32 {
        self.source
            .as_deref()
            .map_or(self.timeline.sample_rate, Source::sample_rate)
    }

    fn total_duration(&self) -> Option<Duration> {
        let (total, offset) = self.timeline.schedule()?;
        Some(Duration::from_secs_f64(
            self.timeline.seconds(total.saturating_sub(offset)),
        ))
    }
}

pub(crate) fn fade_sample(sample: i16, remaining: u64, length: u64) -> i16 {
    if remaining >= length {
        return sample;
    }
    let gain = remaining as f64 / length.saturating_sub(1).max(1) as f64;
    (f64::from(sample) * gain).round() as i16
}

pub(crate) fn frame_at(seconds: f64, rate: u32) -> u64 {
    (seconds * f64::from(rate)).round() as u64
}

fn append_file(
    sink: &Sink,
    path: &Path,
    seconds: f64,
    segment: Segment,
    source_finished: Option<&SourceFinished>,
) -> Result<PreparedTrack, Box<dyn std::error::Error>> {
    let looping = segment.options.repeats();
    // Touhou 6 uses PCM WAV files, which can jump directly to the requested frame.
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("wav"))
    {
        if let Ok(mut reader) = hound::WavReader::open(path) {
            let spec = reader.spec();
            if spec.bits_per_sample == 16 && spec.sample_format == hound::SampleFormat::Int {
                let total = reader.duration();
                let frame = frame_at(seconds, spec.sample_rate).min(u64::from(total));
                reader.seek(frame as u32)?;
                let looping = looping && total > 0;
                let source = PcmWav {
                    reader,
                    spec,
                    looping,
                };
                return Ok(Timeline::append(
                    sink,
                    source,
                    frame,
                    (Some(u64::from(total)), Some(0)),
                    segment,
                    source_finished,
                ));
            }
        }
    }
    let open = || -> Result<_, Box<dyn std::error::Error>> {
        Decoder::new(BufReader::new(File::open(path)?)).map_err(Into::into)
    };
    let mut source = Some(open()?);
    let decoder = source.as_ref().unwrap();
    let rate = decoder.sample_rate();
    let exact = segment.options.passes.is_some() && (looping || segment.options.fade_seconds > 0.0);
    let total = if exact {
        // Container durations can be missing or rounded. Count decoded frames
        // once so a finite repeat or fade ends at the actual PCM boundary.
        let channels = u64::from(decoder.channels());
        let (lower, upper) = decoder.size_hint();
        let samples = if upper == Some(lower) {
            lower
        } else {
            source.take().unwrap().count()
        } as u64;
        Some(samples / channels)
    } else {
        decoder
            .total_duration()
            .map(|duration| frame_at(duration.as_secs_f64(), rate))
    };
    let frame = frame_at(seconds, rate).min(total.unwrap_or(u64::MAX));
    if looping && total != Some(0) {
        drop(source);
        let source = Decoder::new_looped(BufReader::new(File::open(path)?))?;
        return Ok(Timeline::append(
            sink,
            skip_frames(source, frame),
            frame,
            (total, total.map(|_| 0)),
            segment,
            source_finished,
        ));
    }
    let source = match source {
        Some(source) => source,
        None => open()?,
    };
    Ok(Timeline::append(
        sink,
        skip_frames(source, frame),
        frame,
        (total, exact.then_some(0)),
        segment,
        source_finished,
    ))
}

fn skip_frames<S: Source>(mut source: S, frame: u64) -> S
where
    S::Item: rodio::Sample,
{
    let samples = (frame as usize).saturating_mul(usize::from(source.channels()));
    if samples != 0 {
        source.nth(samples - 1);
    }
    source
}

struct PcmWav<R> {
    reader: hound::WavReader<R>,
    spec: hound::WavSpec,
    looping: bool,
}

impl<R: std::io::Read + std::io::Seek> Iterator for PcmWav<R> {
    type Item = i16;
    fn next(&mut self) -> Option<Self::Item> {
        match self.reader.samples().next() {
            Some(sample) => sample.ok(),
            None if self.looping => {
                self.reader.seek(0).ok()?;
                self.reader.samples().next()?.ok()
            }
            None => None,
        }
    }
}

impl<R: std::io::Read + std::io::Seek> Source for PcmWav<R> {
    fn current_frame_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> u16 {
        self.spec.channels
    }
    fn sample_rate(&self) -> u32 {
        self.spec.sample_rate
    }
    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rodio::buffer::SamplesBuffer;

    #[cfg(windows)]
    #[test]
    #[ignore = "requires the PC-98 collection, PMDWin.dll and an audio device"]
    fn switches_pc98_renderer_only_for_pmd_tracks() {
        let folder = PathBuf::from(std::env::var_os("THBGM_TEST_PC98").unwrap()).join("GAMES");
        let mut player = Player::new_with_device(None, Arc::new(|_| {})).unwrap();
        player.set_volume(0.0);
        for game in ["th01j.hdi", "th04j.hdi"] {
            let entries = archive_playlist(&folder.join(game), None).unwrap();
            let entry = if game == "th01j.hdi" {
                &entries[0]
            } else {
                entries
                    .iter()
                    .find(|entry| entry.filename() == Some("ST01.M86"))
                    .unwrap()
            };
            player.play(entry, PlayOptions::ONCE).unwrap();
            player.pause();
            let initial = player.rendered_pmd.clone().unwrap();
            player
                .set_options(PlayOptions {
                    pc98_renderer: pmd::Renderer::PmdWin,
                    ..PlayOptions::ONCE
                })
                .unwrap();
            let current = player.rendered_pmd.clone().unwrap();
            assert_eq!(
                Arc::ptr_eq(&initial.audio, &current.audio),
                game == "th01j.hdi"
            );
            assert!(player.is_paused());
            player.seek(0.0).unwrap();
            assert!(Arc::ptr_eq(
                &current.audio,
                &player.rendered_pmd.as_ref().unwrap().audio
            ));
            player.set_options(PlayOptions::ONCE).unwrap();
            assert_eq!(
                player.rendered_pmd.as_ref().unwrap().renderer,
                pmd::Renderer::Ym2608
            );
        }
    }

    #[test]
    fn dropping_a_queued_track_releases_its_decoder_before_the_mixer_runs() {
        let (sink, mut output) = Sink::new_idle();
        let decoder = Arc::new(());
        let decoder_ref = Arc::downgrade(&decoder);
        let source = SamplesBuffer::new(1, 44100, vec![900i16; 8]).periodic_access(
            Duration::from_millis(10),
            move |_| {
                assert_eq!(Arc::strong_count(&decoder), 1);
            },
        );
        let (send, events) = std::sync::mpsc::channel();
        let finished: SourceFinished = Arc::new(move |position| {
            send.send(Arc::clone(position)).unwrap();
        });
        let prepared = Timeline::append(
            &sink,
            source,
            0,
            (Some(8), None),
            Segment {
                options: PlayOptions::ONCE,
                pass: 0,
            },
            Some(&finished),
        );
        let position = Arc::clone(&prepared.timeline.samples_read);
        assert!(decoder_ref.upgrade().is_some());
        drop(prepared);
        assert!(decoder_ref.upgrade().is_none());
        assert!(events.try_recv().is_err());
        assert_eq!(output.next(), Some(0.0));
        assert!(sink.empty());
        assert!(Arc::ptr_eq(&events.try_recv().unwrap(), &position));
    }

    #[test]
    fn pcm_wav_repeats_from_the_start_after_seeking() {
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: 44100,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut wav = std::io::Cursor::new(Vec::new());
        let mut writer = hound::WavWriter::new(&mut wav, spec).unwrap();
        for sample in [1i16, 2, 3, 4] {
            writer.write_sample(sample).unwrap();
        }
        writer.finalize().unwrap();
        wav.set_position(0);
        let mut reader = hound::WavReader::new(wav).unwrap();
        reader.seek(1).unwrap();
        let source = PcmWav {
            reader,
            spec,
            looping: true,
        };
        assert_eq!(source.take(8).collect::<Vec<_>>(), [3, 4, 1, 2, 3, 4, 1, 2]);
    }

    #[test]
    fn finite_repeats_fade_to_silence_on_the_last_stereo_frame() {
        let (sink, mut output) = Sink::new_idle();
        let source = SamplesBuffer::new(2, 4, vec![900i16; 8]).repeat_infinite();
        let PreparedTrack {
            timeline,
            queued_source: _queued_source,
        } = Timeline::append(
            &sink,
            source,
            0,
            (Some(4), Some(1)),
            Segment {
                options: PlayOptions {
                    passes: NonZeroU32::new(2),
                    fade_seconds: 1.0,
                    ..PlayOptions::ONCE
                },
                pass: 0,
            },
            None,
        );
        assert_eq!(
            output.by_ref().take(8).collect::<Vec<_>>(),
            [900.0 / 32768.0; 8]
        );
        assert_eq!(timeline.cursor(), (1, 1));
        assert_eq!(
            output.by_ref().take(6).collect::<Vec<_>>(),
            [600, 600, 300, 300, 0, 0].map(|sample| sample as f32 / 32768.0)
        );
        assert_eq!(timeline.cursor(), (4, 1));
        let _ = output.next();
        assert!(sink.empty());
    }

    #[test]
    fn seeking_in_the_final_pass_preserves_the_fade_and_repeat_budget() {
        let (sink, mut output) = Sink::new_idle();
        let source = SamplesBuffer::new(1, 4, vec![900i16; 4]).repeat_infinite();
        let PreparedTrack {
            timeline,
            queued_source: _queued_source,
        } = Timeline::append(
            &sink,
            source,
            2,
            (Some(4), Some(1)),
            Segment {
                options: PlayOptions {
                    passes: NonZeroU32::new(2),
                    fade_seconds: 1.0,
                    ..PlayOptions::ONCE
                },
                pass: 1,
            },
            None,
        );
        assert_eq!(timeline.cursor(), (2, 1));
        assert_eq!(
            output.by_ref().take(2).collect::<Vec<_>>(),
            [300.0 / 32768.0, 0.0]
        );
        let _ = output.next();
        assert!(sink.empty());
    }

    #[test]
    fn timeline_starts_at_the_seek_position_and_wraps_at_the_loop_end() {
        let (sink, mut output) = Sink::new_idle();
        let source = SamplesBuffer::new(2, 100, vec![1i16; 200]);
        let PreparedTrack {
            timeline,
            queued_source: _queued_source,
        } = Timeline::append(
            &sink,
            source,
            80,
            (Some(100), Some(30)),
            Segment {
                options: PlayOptions {
                    passes: None,
                    ..PlayOptions::ONCE
                },
                pass: 0,
            },
            None,
        );
        assert_eq!(timeline.duration(), Some(1.0));
        assert_eq!(timeline.loop_start(), Some(0.3));
        assert_eq!(timeline.position(), 0.8);

        assert_eq!(output.by_ref().take(40).count(), 40);
        assert_eq!(timeline.position(), 0.3);
        assert_eq!(output.by_ref().take(20).count(), 20);
        assert_eq!(timeline.position(), 0.4);
    }
}
