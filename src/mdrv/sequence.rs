use super::word;
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Channel {
    Fm,
    Ssg,
    Rhythm,
}

#[derive(Clone, Copy)]
pub(super) struct Note {
    pub tick: usize,
    pub gate: usize,
    pub span: usize,
    pub pitch: u8,
    pub volume: u8,
    pub program: u8,
    pub detune: i8,
    pub sweep: i16,
    pub pan: u8,
    pub noise: u8,
    pub rhythm_levels: [u8; 6],
    pub rhythm_pan: [u8; 6],
}

pub(super) struct Track {
    pub channel: Channel,
    pub notes: Vec<Note>,
    pub tempos: Vec<(usize, u8)>,
    pub end: usize,
    pub loop_start: Option<usize>,
}

pub(super) fn decode(bytes: &[u8], start: usize, channel: Channel) -> Option<Track> {
    let mut track = Track {
        channel,
        notes: Vec::new(),
        tempos: Vec::new(),
        end: 0,
        loop_start: None,
    };
    let mut note = Note {
        tick: 0,
        gate: 0,
        span: 0,
        pitch: 0,
        volume: if channel == Channel::Ssg { 12 } else { 0x60 },
        program: 0,
        detune: 0,
        sweep: 0,
        pan: 3,
        noise: 0,
        rhythm_levels: [31; 6],
        rhythm_pan: [3; 6],
    };
    let mut position = start;
    let mut seen = HashMap::new();
    let mut counters = HashMap::<usize, u8>::new();
    let mut repeat_one = None;
    let mut repeat_two = None;
    let mut return_to = None;
    let mut gate = 8;
    let mut transpose = 0;
    let max_volume = if channel == Channel::Ssg { 15 } else { 127 };
    for _ in 0..100_000 {
        if track.end > 160_000 {
            return None;
        }
        let offset = position;
        seen.entry(offset).or_insert(track.end);
        let op = *bytes.get(position)?;
        position += 1;
        let count = match op {
            0xe1..=0xe3 | 0xe5 | 0xfe | 0xff => 0,
            0xe8 | 0xed | 0xf2 | 0xfb..=0xfd => 4,
            0xee | 0xf3 | 0xf9 | 0xfa => 2,
            0xf6 | 0xf7 => 3,
            0xf1 if channel == Channel::Rhythm => 2,
            0xec if channel == Channel::Rhythm => {
                if bytes.get(position)? & 0x80 != 0 {
                    2
                } else {
                    7
                }
            }
            _ => 1,
        };
        let args = bytes.get(position..position + count)?;
        position += count;
        let branch = |base: usize, argument| -> Option<usize> {
            let delta = word(args, argument)? as i16;
            let target = base.checked_add_signed(isize::from(delta))?;
            (target < bytes.len()).then_some(target)
        };
        match op {
            0x00..=0x8b | 0xf2 => {
                let (pitch, mut len, sweep) = if op == 0xf2 {
                    (args[0], usize::from(args[1]), word(args, 2)? as i16)
                } else {
                    (op, usize::from(args[0]), 0)
                };
                if pitch > 0x8b || pitch & 0x0f > 11 {
                    return None;
                }
                while bytes.get(position..position + 2) == Some(&[0x91, pitch]) && op != 0xf2 {
                    len += usize::from(*bytes.get(position + 2)?);
                    position += 3;
                }
                let slur = bytes.get(position) == Some(&0x91);
                position += usize::from(slur);
                note.tick = track.end;
                note.pitch = (i16::from(pitch >> 4) * 12 + i16::from(pitch & 15) + transpose)
                    .clamp(0, 107) as u8;
                note.gate = if slur || op == 0xf2 || gate == 0 {
                    len.max(1)
                } else {
                    (len * gate / 8).max(1)
                };
                note.span = 0;
                note.sweep = sweep;
                if let Some(previous) = track.notes.last_mut() {
                    previous.span = note.tick - previous.tick;
                }
                track.notes.push(note);
                track.end += len;
            }
            0x90 => {
                track.end += usize::from(args[0]);
                position += usize::from(bytes.get(position) == Some(&0x91));
            }
            0xe0 => repeat_one = Some((position, usize::from(args[0]).max(1), None)),
            0xe1 => {
                if let Some((_, 1, end)) = repeat_one {
                    position = end?;
                    repeat_one = None;
                }
            }
            0xe2 => {
                let (start, left, _) = repeat_one?;
                repeat_one = (left > 1).then_some((start, left - 1, Some(position)));
                if left > 1 {
                    position = start;
                }
            }
            0xe4 => repeat_two = Some((position, usize::from(args[0]).max(1))),
            0xe5 => {
                let (start, left) = repeat_two?;
                repeat_two = (left > 1).then_some((start, left - 1));
                if left > 1 {
                    position = start;
                }
            }
            0xe6 => note.detune = args[0] as i8,
            0xe7 => transpose = i16::from(args[0] as i8),
            0xe9 => track.tempos.push((track.end, args[0])),
            0xea => gate = usize::from(args[0].min(8)),
            0xeb => note.program = args[0],
            0xec if channel == Channel::Rhythm => {
                if args[0] & 0x80 == 0 {
                    note.volume = args[0];
                    note.rhythm_levels.copy_from_slice(&args[1..]);
                } else {
                    *note.rhythm_levels.get_mut(usize::from(args[0] & 0x7f))? = args[1];
                }
            }
            0xec => note.volume = args[0],
            0xef => note.noise = args[0],
            0xf1 if channel == Channel::Rhythm => {
                *note.rhythm_pan.get_mut(usize::from(args[0]))? = args[1];
            }
            0xf1 => note.pan = args[0],
            0xf3 => {
                let target = branch(offset + 2, 0)?;
                let tick = *seen.get(&target)?;
                track.loop_start = (tick < track.end).then_some(tick);
                return Some(track);
            }
            0xf4 => note.volume = note.volume.saturating_add(args[0]).min(max_volume),
            0xf5 => note.volume = note.volume.saturating_sub(args[0]),
            0xf6 => {
                counters.insert(branch(position, 1)?, args[0]);
            }
            0xf7 => {
                let left = counters.entry(offset + 1).or_insert(args[0]);
                *left = left.saturating_sub(1);
                if *left != 0 {
                    position = branch(offset + 3, 1)?;
                }
            }
            0xf9 => {
                let target = branch(position, 0)?;
                if counters.get(&target) == Some(&1) {
                    position = target + 3;
                }
            }
            0xfa => {
                if return_to.replace(position).is_some() {
                    return None;
                }
                position = word(args, 0)?;
            }
            0xff => match return_to.take() {
                Some(caller) => position = caller,
                None => return Some(track),
            },
            // Register, envelope and LFO commands advance by their operands.
            0xe3 | 0xe8 | 0xed | 0xee | 0xf0 | 0xf8 | 0xfb..=0xfe => {}
            _ => return None,
        }
    }
    None
}
