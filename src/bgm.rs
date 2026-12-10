//! Track indexing and PCM streaming for Touhou ZWAV archives.

use crate::game_data::GameData;
use byteorder::{ByteOrder, LittleEndian, ReadBytesExt};
use encoding_rs::SHIFT_JIS;
use rodio::Source;
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufReader, ErrorKind, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Duration;

const HEADER_SIZE: u64 = 16;
const RECORD_SIZE: usize = 52;

#[derive(Clone, Debug)]
pub struct Track {
    pub name: String,
    pub title: Option<String>,
    offset: u64,
    intro_bytes: u64,
    total_bytes: u64,
    channels: u16,
    sample_rate: u32,
}

impl Track {
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn frames(&self) -> u64 {
        self.total_bytes / self.frame_bytes()
    }

    pub fn loop_frame(&self) -> Option<u64> {
        (self.intro_bytes < self.total_bytes).then(|| self.intro_bytes / self.frame_bytes())
    }

    fn frame_bytes(&self) -> u64 {
        u64::from(self.channels) * 2
    }
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, message.into())
}

pub fn load_tracks(archive: &Path, index: Option<&Path>) -> io::Result<Vec<Track>> {
    let mut file = File::open(archive)?;
    let archive_len = file.metadata()?.len();
    if archive_len < HEADER_SIZE {
        return Err(invalid("The BGM archive is shorter than its ZWAV header"));
    }
    let mut header = [0; HEADER_SIZE as usize];
    file.read_exact(&mut header)?;
    if &header[..4] != b"ZWAV" {
        return Err(invalid("Expected a Touhou ZWAV BGM archive"));
    }

    let sibling = archive.with_extension("fmt");
    if let Some(index) = index {
        return parse_index(BufReader::new(File::open(index)?), archive_len);
    }
    match File::open(&sibling) {
        Ok(file) => return parse_index(BufReader::new(file), archive_len),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }

    let folder = archive
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let name = archive
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let (index_name, comments_name) = match name.as_str() {
        "thbgm_tr" => ("thbgm_tr.fmt", "musiccmt_tr.txt"),
        "albgm" => ("albgm.fmt", "musiccmt.txt"),
        _ => ("thbgm.fmt", "musiccmt.txt"),
    };
    let mut game_stem = format!("th{:02x}{:02x}", header[9], header[8]);
    while game_stem.len() > 4 && game_stem.ends_with('0') {
        game_stem.pop();
    }
    let mut archives = dat_files(folder)?;
    archives.retain(|path| !is_bgm_filename(path) && path != archive);
    let candidate_name = |path: &Path| {
        path.file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("")
            .to_ascii_lowercase()
    };
    // Prefer data archives from the game identified by the ZWAV header.
    archives.sort_by_key(|path| {
        let stem = candidate_name(path);
        (
            !stem.starts_with(&game_stem),
            stem.contains("_tr") != (name == "thbgm_tr"),
            stem,
        )
    });
    let mut last_error = None;
    for data_path in archives {
        let Ok(mut data) = GameData::open(&data_path) else {
            continue;
        };
        for bytes in data.music_member(index_name).unwrap_or_default() {
            match parse_index(bytes.as_slice(), archive_len) {
                Ok(mut tracks) => {
                    if let Ok(comments) = data.music_member(comments_name) {
                        for comment in comments {
                            if apply_titles(&comment, &mut tracks) {
                                break;
                            }
                        }
                    }
                    return Ok(tracks);
                }
                Err(error) => last_error = Some(error),
            }
        }
    }
    Err(invalid(match last_error {
        Some(error) => format!("Could not read {index_name} from the game data archive: {error}"),
        None => format!("Could not find {index_name}. Open the original game folder with both the game data archive and the BGM archive."),
    }))
}

fn dat_files(folder: &Path) -> io::Result<Vec<PathBuf>> {
    Ok(std::fs::read_dir(folder)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_file() && is_archive_path(path))
        .collect())
}

fn is_bgm_filename(path: &Path) -> bool {
    path.file_name().is_some_and(|name| {
        ["thbgm.dat", "thbgm_tr.dat", "albgm.dat"]
            .iter()
            .any(|file| name.eq_ignore_ascii_case(file))
    })
}

