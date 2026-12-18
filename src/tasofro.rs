use byteorder::{ByteOrder, LittleEndian as Le, ReadBytesExt};
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

mod tfpk;
mod titles;

#[derive(Clone, Copy, Debug)]
enum Cipher {
    Plain,
    Byte(u8),
    Pak { key: [u8; 16], feedback: bool },
    Cga,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Member {
    pub offset: u64,
    pub size: u64,
    cipher: Cipher,
}

impl Member {
    fn checked(offset: u64, size: u64, cipher: Cipher, end: u64) -> io::Result<Self> {
        if offset.checked_add(size).is_none_or(|last| last > end) {
            return Err(invalid("Archive member extends beyond its container"));
        }
        Ok(Self {
            offset,
            size,
            cipher,
        })
    }

    pub fn open<R: Read + Seek>(self, mut file: R) -> io::Result<MemberReader<R>> {
        file.seek(SeekFrom::Start(self.offset))?;
        let previous = match self.cipher {
            Cipher::Pak { key, .. } => key[..4].try_into().unwrap(),
            _ => [0; 4],
        };
        Ok(MemberReader {
            file,
            member: self,
            position: 0,
            previous,
        })
    }
}

// The member is its own seekable file from the decoder's point of view.
pub(crate) struct MemberReader<R> {
    file: R,
    member: Member,
    position: u64,
    previous: [u8; 4],
}

impl<R: Read> Read for MemberReader<R> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        let limit = output
            .len()
            .min((self.member.size - self.position) as usize);
        let count = self.file.read(&mut output[..limit])?;
        let bytes = &mut output[..count];
        match self.member.cipher {
            Cipher::Plain => {}
            Cipher::Byte(key) => bytes.iter_mut().for_each(|byte| *byte ^= key),
            Cipher::Pak {
                key,
                feedback: false,
            } => {
                for (i, byte) in bytes.iter_mut().enumerate() {
                    *byte ^= key[(self.position as usize + i) % 16];
                }
            }
            Cipher::Pak {
                key,
                feedback: true,
            } => {
                for (i, byte) in bytes.iter_mut().enumerate() {
                    let pos = self.position as usize + i;
                    let previous = std::mem::replace(&mut self.previous[pos % 4], *byte);
                    *byte ^= key[pos % 16] ^ previous;
                }
            }
            Cipher::Cga => {
                let seed = (self.member.size ^ self.member.offset) as u32;
                let mut pos = self.position;
                let mut remaining = bytes;
                while !remaining.is_empty() {
                    let key = cga_word(seed.wrapping_add((pos / 4) as u32));
                    let start = (pos % 4) as usize;
                    let count = remaining.len().min(4 - start);
                    for (byte, key) in remaining[..count].iter_mut().zip(&key[start..]) {
                        *byte ^= key;
                    }
                    remaining = &mut remaining[count..];
                    pos += count as u64;
                }
            }
        }
        self.position += count as u64;
        Ok(count)
    }
}

impl<R: Read + Seek> Seek for MemberReader<R> {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        let position = match from {
            SeekFrom::Start(position) => Some(position),
            SeekFrom::Current(delta) => self.position.checked_add_signed(delta),
            SeekFrom::End(delta) => self.member.size.checked_add_signed(delta),
        }
        .filter(|&pos| pos <= self.member.size)
        .ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "Seek outside archive member")
        })?;
        if position == self.position {
            return Ok(position);
        }
        if let Cipher::Pak {
            key,
            feedback: true,
        } = self.member.cipher
        {
            // Each byte depends on the ciphertext four bytes before it.
            let start = position.saturating_sub(4);
            self.file
                .seek(SeekFrom::Start(self.member.offset + start))?;
            self.previous.copy_from_slice(&key[..4]);
            for pos in start..position {
                self.previous[(pos % 4) as usize] = self.file.read_u8()?;
            }
        } else {
            self.file
                .seek(SeekFrom::Start(self.member.offset + position))?;
        }
        self.position = position;
        Ok(position)
    }
}

