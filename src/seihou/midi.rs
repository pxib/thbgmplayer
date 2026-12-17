use crate::{bgm::Track, game_data, pcm_cache::PcmCache};
use byteorder::{ByteOrder, LittleEndian, ReadBytesExt};
use encoding_rs::SHIFT_JIS;
use fluidsynth_rs::{BankSelect, Settings, Synth};
use midly::{MetaMessage, MidiMessage, Smf, Timing, TrackEventKind};
use rodio::Source;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub(crate) const RATE: u32 = 44_100;

#[derive(Clone, Copy, Debug)]
pub(crate) enum Member {
    Seihou {
        offset: u64,
        packed: u64,
        size: usize,
    },
    Touhou(usize),
}

impl Member {
    fn read(self, path: &Path) -> io::Result<Vec<u8>> {
        match self {
            Self::Touhou(index) => game_data::GameData::open(path)?.midi_member(index),
            Self::Seihou {
                offset,
                packed,
                size,
            } => read_seihou(&mut File::open(path)?, offset, packed, size),
        }
    }
}

fn read_seihou(file: &mut File, offset: u64, packed: u64, size: usize) -> io::Result<Vec<u8>> {
    const LIMIT: usize = 1024 * 1024;
    if size > LIMIT || packed > LIMIT as u64 {
        return Err(super::invalid("Oversized Shuusou Gyoku MIDI member"));
    }
    file.seek(SeekFrom::Start(offset))?;
    let mut packed = vec![0; packed as usize];
    file.read_exact(&mut packed)?;
    let bytes = game_data::decompress(&packed, size)?;
    if bytes.len() != size {
        return Err(super::invalid("Truncated Shuusou Gyoku MIDI member"));
    }
    Ok(bytes)
}

pub(super) fn load_tracks(path: &Path) -> io::Result<Vec<Track>> {
    let mut file = File::open(path)?;
    let mut magic = [0; 4];
    file.read_exact(&mut magic)?;
    let _checksum = file.read_u32::<LittleEndian>()?;
    let count = file.read_u32::<LittleEndian>()? as usize;
    let length = file.metadata()?.len();
    if &magic != b"PBG\x1a" || count > 256 || 12 + count as u64 * 12 > length {
        return Err(super::invalid("Invalid Shuusou Gyoku MIDI archive"));
    }
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        let size = file.read_u32::<LittleEndian>()? as usize;
        let offset = u64::from(file.read_u32::<LittleEndian>()?);
        let _checksum = file.read_u32::<LittleEndian>()?;
        entries.push((offset, size));
    }
    let mut tracks = Vec::with_capacity(count);
    for (index, &(offset, size)) in entries.iter().enumerate() {
        let end = entries.get(index + 1).map_or(length, |next| next.0);
        let packed = end
            .checked_sub(offset)
            .filter(|_| offset >= 12 + count as u64 * 12 && end <= length)
            .ok_or_else(|| super::invalid("Invalid Shuusou Gyoku MIDI member offset"))?;
        let member = Member::Seihou {
            offset,
            packed,
            size,
        };
        let bytes = read_seihou(&mut file, offset, packed, size)?;
        let metadata = metadata(&bytes, ORIGINAL_LOOPS.get(index).copied(), false)?;
        let mut track = Track::midi(
            format!("sh01_{:02}.mid", index + 1),
            member,
            metadata.frames,
            metadata.loop_points,
        )?;
        track.title = metadata.title;
        tracks.push(track);
    }
    Ok(tracks)
}

pub(crate) fn touhou_tracks(data: &mut game_data::GameData) -> io::Result<Vec<Track>> {
    let mut tracks = Vec::new();
    for (index, name) in data.midi_members() {
        let bytes = data.midi_member(index)?;
        if !has_notes(&bytes) {
            continue;
        }
        let metadata = metadata(&bytes, None, true)
            .map_err(|error| super::invalid(&format!("{name}: {error}")))?;
        let mut track = Track::midi(
            name,
            Member::Touhou(index),
            metadata.frames,
            metadata.loop_points,
        )?;
        track.title = metadata.title;
        tracks.push(track);
    }
    tracks.sort_by_key(|track| track.name.to_ascii_lowercase());
    Ok(tracks)
}

pub(crate) fn has_notes(bytes: &[u8]) -> bool {
    Smf::parse(bytes).is_ok_and(|score| score.tracks.iter().flatten().any(|event| {
        matches!(event.kind, TrackEventKind::Midi { message: MidiMessage::NoteOn { vel, .. }, .. } if vel.as_int() > 0)
    }))
}

struct Metadata {
    title: Option<String>,
    frames: u64,
    loop_points: Option<(u64, u64)>,
}

