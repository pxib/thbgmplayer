#[cfg(windows)]
mod pmdwin;
mod sequence;

use crate::pc98::Score;
use crate::pcm_cache::{PcmCache, MEMORY_BYTES};
use byteorder::{ByteOrder, LittleEndian};
use rodio::Source;
use serde::{Deserialize, Serialize};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, Mutex, OnceLock,
};
use std::time::Duration;
use std::{io, path::Path, sync::mpsc};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Renderer {
    #[default]
    Ym2608,
    PmdWin,
}

pub fn pmdwin_available() -> bool {
    #[cfg(windows)]
    return pmdwin::available();
    #[cfg(not(windows))]
    false
}

pub const RATE: u32 = 44_100;
const CHUNK_FRAMES: usize = 2048;
const CHUNK_SAMPLES: usize = CHUNK_FRAMES * 2;
const CHUNK_BYTES: usize = CHUNK_SAMPLES * 2;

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

/// Buffer a source with known boundaries so its decoder can be dropped as soon
/// as it has generated the score. The mixer shares the cache across seeks.
pub(crate) fn buffer_source<S: Iterator<Item = i16> + Send + 'static>(
    open: impl FnOnce() -> io::Result<S>,
    timing: Timing,
) -> io::Result<Option<Arc<Rendered>>> {
    let Ok(pcm) = PcmCache::with_spill(timing.frames as usize * 4) else {
        return Ok(None);
    };
    let mut source = open()?;
    let rendered = Arc::new(Rendered {
        pcm: Mutex::new(pcm),
        ..Rendered::default()
    });
    let mut samples = Vec::with_capacity(CHUNK_SAMPLES);
    let read =
        move |source: &mut S, samples: &mut Vec<i16>, rendered: &Rendered| -> io::Result<bool> {
            let remaining =
                timing.frames - rendered.progress.buffered_frames.load(Ordering::Relaxed);
            let count = ((remaining * 2) as usize).min(CHUNK_SAMPLES);
            samples.clear();
            samples.extend(source.take(count));
            if samples.len() != count {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            rendered.push(samples)?;
            Ok(count as u64 == remaining * 2)
        };
    // Queue half the memory head before playback starts to absorb scheduling
    // delays without blocking the mixer on synthesis.
    for _ in 0..MEMORY_BYTES / CHUNK_BYTES / 2 {
        if read(&mut source, &mut samples, &rendered)? {
            rendered.finish(Ok(timing));
            return Ok(Some(rendered));
        }
    }
    let target = Arc::downgrade(&rendered);
    std::thread::Builder::new()
        .name("midi-render".into())
        .spawn(move || {
            while let Some(rendered) = target.upgrade() {
                match read(&mut source, &mut samples, &rendered) {
                    Ok(false) => {}
                    Ok(true) => {
                        rendered.finish(Ok(timing));
                        break;
                    }
                    Err(error) => {
                        rendered.finish(Err(error));
                        break;
                    }
                }
            }
        })?;
    Ok(Some(rendered))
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

pub fn timing(score: &Score) -> io::Result<Timing> {
    if let Some(&timing) = score.preview.get() {
        return Ok(timing);
    }
    let timing = if score.is_mdt() {
        crate::mdrv::Song::load(&score.data)?.timing()
    } else {
        sequence::measure(&score.data)?
    };
    let _ = score.preview.set(timing);
    Ok(timing)
}

pub fn stream(
    renderer: Renderer,
    score: &Score,
    samples_dir: &Path,
    write: impl FnMut(&[i16]) -> io::Result<()>,
) -> io::Result<Timing> {
    if score.is_mdt() {
        let song = crate::mdrv::Song::load(&score.data)?;
        let _ = score.preview.set(song.timing());
        song.render(samples_dir, CHUNK_FRAMES, write)?;
        return Ok(song.timing());
    }
    if renderer == Renderer::PmdWin {
        #[cfg(windows)]
        {
            // The native scan gives an early duration estimate. The DLL
            // provides the actual playback and export boundaries.
            let _ = timing(score);
            return pmdwin::stream(score, samples_dir, write);
        }
        #[cfg(not(windows))]
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "PMDWin requires Windows",
        ));
    }
    let timing = timing(score)?;
    sequence::render(&score.data, samples_dir, timing.frames, write)?;
    Ok(timing)
}