fn cga_word(mut seed: u32) -> [u8; 4] {
    let mut bytes = [0; 4];
    for byte in bytes.iter_mut().rev() {
        let value = u64::from(seed) * 48271 % 2147483647;
        seed = if value == 0 { 2147483647 } else { value as u32 };
        *byte = seed as u8;
    }
    bytes
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Game {
    Th075,
    Th105,
    Th123,
    Th135,
    Th145,
    Th155,
    Th175,
}

impl Game {
    const ALL: [Self; 7] = [
        Self::Th075,
        Self::Th105,
        Self::Th123,
        Self::Th135,
        Self::Th145,
        Self::Th155,
        Self::Th175,
    ];

    fn archive(self) -> &'static str {
        match self {
            Self::Th075 => "th075bgm.dat",
            Self::Th105 => "th105b.dat",
            Self::Th123 => "th123b.dat",
            Self::Th135 => "th135.pak",
            Self::Th145 => "th145.pak",
            Self::Th155 => "th155.pak",
            Self::Th175 => "data.cga",
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::Th075 => "th075",
            Self::Th105 => "th105",
            Self::Th123 => "th123",
            Self::Th135 => "th135",
            Self::Th145 => "th145",
            Self::Th155 => "th155",
            Self::Th175 => "th175",
        }
    }

    fn secondary(self) -> Option<&'static str> {
        match self {
            Self::Th135 => Some("th135b.pak"),
            Self::Th145 => Some("th145b.pak"),
            Self::Th155 => Some("th155b.pak"),
            _ => None,
        }
    }

    pub fn number(self) -> [u8; 2] {
        match self {
            Self::Th075 => [0x07, 0x50],
            Self::Th105 => [0x10, 0x50],
            Self::Th123 => [0x12, 0x30],
            Self::Th135 => [0x13, 0x50],
            Self::Th145 => [0x14, 0x50],
            Self::Th155 => [0x15, 0x50],
            Self::Th175 => [0x17, 0x50],
        }
    }

    pub fn from_archive(path: &Path) -> Option<Self> {
        let name = path.file_name()?;
        Self::ALL.into_iter().find(|game| {
            name.eq_ignore_ascii_case(game.archive())
                || game
                    .secondary()
                    .is_some_and(|file| name.eq_ignore_ascii_case(file))
        })
    }

    pub fn primary(self, folder: &Path) -> Option<PathBuf> {
        let path = folder.join(self.archive());
        path.is_file().then_some(path)
    }
}

pub(crate) fn find_archive(files: &[PathBuf], input: &Path) -> Option<PathBuf> {
    let stem = input.file_stem().and_then(|stem| stem.to_str());
    files
        .iter()
        .filter_map(|file| {
            let game = Game::from_archive(file)?;
            let preferred = stem.is_some_and(|stem| {
                stem.eq_ignore_ascii_case(game.code())
                    || (game == Game::Th175 && stem.eq_ignore_ascii_case("game"))
            });
            let primary = file.file_name()?.eq_ignore_ascii_case(game.archive());
            Some((!preferred, !primary, game.number(), file))
        })
        .min()
        .map(|(_, _, _, file)| file.clone())
}

