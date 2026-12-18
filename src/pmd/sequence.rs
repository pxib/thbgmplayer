//! KAJA PMD scores in TH02–05. The offsets in the header and control
//! instructions are relative to the byte after the sound-source selector.
//! References for part state and command semantics:
//! https://github.com/nmlgc/ReC98/blob/master/libs/kaja/pmddata.doc
//! https://github.com/myon98/98fmplayer/blob/master/fmdriver/fmdriver_pmd.c

#[path = "synth.rs"]
mod synth;

use super::{Timing, RATE};
use std::{io, path::Path};

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Invalid or unsupported PC-98 PMD score",
    )
}

fn word(data: &[u8], at: usize) -> io::Result<usize> {
    let bytes = data.get(at..at + 2).ok_or_else(invalid)?;
    Ok(u16::from_le_bytes([bytes[0], bytes[1]]) as usize)
}

// Count Timer B periods at the PC-98 OPNA clock. Round only at the
// output boundary, including when tempo changes in the middle of a note.
fn frames(periods: u64) -> u64 {
    (periods * 2304 * u64::from(RATE) + 3_993_600) / 7_987_200
}

struct Settings {
    tempo: u8,
    periods: u16,
    attenuation: [u8; 3],
    drum_volume: u8,
    drum_levels: [u8; 6],
}

