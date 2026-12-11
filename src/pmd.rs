use crate::pc98::Score;
use byteorder::{ByteOrder, LittleEndian};
use rodio::Source;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, Mutex, OnceLock,
};
use std::time::Duration;
use std::{io, path::Path, sync::mpsc};

pub const RATE: u32 = 44_100;
const CHUNK_FRAMES: usize = 2048;
const CHUNK_SAMPLES: usize = CHUNK_FRAMES * 2;
const CHUNK_BYTES: usize = CHUNK_SAMPLES * 2;
// Keep eight render chunks (about 370 ms) in RAM for immediate playback.
const MEMORY_BYTES: usize = 8 * CHUNK_BYTES;

#[derive(Clone, Copy, Debug)]
pub struct Timing {
    pub frames: u64,
    pub loop_frame: Option<u64>,
}

impl Timing {
    pub fn seconds(&self) -> f64 {
        self.frames as f64 / f64::from(RATE)
    }
}

#[derive(Default)]
pub struct Rendered {
    pcm: Mutex<PcmCache>,
    pub progress: Arc<Progress>,
}

impl Rendered {
    fn new(score: &Score) -> Self {
        Self {
            pcm: Mutex::default(),
            progress: Arc::new(Progress {
                preview: Arc::clone(&score.preview),
                ..Progress::default()
            }),
        }
    }

    fn push(&self, samples: &[i16]) -> io::Result<()> {
        let mut bytes = [0; CHUNK_BYTES];
        let bytes = &mut bytes[..samples.len() * 2];
        LittleEndian::write_i16_into(samples, bytes);
        let mut pcm = self.pcm.lock().unwrap();
        let offset = self.progress.buffered_frames.load(Ordering::Relaxed) as usize * 4;
        pcm.write(offset, bytes)?;
        self.progress
            .buffered_frames
            .store((offset + bytes.len()) as u64 / 4, Ordering::Release);
        Ok(())
    }

    fn read_chunk(&self, start: usize, bytes: &mut [u8; CHUNK_BYTES]) -> io::Result<usize> {
        let end = self.progress.buffered_frames.load(Ordering::Acquire) as usize * 2;
        let samples = end.saturating_sub(start).min(CHUNK_SAMPLES);
        if samples != 0 {
            self.pcm
                .lock()
                .unwrap()
                .read(start * 2, &mut bytes[..samples * 2])?;
        }
        Ok(samples)
    }

    fn finish(&self, result: io::Result<Timing>) {
        let timing = result.unwrap_or_else(|error| {
            let _ = self.progress.error.set(error);
            Timing {
                frames: self.progress.buffered_frames.load(Ordering::Acquire),
                loop_frame: None,
            }
        });
        let _ = self.progress.timing.set(timing);
    }
}

#[derive(Default)]
struct PcmCache {
    // Keep startup audio in memory and spill the rest to retain random access.
    head: Vec<u8>,
    tail: Option<File>,
}

impl PcmCache {
    fn write(&mut self, offset: usize, bytes: &[u8]) -> io::Result<()> {
        let head = MEMORY_BYTES.saturating_sub(offset).min(bytes.len());
        self.head.extend_from_slice(&bytes[..head]);
        if head < bytes.len() {
            if self.tail.is_none() {
                self.tail = Some(Self::open_tail()?);
            }
            let tail = self.tail.as_mut().unwrap();
            tail.seek(SeekFrom::Start((offset + head - MEMORY_BYTES) as u64))?;
            tail.write_all(&bytes[head..])?;
        }
        Ok(())
    }

    fn read(&mut self, offset: usize, bytes: &mut [u8]) -> io::Result<()> {
        let head = MEMORY_BYTES.saturating_sub(offset).min(bytes.len());
        if head != 0 {
            bytes[..head].copy_from_slice(&self.head[offset..offset + head]);
        }
        if head < bytes.len() {
            let tail = self.tail.as_mut().ok_or(io::ErrorKind::UnexpectedEof)?;
            tail.seek(SeekFrom::Start((offset + head - MEMORY_BYTES) as u64))?;
            tail.read_exact(&mut bytes[head..])?;
        }
        Ok(())
    }