pub(crate) fn load_tracks(path: &Path, game: Game) -> io::Result<Vec<crate::bgm::Track>> {
    let mut tracks: Vec<crate::bgm::Track> = Vec::new();
    let mut tail = Vec::new();
    let mut titles = HashMap::new();
    if game == Game::Th145 {
        // This arrangement is present in the archive under its own filename.
        titles.insert(
            "kasen2.ogg".into(),
            crate::bgm::MusicRoomTrack {
                title: "kasen2.ogg".into(),
                commentary: None,
                number: None,
            },
        );
    }
    let mut load = |path: &Path, secondary| -> io::Result<()> {
        let mut file = BufReader::new(File::open(path)?);
        let end = file.get_ref().metadata()?.len();
        let members = if matches!(game, Game::Th135 | Game::Th145 | Game::Th155) {
            tfpk::members(&mut file, end, game, &mut titles)?
        } else if game == Game::Th175 {
            cga_members(&mut file, end)?
        } else {
            dat_members(&mut file, end, game == Game::Th075)?
        };

        for (name, &member) in &members {
            if let Some(stem) = name.strip_suffix(".ogg") {
                let metadata = if game == Game::Th175 {
                    members.get(&format!("{name}.ini")).map(|&ini| (ini, true))
                } else {
                    members.get(&format!("{stem}.sfl")).map(|&sfl| (sfl, false))
                };
                let loop_points = match metadata {
                    Some((metadata, ini)) => {
                        let reader = metadata.open(&mut file)?;
                        if ini {
                            ini_loop(reader)?
                        } else {
                            riff(reader, b"SFPL")?.loop_points
                        }
                    }
                    None => None,
                };
                let info = crate::archive_vorbis::inspect(
                    member.open(&mut file)?,
                    member.size,
                    &mut tail,
                )?;
                let track =
                    crate::bgm::Track::vorbis(name.clone(), member, secondary, info, loop_points)?;
                if let Some(existing) = tracks.iter_mut().find(|entry| entry.name == *name) {
                    *existing = track;
                } else {
                    tracks.push(track);
                }
            } else if game == Game::Th075 && name.ends_with(".wav") {
                let info = riff(member.open(&mut file)?, b"WAVE")?;
                let (channels, rate) = info.format.ok_or_else(|| invalid("Missing WAVE format"))?;
                let (offset, bytes) = info.data.ok_or_else(|| invalid("Missing WAVE data"))?;
                tracks.push(crate::bgm::Track::wave(
                    name.clone(),
                    member.offset + offset,
                    bytes,
                    channels,
                    rate,
                    info.loop_points,
                )?);
            }
        }
        Ok(())
    };
    load(path, None)?;
    if let Some(secondary) = game.secondary().filter(|_| {
        path.file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case(game.archive()))
    }) {
        let sibling = path.with_file_name(secondary);
        // Updated music in the secondary archive takes precedence.
        if sibling.is_file() {
            load(&sibling, Some(secondary))?;
        }
    }
    for track in &mut tracks {
        if let Some(info) = titles.remove(&track.name) {
            if track.name != info.title {
                track.title = Some(info.title);
            }
            track.commentary = info.commentary;
        }
        if track.title.is_none() {
            track.title = titles::fallback(game, &track.name).map(str::to_owned);
        }
    }
    tracks.sort_by(|a, b| a.name.cmp(&b.name));
    if tracks.is_empty() {
        return Err(invalid(
            "The Twilight Frontier archive contains no recognized music",
        ));
    }
    Ok(tracks)
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn leaf(name: &[u8]) -> io::Result<&str> {
    std::str::from_utf8(
        name.rsplit(|&byte| matches!(byte, b'/' | b'\\'))
            .next()
            .unwrap_or(name),
    )
    .map_err(|_| invalid("Invalid music member name"))
}

fn dat_members(
    file: &mut (impl Read + Seek),
    end: u64,
    wave: bool,
) -> io::Result<HashMap<String, Member>> {
    let count = usize::from(file.read_u16::<Le>()?);
    let (start, size) = if wave {
        (2, count * 108)
    } else {
        (6, file.read_u32::<Le>()? as usize)
    };
    if size > count * 264 || (start + size) as u64 > end {
        return Err(invalid("Invalid Twilight Frontier DAT table size"));
    }
    let mut bytes = vec![0; size];
    file.read_exact(&mut bytes)?;
    let (mut key, mut step, increment): (u8, u8, u8) = if wave {
        (0x64, 0x64, 0x4d)
    } else {
        mt_xor(&mut bytes, (start + size) as u32);
        (0xc5, 0x83, 0x53)
    };
    for byte in &mut bytes {
        *byte ^= key;
        key = key.wrapping_add(step);
        step = step.wrapping_add(increment);
    }
    let mut table = bytes.as_slice();
    let mut members = HashMap::new();
    for _ in 0..count {
        let (name, size, offset, cipher) = if wave {
            let (name, rest) = table
                .split_at_checked(100)
                .ok_or_else(|| invalid("Short DAT record"))?;
            table = rest;
            let size = u64::from(table.read_u32::<Le>()?);
            let offset = u64::from(table.read_u32::<Le>()?);
            let name = name.split(|&b| b == 0).next().unwrap_or(name);
            (name, size, offset, Cipher::Plain)
        } else {
            let offset = u64::from(table.read_u32::<Le>()?);
            let size = u64::from(table.read_u32::<Le>()?);
            let name_size = usize::from(table.read_u8()?);
            let (name, rest) = table
                .split_at_checked(name_size)
                .ok_or_else(|| invalid("Short DAT name"))?;
            table = rest;
            (name, size, offset, Cipher::Byte((offset >> 1) as u8 | 0x23))
        };
        let member = Member::checked(offset, size, cipher, end)?;
        let ext = if wave { b".wav" } else { b".ogg" };
        if name.ends_with(ext) || (!wave && name.ends_with(b".sfl")) {
            members.insert(leaf(name)?.to_owned(), member);
        }
    }
    Ok(members)
}

