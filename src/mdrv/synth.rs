use super::sequence::Note;
use crate::pmd::RATE;
use std::f32::consts::TAU;
use std::path::Path;
use std::sync::OnceLock;

const RATE_F: f32 = RATE as f32;
const SINE_SIZE: usize = 4096;

fn sine(phase: f32) -> f32 {
    static TABLE: OnceLock<[f32; SINE_SIZE + 1]> = OnceLock::new();
    let table =
        TABLE.get_or_init(|| std::array::from_fn(|i| (TAU * i as f32 / SINE_SIZE as f32).sin()));
    let position = (phase - phase.floor()) * SINE_SIZE as f32;
    let index = position as usize;
    if index == SINE_SIZE {
        return 0.0;
    }
    table[index] + (table[index + 1] - table[index]) * position.fract()
}

pub(crate) fn db_gain(db: f32) -> f32 {
    10.0_f32.powf(-db / 20.0)
}

pub(crate) struct Mix<'a> {
    frames: Vec<[f32; 2]>,
    samples_dir: &'a Path,
    rhythm: [Option<Vec<f32>>; 6],
}

impl<'a> Mix<'a> {
    pub fn new(samples_dir: &'a Path) -> Self {
        Self {
            frames: Vec::new(),
            samples_dir,
            rhythm: Default::default(),
        }
    }

    fn extend(&mut self, frames: usize) {
        if frames > self.frames.len() {
            self.frames.resize(frames, [0.0; 2]);
        }
    }

    pub fn take(&mut self, frames: usize, pcm: &mut Vec<i16>) {
        self.extend(frames);
        pcm.clear();
        for frame in self.frames.drain(..frames) {
            pcm.extend(frame.map(|sample| (sample.clamp(-1.0, 1.0) * 32767.0).round() as i16));
        }
    }

    pub(super) fn fm(
        &mut self,
        start: usize,
        note: Note,
        gate: usize,
        tick_frames: usize,
        voice: &[u8],
    ) {
        let mut fm = Fm::new(voice[4], &voice[6..30], 15);
        let volume = 0.42 * db_gain(f32::from(127 - note.volume.min(127)) * 0.75);
        let pitch = f32::from(note.pitch);
        let base = 440.0 * 2.0_f32.powf((pitch - 57.0) / 12.0) / RATE_F;
        let f_number = 617.0 * 2.0_f32.powf((pitch % 12.0) / 12.0);
        let step = f32::from(note.sweep) / tick_frames as f32;
        let change = base / f_number;
        let len = gate + RATE as usize / 2;
        self.extend(start + len);

        let frames = &mut self.frames[start..start + len];
        let initial = base + change * f32::from(note.detune);
        fm.mix(
            &mut frames[..gate],
            initial,
            change * step,
            volume,
            note.pan,
        );
        fm.release();
        fm.mix(
            &mut frames[gate..],
            initial + change * step * gate as f32,
            0.0,
            volume,
            note.pan,
        );
    }

    pub(crate) fn frames(&mut self, len: usize) -> &mut [[f32; 2]] {
        self.extend(len);
        &mut self.frames[..len]
    }

    pub(super) fn ssg(
        &mut self,
        start: usize,
        note: Note,
        gate: usize,
        tick_frames: usize,
        preset: Option<&[u8]>,
    ) {
        let tone = note.program & 0x40 == 0;
        let noise = note.program & 0x80 == 0;
        if !tone && !noise {
            return;
        }
        let preset = preset.unwrap_or(&[255, 255, 255, 210, 3, 1]);
        let mut envelope = i16::from(preset[0]);
        let rates = [preset[1], preset[2], preset[4], preset[5]];
        let targets = [255, i16::from(preset[3]), 0, 0];
        let mut stage = 0;
        let mut gain = 0.0;
        let pitch = i32::from(note.pitch);
        let base_period =
            (124_800.0 / (32.703_197 * 2.0_f32.powf((pitch % 12) as f32 / 12.0))).round() as i32;
        let period = ((base_period >> (pitch / 12)) - i32::from(note.detune)).max(1);
        let noise_step = 124_800.0 / f32::from((note.noise & 31).max(1)) / RATE_F;
        let mut noise_phase = 0.0;
        let mut lfsr = 1u32;
        let mut phase = 0.0;
        let len = if note.span != 0 {
            (tick_frames * note.span).min(gate + RATE as usize)
        } else {
            gate + RATE as usize
        };
        self.extend(start + len);
        for (i, frame) in self.frames[start..start + len].iter_mut().enumerate() {
            if i.is_multiple_of(tick_frames) || i == gate {
                if i >= gate {
                    stage = 3;
                }
                let target = targets[stage];
                let rate = i16::from(rates[stage]);
                envelope = if stage == 0 {
                    (envelope + rate).min(target)
                } else {
                    (envelope - rate).max(target)
                };
                if envelope == target && stage < 2 {
                    stage += 1;
                }
                let level = ((i16::from(note.volume.min(15)) + 1) * envelope) >> 8;
                gain = if level == 0 {
                    0.0
                } else {
                    0.14 * db_gain(f32::from(15 - level) * 3.0)
                };
            }
            if gain == 0.0 && stage >= 2 {
                break;
            }
            let period =
                (period as f32 + f32::from(note.sweep) * (i / tick_frames) as f32).max(6.0);
            phase = (phase + 124_800.0 / period / RATE_F).fract();
            noise_phase += noise_step;
            while noise_phase >= 1.0 {
                noise_phase -= 1.0;
                lfsr = (lfsr >> 1) | (((lfsr ^ (lfsr >> 3)) & 1) << 16);
            }
            let high = (!tone || phase < 0.5) && (!noise || lfsr & 1 != 0);
            let value = if high { gain } else { -gain };
            frame[0] += value;
            frame[1] += value;
        }
    }

