//! Soundtrack and Music Room data from Touhou Koumakyou: New Classic.

use crate::bgm::Track;
use byteorder::{BigEndian, LittleEndian, ReadBytesExt};
use rodio::Source;
use ruopus::OpusDecoder;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

const INDEX_NAME: &str = "th06MD.dat";
const BANKS: [(&str, &str, &str); 2] = [("bgm", "", "New Classic"), ("bgm2", "o", "Classic")];
const TRACKS_PER_BANK: u32 = 18;
const POS_RATE: u64 = 44_100;
pub(crate) const SAMPLE_RATE: u32 = 48_000;
const PACKET_FRAMES: usize = 960;
const PACKET_HEADER_SIZE: usize = 8;
const PACKET_SIZE: usize = 480;
const BLOCK_SIZE: usize = PACKET_HEADER_SIZE + PACKET_SIZE;
const SEEK_PREROLL_PACKETS: u64 = 4;
const MAX_METADATA: usize = 2 * 1024 * 1024;

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn named(path: &Path, expected: &str) -> bool {
    path.file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case(expected))
}

pub(crate) fn is_index(path: &Path) -> bool {
    named(path, INDEX_NAME) && path.parent().is_some_and(|parent| named(parent, "data"))
}

pub(crate) fn game_folder(index: &Path) -> Option<&Path> {
    if is_index(index) {
        index.parent()?.parent()
    } else {
        None
    }
}

pub(crate) fn find_index(path: &Path) -> Option<PathBuf> {
    let data = if path.is_dir() {
        if named(path, "data") {
            path.to_owned()
        } else {
            path.join("data")
        }
    } else if is_index(path) {
        path.parent()?.to_owned()
    } else if named(path, "th06nc.exe") {
        path.parent()?.join("data")
    } else {
        return None;
    };
    let index = data.join(INDEX_NAME);
    (index.is_file()
        && BANKS.iter().any(|(bank, _, _)| {
            (1..=TRACKS_PER_BANK).any(|number| {
                data.join(bank)
                    .join(format!("th06_{number:02}.opus"))
                    .is_file()
            })
        }))
    .then_some(index)
}

pub(crate) fn load_tracks(index: &Path) -> io::Result<Vec<Track>> {
    let data = index.parent().unwrap_or(Path::new("."));
    let mut archive = Pkgl::open(index)?;
    let strings = music_strings(&data.join("th06IN.dat")).unwrap_or_default();
    let mut tracks = Vec::new();
    for (bank, suffix, label) in BANKS {
        for number in 1..=TRACKS_PER_BANK {
            let stem = format!("th06_{number:02}");
            let name = format!("{bank}/{stem}.opus");
            let audio = match File::open(data.join(&name)) {
                Ok(file) => file,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            let info = OpusInfo::read(audio)?;
            let pos_name = format!("{stem}{suffix}.pos");
            let pos = match fs::read(data.join(bank).join(&pos_name)) {
                Ok(bytes) => bytes,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    archive.member(&pos_name)?
                }
                Err(error) => return Err(error),
            };
            let points = loop_points(&pos, info.frames())?;
            let mut track = Track::new_classic(name, info, points)?;
            let slot = number - 1;
            let title = strings
                .get(&format!("MD_{slot:02}_TITLE"))
                .map_or(stem.as_str(), String::as_str);
            track.title = Some(format!("{title} ({label})"));
            track.commentary = strings
                .get(&format!("MD_{slot:02}_DESC"))
                .map(|text| Arc::from(text.trim_start_matches(['\u{1}', '\u{feff}']).trim()));
            tracks.push(track);
        }
    }
    Ok(tracks)
}

fn loop_points(bytes: &[u8], frames: u64) -> io::Result<(u64, u64)> {
    let mut bytes = bytes;
    let convert = |value| (u64::from(value) * u64::from(SAMPLE_RATE) + POS_RATE / 2) / POS_RATE;
    let start = convert(bytes.read_u32::<LittleEndian>()?);
    // Some stock tracks have a loop end slightly past the last decoded frame.
    let end = convert(bytes.read_u32::<LittleEndian>()?).min(frames);
    if start >= end {
        return Err(invalid("Invalid New Classic .pos loop points"));
    }
    Ok((start, end))
}