impl Settings {
    fn tempo(&mut self, mode: u8, value: u8) {
        if mode == 0xff || mode == 0xfd {
            self.tempo = if mode == 0xff {
                value
            } else {
                self.tempo.saturating_add_signed(value as i8)
            }
            .max(18);
            let bpm = u16::from(self.tempo);
            self.periods = 4396 / bpm + u16::from(4396 % bpm >= 128);
        } else {
            self.periods = if mode == 0xfe {
                (self.periods as i16 - i16::from(value as i8)).clamp(6, 256) as u16
            } else {
                256 - u16::from(mode)
            };
            self.tempo = (4396 / self.periods).min(255) as u8;
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Fm,
    Ssg,
    Rhythm,
}

#[derive(Clone)]
struct Repeat {
    start: usize,
    end: usize,
    left: u8,
}

struct Part {
    kind: Kind,
    pc: usize,
    end: usize,
    pattern_return: Option<usize>,
    repeats: Vec<Repeat>,
    restart: Option<(usize, Vec<Repeat>)>,
    looped: bool,
    finished: bool,
    remaining: u16,
    length: u16,
    cut: u16,
    gate: u8,
    relative_gate: u8,
    transpose: i8,
    master: i8,
    detune: i16,
    pitch: Option<u8>,
    slide: Option<u8>,
    tied: bool,
    volume: u8,
    accent: i16,
    level: u8,
    program: u8,
    pan: u8,
    slots: u8,
    noise: u8,
    envelope: [u8; 5],
    extended: bool,
    lfo: [u8; 4],
    modulation: u8,
    lfo_timer_a: bool,
    waveform: u8,
    drum_mask: u16,
}

impl Part {
    fn new(kind: Kind, pc: usize, end: usize) -> Self {
        Self {
            kind,
            pc,
            end,
            pattern_return: None,
            repeats: Vec::new(),
            restart: None,
            looped: false,
            finished: false,
            remaining: 0,
            length: 0,
            cut: 0,
            gate: 0,
            relative_gate: 0,
            transpose: 0,
            master: 0,
            detune: 0,
            pitch: None,
            slide: None,
            tied: false,
            volume: if kind == Kind::Fm { 108 } else { 8 },
            accent: 0,
            level: 0,
            program: if kind == Kind::Ssg { 7 } else { 0 },
            pan: 3,
            slots: 15,
            noise: 0,
            envelope: [0; 5],
            extended: false,
            lfo: [0; 4],
            modulation: 0,
            lfo_timer_a: false,
            waveform: 0,
            drum_mask: 0,
        }
    }

    pub(super) fn pitch(&self, key: u8) -> io::Result<Option<u8>> {
        let tone = key & 15;
        if tone == 15 {
            return Ok(None);
        }
        if tone == 12 {
            return Ok(self.pitch);
        }
        if tone > 11 || key >= 128 {
            return Err(invalid());
        }
        let pitch =
            i16::from((key >> 4) * 12 + tone) + i16::from(self.transpose) + i16::from(self.master);
        Ok(Some(pitch.clamp(0, 95) as u8))
    }

    fn wait(&mut self, length: u8) {
        self.length = if length == 0 { 256 } else { u16::from(length) };
        self.remaining = self.length;
    }

    fn advance(
        &mut self,
        score: &Score<'_>,
        settings: &mut Settings,
        budget: &mut usize,
    ) -> io::Result<()> {
        let data = score.data;
        let rhythm = self.kind == Kind::Rhythm;
        let maximum = if self.kind == Kind::Fm { 127 } else { 15 };
        let step = if self.kind == Kind::Fm { 4 } else { 1 };
        self.tied = false;
        self.drum_mask = 0;
        // A corrupt command-only loop must not stall the duration worker.
        for _ in 0..1024 {
            *budget = budget.checked_sub(1).ok_or_else(invalid)?;
            let pattern = self.pattern_return.is_some();
            let end = if pattern { score.bank } else { self.end };
            let op = *data[..end].get(self.pc).ok_or_else(invalid)?;
            self.pc += 1;
            let mut read = |count: usize| {
                let at = self.pc;
                self.pc += count;
                data[..end].get(at..self.pc).ok_or_else(invalid)
            };
            if pattern && op == 0xff {
                self.pc = self.pattern_return.take().unwrap();
                continue;
            }
            if !pattern && op == 0x80 {
                if let Some((start, stack)) = &self.restart {
                    self.repeats.clone_from(stack);
                    self.looped = true;
                    self.pc = *start;
                    continue;
                }
                self.finished = true;
                self.pitch = None;
                return Ok(());
            }
            if rhythm && op < 0xc0 {
                if pattern {
                    if op >= 0x80 {
                        self.drum_mask = u16::from_be_bytes([op & 63, read(1)?[0]]);
                    }
                    let len = read(1)?[0];
                    self.wait(len);
                    return Ok(());
                }
                let at = score.patterns + usize::from(op) * 2;
                let start = word(data, at)?;
                if at + 2 > word(data, score.patterns)? || start < at + 2 || start >= score.bank {
                    return Err(invalid());
                }
                self.pattern_return = Some(self.pc);
                self.pc = start;
                continue;
            }
            match op {
                0x00..=0x7f | 0xda => {
                    let (key, slide, len) = if op == 0xda {
                        let args = read(3)?;
                        (args[0], self.pitch(args[1])?, args[2])
                    } else {
                        (op, None, read(1)?[0])
                    };
                    self.pitch = self.pitch(key)?;
                    self.slide = slide;
                    self.wait(len);
                    self.cut = if data.get(self.pc) == Some(&0xfb) {
                        0
                    } else {
                        (u16::from(self.gate)
                            + ((self.length * u16::from(self.relative_gate)) >> 8))
                            .min(self.length - 1)
                    };
                    self.level =
                        (i16::from(self.volume) + self.accent).clamp(0, maximum as i16) as u8;
                    self.accent = 0;
                    return Ok(());
                }
                0xff => self.program = read(1)?[0],
                0xfe => self.gate = read(1)?[0],
                0xfd => self.volume = read(1)?[0],
                0xfc => {
                    let mode = read(1)?[0];
                    let value = if mode >= 0xfb { read(1)?[0] } else { 0 };
                    settings.tempo(mode, value);
                }
                0xfb => self.tied = true,
                0xfa => self.detune = word(read(2)?, 0)? as i16,
                // Ignore saved repeat counters in the file. Keep the stack
                // local to this part so simultaneous renders share score bytes.
                0xf9 => {
                    let target = word(read(2)?, 0)?;
                    if target <= self.pc
                        || target + 4 > end
                        || data[target - 1] != 0xf8
                        || word(data, target + 2)? + 2 != self.pc
                        || self.repeats.len() >= 32
                    {
                        return Err(invalid());
                    }
                    self.repeats.push(Repeat {
                        start: self.pc,
                        end: target,
                        left: data[target],
                    });
                }
                0xf8 => {
                    let repeat = self.repeats.last_mut().ok_or_else(invalid)?;
                    if repeat.end != self.pc {
                        return Err(invalid());
                    }
                    if repeat.left == 1 {
                        self.pc += 4;
                        self.repeats.pop();
                    } else {
                        if repeat.left == 0 {
                            self.looped = true;
                        } else {
                            repeat.left -= 1;
                        }
                        self.pc = repeat.start;
                    }
                }
                0xf7 => {
                    let target = word(read(2)?, 0)?;
                    let repeat = self.repeats.last().ok_or_else(invalid)?;
                    if repeat.end != target {
                        return Err(invalid());
                    }
                    if repeat.left == 1 {
                        self.pc = target + 4;
                        self.repeats.pop();
                    }
                }
                // 00MM.M places the loop marker inside a repeat on the rhythm part.
                0xf6 => self.restart = Some((self.pc, self.repeats.clone())),
                0xf5 => self.transpose = read(1)?[0] as i8,
                0xf4 => self.volume = self.volume.saturating_add(step).min(maximum),
                0xf3 => self.volume = self.volume.saturating_sub(step),
                0xf2 => self.lfo.copy_from_slice(read(4)?),
                0xf1 => self.modulation = read(1)?[0],
                0xf0 => {
                    self.envelope[..4].copy_from_slice(read(4)?);
                    self.extended = false;
                }
                0xee => self.noise = read(1)?[0],
                0xed => self.program = read(1)?[0],
                0xec => self.pan = read(1)?[0],
                0xea => {
                    let level = read(1)?[0];
                    let index = (level >> 5).checked_sub(1).ok_or_else(invalid)?;
                    *settings
                        .drum_levels
                        .get_mut(index as usize)
                        .ok_or_else(invalid)? = level & 31;
                }
                0xe8 => settings.drum_volume = read(1)?[0] & 63,
                0xe3 => self.volume = self.volume.saturating_add(read(1)?[0]).min(maximum),
                0xe2 => self.volume = self.volume.saturating_sub(read(1)?[0]),
                0xde => self.accent = i16::from(read(1)?[0]),
                0xdd => self.accent = -i16::from(read(1)?[0]),
                0xcf => self.slots = read(1)?[0] >> 4,
                0xcd => {
                    self.envelope.copy_from_slice(read(5)?);
                    self.extended = true;
                }
                0xca => self.lfo_timer_a = read(1)?[0] & 1 != 0,
                0xcb => self.waveform = read(1)?[0],
                // FM3 parts are registered when reading the header.
                0xc6 => {
                    read(6)?;
                }
                0xc4 => self.relative_gate = read(1)?[0],
                0xc0 => {
                    let args = read(2)?;
                    let index = match args[0] {
                        0xff => 0,
                        0xfd => 1,
                        0xf9 => 2,
                        _ => return Err(invalid()),
                    };
                    settings.attenuation[index] = args[1];
                }
                0xb2 => self.master = read(1)?[0] as i8,
                // Measure length, secondary LFO settings, modulation depth
                // changes and per-operator detune don't affect sequencing.
                0xdf | 0xbb | 0xb7 => {
                    read(1)?;
                }
                0xd6 => {
                    read(2)?;
                }
                0xc8 => {
                    read(3)?;
                }
                _ => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("Unsupported PMD opcode {op:#04x} at {}", self.pc - 1),
                    ))
                }
            }
        }
        Err(invalid())
    }
}