pub fn find_bgm_archive(path: &Path) -> io::Result<Option<PathBuf>> {
    if crate::pc98::is_image(path) && path.is_file() {
        return Ok(Some(path.to_owned()));
    }
    if is_archive_path(path) {
        if is_bgm_filename(path) {
            return Ok(Some(path.to_owned()));
        }
        let mut magic = [0; 4];
        if let Ok(mut file) = File::open(path) {
            if file.read_exact(&mut magic).is_ok() && &magic == b"ZWAV" {
                return Ok(Some(path.to_owned()));
            }
        }
    }
    if !path.is_dir()
        && !is_archive_path(path)
        && !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    {
        return Ok(None);
    }
    let folder = if path.is_dir() {
        path
    } else {
        path.parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
    };
    let files = dat_files(folder)?;
    let mut names = ["thbgm.dat", "thbgm_tr.dat", "albgm.dat"];
    if path
        .file_stem()
        .is_some_and(|stem| stem.to_string_lossy().to_ascii_lowercase().ends_with("_tr"))
    {
        names.swap(0, 1);
    }
    Ok(names
        .iter()
        .find_map(|name| {
            files
                .iter()
                .find(|path| {
                    path.file_name()
                        .is_some_and(|file| file.eq_ignore_ascii_case(name))
                })
                .cloned()
        })
        .or_else(|| is_archive_path(path).then(|| path.to_owned())))
}

pub struct LibraryScan {
    pub games: Vec<PathBuf>,
    pub unavailable: usize,
}

pub fn scan_library(root: &Path) -> io::Result<LibraryScan> {
    std::fs::read_dir(root)?;
    let mut games = Vec::new();
    let mut unavailable = 0;
    let mut directories = walkdir::WalkDir::new(root).into_iter();
    while let Some(entry) = directories.next() {
        let Ok(entry) = entry else { continue };
        if entry.file_type().is_file() && crate::pc98::is_image(entry.path()) {
            if let Some(game @ 2..=5) = crate::pc98::game_number(entry.path()) {
                games.push(([game, 0], entry.into_path()));
            }
            continue;
        }
        if !entry.file_type().is_dir() {
            continue;
        }
        let directory = entry.path();
        if directory.join("bgm").join("th06_01.wav").is_file() {
            games.push(([6, 0], directory.to_owned()));
            directories.skip_current_dir();
            continue;
        }
        let Some(archive) = find_bgm_archive(directory).ok().flatten() else {
            continue;
        };
        let mut header = [0; HEADER_SIZE as usize];
        if File::open(archive)
            .and_then(|mut file| file.read_exact(&mut header))
            .is_ok()
            && &header[..4] == b"ZWAV"
        {
            games.push(([header[9], header[8]], directory.to_owned()));
            // A game folder may also contain installer or backup copies.
            directories.skip_current_dir();
        } else {
            unavailable += 1;
        }
    }
    games.sort();
    Ok(LibraryScan {
        games: games.into_iter().map(|(_, folder)| folder).collect(),
        unavailable,
    })
}

fn apply_titles(bytes: &[u8], tracks: &mut [Track]) -> bool {
    let titles = music_room_titles(bytes);
    let mut title_found = false;
    for track in tracks {
        let Some((stem, _)) = track.name.rsplit_once('.') else {
            continue;
        };
        let stem = stem.to_ascii_lowercase();
        if let Some(title) = titles.get(&stem) {
            track.title = Some(title.clone());
            title_found = true;
        } else if let Some(base) = stem
            .strip_suffix('b')
            .filter(|stem| stem.starts_with("th13_"))
        {
            if let Some(title) = titles.get(base) {
                track.title = Some(format!("{title} (Spirit World)"));
                title_found = true;
            }
        }
    }
    title_found
}

pub fn classic_titles(folder: &Path) -> HashMap<String, String> {
    let folder = if folder.join("bgm").join("th06_01.wav").is_file() {
        folder
    } else if folder.join("th06_01.wav").is_file() {
        folder.parent().unwrap_or(folder)
    } else {
        return HashMap::new();
    };
    for path in dat_files(folder).unwrap_or_default() {
        if let Ok(mut data) = GameData::open(&path) {
            for member in data.music_member("musiccmt.txt").unwrap_or_default() {
                let titles = music_room_titles(&member);
                if titles.contains_key("th06_01") {
                    return titles;
                }
            }
        }
    }
    HashMap::new()
}

fn music_room_titles(bytes: &[u8]) -> HashMap<String, String> {
    let mut titles = HashMap::new();
    let (text, _, malformed) = SHIFT_JIS.decode(bytes);
    if malformed {
        return titles;
    }
    let mut current = None;
    for line in text.lines().map(str::trim) {
        if let Some(entry) = line.strip_prefix('@') {
            let file = entry.rsplit(['/', '\\']).next().unwrap_or(entry);
            let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
            current = Some(stem);
        } else if let (Some(stem), Some(title)) = (current, line.strip_prefix("No.")) {
            let title = title
                .trim_start()
                .trim_start_matches(|ch: char| ch.is_ascii_digit())
                .trim();
            if !title.is_empty() {
                titles.insert(stem.to_ascii_lowercase(), title.to_owned());
                current = None;
            }
        }
    }
    titles
}