fn music_strings(path: &Path) -> io::Result<HashMap<String, String>> {
    let bytes = Pkgl::open(path)?.member("localization.msgpack")?;
    let strings: HashMap<String, HashMap<String, String>> =
        rmp_serde::from_slice(&bytes).map_err(io::Error::other)?;
    Ok(strings
        .into_iter()
        .filter(|(key, _)| key.starts_with("MD_"))
        .filter_map(|(key, mut translations)| {
            let (primary, fallback) = if key.ends_with("_DESC") {
                ("ja", "en")
            } else {
                ("en", "ja")
            };
            translations
                .remove(primary)
                .or_else(|| translations.remove(fallback))
                .map(|text| (key, text))
        })
        .collect())
}

struct PackageMember {
    offset: u64,
    stored: usize,
    size: usize,
    key: u32,
    compressed: bool,
}

struct Pkgl {
    file: File,
    members: HashMap<String, PackageMember>,
}

// PKGL layout: https://github.com/TheophileECE/touhou-6-nc-music-replacer/blob/main/core.py
impl Pkgl {
    fn open(path: &Path) -> io::Result<Self> {
        let mut file = File::open(path)?;
        let len = file.metadata()?.len();
        let mut magic = [0; 4];
        file.read_exact(&mut magic)?;
        let table_size = file.read_u32::<LittleEndian>()? as usize;
        let payload_start = 8 + table_size as u64;
        if &magic != b"PKGL" || table_size > MAX_METADATA || payload_start > len {
            return Err(invalid("Invalid New Classic PKGL header"));
        }
        let stem = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .ok_or_else(|| invalid("Invalid New Classic archive filename"))?;
        let mut table = vec![0; table_size];
        file.read_exact(&mut table)?;
        decrypt(&mut table, crc32fast::hash(stem.as_bytes()));
        let mut table = table.as_slice();
        let mut members = HashMap::new();
        while !table.is_empty() {
            let flags = table.read_u16::<LittleEndian>()?;
            let key = table.read_u32::<LittleEndian>()?;
            let size = table.read_u64::<LittleEndian>()?;
            let stored = table.read_u64::<LittleEndian>()?;
            let offset = table.read_u64::<LittleEndian>()?;
            let name_len = usize::from(table.read_u16::<LittleEndian>()?);
            let (name, rest) = table
                .split_at_checked(name_len)
                .ok_or_else(|| invalid("Invalid New Classic PKGL filename"))?;
            table = rest;
            // Other PKGL members may contain large assets. Read only bounded metadata.
            if size > MAX_METADATA as u64 || stored > MAX_METADATA as u64 {
                continue;
            }
            if offset < payload_start || offset > len || stored > len - offset {
                return Err(invalid("Invalid New Classic PKGL member range"));
            }
            let name = std::str::from_utf8(name).map_err(io::Error::other)?;
            members.insert(
                name.to_ascii_lowercase(),
                PackageMember {
                    offset,
                    stored: stored as usize,
                    size: size as usize,
                    key,
                    compressed: flags & 1 != 0,
                },
            );
        }
        Ok(Self { file, members })
    }

    fn member(&mut self, name: &str) -> io::Result<Vec<u8>> {
        let member = self.members.get(name).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("Missing PKGL member {name}"),
            )
        })?;
        self.file.seek(SeekFrom::Start(member.offset))?;
        let mut bytes = vec![0; member.stored];
        self.file.read_exact(&mut bytes)?;
        decrypt(&mut bytes, member.key);
        if member.compressed {
            let decoder = ruzstd::decoding::StreamingDecoder::new(bytes.as_slice())
                .map_err(io::Error::other)?;
            let mut output = Vec::with_capacity(member.size);
            decoder
                .take(member.size as u64 + 1)
                .read_to_end(&mut output)?;
            bytes = output;
        }
        if bytes.len() != member.size {
            return Err(invalid("Invalid New Classic PKGL member size"));
        }
        Ok(bytes)
    }
}

