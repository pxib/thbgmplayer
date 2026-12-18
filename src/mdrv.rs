//! MDRV2 2.3 scores as used by Touhou 1. The PCM mixer models the FM and
//! SSG voices in software. The synthesis adapts the MIT-licensed
//! Touhou Reiiden fan port (Felipe-Gomes-Amorim/touhou-reiiden-port,
//! cadc5ecfaba37e11681290b287a6c999fbf821be). See mdrv/LICENSE.

mod sequence;
pub(crate) mod synth;

use crate::pmd::{Timing, RATE};
use sequence::{Channel, Note, Track};
use std::io;
use std::path::Path;

const MAX_SECONDS: usize = 400;
const MAX_NOTES: usize = 200_000;

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Invalid Touhou 1 MDT score")
}

fn word(bytes: &[u8], at: usize) -> Option<usize> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?) as usize)
}

pub struct Song<'a> {
    tracks: Vec<Track>,
    voices: &'a [u8],
    envelopes: &'a [u8],
    tempos: Vec<Tempo>,
    loop_ticks: Option<(usize, usize)>,
    timing: Timing,
}

struct Tempo {
    tick: usize,
    seconds: f64,
    tick_seconds: f64,
}

impl<'a> Song<'a> {
    pub fn load(data: &'a [u8]) -> io::Result<Self> {
        Self::parse(data).ok_or_else(invalid)
    }

    fn parse(data: &'a [u8]) -> Option<Self> {
        if data.get(..2)? != [2, 3] || data.len() > u16::MAX as usize {
            return None;
        }
        let count = usize::from(*data.get(2)?);
        if !(1..=16).contains(&count) {
            return None;
        }
        let bank = 6 + count * 4;
        let fm = word(data, bank)?;
        let ssg = word(data, bank + 2)?;
        let voices = data.get(fm..ssg)?;
        let envelopes = data.get(ssg..)?;
        if fm < bank + 6 || voices.len() % 32 != 0 || envelopes.len() % 6 != 0 {
            return None;
        }
        let mut tracks = Vec::new();
        for entry in data[6..bank].as_chunks::<4>().0 {
            let start = word(entry, 0)?;
            let channel = match entry[2] {
                0 => continue,
                0x80..=0x85 => Channel::Fm,
                0x40..=0x42 => Channel::Ssg,
                0x10 => Channel::Rhythm,
                // TH01's scores can declare unused ADPCM channels.
                0x20..=0x23 => continue,
                _ => return None,
            };
            if !(bank + 6..fm).contains(&start) {
                return None;
            }
            tracks.push(sequence::decode(&data[..fm], start, channel)?);
        }
        if tracks.iter().all(|track| track.notes.is_empty()) {
            return None;
        }
        let mut changes: Vec<_> = tracks
            .iter()
            .flat_map(|track| &track.tempos)
            .copied()
            .collect();
        changes.sort_by_key(|&(tick, _)| tick);
        let mut tempos = vec![Tempo {
            tick: 0,
            seconds: 0.0,
            tick_seconds: Self::tick_length(0x48),
        }];
        for (tick, tempo) in changes {
            let last = tempos.last().unwrap();
            tempos.push(Tempo {
                tick,
                seconds: last.seconds + (tick - last.tick) as f64 * last.tick_seconds,
                tick_seconds: Self::tick_length(tempo),
            });
        }
        let last_tick = tracks.iter().map(|track| track.end).max()?;
        let loop_start = tracks.iter().filter_map(|track| track.loop_start).max();
        let period = tracks
            .iter()
            .filter_map(|track| Some(track.end - track.loop_start?))
            .max();
        let loop_ticks = loop_start.zip(period).filter(|&(_, period)| period != 0);
        let mut song = Self {
            tracks,
            voices,
            envelopes,
            tempos,
            loop_ticks,
            timing: Timing {
                frames: 0,
                loop_frame: None,
            },
        };
        let max_frames = RATE as usize * MAX_SECONDS;
        let (frames, loop_frame) = song.loop_ticks.map_or_else(
            || (song.frame(last_tick) + RATE as usize, None),
            |(start, period)| (song.frame(start + period), Some(song.frame(start))),
        );
        if frames > max_frames || loop_frame.is_some_and(|start| start >= frames) || frames == 0 {
            return None;
        }
        song.timing = Timing {
            frames: frames as u64,
            loop_frame: loop_frame.map(|frame| frame as u64),
        };
        Some(song)
    }

