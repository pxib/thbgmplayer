use crate::bgm::{self, TrackSource};
use crate::player::{fade_sample, frame_at, PlaylistEntry};
use crate::pmd;
use byteorder::{ByteOrder, LittleEndian, ReadBytesExt, WriteBytesExt};
use rodio::{Decoder, Source};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    mpsc, Arc,
};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Format {
    #[default]
    Wav,
    Flac,
    Mp3,
    Ogg,
    Opus,
    Aac,
    Aiff,
    Alac,
    WavPack,
}

impl Format {
    pub fn label(self) -> &'static str {
        match self {
            Self::Wav => "WAV",
            Self::Flac => "FLAC",
            Self::Mp3 => "MP3",
            Self::Ogg => "OGG",
            Self::Opus => "Opus",
            Self::Aac => "AAC",
            Self::Aiff => "AIFF",
            Self::Alac => "ALAC",
            Self::WavPack => "WavPack",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Wav => "wav",
            Self::Flac => "flac",
            Self::Mp3 => "mp3",
            Self::Ogg => "ogg",
            Self::Opus => "opus",
            Self::Aac | Self::Alac => "m4a",
            Self::Aiff => "aiff",
            Self::WavPack => "wv",
        }
    }

    pub fn has_bitrate(self) -> bool {
        matches!(self, Self::Mp3 | Self::Ogg | Self::Opus | Self::Aac)
    }
}

#[derive(Clone)]
pub struct Options {
    pub pc98_renderer: pmd::Renderer,
    pub format: Format,
    pub bitrate: u16,
    pub passes: NonZeroU32,
    pub fade_seconds: f64,
    pub tags: Arc<[Tags]>,
}

#[derive(Clone, Default)]
pub struct Tags {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub track: String,
    pub genre: String,
    pub comment: String,
}

impl Tags {
    fn fields(&self) -> [(&'static str, &'static [u8; 4], &str); 6] {
        [
            ("title", b"INAM", &self.title),
            ("artist", b"IART", &self.artist),
            ("album", b"IPRD", &self.album),
            ("track", b"IPRT", &self.track),
            ("genre", b"IGNR", &self.genre),
            ("comment", b"ICMT", &self.comment),
        ]
    }

    fn write_wav(&self, path: &Path) -> io::Result<()> {
        let mut info = b"INFO".to_vec();
        for (_, id, value) in self.fields() {
            let value = value.trim();
            if value.is_empty() {
                continue;
            }
            let size = u32::try_from(value.len() + 1)
                .map_err(|_| io::Error::other("WAV tag is too large"))?;
            info.extend_from_slice(id);
            info.write_u32::<LittleEndian>(size)?;
            info.extend_from_slice(value.as_bytes());
            info.push(0);
            if size % 2 != 0 {
                info.push(0);
            }
        }
        if info.len() == 4 {
            return Ok(());
        }
        let mut file = fs::OpenOptions::new().read(true).write(true).open(path)?;
        let end = file.seek(SeekFrom::End(0))?;
        let riff_size = u32::try_from(end + info.len() as u64)
            .map_err(|_| io::Error::other("The WAV tags exceed WAV's 4 GiB limit"))?;
        file.write_all(b"LIST")?;
        file.write_u32::<LittleEndian>(info.len() as u32)?;
        file.write_all(&info)?;
        file.seek(SeekFrom::Start(4))?;
        file.write_u32::<LittleEndian>(riff_size)?;
        Ok(())
    }
}

pub enum Event {
    Progress {
        index: usize,
        name: String,
        fraction: Option<f32>,
    },
    Conflict(PathBuf, mpsc::Sender<bool>),
    Finished(Report),
}

#[derive(Default)]
pub struct Report {
    pub written: usize,
    pub skipped: usize,
    pub cancelled: bool,
    pub errors: Vec<String>,
}

pub struct Job {
    pub events: mpsc::Receiver<Event>,
    cancel: Arc<AtomicBool>,
}