fn mt_xor(bytes: &mut [u8], seed: u32) {
    // The SWR/Hisoutensoku table uses the low byte of each MT19937 output.
    let mut state = [0u32; 624];
    state[0] = seed;
    for i in 1..state.len() {
        let prev = state[i - 1];
        state[i] = (prev ^ (prev >> 30))
            .wrapping_mul(1812433253)
            .wrapping_add(i as u32);
    }
    for block in bytes.chunks_mut(624) {
        for i in 0..624 {
            let word = (state[i] & 0x80000000) | (state[(i + 1) % 624] & 0x7fffffff);
            let parity = if word & 1 == 0 { 0 } else { 0x9908b0df };
            state[i] = state[(i + 397) % 624] ^ (word >> 1) ^ parity;
        }
        for (byte, &word) in block.iter_mut().zip(&state) {
            let word = word ^ (word >> 11);
            let word = word ^ ((word << 7) & 0x9d2c5680);
            let word = word ^ ((word << 15) & 0xefc60000);
            *byte ^= (word ^ (word >> 18)) as u8;
        }
    }
}

fn cga_members(file: &mut (impl Read + Seek), end: u64) -> io::Result<HashMap<String, Member>> {
    let footer_offset = end
        .checked_sub(32)
        .ok_or_else(|| invalid("Missing CGA footer"))?;
    let mut footer = [0; 32];
    Member::checked(footer_offset, 32, Cipher::Cga, end)?
        .open(&mut *file)?
        .read_exact(&mut footer)?;
    if Le::read_u32(&footer[20..]) != 24 || Le::read_u32(&footer[28..]) != 32 {
        return Err(invalid("Invalid CGA footer"));
    }
    let count = Le::read_u32(&footer[24..]);
    let size = u64::from(count) * 24;
    let offset = footer_offset
        .checked_sub(size)
        .ok_or_else(|| invalid("Invalid CGA table size"))?;
    let mut table = Member::checked(offset, size, Cipher::Cga, end)?.open(&mut *file)?;
    let mut entries = HashMap::new();
    for _ in 0..count {
        let hash = table.read_u64::<Le>()?;
        let start = table.read_u64::<Le>()?;
        let size = table.read_u64::<Le>()?;
        let member = Member::checked(start, size, Cipher::Cga, offset)?;
        entries.insert(hash, member);
    }
    let hash = |name: &str| {
        u64::from(name.bytes().fold(0x811c9dc5u32, |hash, ch| {
            (hash ^ u32::from(ch)).wrapping_mul(0x1000193)
        }))
    };
    let index = entries
        .get(&hash("data/bgm/.index"))
        .ok_or_else(|| invalid("Missing CGA music index"))?;
    let index = read_metadata(index.open(&mut *file)?)?;
    let index = std::str::from_utf8(&index).map_err(|_| invalid("Invalid CGA music index"))?;
    let mut members = HashMap::new();
    for line in index.lines() {
        let Some((name, _)) = line.trim().rsplit_once(',') else {
            continue;
        };
        if let Some(&member) = entries.get(&hash(&format!("data/bgm/{name}"))) {
            members.insert(name.to_owned(), member);
        }
    }
    Ok(members)
}

fn read_metadata(mut reader: impl Read) -> io::Result<Vec<u8>> {
    const MAX_METADATA: u64 = 1024 * 1024;
    let mut bytes = Vec::new();
    reader
        .by_ref()
        .take(MAX_METADATA + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_METADATA {
        return Err(invalid("Oversized Twilight Frontier music metadata"));
    }
    Ok(bytes)
}

fn ini_loop(reader: impl Read) -> io::Result<Option<(u64, u64)>> {
    let bytes = read_metadata(reader)?;
    let text = std::str::from_utf8(&bytes).map_err(|_| invalid("Invalid CGA loop metadata"))?;
    let (mut start, mut end) = (None, None);
    let mut in_loop = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_loop = line == "[loop0]";
        }
        if in_loop {
            if let Some(value) = line.strip_prefix("repeatstart=") {
                start = value.trim().parse().ok();
            } else if let Some(value) = line.strip_prefix("repeatend=") {
                end = value.trim().parse().ok();
            }
        }
    }
    Ok(start.zip(end))
}

