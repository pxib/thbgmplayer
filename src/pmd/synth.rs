//! Mix PMD voices and sampled drums into the same PCM blocks used by playback and export.
#[path = "tones.rs"]
mod tones;

use super::{invalid, word, Kind, Part, Settings, RATE};
use crate::mdrv::synth::Mix;
use crate::pmd::CHUNK_FRAMES;
use std::{io, path::Path};

pub(super) struct Synth<'a> {
    bank: &'a [u8],
    voices: tones::Voices,
    mix: Mix<'a>,
    pcm: Vec<i16>,
    buffered: usize,
}

impl<'a> Synth<'a> {
    pub fn new(dir: &'a Path, data: &'a [u8]) -> io::Result<Self> {
        let data = data.get(1..).ok_or_else(invalid)?;
        let bank = data.get(word(data, 24)?..).ok_or_else(invalid)?;
        Ok(Self {
            bank,
            voices: tones::Voices::new()?,
            mix: Mix::new(dir),
            pcm: Vec::with_capacity(CHUNK_FRAMES * 2),
            buffered: 0,
        })
    }

    pub fn tick(
        &mut self,
        parts: &[Part],
        settings: &Settings,
        count: usize,
        write: &mut impl FnMut(&[i16]) -> io::Result<()>,
    ) -> io::Result<()> {
        let end = self.buffered + count;
        // The sequencer always places the rhythm part after the melodic parts.
        let (drums, voices) = parts.split_last().ok_or_else(invalid)?;
        self.voices.mix(
            voices,
            settings,
            self.bank,
            &mut self.mix.frames(end)[self.buffered..],
        )?;
        if drums.drum_mask != 0 && drums.remaining == drums.length {
            self.drums(drums.drum_mask, settings);
        }
        // Some early scores stack loud carriers and percussion. Compress
        // just the peaks before the shared mixer converts to signed PCM.
        for sample in self.mix.frames(end)[self.buffered..].iter_mut().flatten() {
            let excess = sample.abs() - 0.85;
            if excess > 0.0 {
                *sample = (0.85 + 0.15 * excess / (0.15 + excess)).copysign(*sample);
            }
        }
        self.buffered = end;
        while self.buffered >= CHUNK_FRAMES {
            self.mix.take(CHUNK_FRAMES, &mut self.pcm);
            write(&self.pcm)?;
            self.buffered -= CHUNK_FRAMES;
        }
        Ok(())
    }

    pub fn finish(mut self, mut write: impl FnMut(&[i16]) -> io::Result<()>) -> io::Result<()> {
        if self.buffered > 0 {
            self.mix.take(self.buffered, &mut self.pcm);
            write(&self.pcm)?;
        }
        Ok(())
    }

    fn drums(&mut self, keys: u16, settings: &Settings) {
        // PMD's eleven rhythm keys select six OPNA samples. Toms and
        // cymbals have separate keys for their stereo positions.
        let mut mask = 0;
        let mut pan = [3; 6];
        let mut levels = settings.drum_levels;
        for (bit, (drum, side, level)) in [
            (0, 3, 31),
            (1, 3, 31),
            (4, 2, 31),
            (4, 3, 31),
            (4, 1, 31),
            (5, 3, 19),
            (1, 3, 31),
            (3, 1, 28),
            (2, 1, 29),
            (2, 3, 31),
            (2, 2, 30),
        ]
        .into_iter()
        .enumerate()
        {
            if keys & (1 << bit) != 0 {
                mask |= 1 << drum;
                pan[drum] = side;
                levels[drum] = levels[drum].min(level);
            }
        }
        self.mix.drums(
            self.buffered,
            mask,
            attenuate(settings.drum_volume, settings.attenuation[2]),
            levels,
            pan,
            RATE as usize * 2,
        );
    }
}

fn attenuate(volume: u8, amount: u8) -> u8 {
    ((u16::from(volume) * (256 - u16::from(amount))) >> 8) as u8
}

fn ssg_level(part: &Part, level: i32, age: u32) -> i16 {
    let [attack, decay, sustain, release, initial] = part.envelope;
    let age = age as i32;
    let level = if part.extended {
        // Approximate the extended five-byte ADSR in PMD ticks.
        let rise = (32 - i32::from(attack & 31)) / 2;
        let peak = 15 - i32::from(release >> 4);
        let envelope = if age < rise {
            i32::from(initial & 15) + (15 - i32::from(initial & 15)) * age / rise
        } else {
            (15 - (age - rise) * i32::from(decay & 31) / 8).max(peak)
                - (age - rise) * i32::from(sustain & 31) / 32
        };
        level * envelope.clamp(0, 15) / 15
    } else if age >= i32::from(attack) {
        let drop = if sustain == 0 {
            0
        } else {
            (age - i32::from(attack)) / i32::from(sustain)
        };
        level + i32::from(decay as i8) - drop
    } else {
        level
    };
    level.clamp(0, 15) as i16
}

fn modulation(part: &Part, age: u32) -> i32 {
    let [_, speed, step, depth] = part.lfo;
    if part.modulation == 0 || depth == 0 {
        return 0;
    }
    let n = age / u32::from(speed.max(1));
    let depth = u32::from(depth);
    let value = if part.waveform == 6 || depth == 255 {
        n.min(depth) as i32
    } else {
        let phase = (n + depth) % (depth * 4);
        depth as i32 - (phase as i32 - 2 * depth as i32).abs()
    };
    value * i32::from(step as i8)
}