    pub fn timing(&self) -> Timing {
        self.timing
    }

    fn tick_length(tempo: u8) -> f64 {
        let steps = if tempo < 17 {
            255
        } else {
            4340 / u32::from(tempo)
        };
        f64::from(steps) * 1152.0 / 3_993_600.0
    }

    fn frame(&self, tick: usize) -> usize {
        let index = self.tempos.partition_point(|tempo| tempo.tick <= tick) - 1;
        let tempo = &self.tempos[index];
        let seconds = tempo.seconds + (tick - tempo.tick) as f64 * tempo.tick_seconds;
        (seconds * f64::from(RATE)).round() as usize
    }

    pub fn render(
        &self,
        samples_dir: &Path,
        block: usize,
        mut write: impl FnMut(&[i16]) -> io::Result<()>,
    ) -> io::Result<()> {
        let end = self.timing.frames as usize;
        let last_tick = self.loop_ticks.map(|(start, period)| start + period);
        let mut notes: Vec<(usize, Channel, Note)> = Vec::new();
        for track in &self.tracks {
            for &note in &track.notes {
                notes.push((self.frame(note.tick), track.channel, note));
            }
            if let (Some(last), Some(start)) = (last_tick, track.loop_start) {
                let period = track.end - start;
                for offset in (period..last.saturating_sub(start)).step_by(period) {
                    for &note in track.notes.iter().filter(|note| note.tick >= start) {
                        let note = Note {
                            tick: note.tick + offset,
                            ..note
                        };
                        if note.tick < last {
                            if notes.len() >= MAX_NOTES {
                                return Err(invalid());
                            }
                            notes.push((self.frame(note.tick), track.channel, note));
                        }
                    }
                }
            }
        }
        if notes.len() > MAX_NOTES {
            return Err(invalid());
        }
        notes.sort_unstable_by_key(|&(frame, _, _)| frame);
        let mut notes = notes.into_iter().peekable();
        let mut mix = synth::Mix::new(samples_dir);
        let mut pcm = Vec::with_capacity(block * 2);
        for at in (0..end).step_by(block) {
            let len = block.min(end - at);
            while notes.peek().is_some_and(|&(frame, _, _)| frame < at + len) {
                let (frame, channel, note) = notes.next().unwrap();
                let gate = self
                    .frame(note.tick + note.gate)
                    .saturating_sub(frame)
                    .max(1);
                let tick_frames = self.frame(note.tick + 1).saturating_sub(frame).max(1);
                let origin = frame - at;
                match channel {
                    Channel::Fm => {
                        let voice = usize::from(note.program & 0x3f) * 32;
                        if let Some(voice) = self.voices.get(voice..voice + 32) {
                            mix.fm(origin, note, gate, tick_frames, voice);
                        }
                    }
                    Channel::Ssg => {
                        let index = usize::from(note.program & 0x3f) * 6;
                        let preset = self.envelopes.get(index..index + 6);
                        mix.ssg(origin, note, gate, tick_frames, preset);
                    }
                    Channel::Rhythm => mix.rhythm(origin, note, gate),
                }
            }
            mix.take(len, &mut pcm);
            write(&pcm)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_a_score_with_an_intro_and_repeat() {
        let mut data = vec![0; 16];
        data[..4].copy_from_slice(&[2, 3, 1, 0]);
        data[6..10].copy_from_slice(&[16, 0, 0x40, 0]);
        // Tempo, instrument, intro note, then a repeated note and a jump back.
        data.extend_from_slice(&[0xe9, 0x48, 0xeb, 0x80, 0x40, 16, 0x44, 32, 0xf3, 0xfc, 0xff]);
        let bank = data.len() as u8;
        data[10..14].copy_from_slice(&[bank, 0, bank, 0]);
        data.extend_from_slice(&[255, 255, 255, 255, 0, 8]);
        let song = Song::load(&data).unwrap();
        let timing = song.timing();
        assert_eq!(timing.loop_frame, Some(song.frame(16) as u64));
        assert_eq!(timing.frames, song.frame(48) as u64);
        let mut count = 0;
        let mut audible = false;
        song.render(Path::new(""), 2048, |samples| {
            count += samples.len();
            audible |= samples.iter().any(|&sample| sample != 0);
            Ok(())
        })
        .unwrap();
        assert_eq!(count, timing.frames as usize * 2);
        assert!(audible);
        assert!(Song::load(&data[..15]).is_err());
    }
}