#[derive(Default)]
pub(crate) struct Riff {
    pub format: Option<(u16, u32)>,
    pub data: Option<(u64, u64)>,
    pub loop_points: Option<(u64, u64)>,
}

pub(crate) fn riff(mut reader: impl Read + Seek, kind: &[u8; 4]) -> io::Result<Riff> {
    let size = reader.seek(SeekFrom::End(0))?;
    reader.rewind()?;
    let mut header = [0; 12];
    reader.read_exact(&mut header)?;
    if &header[..4] != b"RIFF" || &header[8..] != kind {
        return Err(invalid("Invalid RIFF header"));
    }
    let end = (8 + u64::from(Le::read_u32(&header[4..]))).min(size);
    let mut riff = Riff::default();
    let mut cue = None;
    let mut region = None;
    while let Some((tag, length, offset, next)) = riff_chunk(&mut reader, end)? {
        match &tag {
            b"fmt " if length >= 16 => {
                let mut format = [0; 16];
                reader.read_exact(&mut format)?;
                let channels = Le::read_u16(&format[2..]);
                let rate = Le::read_u32(&format[4..]);
                if Le::read_u16(&format) != 1
                    || !(1..=2).contains(&channels)
                    || rate == 0
                    || Le::read_u16(&format[12..]) != channels * 2
                    || Le::read_u16(&format[14..]) != 16
                {
                    return Err(invalid("Expected 16-bit mono or stereo PCM"));
                }
                riff.format = Some((channels, rate));
            }
            b"data" => riff.data = Some((offset, length)),
            b"cue " if length >= 28 => {
                let mut entry = [0; 28];
                reader.read_exact(&mut entry)?;
                if Le::read_u32(&entry) > 0 && &entry[12..16] == b"data" {
                    cue = Some((
                        Le::read_u32(&entry[4..]),
                        u64::from(Le::read_u32(&entry[24..])),
                    ));
                }
            }
            b"LIST" if length >= 4 => {
                let mut list_type = [0; 4];
                reader.read_exact(&mut list_type)?;
                if &list_type == b"adtl" {
                    while let Some((tag, length, _, next)) =
                        riff_chunk(&mut reader, offset + length)?
                    {
                        if &tag == b"ltxt" && length >= 12 {
                            let mut entry = [0; 12];
                            reader.read_exact(&mut entry)?;
                            if &entry[8..] == b"rgn " {
                                region = Some((
                                    Le::read_u32(&entry),
                                    u64::from(Le::read_u32(&entry[4..])),
                                ));
                            }
                        }
                        reader.seek(SeekFrom::Start(next))?;
                    }
                }
            }
            _ => {}
        }
        reader.seek(SeekFrom::Start(next))?;
    }
    riff.loop_points = cue
        .zip(region)
        .and_then(|((cue, start), (region, length))| {
            (cue == region && length > 0).then_some((start, start + length))
        });
    Ok(riff)
}

type RiffChunk = ([u8; 4], u64, u64, u64);