fn decrypt(bytes: &mut [u8], seed: u32) {
    fn mix(mut state: u64) -> u64 {
        state = (state ^ (state >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
        state = (state ^ (state >> 27)).wrapping_mul(0x94D049BB133111EB);
        state ^ (state >> 31)
    }
    const STEP: u64 = 0x9E3779B97F4A7C15;
    let seed = u64::from(seed);
    let state = ((seed * 0x9E3779B1 + 1) ^ (seed << 32)).wrapping_add(STEP);
    let first = mix(state).to_le_bytes();
    let second = mix(state.wrapping_add(STEP)).to_le_bytes();
    for (byte, mask) in bytes
        .iter_mut()
        .zip(first.into_iter().chain(second).cycle())
    {
        *byte ^= mask;
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct OpusInfo {
    channels: u16,
    pre_skip: u64,
    data_offset: u64,
    frames: u64,
}

impl OpusInfo {
    // TH06NC uses Nintendo Opus with fixed-size, 20 ms packets.
    // Container reference: https://github.com/vgmstream/vgmstream/blob/master/src/meta/opus.c
    fn read(mut file: File) -> io::Result<Self> {
        let len = file.metadata()?.len();
        if file.read_u32::<LittleEndian>()? != 0x8000_0001
            || file.read_u32::<LittleEndian>()? < 24
            || file.read_u8()? != 0
        {
            return Err(invalid("Invalid Nintendo Opus header"));
        }
        let channels = u16::from(file.read_u8()?);
        if !matches!(channels, 1 | 2)
            || usize::from(file.read_u16::<LittleEndian>()?) != BLOCK_SIZE
            || file.read_u32::<LittleEndian>()? != SAMPLE_RATE
        {
            return Err(invalid("Unsupported New Classic Opus audio profile"));
        }
        let chunk_offset = u64::from(file.read_u32::<LittleEndian>()?);
        file.seek(SeekFrom::Start(28))?;
        let pre_skip = u64::from(file.read_u16::<LittleEndian>()?);
        file.seek(SeekFrom::Start(chunk_offset))?;
        if chunk_offset < 32 || file.read_u32::<LittleEndian>()? != 0x8000_0004 {
            return Err(invalid("Missing Nintendo Opus data chunk"));
        }
        let size = u64::from(file.read_u32::<LittleEndian>()?);
        let data_offset = chunk_offset + 8;
        if data_offset + size > len || !size.is_multiple_of(BLOCK_SIZE as u64) {
            return Err(invalid("Invalid Nintendo Opus data size"));
        }
        let frames = (size / BLOCK_SIZE as u64 * PACKET_FRAMES as u64)
            .checked_sub(pre_skip)
            .filter(|frames| *frames != 0)
            .ok_or_else(|| invalid("Empty Nintendo Opus audio"))?;
        Ok(Self {
            channels,
            pre_skip,
            data_offset,
            frames,
        })
    }

    pub(crate) fn channels(self) -> u16 {
        self.channels
    }

    pub(crate) fn frames(self) -> u64 {
        self.frames
    }
}

pub(crate) struct OpusSource {
    reader: BufReader<File>,
    info: OpusInfo,
    decoder: OpusDecoder,
    pcm: Vec<i16>,
    cursor: usize,
    position: u64,
    end: u64,
    repeat: Option<u64>,
}

impl OpusSource {
    pub(crate) fn open(
        index: &Path,
        track: &Track,
        info: OpusInfo,
        looping: bool,
        frame: u64,
    ) -> io::Result<Self> {
        let path = index.parent().unwrap_or(Path::new(".")).join(&track.name);
        let mut source = Self {
            reader: BufReader::new(File::open(path)?),
            info,
            decoder: OpusDecoder::new(usize::from(info.channels)),
            pcm: Vec::new(),
            cursor: 0,
            position: 0,
            end: track.frames() * u64::from(info.channels),
            repeat: looping.then(|| track.loop_frame().unwrap_or(0)),
        };
        source.preroll(frame.min(track.frames()))?;
        Ok(source)
    }

    fn preroll(&mut self, frame: u64) -> io::Result<()> {
        let channels = u64::from(self.info.channels);
        self.position = frame * channels;
        if self.position >= self.end {
            return Ok(());
        }
        let raw_frame = frame + self.info.pre_skip;
        let packet = raw_frame / PACKET_FRAMES as u64;
        let first = packet.saturating_sub(SEEK_PREROLL_PACKETS);
        self.reader.seek(SeekFrom::Start(
            self.info.data_offset + first * BLOCK_SIZE as u64,
        ))?;
        for _ in first..=packet {
            self.decode_packet()?;
        }
        self.cursor = ((raw_frame % PACKET_FRAMES as u64) * channels) as usize;
        Ok(())
    }

    fn decode_packet(&mut self) -> io::Result<()> {
        let mut block = [0; BLOCK_SIZE];
        self.reader.read_exact(&mut block)?;
        if (&block[..4]).read_u32::<BigEndian>()? as usize != PACKET_SIZE {
            return Err(invalid("Invalid New Classic Opus packet size"));
        }
        self.pcm = self
            .decoder
            .decode_packet_i16(&block[PACKET_HEADER_SIZE..])
            .map_err(io::Error::other)?;
        if self.pcm.len() != PACKET_FRAMES * usize::from(self.info.channels) {
            return Err(invalid("Invalid New Classic Opus packet duration"));
        }
        self.cursor = 0;
        Ok(())
    }
}

impl Iterator for OpusSource {
    type Item = i16;

    fn next(&mut self) -> Option<i16> {
        if self.position >= self.end {
            let frame = self.repeat?;
            self.decoder = OpusDecoder::new(usize::from(self.info.channels));
            self.preroll(frame).ok()?;
        }
        if self.cursor == self.pcm.len() {
            self.decode_packet().ok()?;
        }
        let sample = self.pcm[self.cursor];
        self.cursor += 1;
        self.position += 1;
        Some(sample)
    }
}

impl Source for OpusSource {
    fn current_frame_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> u16 {
        self.info.channels
    }

    fn sample_rate(&self) -> u32 {
        SAMPLE_RATE
    }

    fn total_duration(&self) -> Option<Duration> {
        self.repeat.is_none().then(|| {
            Duration::from_secs_f64(
                self.end as f64 / f64::from(self.channels()) / f64::from(SAMPLE_RATE),
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bgm::{find_bgm_archive, scan_library, GameCategory, TrackSource};
    use crate::collections::{resolve_tracks, SavedTrack};
    use crate::player::{archive_playlist, PlaylistEntry};
    use crate::search::TrackIndex;

    #[test]
    #[ignore = "requires THBGM_TEST_TH06NC pointing to the installed game folder"]
    fn opens_both_soundtracks_from_the_installed_game() {
        let game = PathBuf::from(std::env::var_os("THBGM_TEST_TH06NC").unwrap());
        let data = game.join("data");
        let index = data.join(INDEX_NAME);
        for path in [&game, &game.join("th06nc.exe"), &data, &index] {
            assert_eq!(find_bgm_archive(path).unwrap().as_ref(), Some(&index));
        }
        let scan = scan_library(&game).unwrap();
        assert_eq!(scan.games, std::slice::from_ref(&game));
        assert_eq!(scan.categories.get(&game), Some(&GameCategory::Major));
        assert_eq!(scan.unavailable, 0);

        let playlist = archive_playlist(&index, None).unwrap();
        assert_eq!(playlist.len(), 36);
        assert_eq!(
            playlist[0].name(),
            "A Dream More Scarlet than Red (New Classic)"
        );
        assert_eq!(
            playlist[18].name(),
            "A Dream More Scarlet than Red (Classic)"
        );
        assert!(playlist.iter().all(|entry| entry.commentary().is_some()));
        let search =
            TrackIndex::build(scan.games, &crate::music_room::MusicRoom::default(), || {
                true
            })
            .unwrap();
        assert_eq!(search.matches("a dream more scarlet than red").len(), 2);

        let saved = [0, 18].map(|entry| SavedTrack::new(&playlist[entry], Some(&game), None));
        assert_ne!(saved[0], saved[1]);
        let restored = resolve_tracks(&saved, &[game]);
        for (actual, i) in restored.iter().zip([0, 18]) {
            assert_eq!(actual.as_ref().unwrap().filename(), playlist[i].filename());
        }
        assert_eq!(playlist[6].duration(), Some(4_954_440.0 / 48_000.0));
        for entry in playlist {
            let PlaylistEntry::Archive { path, track, .. } = entry else {
                panic!("Expected a New Classic archive track");
            };
            let loop_frame = track.loop_frame().unwrap();
            let mut source = TrackSource::open_at(&path, &track, false, loop_frame).unwrap();
            assert_eq!((source.channels(), source.sample_rate()), (2, SAMPLE_RATE));
            let expected: Vec<_> = source.by_ref().take(2048).collect();
            assert_eq!(expected.len(), 2048, "{}", track.name);
            assert!(expected.iter().any(|&sample| sample != 0), "{}", track.name);
            let last_frame = track.frames() - 1;
            let repeated: Vec<_> = TrackSource::open_at(&path, &track, true, last_frame)
                .unwrap()
                .skip(2)
                .take(expected.len())
                .collect();
            assert_eq!(expected, repeated, "{}", track.name);
        }
    }
}