struct Score<'a> {
    data: &'a [u8],
    patterns: usize,
    bank: usize,
}

fn run(
    data: &[u8],
    stop: Option<u64>,
    mut mix: impl FnMut(&[Part], &Settings, usize) -> io::Result<()>,
) -> io::Result<Timing> {
    let [0, data @ ..] = data else {
        return Err(invalid());
    };
    if data.len() > 65535 || word(data, 0)? != 26 {
        return Err(invalid());
    }
    let mut offsets = [0; 13];
    for (i, offset) in offsets.iter_mut().enumerate() {
        *offset = word(data, i * 2)?;
    }
    if offsets.windows(2).any(|pair| pair[1] < pair[0]) || offsets[12] > data.len() {
        return Err(invalid());
    }
    let score = Score {
        data,
        patterns: offsets[11],
        bank: offsets[12],
    };
    let mut parts = Vec::with_capacity(13);
    // Parts sharing Timer B can override each other on the same tick.
    // PMD services PSG, upper FM, lower FM, FM3 extensions, then rhythm.
    for index in [6, 7, 8, 3, 4, 5, 0, 1, 2] {
        parts.push(Part::new(
            if index >= 6 { Kind::Ssg } else { Kind::Fm },
            offsets[index],
            offsets[index + 1],
        ));
    }
    if data.get(offsets[0]) == Some(&0xc6) {
        for i in 0..3 {
            let pc = word(data, offsets[0] + 1 + i * 2)?;
            if pc != 0 {
                if !(offsets[10]..score.patterns).contains(&pc) {
                    return Err(invalid());
                }
                parts.push(Part::new(Kind::Fm, pc, score.patterns));
            }
        }
    }
    parts.push(Part::new(Kind::Rhythm, offsets[10], score.patterns));
    let mut settings = Settings {
        tempo: 78,
        periods: 56,
        attenuation: [0; 3],
        drum_volume: 48,
        drum_levels: [31; 6],
    };
    let mut elapsed = 0;
    let mut first = None;
    let mut budget = 2_000_000;
    loop {
        let frame = frames(elapsed);
        if frame > u64::from(RATE) * 60 * 15 {
            return Err(invalid());
        }
        for part in &mut parts {
            if !part.finished && part.remaining == 0 {
                part.advance(&score, &mut settings, &mut budget)?;
            }
        }
        if parts.iter().all(|p| p.finished || p.looped) {
            if frame == 0 {
                return Err(invalid());
            }
            if parts.iter().all(|p| p.finished) {
                return Ok(Timing {
                    frames: frame,
                    loop_frame: None,
                });
            }
            // The period of the second pass accounts for parts with different
            // intros, as well as tempo changes that persist across a jump.
            if let Some(end) = first {
                return Ok(Timing {
                    frames: frames(end),
                    loop_frame: Some(frames(end.saturating_sub(elapsed - end))),
                });
            }
            first = Some(elapsed);
            for p in &mut parts {
                p.looped = false;
            }
        }
        // Duration scans jump straight to the next command, without allocating
        // instruments, expanding a note list or generating any samples.
        let ticks = if stop.is_some() {
            1
        } else {
            parts
                .iter()
                .filter(|p| !p.finished)
                .map(|p| p.remaining)
                .min()
                .ok_or_else(invalid)?
        };
        elapsed += u64::from(ticks) * u64::from(settings.periods);
        if let Some(limit) = stop {
            let next = frames(elapsed).min(limit);
            mix(&parts, &settings, (next - frame) as usize)?;
            if next == limit {
                return Ok(Timing {
                    frames: next,
                    loop_frame: None,
                });
            }
        }
        for part in &mut parts {
            if !part.finished {
                part.remaining -= ticks;
            }
        }
    }
}