fn riff_chunk(reader: &mut (impl Read + Seek), end: u64) -> io::Result<Option<RiffChunk>> {
    let offset = reader.stream_position()? + 8;
    if offset > end {
        return Ok(None);
    }
    let mut tag = [0; 4];
    reader.read_exact(&mut tag)?;
    let length = u64::from(reader.read_u32::<Le>()?);
    if offset + length > end {
        return Err(invalid("RIFF chunk extends beyond its container"));
    }
    Ok(Some((
        tag,
        length,
        offset,
        (offset + length + (length & 1)).min(end),
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bgm::{find_bgm_archive, scan_library, TrackSource};
    use crate::export::{Event, Format, Job, Options};
    use crate::player::{archive_playlist, PlaylistEntry};
    use rodio::Source;
    use std::num::NonZeroU32;
    use std::path::PathBuf;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    #[test]
    #[ignore = "requires THBGM_TEST_TASOFRO pointing to the installed game collection"]
    fn installed_music_streams() {
        let root = PathBuf::from(std::env::var_os("THBGM_TEST_TASOFRO").unwrap());
        let scan = scan_library(&root).unwrap();
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let output =
            std::env::temp_dir().join(format!("thbgm-tasofro-{}-{unique}", std::process::id()));
        std::fs::create_dir(&output).unwrap();
        let mut failures = Vec::new();
        for game in Game::ALL {
            let result = (|| -> Result<(usize, usize), Box<dyn std::error::Error>> {
                let folder = scan
                    .games
                    .iter()
                    .find(|folder| {
                        find_bgm_archive(folder)
                            .ok()
                            .flatten()
                            .as_deref()
                            .and_then(Game::from_archive)
                            == Some(game)
                    })
                    .ok_or("missing from library scan")?;
                let archive = find_bgm_archive(folder)?.unwrap();
                let playlist = archive_playlist(&archive, None)?;
                let mut loops = 0;
                for entry in &playlist {
                    let PlaylistEntry::Archive { track, .. } = entry else {
                        unreachable!()
                    };
                    let check = (|| -> Result<(), Box<dyn std::error::Error>> {
                        if entry.name() == track.name || entry.name().trim().is_empty() {
                            return Err("missing display title".into());
                        }
                        let mut beginning = TrackSource::open_at(&archive, track, false, 0)?;
                        let channels = usize::from(beginning.channels());
                        let rate = u64::from(beginning.sample_rate());
                        if beginning.by_ref().take(8192).count() != 8192 {
                            return Err("early EOF".into());
                        }

                        let frame = (track.frames() / 2).min(5 * rate);
                        let mut seek = TrackSource::open_at(&archive, track, false, frame)?;
                        let skip = frame as usize * channels - 8192;
                        let expected: Vec<_> = beginning.skip(skip).take(128).collect();
                        if expected.len() != 128 || !seek.by_ref().take(128).eq(expected) {
                            return Err("page seek differs from linear decode".into());
                        }

                        let last = track.frames() - 1;
                        if TrackSource::open_at(&archive, track, false, last)?
                            .take(channels + 1)
                            .count()
                            != channels
                        {
                            return Err("incorrect end boundary".into());
                        }

                        if let Some(start) = track.loop_frame() {
                            loops += 1;
                            let mut looping = TrackSource::open_at(&archive, track, true, last)?;
                            let mut restarted =
                                TrackSource::open_at(&archive, track, false, start)?;
                            for _ in 0..channels {
                                looping.next().ok_or("early EOF before loop")?;
                            }
                            for _ in 0..128 {
                                let sample = restarted.next().ok_or("early EOF at loop start")?;
                                if looping.next() != Some(sample) {
                                    return Err("incorrect loop restart".into());
                                }
                            }
                        }
                        Ok(())
                    })();
                    check.map_err(|error| format!("{}: {error}", track.name))?;
                }

                // Exercise the export path through one complete pass from each game.
                let PlaylistEntry::Archive { track, .. } = &playlist[0] else {
                    unreachable!()
                };
                let folder = output.join(game.code());
                std::fs::create_dir(&folder)?;
                let job = Job::start(
                    std::sync::Arc::from([playlist[0].clone()]),
                    folder.clone(),
                    Options {
                        pc98_renderer: Default::default(),
                        format: Format::Wav,
                        bitrate: 0,
                        passes: NonZeroU32::MIN,
                        fade_seconds: 0.0,
                        tags: Default::default(),
                    },
                    egui::Context::default(),
                )?;
                let report = loop {
                    if let Event::Finished(report) =
                        job.events.recv_timeout(Duration::from_secs(30))?
                    {
                        break report;
                    }
                };
                if report.written != 1 {
                    return Err(format!("WAV export failed: {:?}", report.errors).into());
                }
                let wav = std::fs::read_dir(folder)?
                    .next()
                    .ok_or("missing WAV export")??;
                let audio = hound::WavReader::open(wav.path())?;
                if u64::from(audio.duration()) != track.frames()
                    || audio.spec().sample_rate != track.sample_rate()
                {
                    return Err("incorrect WAV export length or sample rate".into());
                }
                Ok((playlist.len(), loops))
            })();
            match result {
                Ok((tracks, loops)) => {
                    println!("{}: {tracks} tracks, {loops} native loops", game.archive())
                }
                Err(error) => {
                    println!("{}: {error}", game.archive());
                    failures.push(game.archive());
                }
            }
        }
        std::fs::remove_dir_all(output).unwrap();
        assert!(failures.is_empty(), "Failed installations: {failures:?}");
    }
}
