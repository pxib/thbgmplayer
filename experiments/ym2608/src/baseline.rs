//! Original software oscillator retained for A/B comparisons only.
use super::*;
use crate::mdrv::synth::{db_gain, Fm};

pub(super) struct Voices([Voice; 12]);

impl Voices {
    pub(super) fn new() -> io::Result<Self> {
        Ok(Self(Default::default()))
    }

    pub(super) fn mix(
        &mut self,
        parts: &[Part],
        settings: &Settings,
        bank: &[u8],
        frames: &mut [[f32; 2]],
    ) -> io::Result<()> {
        for (voice, part) in self.0.iter_mut().zip(parts) {
            voice.tick(part, settings, bank, frames)?;
        }
        Ok(())
    }
}

#[derive(Default)]
struct Voice {
    fm: Option<Fm>,
    phase: f32,
    noise_phase: f32,
    noise: u32,
    frequency: f32,
    gain: f32,
    age: u32,
    lfo_periods: u32,
    release: u32,
    envelope: i16,
}

impl Voice {
    fn tick(
        &mut self,
        part: &Part,
        settings: &Settings,
        bank: &[u8],
        frames: &mut [[f32; 2]],
    ) -> io::Result<()> {
        let fm = part.kind == Kind::Fm;
        if let Some(key) = part.pitch.filter(|_| part.remaining > part.cut) {
            if part.remaining == part.length && !part.tied {
                self.age = 0;
                if part.modulation & 4 == 0 {
                    self.lfo_periods = 0;
                }
                self.release = 0;
                self.envelope = 0;
                if fm {
                    // Embedded records contain a program ID, six groups of
                    // four register bytes, then the feedback/algorithm byte.
                    let patch = bank
                        .as_chunks::<26>()
                        .0
                        .iter()
                        .find(|p| p[0] == part.program)
                        .ok_or_else(invalid)?;
                    self.fm = Some(Fm::new(patch[25], &patch[1..25], part.slots));
                }
            }
            let fraction = f32::from(part.length - part.remaining) / f32::from(part.length);
            let pitch =
                f32::from(key) + fraction * (f32::from(part.slide.unwrap_or(key)) - f32::from(key));
            // One Timer A interrupt spans 64 Timer B base periods.
            let lfo = modulation(part, self.lfo_periods / 64);
            if self.age >= u32::from(part.lfo[0]) {
                self.lfo_periods += if part.lfo_timer_a {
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
            let amplitude = if part.modulation & 2 != 0 { lfo } else { 0 };
            let level = i32::from(attenuate(
                part.level,
                settings.attenuation[usize::from(!fm)],
            )) + amplitude;
            let hz = 16.351_599 * 2.0_f32.powf(pitch / 12.0);
            if fm {
                let fnum = 618.0 * 2.0_f32.powf((pitch % 12.0) / 12.0);
                self.frequency = hz * (1.0 + detune / fnum) / RATE as f32;
                self.gain = 0.42 * db_gain((127 - level.clamp(0, 127)) as f32 * 0.75);
            } else {
                let period = (124_800.0 / (2.0 * hz)).round() - detune;
                self.frequency = 124_800.0 / period.max(6.0) / RATE as f32;
                self.envelope = ssg_level(part, level, self.age);
            }
            self.age += 1;
        } else if let Some(channel) = &mut self.fm {
            channel.release();
        } else if self.envelope > 0 {
            self.release += 1;
            let rr = u32::from(part.envelope[3]);
            if part.extended {
                self.envelope -= 1;
            } else if rr == 0 {
                self.envelope = 0;
            } else if self.release.is_multiple_of(rr) {
                self.envelope -= 1;
            }
        }
        if let Some(channel) = &mut self.fm {
            if !channel.mix(frames, self.frequency, 0.0, self.gain, part.pan) {
                self.fm = None;
            }
        } else if self.envelope > 0 {
            self.ssg(part, frames);
        }
        Ok(())
    }

    fn ssg(&mut self, part: &Part, frames: &mut [[f32; 2]]) {
        let tone = part.program & 7 != 0;
        let noise = part.program & 0x38 != 0;
        if !tone && !noise {
            return;
        }
        let gain = 0.10 * db_gain(f32::from(15 - self.envelope) * 3.0);
        let step = 124_800.0 / f32::from((part.noise & 31).max(1)) / RATE as f32;
        if self.noise == 0 {
            self.noise = 1;
        }
        for frame in frames {
            self.phase = (self.phase + self.frequency).fract();
            if noise {
                self.noise_phase += step;
                while self.noise_phase >= 1.0 {
                    self.noise_phase -= 1.0;
                    self.noise = (self.noise >> 1) | (((self.noise ^ (self.noise >> 3)) & 1) << 16);
                }
            }
            let high = (!tone || self.phase < 0.5) && (!noise || self.noise & 1 != 0);
            let sample = if high { gain } else { -gain };
            frame[0] += sample;
            frame[1] += sample;
        }
    }
}