pub(super) fn measure(data: &[u8]) -> io::Result<Timing> {
    run(data, None, |_, _, _| Ok(()))
}

pub(super) fn render(
    data: &[u8],
    samples_dir: &Path,
    frames: u64,
    mut write: impl FnMut(&[i16]) -> io::Result<()>,
) -> io::Result<()> {
    let mut synth = synth::Synth::new(samples_dir, data)?;
    run(data, Some(frames), |parts, settings, count| {
        synth.tick(parts, settings, count, &mut write)
    })?;
    synth.finish(write)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Build a single active part. Offsets start after the mode byte, with
    // the remaining parts each pointing to a single end marker.
    pub(super) fn score(index: usize, commands: &[u8], patterns: &[u8], bank: &[u8]) -> Vec<u8> {
        let mut data = vec![0; 27];
        for i in 0..13 {
            let offset = (data.len() - 1) as u16;
            data[1 + 2 * i..3 + 2 * i].copy_from_slice(&offset.to_le_bytes());
            match i {
                11 => data.extend_from_slice(patterns),
                12 => data.extend_from_slice(bank),
                _ if i == index => data.extend_from_slice(commands),
                _ => data.push(0x80),
            }
        }
        data
    }

    pub(super) fn pcm(data: &[u8]) -> Vec<i16> {
        let mut samples = Vec::new();
        let timing = measure(data).unwrap();
        render(data, Path::new("no-samples"), timing.frames, |block| {
            assert!(block.len() <= 2 * crate::pmd::CHUNK_FRAMES);
            samples.extend_from_slice(block);
            Ok(())
        })
        .unwrap();
        assert_eq!(samples.len() as u64, timing.frames * 2);
        samples
    }

    #[test]
    fn tempo_change_and_intro_use_timer_b_periods() {
        // Timer B 200, then 80 BPM (54 periods), followed by a tied note.
        let data = score(
            6,
            &[
                0xfc, 200, 0x0f, 7, 0xf6, 0xfc, 0xff, 80, 0x39, 6, 0xfb, 0x39, 4, 0x80,
            ],
            &[],
            &[],
        );
        let t = measure(&data).unwrap();
        assert_eq!(t.frames, frames(7 * 56 + 10 * 54));
        assert_eq!(t.loop_frame, Some(frames(7 * 56)));
        let samples = pcm(&data);
        let (intro, body) = samples.split_at(t.loop_frame.unwrap() as usize * 2);
        assert!(intro.iter().all(|&s| s == 0));
        // Allow for filter startup and zero crossings.
        assert!(body
            .chunks(256)
            .all(|chunk| chunk.iter().any(|s| s.unsigned_abs() > 32)));
    }

    #[test]
    fn final_repeat_skips_ending_and_restores_loop_state() {
        // Part A starts at 26. F9 and F7 address F8's count byte,
        // and F8 points back to the word following F9.
        let data = score(
            0,
            &[
                0xf9, 38, 0, 0x0f, 2, 0xf6, 0x0f, 3, 0xf7, 38, 0, 0xf8, 2, 99, 27, 0, 0x80,
            ],
            &[],
            &[],
        );
        let t = measure(&data).unwrap();
        assert_eq!(t.frames, frames(10 * 56));
        assert_eq!(t.loop_frame, Some(frames(7 * 56)));
        assert_eq!(measure(&data).unwrap().frames, t.frames);
    }

    #[test]
    fn embedded_fm_program_renders_at_concert_pitch() {
        let mut patch = [0; 26];
        patch[0] = 42;
        patch[1..5].fill(1);
        patch[9..13].fill(31);
        patch[25] = 7; // Four identical unmodulated carriers
        let data = score(0, &[0xff, 42, 0xfd, 127, 0x49, 48, 0x80], &[], &patch);
        let samples = pcm(&data);
        assert!((pitch(&samples) - 440.0).abs() < 2.0);
        assert!(samples.as_chunks::<2>().0.iter().all(|p| p[0] == p[1]));
        let err = render(&data, Path::new(""), measure(&data).unwrap().frames, |_| {
            Err(io::ErrorKind::Interrupted.into())
        })
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::Interrupted);
    }

    pub(super) fn pitch(samples: &[i16]) -> f64 {
        let n = samples
            .windows(3)
            .step_by(2)
            .filter(|w| w[0] <= 0 && w[2] > 0)
            .count();
        2. * n as f64 * f64::from(RATE) / samples.len() as f64
    }

    #[test]
    fn rhythm_patterns_can_repeat_without_sample_files() {
        // K ends at 39, followed by the two-byte pattern offset.
        let data = score(10, &[0, 0, 0x80], &[41, 0, 0x80, 1, 24, 0xff], &[]);
        let t = measure(&data).unwrap();
        assert_eq!(t.frames, frames(48 * 56));
        assert!(t.loop_frame.is_none());
        let samples = pcm(&data);
        for section in samples.chunks(t.frames as usize) {
            assert!(section.iter().any(|s| s.unsigned_abs() > 64));
        }
    }

    #[test]
    fn malformed_offsets_truncation_and_empty_loops_fail() {
        for commands in [
            &[0xf6, 0x80][..],
            &[0xf9, 255, 255, 0x80],
            &[0xfa, 0],
            &[0xf8, 0, 0, 0, 0],
            &[0x81],
        ] {
            assert!(measure(&score(0, commands, &[], &[])).is_err());
        }
        let data = score(6, &[0x40, 12, 0x80], &[], &[]);
        for i in 0..data.len() {
            assert!(measure(&data[..i]).is_err());
        }
        let mut bad = data.clone();
        bad[3] = 255;
        assert!(measure(&bad).is_err());
        assert!(measure(&score(10, &[0, 0x80], &[255, 255], &[])).is_err());
    }
}