impl Job {
    pub fn start(
        entries: Arc<[PlaylistEntry]>,
        folder: PathBuf,
        options: Options,
        ctx: egui::Context,
    ) -> io::Result<Self> {
        let (send, events) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        std::thread::Builder::new()
            .name("audio-export".into())
            .spawn(move || {
                let emit = |event| {
                    let _ = send.send(event);
                    ctx.request_repaint();
                };
                let report = run(&entries, &folder, options, &worker_cancel, &emit);
                emit(Event::Finished(report));
            })?;
        Ok(Self { events, cancel })
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn run(
    entries: &[PlaylistEntry],
    folder: &Path,
    options: Options,
    cancel: &AtomicBool,
    emit: &impl Fn(Event),
) -> Report {
    let mut report = Report::default();
    let folder = match folder.canonicalize().and_then(|path| {
        if path.is_dir() {
            Ok(path)
        } else {
            Err(io::Error::other("Choose an existing output folder"))
        }
    }) {
        Ok(folder) => folder,
        Err(error) => {
            report
                .errors
                .push(format!("{} — {error}", folder.display()));
            return report;
        }
    };
    let inputs: HashSet<_> = entries
        .iter()
        .flat_map(|entry| {
            let loose = match entry {
                PlaylistEntry::Archive { path, track, .. } => track.loose_audio_path(path),
                _ => None,
            };
            std::iter::once(entry.path().canonicalize())
                .chain(loose.map(|path| path.canonicalize()))
        })
        .filter_map(Result::ok)
        .map(|path| path_key(&path))
        .collect();
    let mut used = HashSet::new();
    for (index, entry) in entries.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let stem = filename_stem(entry);
        let extension = options.format.extension();
        let destination = (1..)
            .map(|number| {
                let name = if number == 1 {
                    format!("{stem}.{extension}")
                } else {
                    format!("{stem} ({number}).{extension}")
                };
                folder.join(name)
            })
            .find(|path| {
                !is_input(path, &inputs)
                    && used.insert(path.file_name().unwrap().to_string_lossy().to_lowercase())
            })
            .unwrap();
        let progress = |fraction| {
            emit(Event::Progress {
                index,
                name: entry.name().to_owned(),
                fraction,
            });
        };
        progress(None);
        match export_one(
            entry,
            &destination,
            &inputs,
            &options,
            options.tags.get(index),
            cancel,
            emit,
            progress,
        ) {
            Ok(true) => report.written += 1,
            Ok(false) => report.skipped += 1,
            Err(_) if cancel.load(Ordering::Relaxed) => break,
            Err(error) => report.errors.push(format!("{} — {error}", entry.name())),
        }
    }
    report.cancelled = cancel.load(Ordering::Relaxed);
    report
}

fn filename_stem(entry: &PlaylistEntry) -> String {
    let mut stem: String = entry
        .filename()
        .and_then(|name| Path::new(name).file_stem())
        .and_then(|stem| stem.to_str())
        .unwrap_or("Track")
        .chars()
        .take(60)
        .map(|ch| {
            if ch.is_control() || "<>:\"/\\|?*".contains(ch) {
                '_'
            } else {
                ch
            }
        })
        .collect::<String>()
        .trim_matches([' ', '.'])
        .to_owned();
    if crate::new_classic::is_index(entry.path())
        && entry
            .filename()
            .is_some_and(|name| name.starts_with("bgm2/"))
    {
        stem.push_str(" (Classic)");
    }
    let device = stem
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    if matches!(device.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ["COM", "LPT"].iter().any(|prefix| {
            device.strip_prefix(prefix).is_some_and(|n| {
                matches!(
                    n,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
        })
    {
        stem.insert(0, '_');
    }
    if stem.is_empty() {
        "Track".into()
    } else {
        stem
    }
}

fn path_key(path: &Path) -> std::ffi::OsString {
    #[cfg(windows)]
    return path.to_string_lossy().to_lowercase().into();
    #[cfg(not(windows))]
    return path.as_os_str().into();
}

fn is_input(path: &Path, inputs: &HashSet<std::ffi::OsString>) -> bool {
    inputs.contains(&path_key(path))
        || path
            .canonicalize()
            .is_ok_and(|real| inputs.contains(&path_key(&real)))
}

fn check_cancel(cancel: &AtomicBool) -> io::Result<()> {
    if cancel.load(Ordering::Relaxed) {
        Err(io::ErrorKind::Interrupted.into())
    } else {
        Ok(())
    }
}

fn confirm(path: &Path, cancel: &AtomicBool, emit: &impl Fn(Event)) -> io::Result<bool> {
    let (send, answer) = mpsc::channel();
    emit(Event::Conflict(path.to_owned(), send));
    loop {
        check_cancel(cancel)?;
        match answer.recv_timeout(Duration::from_millis(50)) {
            Ok(replace) => return Ok(replace),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(false),
        }
    }
}

fn export_one(
    entry: &PlaylistEntry,
    destination: &Path,
    inputs: &HashSet<std::ffi::OsString>,
    options: &Options,
    tags: Option<&Tags>,
    cancel: &AtomicBool,
    emit: &impl Fn(Event),
    progress: impl Fn(Option<f32>),
) -> io::Result<bool> {
    let replace = match fs::symlink_metadata(destination) {
        Ok(metadata) if metadata.is_dir() => {
            return Err(io::Error::other(format!(
                "A folder already exists at {}",
                destination.display()
            )));
        }
        Ok(_) => {
            if !confirm(destination, cancel, emit)? {
                return Ok(false);
            }
            true
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(error),
    };
    let scratch = Scratch::new(destination.parent().unwrap())?;
    let audio = Audio::prepare(entry, &scratch, cancel, options.pc98_renderer)?;
    let loop_frames = audio.frames - audio.loop_frame;
    let frames = loop_frames
        .checked_mul(u64::from(options.passes.get()))
        .and_then(|frames| frames.checked_add(audio.loop_frame))
        .ok_or_else(|| io::Error::other("Export duration is too long"))?;
    let fade = frame_at(options.fade_seconds, audio.rate).min(frames);
    let mut encoder = Encoder::new(
        &scratch,
        options.format,
        options.bitrate,
        &audio,
        frames,
        tags,
    )?;
    let mut position = 0;
    let mut last_update = Instant::now();
    progress(Some(0.0));
    let mut block = vec![0; 1024 * usize::from(audio.channels)];
    check_cancel(cancel)?;
    let mut source = audio.open(options.passes.get() > 1)?;
    for pass in 0..options.passes.get() {
        let start = if pass == 0 { 0 } else { audio.loop_frame };
        for offset in (start..audio.frames).step_by(1024) {
            check_cancel(cancel)?;
            let channels = usize::from(audio.channels);
            let frames_in_block = (audio.frames - offset).min(1024) as usize;
            let samples = &mut block[..frames_in_block * channels];
            source(samples, pass != 0 && offset == start)?;
            let end = position + frames_in_block as u64;
            let fade_start = (frames - fade).clamp(position, end);
            let first_sample = (fade_start - position) as usize * channels;
            for (frame, index) in samples[first_sample..]
                .chunks_exact_mut(channels)
                .zip(fade_start..end)
            {
                let remaining = frames - index - 1;
                for sample in frame {
                    *sample = fade_sample(*sample, remaining, fade);
                }
            }
            position = end;
            encoder.write(samples)?;
            if last_update.elapsed() >= Duration::from_millis(50) {
                progress(Some((position as f64 / frames as f64) as f32));
                last_update = Instant::now();
            }
        }
    }
    drop(source);
    encoder.finish(cancel)?;
    progress(Some(1.0));
    check_cancel(cancel)?;
    let output = scratch.path.join("output");
    if options.format == Format::Wav {
        if let Some(tags) = tags {
            tags.write_wav(&output)?;
        }
    }
    check_cancel(cancel)?;
    if !replace {
        match publish_new(&output, destination) {
            Ok(()) => return Ok(true),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        if !is_input(destination, inputs) && !confirm(destination, cancel, emit)? {
            return Ok(false);
        }
    }
    check_cancel(cancel)?;
    if is_input(destination, inputs) {
        return Err(io::Error::other("The output path is an audio source"));
    }
    fs::rename(output, destination)?;
    Ok(true)
}

struct Scratch {
    path: PathBuf,
}

impl Scratch {
    fn new(folder: &Path) -> io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = folder.join(format!(".thbgm-export-{}-{id}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self { path }),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        for file in ["pcm", "output", "ffmpeg.log"] {
            let _ = fs::remove_file(self.path.join(file));
        }
        let _ = fs::remove_dir(&self.path);
    }
}

#[cfg(not(windows))]
fn publish_new(source: &Path, destination: &Path) -> io::Result<()> {
    fs::hard_link(source, destination)
}

#[cfg(windows)]
fn publish_new(source: &Path, destination: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVE_FILE_FLAGS};

    let wide = |path: &Path| {
        path.as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>()
    };
    let source = wide(source);
    let destination = wide(destination);
    // A zero flag performs a same-volume rename and fails if the target exists.
    unsafe {
        MoveFileExW(
            PCWSTR(source.as_ptr()),
            PCWSTR(destination.as_ptr()),
            MOVE_FILE_FLAGS(0),
        )
    }
    .map_err(|error| {
        let code = error.code().0;
        if code as u32 >> 16 == 0x8007 {
            io::Error::from_raw_os_error(code & 0xffff)
        } else {
            io::Error::other(error)
        }
    })
}

enum Input<'a> {
    Archive(&'a Path, &'a bgm::Track),
    Wav(&'a Path),
    Pcm(PathBuf),
}

struct Audio<'a> {
    input: Input<'a>,
    channels: u16,
    rate: u32,
    frames: u64,
    loop_frame: u64,
}

// The second argument marks the first block of a repeated pass. Standalone
// readers seek explicitly. Archive sources already implement native looping.
type ReadSamples = Box<dyn FnMut(&mut [i16], bool) -> io::Result<()>>;

impl<'a> Audio<'a> {
    fn prepare(
        entry: &'a PlaylistEntry,
        scratch: &Scratch,
        cancel: &AtomicBool,
        renderer: pmd::Renderer,
    ) -> io::Result<Self> {
        check_cancel(cancel)?;
        let audio = match entry {
            PlaylistEntry::Archive { path, track, .. } => Self {
                input: Input::Archive(path, track),
                channels: track.channels(),
                rate: track.sample_rate(),
                frames: track.frames(),
                loop_frame: track.loop_frame().unwrap_or(0),
            },
            PlaylistEntry::File { path, .. } => {
                if let Some(reader) = pcm_wav(path) {
                    let spec = reader.spec();
                    let length = u64::from(reader.duration());
                    let (loop_frame, frames) = bgm::classic_loop(path)?.unwrap_or((0, length));
                    if frames > length {
                        return Err(io::Error::other("The loop end is beyond the WAV audio"));
                    }
                    Self {
                        input: Input::Wav(path),
                        channels: spec.channels,
                        rate: spec.sample_rate,
                        frames,
                        loop_frame,
                    }
                } else {
                    Self::spool(scratch, |writer| decode(path, writer, cancel))?
                }
            }
            PlaylistEntry::Pc98 { path, score } => Self::spool(scratch, |writer| {
                let path = std::path::absolute(path)?;
                let mut bytes = Vec::new();
                let timing = pmd::stream(renderer, score, path.parent().unwrap(), |block| {
                    check_cancel(cancel)?;
                    bytes.resize(block.len() * 2, 0);
                    LittleEndian::write_i16_into(block, &mut bytes);
                    writer.write_all(&bytes)
                })?;
                Ok((2, pmd::RATE, timing.frames, timing.loop_frame.unwrap_or(0)))
            })?,
        };
        if audio.channels == 0 || audio.rate == 0 || audio.frames <= audio.loop_frame {
            return Err(io::Error::other("The source has no playable audio frames"));
        }
        Ok(audio)
    }

    fn spool(
        scratch: &Scratch,
        decode: impl FnOnce(&mut BufWriter<File>) -> io::Result<(u16, u32, u64, u64)>,
    ) -> io::Result<Self> {
        // Decode to disk when the exact frame count isn't known beforehand.
        let pcm = scratch.path.join("pcm");
        let mut writer = BufWriter::new(File::create(&pcm)?);
        let (channels, rate, frames, loop_frame) = decode(&mut writer)?;
        writer.flush()?;
        Ok(Self {
            input: Input::Pcm(pcm),
            channels,
            rate,
            frames,
            loop_frame,
        })
    }

    fn open(&self, looping: bool) -> io::Result<ReadSamples> {
        match &self.input {
            Input::Archive(path, track) => {
                let mut source = TrackSource::open_at(path, track, looping, 0)?;
                if source.channels() != self.channels || source.sample_rate() != self.rate {
                    return Err(io::Error::other(
                        "The archive audio format changed during export",
                    ));
                }
                if let TrackSource::Pcm(mut pcm) = source {
                    return Ok(Box::new(move |block, _| pcm.read_samples(block)));
                }
                Ok(Box::new(move |block, _| {
                    for sample in block {
                        *sample = source.next().ok_or(io::ErrorKind::UnexpectedEof)?;
                    }
                    Ok(())
                }))
            }
            Input::Wav(path) => {
                let mut reader = hound::WavReader::open(path).map_err(io::Error::other)?;
                let spec = reader.spec();
                if spec.channels != self.channels
                    || spec.sample_rate != self.rate
                    || u64::from(reader.duration()) < self.frames
                {
                    return Err(io::Error::other("The WAV source changed during export"));
                }
                let loop_frame = self.loop_frame as u32;
                Ok(Box::new(move |block, restart| {
                    if restart {
                        reader.seek(loop_frame)?;
                    }
                    let mut samples = reader.samples::<i16>();
                    for sample in block {
                        *sample = samples
                            .next()
                            .ok_or(io::ErrorKind::UnexpectedEof)?
                            .map_err(io::Error::other)?;
                    }
                    Ok(())
                }))
            }
            Input::Pcm(path) => {
                let file = File::open(path)?;
                let mut reader = BufReader::new(file);
                let loop_offset = self.loop_frame * u64::from(self.channels) * 2;
                Ok(Box::new(move |block, restart| {
                    if restart {
                        reader.seek(SeekFrom::Start(loop_offset))?;
                    }
                    reader.read_i16_into::<LittleEndian>(block)
                }))
            }
        }
    }
}

fn pcm_wav(path: &Path) -> Option<hound::WavReader<BufReader<File>>> {
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("wav"))
    {
        return None;
    }
    let reader = hound::WavReader::open(path).ok()?;
    let spec = reader.spec();
    (spec.bits_per_sample == 16 && spec.sample_format == hound::SampleFormat::Int).then_some(reader)
}

fn decode(
    path: &Path,
    writer: &mut impl Write,
    cancel: &AtomicBool,
) -> io::Result<(u16, u32, u64, u64)> {
    let bounds = bgm::classic_loop(path)?;
    let mut source = Decoder::new(BufReader::new(File::open(path)?)).map_err(io::Error::other)?;
    let channels = source.channels();
    let rate = source.sample_rate();
    if channels == 0 || rate == 0 {
        return Err(io::Error::other("Invalid source audio format"));
    }
    let max_samples = bounds.map_or(u64::MAX, |(_, end)| end * u64::from(channels));
    let mut count = 0;
    while count < max_samples {
        check_cancel(cancel)?;
        for _ in 0..(max_samples - count).min(4096) {
            let Some(sample) = source.next() else {
                if bounds.is_some() || count % u64::from(channels) != 0 {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
                return Ok((channels, rate, count / u64::from(channels), 0));
            };
            if source.channels() != channels || source.sample_rate() != rate {
                return Err(io::Error::other(
                    "The source changes its audio format mid-track",
                ));
            }
            writer.write_i16::<LittleEndian>(sample)?;
            count += 1;
        }
    }
    let (start, end) = bounds.unwrap();
    Ok((channels, rate, end, start))
}

enum Encoder {
    Wav(hound::WavWriter<BufWriter<File>>),
    External(Flac),
}

impl Encoder {
    fn new(
        scratch: &Scratch,
        format: Format,
        bitrate: u16,
        audio: &Audio<'_>,
        frames: u64,
        tags: Option<&Tags>,
    ) -> io::Result<Self> {
        let output = scratch.path.join("output");
        if format == Format::Wav {
            let max_frames = u64::from(u32::MAX - 60) / (u64::from(audio.channels) * 2);
            if frames > max_frames {
                return Err(io::Error::other(
                    "The export exceeds WAV's 4 GiB limit. Use FLAC or reduce the loop count.",
                ));
            }
            let spec = hound::WavSpec {
                channels: audio.channels,
                sample_rate: audio.rate,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            };
            return Ok(Self::Wav(
                hound::WavWriter::create(output, spec).map_err(io::Error::other)?,
            ));
        }
        if format == Format::Flac
            && (audio.channels > 8 || audio.rate > 1_048_575 || frames >= 1 << 36)
        {
            return Err(io::Error::other(
                "The export exceeds FLAC's audio format limits",
            ));
        }
        let (codec, muxer) = match format {
            Format::Wav => unreachable!(),
            Format::Flac => ("flac", "flac"),
            Format::Mp3 => ("libmp3lame", "mp3"),
            Format::Ogg => ("libvorbis", "ogg"),
            Format::Opus => ("libopus", "opus"),
            Format::Aac => ("aac", "ipod"),
            Format::Aiff => ("pcm_s16be", "aiff"),
            Format::Alac => ("alac", "ipod"),
            Format::WavPack => ("wavpack", "wv"),
        };
        Flac::new_encoded(
            scratch,
            output,
            audio.channels,
            audio.rate,
            codec,
            muxer,
            format.has_bitrate().then_some(bitrate),
            tags,
        )
        .map(Self::External)
    }

    fn write(&mut self, samples: &[i16]) -> io::Result<()> {
        match self {
            Self::Wav(writer) => {
                let mut block = writer.get_i16_writer(samples.len() as u32);
                for &sample in samples {
                    block.write_sample(sample);
                }
                block.flush().map_err(io::Error::other)
            }
            Self::External(flac) => {
                flac.bytes.resize(samples.len() * 2, 0);
                LittleEndian::write_i16_into(samples, &mut flac.bytes);
                flac.child
                    .stdin
                    .as_mut()
                    .unwrap()
                    .write_all(&flac.bytes)
                    .map_err(|error| flac.error(error))
            }
        }
    }

    fn finish(self, cancel: &AtomicBool) -> io::Result<()> {
        match self {
            Self::Wav(writer) => writer.finalize().map_err(io::Error::other),
            Self::External(mut flac) => flac.finish(cancel),
        }
    }
}

struct Flac {
    child: Child,
    log: PathBuf,
    bytes: Vec<u8>,
}

impl Flac {
    fn new_encoded(
        scratch: &Scratch,
        output: PathBuf,
        channels: u16,
        rate: u32,
        codec: &str,
        muxer: &str,
        bitrate: Option<u16>,
        tags: Option<&Tags>,
    ) -> io::Result<Self> {
        let log = scratch.path.join("ffmpeg.log");
        let mut command = Command::new("ffmpeg");
        command
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-nostdin",
                "-n",
                "-f",
                "s16le",
            ])
            .arg("-ar")
            .arg(rate.to_string())
            .arg("-ac")
            .arg(channels.to_string())
            .args(["-i", "pipe:0", "-c:a", codec]);
        if let Some(bitrate) = bitrate {
            command.args(["-b:a", &format!("{bitrate}k")]);
        }
        if let Some(tags) = tags {
            if muxer == "aiff" {
                command.args(["-write_id3v2", "1"]);
            }
            for (key, _, value) in tags.fields() {
                if !value.trim().is_empty() {
                    command
                        .arg("-metadata")
                        .arg(format!("{key}={}", value.trim()));
                }
            }
        }
        command
            .args(["-f", muxer])
            .arg(output)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(File::create(&log)?);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000); // CREATE_NO_WINDOW
        }
        let child = command.spawn().map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                io::Error::other("Compressed audio export requires FFmpeg on PATH")
            } else {
                error
            }
        })?;
        Ok(Self {
            child,
            log,
            bytes: Vec::new(),
        })
    }

    fn error(&self, error: impl std::fmt::Display) -> io::Error {
        let mut log = String::new();
        if let Ok(file) = File::open(&self.log) {
            let _ = file.take(8192).read_to_string(&mut log);
        }
        if log.trim().is_empty() {
            io::Error::other(format!("Audio encoder failed: {error}"))
        } else {
            io::Error::other(format!("Audio encoder failed: {}", log.trim()))
        }
    }

    fn finish(&mut self, cancel: &AtomicBool) -> io::Result<()> {
        drop(self.child.stdin.take());
        loop {
            check_cancel(cancel)?;
            if let Some(status) = self.child.try_wait()? {
                return if status.success() {
                    Ok(())
                } else {
                    Err(self.error(status))
                };
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Flac {
    fn drop(&mut self) {
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::archive_playlist;

    struct Fixture(Scratch);

    impl Fixture {
        fn new() -> Self {
            Self(Scratch::new(&std::env::temp_dir()).unwrap())
        }

        fn path(&self) -> &Path {
            &self.0.path
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(self.path());
        }
    }

    fn archive(folder: &Path) -> PlaylistEntry {
        let path = folder.join("thbgm.dat");
        let mut file = File::create(&path).unwrap();
        file.write_all(b"ZWAV").unwrap();
        file.write_all(&[0; 12]).unwrap();
        for sample in [100, -100, 200, -200, 300, -300, 400, -400] {
            file.write_i16::<LittleEndian>(sample).unwrap();
        }
        drop(file);
        let mut index = [0; 52];
        index[..9].copy_from_slice(b"track.wav");
        index[16..20].copy_from_slice(&16u32.to_le_bytes());
        index[24..28].copy_from_slice(&8u32.to_le_bytes());
        index[28..32].copy_from_slice(&16u32.to_le_bytes());
        index[32..34].copy_from_slice(&1u16.to_le_bytes());
        index[34..36].copy_from_slice(&2u16.to_le_bytes());
        index[36..40].copy_from_slice(&8000u32.to_le_bytes());
        index[40..44].copy_from_slice(&32000u32.to_le_bytes());
        index[44..46].copy_from_slice(&4u16.to_le_bytes());
        index[46..48].copy_from_slice(&16u16.to_le_bytes());
        fs::write(path.with_extension("fmt"), index).unwrap();
        archive_playlist(&path, None).unwrap().remove(0)
    }

    fn options(format: Format) -> Options {
        Options {
            pc98_renderer: pmd::Renderer::default(),
            format,
            bitrate: 192,
            passes: NonZeroU32::new(2).unwrap(),
            fade_seconds: 3.0 / 8000.0,
            tags: Arc::default(),
        }
    }

    #[test]
    fn batch_wav_tags_follow_each_entry() {
        let folder = Fixture::new();
        let entry = archive(folder.path());
        let report = run(
            &[entry.clone(), entry],
            folder.path(),
            Options {
                tags: Arc::from([
                    Tags {
                        title: "First track".into(),
                        ..Tags::default()
                    },
                    Tags {
                        title: "Second track".into(),
                        ..Tags::default()
                    },
                ]),
                ..options(Format::Wav)
            },
            &AtomicBool::new(false),
            &|_| {},
        );
        assert_eq!(report.written, 2, "{:?}", report.errors);
        for (name, title) in [
            ("track.wav", "First track"),
            ("track (2).wav", "Second track"),
        ] {
            let path = folder.path().join(name);
            let bytes = fs::read(&path).unwrap();
            assert_eq!(
                LittleEndian::read_u32(&bytes[4..8]) as usize,
                bytes.len() - 8
            );
            assert!(bytes
                .windows(title.len())
                .any(|window| window == title.as_bytes()));
            let reader = hound::WavReader::open(path).unwrap();
            assert_eq!(reader.duration(), 6);
        }
    }

    #[test]
    #[ignore = "requires FFmpeg and FFprobe on PATH"]
    fn exported_tags_round_trip_in_all_formats() {
        let folder = Fixture::new();
        let source = folder.path().join("source.wav");
        let mut writer = hound::WavWriter::create(
            &source,
            hound::WavSpec {
                channels: 2,
                sample_rate: 48_000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )
        .unwrap();
        for _ in 0..9600 {
            writer.write_sample(0i16).unwrap();
        }
        writer.finalize().unwrap();
        let tags = Tags {
            title: "東方 / Touhou".into(),
            artist: "ZUN".into(),
            album: "Soundtrack".into(),
            track: "3".into(),
            genre: "Game Soundtrack".into(),
            comment: "音楽\nMusic".into(),
        };
        let entries = [PlaylistEntry::file(source)];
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
            let destination = folder.path().join(format.label());
            fs::create_dir(&destination).unwrap();
            let report = run(
                &entries,
                &destination,
                Options {
                    tags: Arc::from([tags.clone()]),
                    ..options(format)
                },
                &AtomicBool::new(false),
                &|_| {},
            );
            assert_eq!(report.written, 1, "{}: {:?}", format.label(), report.errors);
            let output = Command::new("ffprobe")
                .args([
                    "-v",
                    "error",
                    "-show_format",
                    "-show_streams",
                    "-of",
                    "json",
                ])
                .arg(destination.join(format!("source.{}", format.extension())))
                .output()
                .unwrap();
            assert!(output.status.success());
            let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
            for (key, _, expected) in tags.fields() {
                let actual = [&json["format"]["tags"], &json["streams"][0]["tags"]]
                    .into_iter()
                    .filter_map(|value| value.as_object())
                    .find_map(|map| map.iter().find(|(name, _)| name.eq_ignore_ascii_case(key)))
                    .and_then(|(_, value)| value.as_str());
                assert_eq!(actual, Some(expected), "{} {key}: {json}", format.label());
            }
        }
    }

    #[test]
    #[ignore = "requires THBGM_TEST_TH06NC pointing to the installed game folder"]
    fn exports_new_classic_and_classic_opus_tracks() {
        let game = PathBuf::from(std::env::var_os("THBGM_TEST_TH06NC").unwrap());
        let index = bgm::find_bgm_archive(&game).unwrap().unwrap();
        let playlist = archive_playlist(&index, None).unwrap();
        let entries = [playlist[2].clone(), playlist[20].clone()];
        let folder = Fixture::new();
        let report = run(
            &entries,
            folder.path(),
            Options {
                fade_seconds: 0.0,
                ..options(Format::Wav)
            },
            &AtomicBool::new(false),
            &|_| {},
        );
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(report.written, 2);
        for (entry, name) in entries.iter().zip(["th06_03.wav", "th06_03 (Classic).wav"]) {
            let PlaylistEntry::Archive { track, .. } = entry else {
                panic!("Expected a New Classic archive track");
            };
            let output = hound::WavReader::open(folder.path().join(name)).unwrap();
            assert_eq!(output.spec().sample_rate, 48_000);
            assert_eq!(output.spec().channels, 2);
            assert_eq!(
                u64::from(output.duration()),
                2 * track.frames() - track.loop_frame().unwrap()
            );
        }
    }

    #[test]
    #[ignore = "requires THBGM_TEST_COLLECTION with Touhou 6 and a MIDI instrument bank"]
    fn exports_original_touhou_midi_with_native_loop() {
        let root = PathBuf::from(std::env::var_os("THBGM_TEST_COLLECTION").unwrap());
        let game = fs::read_dir(root)
            .unwrap()
            .flatten()
            .find(|entry| entry.file_name().to_string_lossy().starts_with("Touhou 6 "))
            .unwrap()
            .path();
        let archive = bgm::midi_archive(&game).unwrap();
        let playlist = archive_playlist(&archive, None).unwrap();
        let entry = &playlist[0];
        let PlaylistEntry::Archive { track, .. } = entry else {
            panic!("Expected a MIDI archive track")
        };
        let folder = Fixture::new();
        let report = run(
            std::slice::from_ref(entry),
            folder.path(),
            options(Format::Wav),
            &AtomicBool::new(false),
            &|_| {},
        );
        assert_eq!(report.written, 1, "{:?}", report.errors);
        let mut output = hound::WavReader::open(folder.path().join("th06_01.wav")).unwrap();
        assert_eq!(
            u64::from(output.duration()),
            2 * track.frames() - track.loop_frame().unwrap()
        );
        assert!(output.samples::<i16>().any(|sample| sample.unwrap() != 0));
    }

    #[test]
    fn exports_the_intro_once_and_fades_the_final_stereo_frames() {
        let folder = Fixture::new();
        let entry = archive(folder.path());
        let report = run(
            &[entry],
            folder.path(),
            options(Format::Wav),
            &AtomicBool::new(false),
            &|_| {},
        );
        assert_eq!(report.written, 1, "{:?}", report.errors);
        let wav = hound::WavReader::open(folder.path().join("track.wav")).unwrap();
        assert_eq!(wav.spec().sample_rate, 8000);
        assert_eq!(
            wav.into_samples::<i16>()
                .collect::<Result<Vec<_>, _>>()
                .unwrap(),
            [100, -100, 200, -200, 300, -300, 400, -400, 150, -150, 0, 0]
        );
    }

    #[test]
    fn batch_requires_confirmation_and_preserves_existing_files_when_cancelled() {
        let folder = Fixture::new();
        let entry = archive(folder.path());
        let output = folder.path().join("track.wav");
        fs::write(&output, b"existing").unwrap();
        let report = run(
            &[entry.clone(), entry.clone()],
            folder.path(),
            options(Format::Wav),
            &AtomicBool::new(false),
            &|event| {
                if let Event::Conflict(path, reply) = event {
                    assert!(path.ends_with("track.wav"));
                    reply.send(false).unwrap();
                }
            },
        );
        assert_eq!(
            (report.written, report.skipped),
            (1, 1),
            "{:?}",
            report.errors
        );
        assert_eq!(fs::read(&output).unwrap(), b"existing");
        assert!(folder.path().join("track (2).wav").exists());

        let cancel = AtomicBool::new(false);
        let report = run(
            std::slice::from_ref(&entry),
            folder.path(),
            options(Format::Wav),
            &cancel,
            &|event| match event {
                Event::Conflict(_, reply) => reply.send(true).unwrap(),
                Event::Progress {
                    fraction: Some(0.0),
                    ..
                } => cancel.store(true, Ordering::Relaxed),
                _ => {}
            },
        );
        assert!(report.cancelled);
        assert_eq!(fs::read(&output).unwrap(), b"existing");
        assert!(fs::read_dir(folder.path())
            .unwrap()
            .all(|entry| !entry.unwrap().path().is_dir()));

        let report = run(
            &[entry],
            folder.path(),
            options(Format::Wav),
            &AtomicBool::new(false),
            &|event| {
                if let Event::Conflict(_, reply) = event {
                    reply.send(true).unwrap();
                }
            },
        );
        assert_eq!(report.written, 1, "{:?}", report.errors);
        assert!(hound::WavReader::open(&output).is_ok());
    }

    #[test]
    fn protects_a_file_created_while_encoding() {
        let folder = Fixture::new();
        let output = folder.path().join("track.wav");
        let report = run(
            &[archive(folder.path())],
            folder.path(),
            options(Format::Wav),
            &AtomicBool::new(false),
            &|event| match event {
                Event::Progress {
                    fraction: Some(1.0),
                    ..
                } => {
                    fs::write(&output, b"created during export").unwrap();
                }
                Event::Conflict(_, reply) => reply.send(false).unwrap(),
                _ => {}
            },
        );
        assert_eq!(
            (report.written, report.skipped),
            (0, 1),
            "{:?}",
            report.errors
        );
        assert_eq!(fs::read(output).unwrap(), b"created during export");
    }

    #[test]
    fn uses_touhou_6_sidecar_bounds_and_keeps_the_source_wav() {
        let folder = Fixture::new();
        let path = folder.path().join("th06_01.wav");
        let mut wav = hound::WavWriter::create(
            &path,
            hound::WavSpec {
                channels: 1,
                sample_rate: 8000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )
        .unwrap();
        for sample in [10i16, 20, 30, 40] {
            wav.write_sample(sample).unwrap();
        }
        wav.finalize().unwrap();
        let original = fs::read(&path).unwrap();
        fs::write(path.with_extension("pos"), [1, 0, 0, 0, 3, 0, 0, 0]).unwrap();
        let report = run(
            &[PlaylistEntry::file(path.clone())],
            folder.path(),
            Options {
                fade_seconds: 0.0,
                ..options(Format::Wav)
            },
            &AtomicBool::new(false),
            &|_| {},
        );
        assert_eq!(report.written, 1, "{:?}", report.errors);
        assert_eq!(fs::read(path).unwrap(), original);
        let exported = hound::WavReader::open(folder.path().join("th06_01 (2).wav")).unwrap();
        assert_eq!(
            exported
                .into_samples::<i16>()
                .collect::<Result<Vec<_>, _>>()
                .unwrap(),
            [10, 20, 30, 20, 30]
        );
    }

    #[test]
    #[ignore = "requires FFmpeg on PATH"]
    fn flac_round_trips_the_exported_pcm() {
        let folder = Fixture::new();
        let report = run(
            &[archive(folder.path())],
            folder.path(),
            options(Format::Flac),
            &AtomicBool::new(false),
            &|_| {},
        );
        assert_eq!(report.written, 1, "{:?}", report.errors);
        let flac = Decoder::new(BufReader::new(
            File::open(folder.path().join("track.flac")).unwrap(),
        ))
        .unwrap();
        assert_eq!(flac.sample_rate(), 8000);
        assert_eq!(
            flac.collect::<Vec<_>>(),
            [100, -100, 200, -200, 300, -300, 400, -400, 150, -150, 0, 0]
        );
    }

    #[test]
    #[ignore = "requires the THBGM_TEST_COLLECTION folder with Touhou 6"]
    fn reads_native_touhou_6_loop_points_from_game_data() {
        let collection = PathBuf::from(std::env::var_os("THBGM_TEST_COLLECTION").unwrap());
        let library = bgm::scan_library(&collection).unwrap();
        let path = library
            .games
            .iter()
            .map(|folder| folder.join("bgm/th06_01.wav"))
            .find(|path| path.is_file() && !path.with_extension("pos").exists())
            .expect("Find a Touhou 6 installation without a .pos sidecar");
        let (start, end) = bgm::classic_loop(&path).unwrap().unwrap();
        let reader = hound::WavReader::open(path).unwrap();
        assert!(start > 0 && end <= u64::from(reader.duration()));
    }

    #[test]
    #[ignore = "requires the original Touhou 1 HDI image"]
    fn exports_touhou_1_looped_audio() {
        let root = PathBuf::from(std::env::var_os("THBGM_TEST_PC98").unwrap());
        let entries = archive_playlist(&root.join("GAMES/th01j.hdi"), None).unwrap();
        assert_eq!(entries.len(), 16);
        for entry in &entries {
            let PlaylistEntry::Pc98 { score, .. } = entry else {
                unreachable!()
            };
            let song = crate::mdrv::Song::load(&score.data)
                .unwrap_or_else(|error| panic!("{}: {error}", score.name));
            assert!(
                song.timing().frames > u64::from(pmd::RATE),
                "{}",
                score.name
            );
        }
        let entry = entries[0].clone();
        let PlaylistEntry::Pc98 { score, .. } = &entry else {
            unreachable!()
        };
        let timing = crate::mdrv::Song::load(&score.data).unwrap().timing();
        let folder = Fixture::new();
        let report = run(
            &[entry],
            folder.path(),
            Options {
                fade_seconds: 0.5,
                ..options(Format::Wav)
            },
            &AtomicBool::new(false),
            &|_| {},
        );
        assert_eq!(report.written, 1, "{:?}", report.errors);
        let mut reader = hound::WavReader::open(folder.path().join("REIMU.wav")).unwrap();
        assert_eq!(
            u64::from(reader.duration()),
            timing.frames * 2 - timing.loop_frame.unwrap()
        );
        assert!(reader
            .samples::<i16>()
            .take(pmd::RATE as usize)
            .any(|sample| sample.unwrap().unsigned_abs() > 500));
        reader.seek(reader.duration() - 1).unwrap();
        assert_eq!(
            reader
                .samples::<i16>()
                .collect::<Result<Vec<_>, _>>()
                .unwrap(),
            [0, 0]
        );
    }

    #[test]
    #[ignore = "requires the PC-98 collection"]
    fn exports_pc98_pmd_to_wav() {
        check_pc98_export(pmd::Renderer::Ym2608);
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires the PC-98 collection and PMDWin.dll"]
    fn exports_pc98_pmdwin_to_wav() {
        check_pc98_export(pmd::Renderer::PmdWin);
    }

    fn check_pc98_export(renderer: pmd::Renderer) {
        let library = PathBuf::from(std::env::var_os("THBGM_TEST_PC98").unwrap());
        let path = bgm::scan_library(&library)
            .unwrap()
            .games
            .into_iter()
            .find(|path| path.ends_with("th04j.hdi"))
            .unwrap();
        let entry = archive_playlist(&path, None)
            .unwrap()
            .into_iter()
            .find(|entry| entry.filename() == Some("ST01.M86"))
            .unwrap();
        let PlaylistEntry::Pc98 { score, .. } = &entry else {
            unreachable!()
        };
        let mut head = Vec::new();
        let timing = match renderer {
            pmd::Renderer::Ym2608 => pmd::timing(score).unwrap(),
            pmd::Renderer::PmdWin => {
                pmd::stream(renderer, score, path.parent().unwrap(), |samples| {
                    if head.len() < 44100 {
                        head.extend_from_slice(samples);
                    }
                    Ok(())
                })
                .unwrap()
            }
        };
        let folder = Fixture::new();
        let report = run(
            &[entry],
            folder.path(),
            Options {
                pc98_renderer: renderer,
                fade_seconds: 0.5,
                ..options(Format::Wav)
            },
            &AtomicBool::new(false),
            &|_| {},
        );
        assert_eq!(report.written, 1, "{:?}", report.errors);
        let mut reader = hound::WavReader::open(folder.path().join("ST01.wav")).unwrap();
        if renderer == pmd::Renderer::PmdWin {
            assert!(head.iter().any(|&x| x != 0));
            assert_eq!(
                reader
                    .samples::<i16>()
                    .take(head.len())
                    .collect::<Result<Vec<_>, _>>()
                    .unwrap(),
                head
            );
        }
        let target = timing.frames * 2 - timing.loop_frame.unwrap();
        assert_eq!(u64::from(reader.duration()), target);
        reader.seek(reader.duration() - 1).unwrap();
        assert_eq!(
            reader
                .samples::<i16>()
                .collect::<Result<Vec<_>, _>>()
                .unwrap(),
            [0, 0]
        );
    }
}