    fn open_tail() -> io::Result<File> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mut options = OpenOptions::new();
        options.read(true).write(true).create_new(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows::Win32::Storage::FileSystem::FILE_FLAG_DELETE_ON_CLOSE;
            options.custom_flags(FILE_FLAG_DELETE_ON_CLOSE.0);
        }
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("thbgm-{}-{id}.pcm", std::process::id()));
            match options.open(&path) {
                Ok(file) => {
                    #[cfg(not(windows))]
                    std::fs::remove_file(path)?;
                    return Ok(file);
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
    }
}

#[derive(Default)]
pub struct Progress {
    timing: OnceLock<Timing>,
    error: OnceLock<io::Error>,
    preview: Arc<OnceLock<Timing>>,
    buffered_frames: AtomicU64,
}

impl Progress {
    pub fn timing(&self) -> Option<Timing> {
        self.timing.get().copied()
    }

    pub fn preview(&self) -> Option<Timing> {
        self.preview.get().copied()
    }

    pub fn error(&self) -> Option<&io::Error> {
        self.error.get()
    }

    pub fn seek_limit(&self) -> u64 {
        self.timing().map_or_else(
            || {
                self.buffered_frames
                    .load(Ordering::Acquire)
                    .saturating_sub(1)
            },
            |timing| timing.frames,
        )
    }
}

pub struct PmdSource {
    audio: Arc<Rendered>,
    position: usize,
    samples_read: Arc<AtomicU64>,
    played: u64,
    looping: bool,
    chunk: Box<[u8; CHUNK_BYTES]>,
    chunk_start: usize,
    chunk_len: usize,
    silence: usize,
    lookahead: u64,
}

impl PmdSource {
    pub fn new(
        audio: Arc<Rendered>,
        frame: u64,
        looping: bool,
        samples_read: Arc<AtomicU64>,
    ) -> Self {
        Self {
            position: frame as usize * 2,
            audio,
            samples_read,
            played: 0,
            looping,
            chunk: Box::new([0; CHUNK_BYTES]),
            chunk_start: 0,
            chunk_len: 0,
            silence: 0,
            lookahead: 0,
        }
    }

    pub fn with_lookahead(mut self, frames: u64) -> Self {
        self.lookahead = frames;
        self
    }
}

impl Iterator for PmdSource {
    type Item = i16;