fn metadata(bytes: &[u8], original_loop: Option<(u64, u64)>, touhou: bool) -> io::Result<Metadata> {
    let score = Smf::parse(bytes).map_err(|error| super::invalid(&error.to_string()))?;
    let Timing::Metrical(division) = score.header.timing else {
        return Err(super::invalid("Expected a beat-based MIDI"));
    };
    if division.as_int() == 0 {
        return Err(super::invalid("Invalid MIDI tick division"));
    }
    let mut title = None;
    let mut tempos = Vec::new();
    let mut last = 0;
    let mut loop_start = None;
    let mut loop_end = None;
    for track in &score.tracks {
        let mut tick = 0u64;
        for event in track {
            tick += u64::from(event.delta.as_int());
            match event.kind {
                TrackEventKind::Meta(MetaMessage::TrackName(name)) if title.is_none() => {
                    let (decoded, _, _) = SHIFT_JIS.decode(name);
                    let trimmed = decoded.trim_matches(|c: char| c.is_whitespace() || c == '\0');
                    if !trimmed.is_empty() {
                        title = Some(trimmed.to_owned());
                    }
                }
                TrackEventKind::Meta(MetaMessage::Tempo(tempo)) => {
                    tempos.push((tick, u64::from(tempo.as_int().max(1))));
                }
                TrackEventKind::Midi {
                    message: MidiMessage::Controller { controller, value },
                    ..
                } if touhou && value.as_int() == 0 => match controller.as_int() {
                    2 => {
                        loop_start = Some(tick);
                    }
                    4 => {
                        loop_end = Some(tick);
                    }
                    _ => {}
                },
                _ => {}
            }
        }
        last = last.max(tick);
    }
    tempos.sort_by_key(|&(tick, _)| tick);
    let frame_at = |target: u64| {
        let mut elapsed = 0u128;
        let mut previous = 0;
        let mut tempo = 500_000;
        for &(tick, next) in tempos.iter().take_while(|&&(tick, _)| tick < target) {
            elapsed += u128::from(tick - previous) * u128::from(tempo);
            previous = tick;
            tempo = next;
        }
        elapsed += u128::from(target - previous) * u128::from(tempo);
        let divisor = u128::from(division.as_int()) * 1_000_000;
        ((elapsed * u128::from(RATE) + divisor / 2) / divisor) as u64
    };
    let loop_points =
        original_loop
            .or_else(|| loop_start.zip(loop_end))
            .and_then(|(start, end)| {
                (start < end && end <= last).then(|| (frame_at(start), frame_at(end)))
            });
    let frames = loop_points.map_or_else(|| frame_at(last) + u64::from(RATE), |(_, end)| end);
    if frames == 0 || frames > u64::from(RATE) * 20 * 60 {
        return Err(super::invalid(&format!("Invalid MIDI duration ({frames} frames, last tick {last}, loop {loop_start:?}..{loop_end:?})")));
    }
    Ok(Metadata {
        title,
        frames,
        loop_points,
    })
}

fn instrument_bank(path: &Path) -> io::Result<PathBuf> {
    if let Some(path) = std::env::var_os("THBGM_MIDI_BANK").filter(|path| !path.is_empty()) {
        return Ok(PathBuf::from(path));
    }
    let local = path.with_file_name("gm.sf2");
    if local.is_file() {
        return Ok(local);
    }
    #[cfg(windows)]
    if let Some(windows) = std::env::var_os("SystemRoot") {
        let bank = PathBuf::from(windows).join("System32/drivers/gm.dls");
        if bank.is_file() {
            return Ok(bank);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        "MIDI playback needs an instrument bank. Set THBGM_MIDI_BANK to an SF2 or DLS file.",
    ))
}

const BLOCK_SAMPLES: usize = 2048;

pub(crate) struct MidiSource {
    synth: Option<Synth>,
    render: [f32; BLOCK_SAMPLES],
    block: [i16; BLOCK_SAMPLES],
    cached_loop: PcmCache,
    repeat: Option<usize>,
    end: usize,
    rendered: usize,
    position: usize,
    replaying: bool,
}