    pub(super) fn rhythm(&mut self, start: usize, note: Note, gate: usize) {
        self.drums(
            start,
            note.program,
            note.volume,
            note.rhythm_levels,
            note.rhythm_pan,
            gate,
        );
    }

    pub(crate) fn drums(
        &mut self,
        start: usize,
        mask: u8,
        volume: u8,
        levels: [u8; 6],
        panning: [u8; 6],
        gate: usize,
    ) {
        const NAMES: [&str; 6] = ["BD", "SD", "TOP", "HH", "TOM", "RIM"];
        for index in 0..self.rhythm.len() {
            if mask & (1 << index) == 0 {
                continue;
            }
            let peak = 0.28
                * db_gain(
                    f32::from(63 - volume.min(63)) * 0.75
                        + f32::from(31 - levels[index].min(31)) * 0.75,
                );
            let sample = self.rhythm[index].get_or_insert_with(|| {
                let path = self.samples_dir.join(format!("2608_{}.WAV", NAMES[index]));
                read_sample(&path).unwrap_or_else(|| drum(index))
            });
            let len = sample.len().min(gate + 220);
            self.extend(start + len);
            for (i, (&value, frame)) in self.rhythm[index]
                .as_ref()
                .unwrap()
                .iter()
                .zip(&mut self.frames[start..start + len])
                .enumerate()
            {
                let tail = 1.0 - i.saturating_sub(gate) as f32 / 220.0;
                pan(frame, peak * value * tail, panning[index]);
            }
        }
    }
}

fn read_sample(path: &Path) -> Option<Vec<f32>> {
    let mut reader = hound::WavReader::open(path).ok()?;
    let spec = reader.spec();
    if spec.channels != 1
        || spec.sample_rate == 0
        || reader.duration() > spec.sample_rate.saturating_mul(2)
        || spec.sample_format != hound::SampleFormat::Int
        || !(8..=32).contains(&spec.bits_per_sample)
    {
        return None;
    }
    let divisor = (1u32 << (spec.bits_per_sample - 1)) as f32;
    let input: Vec<_> = reader
        .samples::<i32>()
        .map(|sample| sample.map(|sample| sample as f32 / divisor))
        .collect::<Result<_, _>>()
        .ok()?;
    if input.is_empty() {
        return None;
    }
    if spec.sample_rate == RATE {
        return Some(input);
    }
    let step = f64::from(spec.sample_rate) / f64::from(RATE);
    let frames = (input.len() as f64 / step).ceil() as usize;
    Some(
        (0..frames)
            .map(|index| {
                let position = index as f64 * step;
                let left = input[position as usize];
                let right = input.get(position as usize + 1).copied().unwrap_or(left);
                left + (right - left) * position.fract() as f32
            })
            .collect(),
    )
}

fn pan(frame: &mut [f32; 2], value: f32, pan: u8) {
    if pan & 1 != 0 {
        frame[0] += value;
    }
    if pan & 2 != 0 {
        frame[1] += value;
    }
}

/// One four-operator OPN channel, shared by the MDT and PMD sequencers.
/// Registers are in hardware slot order, beginning with DT/MUL.
pub(crate) struct Fm {
    ops: [Operator; 4],
    algorithm: u8,
    feedback: f32,
    history: [f32; 2],
    released: bool,
}

impl Fm {
    pub(crate) fn new(flags: u8, voice: &[u8], mask: u8) -> Self {
        let algorithm = flags & 7;
        let feedback = (flags >> 3) & 7;
        let feedback = if feedback == 0 {
            0.0
        } else {
            0.5 * 2.0_f32.powi(i32::from(feedback) - 7)
        };
        let slots = [0, 2, 1, 3];
        let mut ops = slots.map(|slot| Operator::new(voice, slot));
        for (index, op) in ops.iter_mut().enumerate() {
            if mask & (1 << index) == 0 {
                op.gain = 0.0;
            }
        }

        Self {
            ops,
            algorithm,
            feedback,
            history: [0.0; 2],
            released: false,
        }
    }

    pub(crate) fn release(&mut self) {
        if !self.released {
            self.released = true;
            for op in &mut self.ops {
                op.stage = Stage::Release;
            }
        }
    }

