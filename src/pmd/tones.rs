//! Convert PMD part state to YM2608 register writes at each sequencer tick.
use super::{attenuate, invalid, modulation, ssg_level, Kind, Part, Settings};
use std::io;
use thbgm_ym2608_core::Chip;

// PMD key masks use logical operator order. The registers store 1, 3, 2, 4.
const SLOTS: [u8; 4] = [1, 4, 2, 8];
const CARRIERS: [u8; 8] = [8, 8, 8, 8, 10, 14, 14, 15];

struct Tone {
    pitch: f32,
    detune: f32,
    level: i32,
}

fn fm(chip: &mut Chip, channel: usize, part: &Part, patch: &[u8; 26], tone: Tone, split: bool) {
    let Tone {
        pitch,
        detune,
        level,
    } = tone;
    let offset = (channel % 3) as u16 + if channel >= 3 { 0x100 } else { 0 };
    let start = part.remaining == part.length && !part.tied;
    if start {
        chip.write(0xb0 + offset, patch[25] & 0x3f);
        chip.write(0xb4 + offset, part.pan << 6);
    }
    let carriers = CARRIERS[(patch[25] & 7) as usize];
    let block = (pitch / 12.0) as u16;
    let number = (618.0 * 2.0f32.powf((pitch % 12.0) / 12.0) + detune)
        .round()
        .clamp(1., 2047.) as u16;
    let freq = block << 11 | number;
    let mut set_pitch = |reg| {
        chip.write(reg + 4, (freq >> 8) as u8);
        chip.write(reg, freq as u8);
    };
    if split && channel == 2 {
        for (i, reg) in [0xa9, 0xaa, 0xa8, 0xa2].into_iter().enumerate() {
            if part.slots & (1 << i) != 0 {
                set_pitch(reg);
            }
        }
    } else {
        set_pitch(0xa0 + offset);
    }
    for (slot, mask) in SLOTS.into_iter().enumerate() {
        if part.slots & mask == 0 {
            continue;
        }
        let op = offset + slot as u16 * 4;
        if start {
            for group in [0, 2, 3, 4, 5] {
                chip.write(0x30 + op + group as u16 * 16, patch[1 + slot + group * 4]);
            }
            chip.write(0x90 + op, 0);
        }
        let mut tl = patch[5 + slot] & 127;
        if carriers & mask != 0 {
            tl = tl
                .saturating_add((127 - level.clamp(0, 127)) as u8)
                .min(127);
        }
        chip.write(0x40 + op, tl);
    }
}

#[derive(Default)]
struct Voice {
    age: u32,
    lfo_periods: u32,
    release: u32,
    envelope: i16,
}

pub(super) struct Voices {
    chip: Chip,
    parts: [Voice; 12],
    keys: [u8; 6],
    mixer: u8,
    split: bool,
}

impl Voices {
    pub(super) fn new() -> io::Result<Self> {
        Ok(Self {
            chip: Chip::new()?,
            parts: Default::default(),
            keys: [0; 6],
            mixer: 0x3f,
            split: false,
        })
    }