impl MidiSource {
    pub(crate) fn open(
        path: &Path,
        member: Member,
        end: u64,
        repeat: Option<u64>,
        frame: u64,
    ) -> io::Result<Self> {
        let bytes = member.read(path)?;
        let bank = instrument_bank(path)?;
        // Microsoft's GM bank has no GS melodic variation banks. Use the
        // base GM programs so notes with SC-88Pro bank selections still sound.
        let bank_select = if matches!(member, Member::Touhou(_))
            && bank
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("gm.dls"))
        {
            BankSelect::Gm
        } else {
            BankSelect::Gs
        };
        let mut synth = Synth::new(Settings {
            sample_rate: RATE as f32,
            bank_select,
            ..Settings::default()
        });
        synth.load_soundfont_file(&bank).map_err(|error| {
            super::invalid(&format!(
                "Could not load MIDI bank {}: {error}",
                bank.display()
            ))
        })?;
        synth
            .load_midi(&bytes)
            .map_err(|error| super::invalid(&error.to_string()))?;
        let position = frame.min(end) as usize * 2;
        let end = end as usize * 2;
        let repeat = repeat.map(|start| start as usize * 2);
        let mut source = Self {
            synth: Some(synth),
            render: [0.0; BLOCK_SAMPLES],
            block: [0; BLOCK_SAMPLES],
            cached_loop: PcmCache::for_loop(repeat.map_or(0, |start| (end - start) * 2)),
            repeat,
            end,
            rendered: 0,
            position,
            replaying: false,
        };
        while source.rendered < source.position {
            source.render_block()?;
        }
        Ok(source)
    }

    fn render_block(&mut self) -> io::Result<()> {
        let count = self.block.len().min(self.end - self.rendered);
        self.synth
            .as_mut()
            .expect("MIDI synthesis is still active")
            .render(&mut self.render[..count]);
        let first_needed = self.position.min(self.repeat.unwrap_or(self.end));
        let skip = first_needed.saturating_sub(self.rendered).min(count);
        for (sample, value) in self.block[skip..count]
            .iter_mut()
            .zip(&self.render[skip..count])
        {
            *sample = (value.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        }
        if let Some(start) = self.repeat {
            let offset = start.saturating_sub(self.rendered).min(count);
            if offset < count {
                let mut bytes = [0; BLOCK_SAMPLES * 2];
                let bytes = &mut bytes[..(count - offset) * 2];
                LittleEndian::write_i16_into(&self.block[offset..count], bytes);
                self.cached_loop
                    .write((self.rendered + offset - start) * 2, bytes)?;
            }
        }
        self.rendered += count;
        if self.rendered == self.end {
            self.synth = None;
        }
        Ok(())
    }

    fn read_loop_block(&mut self, offset: usize, count: usize) -> io::Result<()> {
        let mut bytes = [0; BLOCK_SAMPLES * 2];
        let bytes = &mut bytes[..count * 2];
        self.cached_loop.read(offset * 2, bytes)?;
        LittleEndian::read_i16_into(bytes, &mut self.block[..count]);
        Ok(())
    }
}

impl Iterator for MidiSource {
    type Item = i16;

    fn next(&mut self) -> Option<Self::Item> {
        if self.position == self.end {
            self.position = self.repeat?;
            self.replaying = true;
        }
        let offset = if self.replaying {
            let offset = self.position - self.repeat?;
            if offset % BLOCK_SAMPLES == 0
                && self
                    .read_loop_block(offset, (self.end - self.position).min(BLOCK_SAMPLES))
                    .is_err()
            {
                self.position = self.end;
                self.repeat = None;
                return None;
            }
            offset
        } else {
            if self.position == self.rendered && self.render_block().is_err() {
                self.position = self.end;
                self.repeat = None;
                return None;
            }
            self.position
        };
        let sample = self.block[offset % BLOCK_SAMPLES];
        self.position += 1;
        Some(sample)
    }
}

impl Source for MidiSource {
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
        self.repeat
            .is_none()
            .then(|| Duration::from_secs_f64(self.end as f64 / (2.0 * f64::from(RATE))))
    }
}

// Original MUSIC.DAT pulse boundaries from ReC98's Shuusou Gyoku P0310-2.
// https://rec98.nmlgc.net/blog/2024-03-09
const ORIGINAL_LOOPS: &[(u64, u64)] = &[
    (16557, 94317),
    (75361, 183841),
    (31561, 93001),
    (4800, 89280),
    (1184, 77984),
    (73666, 181186),
    (8640, 104640),
    (31606, 158326),
    (961, 93121),
    (108481, 223681),
    (8641, 127681),
    (1198, 140398),
    (961, 62401),
    (75601, 185041),
    (90510, 183630),
    (6721, 141121),
    (961, 77761),
    (2880, 144960),
    (86401, 101761),
    (961, 43201),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn touhou_loop_uses_midi_controller_ticks_and_ignores_trailing_events() {
        // 96 ticks per beat, with a tempo change to 1 second per beat at the loop start.
        let events = [
            0, 0x90, 60, 100, 96, 0xb0, 2, 0, 0, 0xff, 0x51, 3, 0x0f, 0x42, 0x40, 96, 0x80, 60, 0,
            0, 0xb0, 4, 0, 96, 0xff, 0x2f, 0,
        ];
        let mut bytes = b"MThd\0\0\0\x06\0\0\0\x01\0\x60MTrk".to_vec();
        bytes.extend_from_slice(&(events.len() as u32).to_be_bytes());
        bytes.extend_from_slice(&events);
        assert!(has_notes(&bytes));
        let info = metadata(&bytes, None, true).unwrap();
        assert_eq!(info.loop_points, Some((22_050, 66_150)));
        assert_eq!(info.frames, 66_150);

        let empty = b"MThd\0\0\0\x06\0\0\0\x01\0\x60MTrk\0\0\0\x04\0\xff\x2f\0";
        assert!(!has_notes(empty));
    }
}