    pub(crate) fn mix(
        &mut self,
        frames: &mut [[f32; 2]],
        base: f32,
        step: f32,
        volume: f32,
        pan_bits: u8,
    ) -> bool {
        let ops = &mut self.ops;
        for (i, frame) in frames.iter_mut().enumerate() {
            let gain = ops.each_mut().map(Operator::envelope);
            if self.released && gain.iter().all(|&gain| gain < 0.00001) {
                return false;
            }
            let op = |slot: usize, modulation: f32| {
                sine(ops[slot].phase + 2.0 * modulation) * gain[slot]
            };
            let first =
                sine(ops[0].phase + self.feedback * (self.history[0] + self.history[1])) * gain[0];
            self.history = [first, self.history[0]];
            let value = match self.algorithm {
                0 => op(3, op(2, op(1, first))),
                1 => op(3, op(2, first + op(1, 0.0))),
                2 => op(3, first + op(2, op(1, 0.0))),
                3 => op(3, op(1, first) + op(2, 0.0)),
                4 => (op(1, first) + op(3, op(2, 0.0))) * 0.5,
                5 => (op(1, first) + op(2, first) + op(3, first)) / 3.0,
                6 => (op(1, first) + op(2, 0.0) + op(3, 0.0)) / 3.0,
                _ => (first + op(1, 0.0) + op(2, 0.0) + op(3, 0.0)) * 0.25,
            } * volume;

            let frequency = (base + i as f32 * step).clamp(0.0, 0.45);
            for op in &mut *ops {
                op.phase = (op.phase + frequency * op.ratio + op.detune).fract();
            }
            pan(frame, value, pan_bits);
        }
        true
    }
}

#[derive(Clone, Copy)]
enum Stage {
    Attack,
    Decay,
    Sustain,
    Release,
}

struct Operator {
    stage: Stage,
    phase: f32,
    ratio: f32,
    detune: f32,
    level: f32,
    gain: f32,
    attack: f32,
    decay: f32,
    sustain: f32,
    release: f32,
    sustain_level: f32,
}

impl Operator {
    fn new(voice: &[u8], slot: usize) -> Self {
        let dt_mul = voice[slot];
        let detune = (dt_mul >> 4) & 7;
        let detune_sign = if detune & 4 == 0 { 1.0 } else { -1.0 };
        let multiple = dt_mul & 15;
        let attack = voice[8 + slot] & 31;
        let sustain_level = voice[20 + slot] >> 4;
        let rate = |rate: u8| {
            if rate == 0 {
                1.0
            } else {
                db_gain(60.0 / (20.0 * 2.0_f32.powf(-f32::from(rate) / 3.0) * RATE_F))
            }
        };
        Self {
            stage: Stage::Attack,
            phase: 0.0,
            ratio: if multiple == 0 {
                0.5
            } else {
                f32::from(multiple)
            },
            detune: detune_sign * f32::from(detune & 3) / RATE_F,
            level: 0.0,
            gain: db_gain(f32::from(voice[4 + slot] & 127) * 0.75),
            attack: 1.0 / (3.0 * 2.0_f32.powf(-f32::from(attack) / 3.2) * RATE_F).max(1.0),
            decay: rate(voice[12 + slot] & 31),
            sustain: rate(voice[16 + slot] & 31),
            release: rate((voice[20 + slot] & 15) * 2 + 1),
            sustain_level: db_gain(if sustain_level == 15 {
                93.0
            } else {
                f32::from(sustain_level) * 3.0
            }),
        }
    }

    fn envelope(&mut self) -> f32 {
        match self.stage {
            Stage::Attack => {
                self.level += self.attack * (1.2 - self.level);
                if self.level >= 0.999 {
                    self.level = 1.0;
                    self.stage = Stage::Decay;
                }
            }
            Stage::Decay => {
                self.level *= self.decay;
                if self.level <= self.sustain_level {
                    self.level = self.sustain_level;
                    self.stage = Stage::Sustain;
                }
            }
            Stage::Sustain => self.level *= self.sustain,
            Stage::Release => self.level *= self.release,
        }
        self.level * self.gain
    }
}

fn drum(kind: usize) -> Vec<f32> {
    let duration = [0.18, 0.2, 0.45, 0.26, 0.07, 0.075][kind];
    let mut seed = 12345u32;
    let mut phase = 0.0;
    let mut previous = 0.0;
    (0..(duration * RATE_F) as usize)
        .map(|i| {
            let time = i as f32 / RATE_F;
            let level = (-4.0 * time / duration).exp();
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = ((seed >> 8) & 0xffff) as f32 / 32768.0 - 1.0;
            let value = match kind {
                0 => {
                    phase += (45.0 + 120.0 * (-30.0 * time).exp()) / RATE_F;
                    sine(phase) * 1.5
                }
                1 | 3 => {
                    phase += if kind == 1 { 190.0 } else { 110.0 } / RATE_F;
                    noise * 0.7 + sine(phase) * 0.4
                }
                _ => (noise - previous) * 0.5,
            };
            previous = noise;
            value * level
        })
        .collect()
}