    fn next(&mut self) -> Option<i16> {
        if self.silence != 0 {
            self.silence -= 1;
            return Some(0);
        }
        if self.lookahead > 0
            && self.position.is_multiple_of(2)
            && self.audio.progress.timing().is_none()
            && (self.position as u64 / 2).saturating_add(self.lookahead)
                >= self.audio.progress.buffered_frames.load(Ordering::Acquire)
        {
            // Wait for enough rendered PCM to know a finite fade can still
            // start on time. Retry at a stereo frame boundary.
            self.silence = 127;
            return Some(0);
        }
        let mut offset = self.position.wrapping_sub(self.chunk_start);
        if offset >= self.chunk_len {
            if let Some(timing) = self.audio.progress.timing() {
                if self.position >= timing.frames as usize * 2 {
                    if !self.looping || timing.frames == 0 || self.audio.progress.error().is_some()
                    {
                        return None;
                    }
                    self.position = timing.loop_frame.unwrap_or(0) as usize * 2;
                    offset = self.position.wrapping_sub(self.chunk_start);
                }
            }
            if offset >= self.chunk_len {
                offset = self.position % CHUNK_SAMPLES;
                self.chunk_start = self.position - offset;
                self.chunk_len = match self.audio.read_chunk(self.chunk_start, &mut self.chunk) {
                    Ok(len) => len,
                    Err(error) => {
                        let _ = self.audio.progress.error.set(error);
                        return None;
                    }
                };
            }
        }
        if offset < self.chunk_len {
            let sample = LittleEndian::read_i16(&self.chunk[offset * 2..]);
            self.position += 1;
            self.played += 1;
            self.samples_read.store(self.played, Ordering::Relaxed);
            Some(sample)
        } else {
            // The mixer must keep moving during a temporary underrun. Retry on
            // a stereo frame boundary without counting the silence as playback.
            self.silence = 127;
            Some(0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_plays_buffered_pcm_before_timing_is_ready() {
        let audio = Arc::new(Rendered::default());
        audio.push(&[1, 2, 3, 4]).unwrap();
        let count = Arc::new(AtomicU64::new(0));
        let mut source = PmdSource::new(Arc::clone(&audio), 0, true, Arc::clone(&count));
        assert_eq!(source.by_ref().take(4).collect::<Vec<_>>(), [1, 2, 3, 4]);
        assert!(audio.progress.timing().is_none());
        assert!(source.by_ref().take(128).all(|sample| sample == 0));
        assert_eq!(count.load(Ordering::Relaxed), 4);
        assert!(audio
            .progress
            .timing
            .set(Timing {
                frames: 2,
                loop_frame: Some(1)
            })
            .is_ok());
        assert_eq!(source.take(4).collect::<Vec<_>>(), [3, 4, 3, 4]);

        let mut once = PmdSource::new(audio, 1, false, Arc::new(AtomicU64::new(0)));
        assert_eq!(once.next(), Some(3));
        assert_eq!(once.next(), Some(4));
        assert_eq!(once.next(), None);
    }

    #[test]
    fn spilled_pcm_keeps_seek_and_loop_boundaries() {
        let audio = Arc::new(Rendered::default());
        let split = (MEMORY_BYTES / 4) as u64;
        for _ in 0..MEMORY_BYTES / CHUNK_BYTES {
            audio.push(&[1; CHUNK_SAMPLES]).unwrap();
        }
        let source = |frame, looping| {
            PmdSource::new(
                Arc::clone(&audio),
                frame,
                looping,
                Arc::new(AtomicU64::new(0)),
            )
        };
        let mut live = source(split - 1, true);
        assert_eq!(live.by_ref().take(2).collect::<Vec<_>>(), [1, 1]);
        assert!(live.by_ref().take(128).all(|sample| sample == 0));
        audio.push(&[-2, 3, -4, 5]).unwrap();
        assert_eq!(audio.progress.seek_limit(), split + 1);
        assert_eq!(live.by_ref().take(4).collect::<Vec<_>>(), [-2, 3, -4, 5]);
        let pcm = audio.pcm.lock().unwrap();
        assert_eq!(pcm.head.len(), MEMORY_BYTES);
        assert_eq!(pcm.tail.as_ref().unwrap().metadata().unwrap().len(), 8);
        drop(pcm);
        audio.finish(Ok(Timing {
            frames: split + 2,
            loop_frame: Some(split - 1),
        }));
        assert_eq!(live.take(6).collect::<Vec<_>>(), [1, 1, -2, 3, -4, 5]);
        assert_eq!(source(split + 1, false).collect::<Vec<_>>(), [-4, 5]);
    }

    #[test]
    fn render_failure_does_not_loop_partial_audio() {
        let audio = Arc::new(Rendered::default());
        audio.push(&[1, -1]).unwrap();
        audio.finish(Err(io::Error::other("The PCM cache is full")));
        let source = PmdSource::new(Arc::clone(&audio), 0, true, Arc::new(AtomicU64::new(0)));
        assert_eq!(source.collect::<Vec<_>>(), [1, -1]);
        assert!(audio.progress.error().is_some());
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires the PC-98 collection and the official PMDWin DLL"]
    fn starts_pc98_tracks_while_they_are_still_rendering() {
        use crate::{bgm, pc98};
        use std::time::Instant;
        let collection = std::path::PathBuf::from(std::env::var_os("THBGM_TEST_PC98").unwrap());
        let library = bgm::scan_library(&collection).unwrap();
        let mut looping_tracks = 0;
        for (name, minimum, filename) in [
            ("th02j.hdi", 15, "BOSS1.M"),
            ("th03j.hdi", 21, "00MM.M"),
            ("th04j.hdi", 46, "ST01.M86"),
            ("th05j.hdi", 173, "ST01.M2"),
        ] {
            let path = library
                .games
                .iter()
                .find(|path| path.ends_with(name))
                .unwrap();
            let scores = pc98::load_scores(path).unwrap();
            assert!(scores.len() >= minimum, "{name}");
            let score = scores.iter().find(|score| score.name == filename).unwrap();
            let folder = path.parent().unwrap();
            let preview = DurationReader::new(folder).unwrap().timing(score).unwrap();
            let started = Instant::now();
            let audio = start(score, folder).unwrap();
            let ready = started.elapsed();
            assert!(
                audio.progress.timing().is_none(),
                "{name} had already finished rendering"
            );
            let mut source =
                PmdSource::new(Arc::clone(&audio), 0, true, Arc::new(AtomicU64::new(0)));
            assert_eq!(source.by_ref().take(CHUNK_SAMPLES).count(), CHUNK_SAMPLES);
            while audio.progress.timing().is_none() && started.elapsed() < Duration::from_secs(30) {
                std::thread::sleep(Duration::from_millis(10));
            }
            let timing = audio.progress.timing().expect("PMD render did not finish");
            assert!(timing.frames > u64::from(RATE), "{name} {filename}");
            let rendered_seconds = timing.frames as f64 / f64::from(RATE);
            assert!(
                (preview.seconds() - rendered_seconds).abs() < 1.0,
                "{name} {filename}"
            );
            if filename == "00MM.M" {
                let measured_loop = preview.loop_frame.unwrap();
                let rendered_loop = timing.loop_frame.unwrap();
                assert!(rendered_loop > u64::from(RATE) * 20);
                assert!(measured_loop.abs_diff(rendered_loop) < u64::from(RATE));
            }
            assert!(
                PmdSource::new(Arc::clone(&audio), 0, false, Arc::new(AtomicU64::new(0)))
                    .any(|sample| sample.unsigned_abs() > 64),
                "{name} {filename}"
            );
            if let Some(loop_frame) = timing.loop_frame {
                looping_tracks += 1;
                assert!(loop_frame < timing.frames);
                let count = || Arc::new(AtomicU64::new(0));
                let end = PmdSource::new(Arc::clone(&audio), timing.frames - 1, true, count());
                let beginning = PmdSource::new(audio, loop_frame, false, count());
                assert_eq!(
                    end.skip(2).take(64).collect::<Vec<_>>(),
                    beginning.take(64).collect::<Vec<_>>()
                );
            }
            println!(
                "{name}: first buffer in {ready:?}, rendered in {:?}",
                started.elapsed()
            );
        }
        assert!(looping_tracks > 0);
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires the PC-98 collection, PMDWin, and an audio device"]
    fn transport_stays_responsive_during_pc98_rendering() {
        use crate::playback::{Command, PlaybackMode, Transport};
        use crate::player::{archive_playlist, PlaylistEntry};
        let collection = std::path::PathBuf::from(std::env::var_os("THBGM_TEST_PC98").unwrap());
        let entries: Arc<[PlaylistEntry]> =
            archive_playlist(&collection.join("GAMES/th04j.hdi"), None)
                .unwrap()
                .into();
        let first = entries
            .iter()
            .position(|entry| entry.filename() == Some("ST04.M86"))
            .unwrap();
        let second = entries
            .iter()
            .position(|entry| entry.filename() == Some("ST02.M86"))
            .unwrap();
        let logo = entries
            .iter()
            .position(|entry| entry.filename() == Some("LOGO.M86"))
            .unwrap();
        let transport = Transport::new(
            egui::Context::default(),
            0,
            PlaybackMode::Loop,
            crate::playback::PlaybackSettings::default(),
            None,
            #[cfg(windows)]
            None,
        )
        .unwrap();
        transport
            .send(Command::Start(Arc::clone(&entries), first))
            .unwrap();
        transport.send(Command::Pause).unwrap();
        let paused = transport.snapshot();
        assert!(paused.paused);
        assert!(paused.timeline.unwrap().is_measuring());
        let start = std::time::Instant::now();
        let timeline = loop {
            let timeline = transport.snapshot().timeline.unwrap();
            if timeline.duration().is_some() {
                break timeline;
            }
            assert!(start.elapsed() < Duration::from_secs(2));
            std::thread::sleep(Duration::from_millis(5));
        };
        assert!(timeline.is_measuring());
        assert!(timeline.loop_start().is_some_and(|start| start > 10.0));
        let duration = timeline.duration().unwrap();
        assert!(timeline
            .seek_limit()
            .is_some_and(|limit| 0.0 < limit && limit < duration));
        transport.send(Command::Seek(duration)).unwrap();
        let timeline = transport.snapshot().timeline.unwrap();
        assert!(timeline.position() > 0.0 && timeline.position() < duration);
        transport.send(Command::Resume).unwrap();
        transport
            .send(Command::Start(Arc::clone(&entries), second))
            .unwrap();
        assert_eq!(transport.snapshot().playing.unwrap().index, second);
        assert!(transport.snapshot().timeline.unwrap().is_measuring());
        transport.send(Command::Start(entries, logo)).unwrap();
        let start = std::time::Instant::now();
        while transport.snapshot().timeline.unwrap().is_measuring() {
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(transport
            .snapshot()
            .timeline
            .unwrap()
            .loop_start()
            .is_none());
        transport.send(Command::Stop).unwrap();
        assert!(!transport.snapshot().active);
    }
}

impl Source for PmdSource {
    fn current_frame_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> u16 {
        2
    }
    fn sample_rate(&self) -> u32 {
        RATE
    }
    fn total_duration(&self) -> Option<Duration> {
        if self.looping {
            return None;
        }
        self.audio
            .progress
            .timing()
            .map(|timing| Duration::from_secs_f64(timing.frames as f64 / f64::from(RATE)))
    }
}

pub fn start(score: &Score, samples_dir: &Path) -> io::Result<Arc<Rendered>> {
    if score.is_mdt() {
        return start_mdt(score, samples_dir);
    }
    #[cfg(windows)]
    return windows_backend::start(score, samples_dir);
    #[cfg(not(windows))]
    {
        let _ = samples_dir;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "PMD playback requires PMDWin on Windows",
        ))
    }
}

#[cfg(windows)]
pub use windows_backend::DurationReader;

pub fn stream(
    score: &Score,
    samples_dir: &Path,
    write: impl FnMut(&[i16]) -> io::Result<()>,
) -> io::Result<Timing> {
    if score.is_mdt() {
        let song = crate::mdrv::Song::load(&score.data)?;
        song.render(samples_dir, CHUNK_FRAMES, write)?;
        return Ok(song.timing());
    }
    #[cfg(windows)]
    return windows_backend::stream(score, samples_dir, write);
    #[cfg(not(windows))]
    {
        let _ = samples_dir;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "PMD export requires PMDWin on Windows",
        ))
    }
}

fn start_mdt(score: &Score, samples_dir: &Path) -> io::Result<Arc<Rendered>> {
    let rendered = Arc::new(Rendered::new(score));
    let score = score.clone();
    let samples_dir = samples_dir.to_owned();
    let target = Arc::downgrade(&rendered);
    let (ready, started) = mpsc::sync_channel::<io::Result<()>>(1);
    std::thread::Builder::new()
        .name("mdt-render".into())
        .spawn(move || {
            let mut ready = Some(ready);
            let result = (|| {
                let song = crate::mdrv::Song::load(&score.data)?;
                let timing = song.timing();
                let _ = score.preview.set(timing);
                song.render(&samples_dir, CHUNK_FRAMES, |samples| {
                    let target = target.upgrade().ok_or(io::ErrorKind::Interrupted)?;
                    target.push(samples)?;
                    if let Some(ready) = ready.take() {
                        let _ = ready.send(Ok(()));
                    }
                    Ok(())
                })?;
                Ok(timing)
            })();
            if let Some(ready) = ready {
                let _ = ready.send(result.map(|_| ()));
            } else if let Some(target) = target.upgrade() {
                target.finish(result);
            }
        })?;
    started
        .recv()
        .map_err(|_| io::Error::other("MDT renderer stopped"))??;
    Ok(rendered)
}

#[cfg(windows)]
mod windows_backend {
    use super::{Rendered, Timing, CHUNK_FRAMES, RATE};
    use crate::pc98::Score;
    use std::ffi::{c_char, c_void};
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use std::ptr::NonNull;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{mpsc, Arc, Weak};
    use std::{env, fs, io};
    use windows::core::{GUID, HRESULT, PCSTR, PCWSTR};
    use windows::Win32::Foundation::{FreeLibrary, HMODULE};
    use windows::Win32::Globalization::{WideCharToMultiByte, CP_ACP, WC_NO_BEST_FIT_CHARS};
    use windows::Win32::System::LibraryLoader::{
        GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
        LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
    };

    struct Library(HMODULE);

    impl Drop for Library {
        fn drop(&mut self) {
            unsafe {
                let _ = FreeLibrary(self.0);
            }
        }
    }

    // IFMPMD as declared by PMDWin 0.52 in pcmmusdriver.h. Each worker owns
    // an instance, created through the DLL factory without COM registration.
    #[repr(C)]
    struct DriverVtable {
        query_interface: usize,
        add_ref: usize,
        release: unsafe extern "system" fn(NonNull<Driver>) -> u32,
        init: unsafe extern "system" fn(NonNull<Driver>, *mut c_char) -> bool,
        music_load: usize,
        music_load2: unsafe extern "system" fn(NonNull<Driver>, *mut u8, i32) -> i32,
        getmusicfilename: usize,
        music_start: unsafe extern "system" fn(NonNull<Driver>),
        music_stop: usize,
        getloopcount: unsafe extern "system" fn(NonNull<Driver>) -> i32,
        getlength:
            unsafe extern "system" fn(NonNull<Driver>, *mut c_char, *mut i32, *mut i32) -> bool,
        getpos: usize,
        setpos: usize,
        getpcmdata: unsafe extern "system" fn(NonNull<Driver>, *mut i16, i32),
        loadrhythmsample: usize,
        setpcmdir: usize,
        setpcmrate: unsafe extern "system" fn(NonNull<Driver>, i32),
    }

    #[repr(C)]
    struct Driver {
        vtable: *const DriverVtable,
    }

    struct Decoder {
        driver: NonNull<Driver>,
        _library: Library,
    }

    impl Decoder {
        fn vtable(&self) -> &DriverVtable {
            unsafe { &*self.driver.as_ref().vtable }
        }

        fn pcm(&self, block: &mut [i16]) -> i32 {
            unsafe {
                (self.vtable().getpcmdata)(
                    self.driver,
                    block.as_mut_ptr(),
                    (block.len() / 2) as i32,
                );
                (self.vtable().getloopcount)(self.driver)
            }
        }

        fn load(&self, score: &[u8]) -> io::Result<()> {
            let mut score = score.to_vec();
            let length = i32::try_from(score.len())
                .map_err(|_| io::Error::other("PMD score is too large"))?;
            let api = self.vtable();
            let result = unsafe { (api.music_load2)(self.driver, score.as_mut_ptr(), length) };
            if result != 0 {
                return Err(io::Error::other(format!(
                    "PMDWin could not load this score (code {result})."
                )));
            }
            unsafe {
                (api.music_start)(self.driver);
            }
            Ok(())
        }
    }

    impl Drop for Decoder {
        fn drop(&mut self) {
            unsafe {
                (self.vtable().release)(self.driver);
            }
        }
    }

    fn ansi_path(path: &Path) -> io::Result<Vec<u8>> {
        let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        let mut encoded = vec![0u8; wide.len() * 4];
        let mut replaced = false.into();
        let length = unsafe {
            WideCharToMultiByte(
                CP_ACP,
                WC_NO_BEST_FIT_CHARS,
                &wide,
                Some(&mut encoded),
                PCSTR::null(),
                Some(&mut replaced),
            )
        };
        if length <= 0 || replaced.as_bool() || length >= 240 {
            return Err(io::Error::other(
                "PMDWin requires shorter paths in the Windows system code page.",
            ));
        }

        encoded.truncate(length as usize);
        Ok(encoded)
    }

    fn open(samples_dir: &Path) -> io::Result<Decoder> {
        let path = match env::var_os("THBGM_PMDWIN_DLL") {
            Some(path) => std::path::absolute(PathBuf::from(path))?,
            None => env::current_exe()?.with_file_name("PMDWin.dll"),
        };
        if !path.is_file() {
            return Err(io::Error::new(io::ErrorKind::NotFound,
                "Install the matching PMDWin 0.52 DLL beside THBGM or set THBGM_PMDWIN_DLL to its path."));
        }
        let wide_path: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        let mut directory = ansi_path(samples_dir)?;
        let library = Library(
            unsafe {
                LoadLibraryExW(
                    PCWSTR(wide_path.as_ptr()),
                    None,
                    LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
                )
            }
            .map_err(|error| {
                io::Error::other(format!(
                    "Could not load PMDWin at {} ({error})",
                    path.display()
                ))
            })?,
        );
        let decoder = unsafe {
            let factory = GetProcAddress(library.0, PCSTR(c"pmd_CoCreateInstance".as_ptr().cast()))
                .ok_or_else(|| io::Error::other("PMDWin has no instance factory"))?;
            let factory: unsafe extern "system" fn(
                &GUID,
                *mut c_void,
                u32,
                &GUID,
                *mut *mut Driver,
            ) -> HRESULT = std::mem::transmute(factory);
            let class = GUID::from_u128(0x97C7C3F0_35D8_4304_8C1B_AA926E7AEC5C);
            let interface = GUID::from_u128(0x81977D60_9496_4F20_A3BB_19B19943DA6D);
            let mut driver = std::ptr::null_mut();
            factory(&class, std::ptr::null_mut(), 1, &interface, &mut driver).ok()?;
            let driver = NonNull::new(driver)
                .ok_or_else(|| io::Error::other("PMDWin returned no decoder"))?;
            let decoder = Decoder {
                driver,
                _library: library,
            };
            let api = decoder.vtable();
            if !(api.init)(driver, directory.as_mut_ptr().cast()) {
                return Err(io::Error::other(
                    "PMDWin could not initialize the YM2608 rhythm samples.",
                ));
            }
            (api.setpcmrate)(driver, RATE as i32);
            decoder
        };
        Ok(decoder)
    }

    pub struct DurationReader {
        decoder: Decoder,
        scratch: PathBuf,
        filename: Vec<u8>,
    }

    impl DurationReader {
        pub fn new(samples_dir: &Path) -> io::Result<Self> {
            let decoder = open(samples_dir)?;
            static NEXT: AtomicU64 = AtomicU64::new(0);
            // PMDWin's timing API takes a filename. One temporary score serves
            // the whole scan and is deleted when the scan completes or is canceled.
            loop {
                let id = NEXT.fetch_add(1, Ordering::Relaxed);
                let scratch = env::temp_dir().join(format!("thbgm-{}-{id}.m", std::process::id()));
                let filename = ansi_path(&scratch)?;
                match fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&scratch)
                {
                    Ok(_) => {
                        return Ok(Self {
                            decoder,
                            scratch,
                            filename,
                        })
                    }
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(error) => return Err(error),
                }
            }
        }

        pub fn timing(&mut self, score: &Score) -> Option<Timing> {
            if let Some(timing) = score.preview.get() {
                return Some(*timing);
            }
            fs::write(&self.scratch, &score.data).ok()?;
            let mut length = 0;
            let mut loop_length = 0;
            let measured = unsafe {
                (self.decoder.vtable().getlength)(
                    self.decoder.driver,
                    self.filename.as_mut_ptr().cast(),
                    &mut length,
                    &mut loop_length,
                )
            };
            if !measured || length <= 0 {
                return None;
            }
            let to_frames = |milliseconds| u64::from(RATE) * milliseconds as u64 / 1000;
            let timing = Timing {
                frames: to_frames(length),
                loop_frame: (0 < loop_length && loop_length <= length)
                    .then(|| to_frames(length - loop_length)),
            };
            let _ = score.preview.set(timing);
            Some(timing)
        }
    }

    impl Drop for DurationReader {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.scratch);
        }
    }

    pub fn start(score: &Score, samples_dir: &Path) -> io::Result<Arc<Rendered>> {
        let rendered = Arc::new(Rendered::new(score));
        let render_score = Arc::clone(&score.data);
        let target = Arc::downgrade(&rendered);
        let directory = samples_dir.to_owned();
        let (ready, started) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("pmd-render".into())
            .spawn(move || {
                match open(&directory).and_then(|decoder| {
                    decoder.load(&render_score)?;
                    Ok(decoder)
                }) {
                    Ok(decoder) => render(&decoder, target, ready),
                    Err(error) => {
                        let _ = ready.send(Err(error));
                    }
                }
            })?;
        // Wait for the decoder and the first small PCM buffer. The rest of
        // the score is rendered independently of the playback control thread.
        started
            .recv()
            .map_err(|_| io::Error::other("PMDWin renderer stopped"))??;
        if score.preview.get().is_none() {
            // Search results and saved playlists can start before the game
            // list has measured this score.
            let score = score.clone();
            let directory = samples_dir.to_owned();
            let _ = std::thread::Builder::new()
                .name("pmd-timing".into())
                .spawn(move || {
                    if let Ok(mut reader) = DurationReader::new(&directory) {
                        reader.timing(&score);
                    }
                });
        }
        Ok(rendered)
    }

    fn render(decoder: &Decoder, target: Weak<Rendered>, ready: mpsc::SyncSender<io::Result<()>>) {
        let mut ready = Some(ready);
        let mut chunk = Vec::with_capacity(CHUNK_FRAMES * 2);
        let result = render_pcm::<64>(decoder, |block, boundary, timing| {
            if target.strong_count() == 0 {
                return Err(io::ErrorKind::Interrupted.into());
            }
            chunk.extend_from_slice(block);
            if chunk.len() == CHUNK_FRAMES * 2 || boundary || timing.is_some() {
                let Some(target) = target.upgrade() else {
                    return Err(io::ErrorKind::Interrupted.into());
                };
                if !chunk.is_empty() {
                    target.push(&chunk)?;
                    chunk.clear();
                }
                if let Some(timing) = timing {
                    let _ = target.progress.timing.set(timing);
                }
                if let Some(sender) = ready.take() {
                    let _ = sender.send(Ok(()));
                }
            }
            Ok(())
        });
        if let Some(sender) = ready {
            let _ = sender.send(result.map(|_| ()));
        } else if let Some(target) = target.upgrade() {
            target.finish(result);
        }
    }

    pub fn stream(
        score: &Score,
        samples_dir: &Path,
        mut write: impl FnMut(&[i16]) -> io::Result<()>,
    ) -> io::Result<Timing> {
        let decoder = open(samples_dir)?;
        decoder.load(&score.data)?;
        // Measure the boundary one frame at a time, but deliver PCM in blocks.
        let mut pcm = Vec::with_capacity(CHUNK_FRAMES * 2);
        let mut measured = 0;
        render_pcm::<1>(&decoder, |block, boundary, _| {
            pcm.extend_from_slice(block);
            measured += 1;
            if measured == CHUNK_FRAMES || boundary {
                write(&pcm)?;
                pcm.clear();
                measured = 0;
            }
            Ok(())
        })
        .and_then(|timing| {
            write(&pcm)?;
            Ok(timing)
        })
    }

    fn render_pcm<const BLOCK: usize>(
        decoder: &Decoder,
        mut write: impl FnMut(&[i16], bool, Option<Timing>) -> io::Result<()>,
    ) -> io::Result<Timing> {
        const MAX_FRAMES: usize = RATE as usize * 60 * 15;
        let mut block = vec![0; BLOCK * 2];
        let mut first_loop = None;
        for frame in (0..MAX_FRAMES).step_by(BLOCK) {
            let count = decoder.pcm(&mut block);
            let timing = if count < 0 || frame + BLOCK >= MAX_FRAMES {
                Some(Timing {
                    frames: first_loop.unwrap_or(frame + BLOCK) as u64,
                    loop_frame: None,
                })
            } else if let Some(end) = first_loop.filter(|_| count >= 2) {
                Some(Timing {
                    frames: end as u64,
                    loop_frame: Some(end.saturating_sub(frame - end) as u64),
                })
            } else {
                if count == 1 && first_loop.is_none() {
                    first_loop = Some(frame);
                }
                None
            };
            let samples = if first_loop.is_none() {
                &block[..]
            } else {
                &[]
            };
            write(samples, first_loop == Some(frame), timing)?;
            if let Some(timing) = timing {
                return Ok(timing);
            }
        }
        Err(io::Error::other(
            "PMDWin did not finish rendering the score",
        ))
    }
}
