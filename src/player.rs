use crate::bgm::{self, ArchiveSource, Track};
use rodio::{Decoder, OutputStream, OutputStreamHandle, Sink, Source};
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};
use std::time::Duration;
use walkdir::WalkDir;

#[derive(Clone, Debug)]
pub enum PlaylistEntry {
    File {
        path: PathBuf,
        title: Option<String>,
    },
    Archive {
        path: PathBuf,
        track: Track,
    },
}

impl PlaylistEntry {
    pub fn file(path: PathBuf) -> Self {
        Self::File { path, title: None }
    }

    pub fn path(&self) -> &Path {
        match self {
            Self::File { path, .. } | Self::Archive { path, .. } => path,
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
        }
    }

    pub fn filename(&self) -> Option<&str> {
        match self {
            Self::File { path, .. } => path.file_name().and_then(|name| name.to_str()),
            Self::Archive { track, .. } => Some(&track.name),
        }
    }

    pub fn duration(&self) -> Option<f64> {
        match self {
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

pub fn archive_playlist(path: &Path, index: Option<&Path>) -> std::io::Result<Vec<PlaylistEntry>> {
    Ok(bgm::load_tracks(path, index)?
        .into_iter()
        .map(|track| PlaylistEntry::Archive {
            path: path.to_owned(),
            track,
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
    let titles = bgm::classic_titles(path);
    files
        .into_iter()
        .map(|path| {
            let title = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .and_then(|stem| titles.get(&stem.to_ascii_lowercase()))
                .cloned();
            PlaylistEntry::File { path, title }
        })
        .collect()
}

pub struct Player {
    sink: Option<Sink>,
    playback: Option<Playback>,
    volume: f32,
    stream_handle: OutputStreamHandle,
    _stream: OutputStream,
}

impl Player {
    pub fn new() -> Result<Self, Box<dyn std::error::Error>> {
        let (stream, stream_handle) = OutputStream::try_default()?;
        Ok(Self {
            sink: None,
            playback: None,
            volume: 1.0,
            stream_handle,
            _stream: stream,
        })
    }

    pub fn play(
        &mut self,
        entry: &PlaylistEntry,
        looping: bool,
    ) -> Result<(), Box<dyn std::error::Error>> {
        self.start(entry, looping, 0.0, false)
    }

    fn start(
        &mut self,
        entry: &PlaylistEntry,
        looping: bool,
        seconds: f64,
        paused: bool,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let sink = Sink::try_new(&self.stream_handle)?;
        sink.set_volume(self.volume);
        sink.pause();
        let timeline = match entry {
            PlaylistEntry::File { path, .. } => append_file(&sink, path, seconds, looping)?,
            PlaylistEntry::Archive { path, track } => {
                let frame = frame_at(seconds, track.sample_rate()).min(track.frames());
                let source = ArchiveSource::open_at(path, track, looping, frame)?;
                Timeline::append(
                    &sink,
                    source,
                    frame,
                    Some(track.frames()),
                    looping.then(|| track.loop_frame().unwrap_or(0)),
                )
            }
        };
        self.stop();
        if !paused {
            sink.play();
        }
        self.sink = Some(sink);
        self.playback = Some(Playback {
            entry: entry.clone(),
            looping,
            timeline,
        });
        Ok(())
    }

    pub fn timeline(&self) -> Option<&Timeline> {
        self.playback.as_ref().map(|playback| &playback.timeline)
    }

    pub fn seek(&mut self, seconds: f64) -> Result<(), Box<dyn std::error::Error>> {
        if let Some(playback) = &self.playback {
            self.start(
                &playback.entry.clone(),
                playback.looping,
                seconds,
                self.is_paused(),
            )?;
        }
        Ok(())
    }

    pub fn set_looping(&mut self, looping: bool) -> Result<(), Box<dyn std::error::Error>> {
        if let Some(playback) = &self.playback {
            if playback.looping != looping && self.is_active() {
                self.start(
                    &playback.entry.clone(),
                    looping,
                    playback.timeline.position(),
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
    }

    pub fn wait(&self) {
        if let Some(sink) = &self.sink {
            sink.sleep_until_end();
        }
    }
}

struct Playback {
    entry: PlaylistEntry,
    looping: bool,
    timeline: Timeline,
}

#[derive(Clone)]
pub struct Timeline {
    samples_read: Arc<AtomicU64>,
    channels: u16,
    sample_rate: u32,
    start_frame: u64,
    total_frames: Option<u64>,
    loop_frame: Option<u64>,
}

impl Timeline {
    #[cfg(test)]
    pub(crate) fn shares_position_with(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.samples_read, &other.samples_read)
    }

    fn append(
        sink: &Sink,
        source: impl Source<Item = i16> + Send + 'static,
        start_frame: u64,
        total_frames: Option<u64>,
        loop_frame: Option<u64>,
    ) -> Self {
        let samples_read = Arc::new(AtomicU64::new(0));
        let timeline = Self {
            samples_read: Arc::clone(&samples_read),
            channels: source.channels(),
            sample_rate: source.sample_rate(),
            start_frame,
            total_frames,
            loop_frame,
        };
        sink.append(CountedSource {
            source,
            samples_read,
            count: 0,
        });
        timeline
    }

    pub fn position(&self) -> f64 {
        let samples = self.samples_read.load(Ordering::Relaxed);
        let frame = self.start_frame + samples / u64::from(self.channels);
        let frame = match (self.total_frames, self.loop_frame) {
            (Some(end), Some(start)) if frame >= end && samples != 0 => {
                start + (frame - end) % (end - start)
            }
            (Some(end), _) => frame.min(end),
            _ => frame,
        };
        self.seconds(frame)
    }

    pub fn duration(&self) -> Option<f64> {
        self.total_frames.map(|frame| self.seconds(frame))
    }

    pub fn loop_start(&self) -> Option<f64> {
        self.loop_frame.map(|frame| self.seconds(frame))
    }

    fn seconds(&self, frame: u64) -> f64 {
        frame as f64 / f64::from(self.sample_rate)
    }
}

struct CountedSource<S> {
    source: S,
    samples_read: Arc<AtomicU64>,
    count: u64,
}

impl<S: Iterator<Item = i16>> Iterator for CountedSource<S> {
    type Item = i16;

    fn next(&mut self) -> Option<Self::Item> {
        let sample = self.source.next()?;
        self.count += 1;
        self.samples_read.store(self.count, Ordering::Relaxed);
        Some(sample)
    }
}

impl<S: Source<Item = i16>> Source for CountedSource<S> {
    fn current_frame_len(&self) -> Option<usize> {
        self.source.current_frame_len()
    }
    fn channels(&self) -> u16 {
        self.source.channels()
    }
    fn sample_rate(&self) -> u32 {
        self.source.sample_rate()
    }
    fn total_duration(&self) -> Option<Duration> {
        self.source.total_duration()
    }
}

fn frame_at(seconds: f64, rate: u32) -> u64 {
    (seconds * f64::from(rate)).round() as u64
}

fn append_file(
    sink: &Sink,
    path: &Path,
    seconds: f64,
    looping: bool,
) -> Result<Timeline, Box<dyn std::error::Error>> {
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
                    Some(u64::from(total)),
                    looping.then_some(0),
                ));
            }
        }
    }
    let source = Decoder::new(BufReader::new(File::open(path)?))?;
    let rate = source.sample_rate();
    let total = source
        .total_duration()
        .map(|duration| frame_at(duration.as_secs_f64(), rate));
    let frame = frame_at(seconds, rate).min(total.unwrap_or(u64::MAX));
    if looping && total != Some(0) {
        let source = Decoder::new_looped(BufReader::new(File::open(path)?))?;
        return Ok(Timeline::append(
            sink,
            skip_frames(source, frame),
            frame,
            total,
            total.map(|_| 0),
        ));
    }
    Ok(Timeline::append(
        sink,
        skip_frames(source, frame),
        frame,
        total,
        None,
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
    fn timeline_starts_at_the_seek_position_and_wraps_at_the_loop_end() {
        let (sink, mut output) = Sink::new_idle();
        let source = SamplesBuffer::new(2, 100, vec![1i16; 200]);
        let timeline = Timeline::append(&sink, source, 80, Some(100), Some(30));
        assert_eq!(timeline.duration(), Some(1.0));
        assert_eq!(timeline.loop_start(), Some(0.3));
        assert_eq!(timeline.position(), 0.8);

        assert_eq!(output.by_ref().take(40).count(), 40);
        assert_eq!(timeline.position(), 0.3);
        assert_eq!(output.by_ref().take(20).count(), 20);
        assert_eq!(timeline.position(), 0.4);
    }
}