fn supplemental_title(filename: &str) -> Option<String> {
    // These tracks can be absent from the Music Room or listed under a different filename.
    let title = match filename.to_ascii_lowercase().as_str() {
        // https://www.thpatch.net/wiki/Touhou_Patch_Center:BGM_modding/en
        "th10_17.wav" | "th128_08.wav" => "プレイヤーズスコア (Player's Score)",
        // https://thwiki.cc/战斗前会话
        "th19_90.wav" => "Pre-Battle Conversation Theme 1",
        "th19_91.wav" => "Pre-Battle Conversation Theme 2",
        // https://thwiki.cc/曲名不详
        "th125_07.wav" => "Untitled (Hatate Unlock Theme)",
        _ => return None,
    };
    Some(title.to_owned())
}

fn parse_index(mut reader: impl Read, archive_len: u64) -> io::Result<Vec<Track>> {
    let mut tracks = Vec::new();
    let mut record = [0; RECORD_SIZE];
    loop {
        // The table may end at EOF or at a zero-filled entry.
        if reader.read(&mut record[..1])? == 0 || record[0] == 0 {
            break;
        }
        reader.read_exact(&mut record[1..])?;

        let name_end = record[..16].iter().position(|&b| b == 0).unwrap_or(16);
        let name_bytes = &record[..name_end];
        let name = match std::str::from_utf8(name_bytes) {
            Ok(name) => name.to_owned(),
            Err(_) => SHIFT_JIS.decode(name_bytes).0.into_owned(),
        };
        if !name.to_ascii_lowercase().ends_with(".wav") || name.chars().any(char::is_control) {
            return Err(invalid("Invalid track filename in the BGM index"));
        }
        let u16_at = |position| LittleEndian::read_u16(&record[position..]);
        let u32_at = |position| LittleEndian::read_u32(&record[position..]);
        let offset = u64::from(u32_at(16));
        let intro_bytes = u64::from(u32_at(24));
        let game = name
            .split('_')
            .next()
            .and_then(|prefix| prefix.strip_prefix("th"))
            .and_then(|number| number.get(..2))
            .and_then(|number| number.parse::<u8>().ok());
        let total_bytes = u64::from(u32_at(if game.is_some_and(|id| id >= 13) {
            20
        } else {
            28
        }));
        let channels = u16_at(34);
        let sample_rate = u32_at(36);
        let frame_bytes = u64::from(channels) * 2;

        if u16_at(32) != 1
            || u16_at(46) != 16
            || !(1..=2).contains(&channels)
            || sample_rate == 0
            || u64::from(u16_at(44)) != frame_bytes
        {
            return Err(invalid(format!(
                "{name}: expected 16-bit mono or stereo PCM"
            )));
        }
        if offset < HEADER_SIZE
            || offset + total_bytes > archive_len
            || total_bytes == 0
            || intro_bytes > total_bytes
            || intro_bytes % frame_bytes != 0
            || total_bytes % frame_bytes != 0
        {
            return Err(invalid(format!(
                "{name}: invalid audio boundaries for this archive"
            )));
        }
        tracks.push(Track {
            title: supplemental_title(&name),
            name,
            offset,
            intro_bytes,
            total_bytes,
            channels,
            sample_rate,
        });
    }
    if tracks.is_empty() {
        return Err(invalid("The track index contains no tracks"));
    }
    Ok(tracks)
}

pub fn is_archive_path(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("dat"))
}

pub struct ArchiveSource<R = BufReader<File>> {
    reader: R,
    track: Track,
    position: u64,
    looping: bool,
}

impl ArchiveSource {
    pub fn open_at(path: &Path, track: &Track, looping: bool, frame: u64) -> io::Result<Self> {
        let mut reader = BufReader::new(File::open(path)?);
        let mut magic = [0; 4];
        reader.read_exact(&mut magic)?;
        if &magic != b"ZWAV"
            || reader.get_ref().metadata()?.len() < track.offset + track.total_bytes
        {
            return Err(invalid(
                "The BGM archive changed since the tracks were loaded. Refresh the library.",
            ));
        }
        Self::new(reader, track.clone(), looping, frame)
    }
}

impl<R: Read + Seek> ArchiveSource<R> {
    fn new(mut reader: R, track: Track, looping: bool, frame: u64) -> io::Result<Self> {
        let position = frame.min(track.frames()) * track.frame_bytes();
        reader.seek(SeekFrom::Start(track.offset + position))?;
        Ok(Self {
            reader,
            track,
            position,
            looping,
        })
    }
}

impl<R: Read + Seek> Iterator for ArchiveSource<R> {
    type Item = i16;