pub fn start(renderer: Renderer, score: &Score, samples_dir: &Path) -> io::Result<Arc<Rendered>> {
    let rendered = Arc::new(Rendered::new(score));
    let score = score.clone();
    let samples_dir = samples_dir.to_owned();
    let target = Arc::downgrade(&rendered);
    let (ready, started) = mpsc::sync_channel::<io::Result<()>>(1);
    std::thread::Builder::new()
        .name("pc98-render".into())
        .spawn(move || {
            let mut ready = Some(ready);
            let result = stream(renderer, &score, &samples_dir, |samples| {
                let target = target.upgrade().ok_or(io::ErrorKind::Interrupted)?;
                if samples.is_empty() {
                    return Ok(());
                }
                target.push(samples)?;
                if let Some(ready) = ready.take() {
                    let _ = ready.send(Ok(()));
                }
                Ok(())
            });
            if let Some(ready) = ready {
                let _ = ready.send(result.map(|_| ()));
            } else if let Some(target) = target.upgrade() {
                target.finish(result);
            }
        })?;
    started
        .recv()
        .map_err(|_| io::Error::other("PC-98 renderer stopped"))??;
    Ok(rendered)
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
        assert_eq!(pcm.resident_bytes(), MEMORY_BYTES);
        assert_eq!(pcm.spilled_bytes(), 8);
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

    #[test]
    #[ignore = "renders every PMD score in THBGM_TEST_PC98"]
    fn renders_pc98_collection_to_exact_frame_counts() {
        let dir =
            std::path::PathBuf::from(std::env::var_os("THBGM_TEST_PC98").unwrap()).join("GAMES");
        for game in 2..=5 {
            let scores = crate::pc98::load_scores(&dir.join(format!("th0{game}j.hdi"))).unwrap();
            assert!(!scores.is_empty());
            let workers = std::thread::available_parallelism()
                .map_or(1, usize::from)
                .min(6);
            std::thread::scope(|scope| {
                let dir = dir.as_path();
                for batch in scores.chunks(scores.len().div_ceil(workers)) {
                    scope.spawn(move || {
                        for score in batch {
                            let mut count = 0;
                            let mut peak = 0;
                            let timing = stream(Renderer::Ym2608, score, dir, |samples| {
                                count += samples.len();
                                for sample in samples {
                                    peak = peak.max(sample.unsigned_abs());
                                }
                                Ok(())
                            })
                            .unwrap_or_else(|e| panic!("TH0{game} {}: {e}", score.name));
                            assert_eq!(count as u64, timing.frames * 2, "{}", score.name);
                            assert!(
                                (65..32767).contains(&peak),
                                "TH0{game} {} peak {peak}",
                                score.name
                            );
                        }
                    });
                }
            });
            println!("TH0{game} rendered {} scores", scores.len());
        }
    }

    #[test]
    #[ignore = "requires the PC-98 collection"]
    fn starts_pc98_tracks_while_they_are_still_rendering() {
        check_pc98_playback(Renderer::Ym2608);
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires the PC-98 collection and PMDWin.dll"]
    fn starts_pc98_tracks_with_pmdwin() {
        assert!(pmdwin_available());
        check_pc98_playback(Renderer::PmdWin);
    }

    fn check_pc98_playback(renderer: Renderer) {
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
            let preview = timing(score).unwrap();
            let started = Instant::now();
            let audio = start(renderer, score, folder).unwrap();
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
            assert!(
                audio.progress.error().is_none(),
                "{:?}",
                audio.progress.error()
            );
            if renderer == Renderer::Ym2608 {
                assert_eq!(preview.frames, timing.frames, "{name} {filename}");
            } else {
                assert!(
                    (preview.seconds() - timing.seconds()).abs() < 1.0,
                    "{name} {filename}: {preview:?} {timing:?}"
                );
            }
            if filename == "00MM.M" {
                let measured_loop = preview.loop_frame.unwrap();
                let rendered_loop = timing.loop_frame.unwrap();
                assert!(rendered_loop > u64::from(RATE) * 20);
                if renderer == Renderer::Ym2608 {
                    assert_eq!(measured_loop, rendered_loop);
                } else {
                    assert!(measured_loop.abs_diff(rendered_loop) < u64::from(RATE));
                }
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
    #[ignore = "requires the PC-98 collection and an audio device"]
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