    pub(super) fn mix(
        &mut self,
        voices: &[Part],
        settings: &Settings,
        bank: &[u8],
        frames: &mut [[f32; 2]],
    ) -> io::Result<()> {
        let chip = &mut self.chip;
        let split = voices.len() > 9;
        if split && !self.split {
            chip.write(0x27, 0x40);
            self.split = true;
        }
        let mut wanted = [0u8; 6];
        let mut retrigger = [0u8; 6];
        for (index, part) in voices.iter().enumerate() {
            let v = &mut self.parts[index];
            let Some(key) = part.pitch.filter(|_| part.remaining > part.cut) else {
                if part.kind == Kind::Ssg && v.envelope > 0 {
                    v.release += 1;
                    let rr = u32::from(part.envelope[3]);
                    if part.extended {
                        v.envelope -= 1;
                    } else if rr == 0 {
                        v.envelope = 0;
                    } else if v.release.is_multiple_of(rr) {
                        v.envelope -= 1;
                    }
                    chip.write(8 + index as u16, v.envelope as u8);
                }
                continue;
            };
            let start = part.remaining == part.length && !part.tied;
            if start {
                v.age = 0;
                v.release = 0;
                if part.modulation & 4 == 0 {
                    v.lfo_periods = 0;
                }
            }
            let t = f32::from(part.length - part.remaining) / f32::from(part.length);
            let pitch =
                f32::from(key) + t * (f32::from(part.slide.unwrap_or(key)) - f32::from(key));
            let lfo = modulation(part, v.lfo_periods / 64);
            if v.age >= u32::from(part.lfo[0]) {
                v.lfo_periods += if part.lfo_timer_a {
                    u32::from(settings.periods)
                } else {
                    64
                };
            }
            let detune = f32::from(part.detune)
                + if part.modulation & 1 != 0 {
                    lfo as f32
                } else {
                    0.0
                };
            let ssg = part.kind == Kind::Ssg;
            let level = i32::from(attenuate(
                part.level,
                settings.attenuation[usize::from(ssg)],
            )) + if part.modulation & 2 != 0 { lfo } else { 0 };
            if ssg {
                let period = (124_800.0 / (32.703_197 * 2.0f32.powf(pitch / 12.0)) - detune)
                    .round()
                    .clamp(1., 4095.) as u16;
                chip.write(2 * index as u16, period as u8);
                chip.write(2 * index as u16 + 1, (period >> 8) as u8);
                let mask = 0x09 << index;
                self.mixer = (self.mixer | mask) & !(part.program & mask);
                if part.program & 0x38 != 0 {
                    chip.write(6, part.noise & 31);
                }
                v.envelope = ssg_level(part, level, v.age);
                chip.write(8 + index as u16, v.envelope as u8);
            } else {
                // PMD visits PSG, D-F, A-C, then the split FM3 parts.
                let channel = if index < 6 { index } else { (index - 6).min(2) };
                let patch = bank
                    .as_chunks::<26>()
                    .0
                    .iter()
                    .find(|p| p[0] == part.program)
                    .ok_or_else(invalid)?;
                fm(
                    chip,
                    channel,
                    part,
                    patch,
                    Tone {
                        pitch,
                        detune,
                        level,
                    },
                    split,
                );
                wanted[channel] |= part.slots;
                if start {
                    retrigger[channel] |= part.slots;
                }
            }
            v.age += 1;
        }
        chip.write(7, self.mixer);
        for channel in 0..6 {
            let code = [0, 1, 2, 4, 5, 6][channel];
            let held = self.keys[channel] & wanted[channel] & !retrigger[channel];
            if self.keys[channel] != held {
                chip.write(0x28, code | (held << 4));
            }
            if held != wanted[channel] {
                chip.key_on(code | (wanted[channel] << 4));
            }
        }
        self.keys = wanted;

        chip.mix(frames);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::tests::{pcm, pitch, score};
    use super::Chip;

    fn tone(part: usize, notes: &[u8]) -> Vec<i16> {
        let mut patch = [0; 26];
        patch[1..5].fill(1);
        patch[9..13].fill(31);
        patch[21..25].fill(15);
        patch[25] = 7;
        let mut commands = notes.to_vec();
        commands.push(0x80);
        pcm(&score(part, &commands, &[], &patch))
    }

    #[test]
    fn both_fm_banks_play_a440_on_the_selected_side() {
        for part in 0..6 {
            let pan = if part % 2 == 0 { 2 } else { 1 };
            let samples = tone(part, &[0xec, pan, 0xfd, 110, 0x49, 96]);
            let silent = usize::from(pan == 2);
            assert!(samples.iter().skip(silent).step_by(2).all(|&s| s == 0));
            let hz = pitch(&samples[1 - silent..]);
            assert!((hz - 440.).abs() < 2., "channel {part} measured {hz} Hz");
        }
    }

    #[test]
    fn ssg_is_centered_and_tuned() {
        let samples = tone(6, &[0xfd, 14, 0x39, 96]);
        assert!(samples.as_chunks::<2>().0.iter().all(|p| p[0] == p[1]));
        let hz = pitch(&samples);
        assert!((hz - 440.).abs() < 2., "measured {hz} Hz");
    }

    #[test]
    fn retrigger_restarts_the_attack_and_rest_releases_it() {
        let notes = [0xfd, 110, 0x49, 24, 0x49, 24, 0x0f, 24];
        let retriggered = tone(0, &notes);
        let tied = tone(0, &[0xfd, 110, 0x49, 24, 0xfb, 0x49, 24, 0x0f, 24]);
        let third = tied.len() / 3;
        assert_eq!(&retriggered[..third - 4], &tied[..third - 4]);
        assert_ne!(&retriggered[third..2 * third], &tied[third..2 * third]);
        assert!(retriggered[third..2 * third]
            .iter()
            .any(|s| s.unsigned_abs() > 200));
        assert!(retriggered[third * 5 / 2..]
            .iter()
            .all(|s| s.unsigned_abs() < 10));
    }

    #[test]
    fn no_phase_drift_across_irregular_buffers() {
        let tone = || {
            let mut chip = Chip::new().unwrap();
            for (reg, value) in [(0, 27), (1, 1), (7, 0x3e), (8, 15)] {
                chip.write(reg, value);
            }
            chip
        };
        let mut expected = vec![[0.; 2]; 44101];
        let mut actual = expected.clone();
        tone().mix(&mut expected);
        let mut chip = tone();
        for chunk in actual.chunks_mut(701) {
            chip.mix(chunk);
        }
        assert_eq!(actual, expected);
    }
}