    fn next(&mut self) -> Option<Self::Item> {
        if self.position == self.track.total_bytes {
            if !self.looping {
                return None;
            }
            let loop_position = self.track.loop_frame().unwrap_or(0) * self.track.frame_bytes();
            self.looping = self
                .reader
                .seek(SeekFrom::Start(self.track.offset + loop_position))
                .is_ok();
            if !self.looping {
                return None;
            }
            self.position = loop_position;
        }
        match self.reader.read_i16::<LittleEndian>() {
            Ok(sample) => {
                self.position += 2;
                Some(sample)
            }
            Err(_) => {
                self.position = self.track.total_bytes;
                self.looping = false;
                None
            }
        }
    }
}

impl<R: Read + Seek> Source for ArchiveSource<R> {
    fn current_frame_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> u16 {
        self.track.channels
    }

    fn sample_rate(&self) -> u32 {
        self.track.sample_rate
    }

    fn total_duration(&self) -> Option<Duration> {
        if self.looping {
            return None;
        }
        let frames = self.track.frames();
        Some(Duration::from_secs_f64(
            frames as f64 / f64::from(self.track.sample_rate),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn record(offset: u32, intro: u32, total: u32) -> [u8; RECORD_SIZE] {
        let mut entry = [0; RECORD_SIZE];
        entry[..11].copy_from_slice(b"th07_01.wav");
        LittleEndian::write_u32(&mut entry[16..], offset);
        LittleEndian::write_u32(&mut entry[24..], intro);
        LittleEndian::write_u32(&mut entry[28..], total);
        LittleEndian::write_u16(&mut entry[32..], 1);
        LittleEndian::write_u16(&mut entry[34..], 2);
        LittleEndian::write_u32(&mut entry[36..], 44100);
        LittleEndian::write_u16(&mut entry[44..], 4);
        LittleEndian::write_u16(&mut entry[46..], 16);
        entry
    }

    #[test]
    fn loops_stereo_frames_after_playing_intro_once() {
        let mut fmt = record(20, 4, 12).to_vec();
        fmt.extend(record(32, 0, 4));
        fmt.extend([0; RECORD_SIZE]);
        let tracks = parse_index(&fmt[..], 36).unwrap();
        assert_eq!(tracks.len(), 2);
        let mut archive = vec![0; 20];
        for sample in [1i16, 2, 3, 4, 5, 6, 77, 88] {
            archive.extend(sample.to_le_bytes());
        }
        let looping =
            ArchiveSource::new(Cursor::new(&archive), tracks[0].clone(), true, 0).unwrap();
        assert_eq!(
            looping.take(12).collect::<Vec<_>>(),
            [1, 2, 3, 4, 5, 6, 3, 4, 5, 6, 3, 4]
        );
        let once = ArchiveSource::new(Cursor::new(&archive), tracks[0].clone(), false, 0).unwrap();
        assert_eq!(once.collect::<Vec<_>>(), [1, 2, 3, 4, 5, 6]);

        let seek = ArchiveSource::new(Cursor::new(&archive), tracks[0].clone(), true, 2).unwrap();
        assert_eq!(seek.take(6).collect::<Vec<_>>(), [5, 6, 3, 4, 5, 6]);
    }

    #[test]
    fn rejects_partial_records_and_invalid_audio_boundaries() {
        for bad_record in [
            &record(16, 4, 12)[..51],
            &record(16, 4, 20)[..],
            &record(16, 2, 12)[..],
        ] {
            assert!(parse_index(bad_record, 32).is_err());
        }
    }

    #[test]
    fn reads_the_modern_loop_end_and_matches_music_room_titles() {
        let mut entry = record(16, 4, 40);
        entry[2..4].copy_from_slice(b"18");
        LittleEndian::write_u32(&mut entry[20..], 12);
        let mut tracks = parse_index(&entry[..], 28).unwrap();
        assert_eq!(tracks[0].total_bytes, 12);
        assert!(apply_titles(
            b"@bgm/th18_01.wav\r\nTitle\r\nNo.1 A Music Room title\r\n",
            &mut tracks,
        ));
        assert_eq!(tracks[0].title.as_deref(), Some("A Music Room title"));
    }

    #[test]
    fn names_spirit_world_tracks_from_their_base_tracks() {
        let mut entry = record(16, 4, 12);
        entry[..12].copy_from_slice(b"th13_01b.wav");
        LittleEndian::write_u32(&mut entry[20..], 12);
        let mut tracks = parse_index(&entry[..], 28).unwrap();
        assert!(apply_titles(
            b"@bgm/th13_01.wav\nNo.2 Stage theme\n",
            &mut tracks
        ));
        assert_eq!(
            tracks[0].title.as_deref(),
            Some("Stage theme (Spirit World)")
        );
    }
}
