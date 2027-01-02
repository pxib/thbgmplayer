//! Track indexing and audio streaming for Touhou archives.

use crate::game_data::GameData;
use crate::{archive_vorbis, malice_eater, new_classic, seihou, tasofro};
use byteorder::{ByteOrder, LittleEndian, ReadBytesExt};
use encoding_rs::SHIFT_JIS;
use rodio::Source;
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufReader, ErrorKind, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Duration;

const HEADER_SIZE: u64 = 16;
const RECORD_SIZE: usize = 52;
const UWABAMI_BGM: &str = "albgm.dat";

#[derive(Clone, Copy, Debug)]
enum Storage {
    Zwav,
    Wave,
    Vorbis(tasofro::Member, Option<&'static str>),
    NewClassic(new_classic::OpusInfo),
    SeihouWave,
    SeihouVorbis(Option<seihou::pbg6::Member>),
    MaliceEater(malice_eater::Member),
    Midi(seihou::midi::Member),
}

#[derive(Clone, Debug)]
pub struct Track {
    pub name: String,
    pub title: Option<String>,
    pub commentary: Option<Arc<str>>,
    pub music_room_number: Option<u16>,
    offset: u64,
    intro_bytes: u64,
    total_bytes: u64,
    channels: u16,
    sample_rate: u32,
    storage: Storage,
}

impl Track {
    pub(crate) fn wave(
        name: String,
        offset: u64,
        bytes: u64,
        channels: u16,
        rate: u32,
        points: Option<(u64, u64)>,
    ) -> io::Result<Self> {
        let frame_bytes = u64::from(channels) * 2;
        if !bytes.is_multiple_of(frame_bytes) {
            return Err(invalid(format!("{name}: incomplete PCM frame")));
        }
        let mut track = Self::member(
            name,
            channels,
            rate,
            bytes / frame_bytes,
            points,
            Storage::Wave,
        )?;
        track.offset = offset;
        Ok(track)
    }

    pub(crate) fn vorbis(
        name: String,
        member: tasofro::Member,
        secondary: Option<&'static str>,
        info: archive_vorbis::Info,
        points: Option<(u64, u64)>,
    ) -> io::Result<Self> {
        Self::member(
            name,
            info.channels,
            info.rate,
            info.frames,
            points,
            Storage::Vorbis(member, secondary),
        )
    }

    pub(crate) fn new_classic(
        name: String,
        info: new_classic::OpusInfo,
        points: (u64, u64),
    ) -> io::Result<Self> {
        Self::member(
            name,
            info.channels(),
            new_classic::SAMPLE_RATE,
            info.frames(),
            Some(points),
            Storage::NewClassic(info),
        )
    }

    pub(crate) fn loose_wave(
        name: String,
        offset: u64,
        bytes: u64,
        channels: u16,
        rate: u32,
        points: Option<(u64, u64)>,
    ) -> io::Result<Self> {
        let mut track = Self::wave(name, offset, bytes, channels, rate, points)?;
        track.storage = Storage::SeihouWave;
        Ok(track)
    }

    pub(crate) fn seihou_vorbis(
        name: String,
        member: Option<seihou::pbg6::Member>,
        info: archive_vorbis::Info,
        points: Option<(u64, u64)>,
    ) -> io::Result<Self> {
        Self::member(
            name,
            info.channels,
            info.rate,
            info.frames,
            points,
            Storage::SeihouVorbis(member),
        )
    }

    pub(crate) fn malice_eater(
        name: String,
        member: malice_eater::Member,
        info: archive_vorbis::Info,
        points: Option<(u64, u64)>,
    ) -> io::Result<Self> {
        Self::member(
            name,
            info.channels,
            info.rate,
            info.frames,
            points,
            Storage::MaliceEater(member),
        )
    }

    pub(crate) fn midi(
        name: String,
        member: seihou::midi::Member,
        frames: u64,
        points: Option<(u64, u64)>,
    ) -> io::Result<Self> {
        Self::member(
            name,
            2,
            seihou::midi::RATE,
            frames,
            points,
            Storage::Midi(member),
        )
    }

    fn member(
        name: String,
        channels: u16,
        sample_rate: u32,
        frames: u64,
        points: Option<(u64, u64)>,
        storage: Storage,
    ) -> io::Result<Self> {
        let (intro, end) = points.unwrap_or((frames, frames));
        let frame_bytes = u64::from(channels) * 2;
        if end == 0 || frames > u64::MAX / frame_bytes || end > frames || intro > end {
            return Err(invalid(format!(
                "{name}: invalid audio or loop boundaries ({intro}..{end}, {frames} frames)"
            )));
        }
        Ok(Self {
            name,
            title: None,
            commentary: None,
            music_room_number: None,
            offset: 0,
            intro_bytes: intro * frame_bytes,
            total_bytes: end * frame_bytes,
            channels,
            sample_rate,
            storage,
        })
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn channels(&self) -> u16 {
        self.channels
    }

    pub fn frames(&self) -> u64 {
        self.total_bytes / self.frame_bytes()
    }

    pub fn loop_frame(&self) -> Option<u64> {
        (self.intro_bytes < self.total_bytes).then(|| self.intro_bytes / self.frame_bytes())
    }

    pub(crate) fn is_malice_eater(&self) -> bool {
        matches!(self.storage, Storage::MaliceEater(_))
    }

    pub(crate) fn is_midi(&self) -> bool {
        matches!(self.storage, Storage::Midi(_))
    }

    pub(crate) fn is_touhou_midi(&self) -> bool {
        matches!(self.storage, Storage::Midi(seihou::midi::Member::Touhou(_)))
    }

    pub(crate) fn is_packed_seihou_vorbis(&self) -> bool {
        matches!(self.storage, Storage::SeihouVorbis(Some(_)))
    }

    pub(crate) fn read_packed_seihou_vorbis(&self, path: &Path) -> io::Result<Option<Arc<[u8]>>> {
        let Storage::SeihouVorbis(Some(member)) = self.storage else {
            return Ok(None);
        };
        let data = member.read(&mut File::open(path)?)?;
        Ok(Some(Arc::from(data)))
    }

    pub(crate) fn loose_audio_path(&self, source: &Path) -> Option<PathBuf> {
        let directory = match self.storage {
            Storage::SeihouWave => "WAVE",
            Storage::SeihouVorbis(None) => "music",
            _ => return None,
        };
        Some(seihou::loose_track(source, directory, &self.name))
    }

    fn frame_bytes(&self) -> u64 {
        u64::from(self.channels) * 2
    }
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, message.into())
}

pub fn load_tracks(archive: &Path, index: Option<&Path>) -> io::Result<Vec<Track>> {
    if let Some(game) = seihou::Game::from_source(archive) {
        if index.is_some() {
            return Err(invalid("Seihou soundtracks use their own track index"));
        }
        return seihou::load_tracks(archive, game);
    }
    if malice_eater::is_source(archive) {
        if index.is_some() {
            return Err(invalid("雪晶石 soundtracks use their own track index"));
        }
        return malice_eater::load_tracks(archive);
    }
    if new_classic::is_index(archive) {
        if index.is_some() {
            return Err(invalid("Track index overrides apply to ZWAV archives"));
        }
        return new_classic::load_tracks(archive);
    }
    if let Some(game) = tasofro::Game::from_archive(archive) {
        if index.is_some() {
            return Err(invalid("Track index overrides apply to ZWAV archives"));
        }
        return tasofro::load_tracks(archive, game);
    }
    if let Some(mut data) = touhou_midi_data(archive) {
        if index.is_some() {
            return Err(invalid("MIDI soundtracks use their own loop points"));
        }
        let mut tracks = seihou::midi::touhou_tracks(&mut data)?;
        if !apply_music_room(&mut data, "musiccmt.txt", &mut tracks) {
            apply_music_room(&mut data, "musiccmt_tr.txt", &mut tracks);
        }
        if tracks.iter().any(|track| track.commentary.is_none()) {
            if let Some(folder) = archive.parent() {
                for path in archive_files(folder).unwrap_or_default() {
                    if path != archive {
                        if let Ok(mut data) = GameData::open(&path) {
                            if apply_music_room(&mut data, "musiccmt.txt", &mut tracks) {
                                break;
                            }
                        }
                    }
                }
            }
        }
        tracks.sort_by_key(|track| track.music_room_number.unwrap_or(u16::MAX));
        return Ok(tracks);
    }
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

    let mut external_tracks = if let Some(index) = index {
        Some(parse_index(
            BufReader::new(File::open(index)?),
            archive_len,
        )?)
    } else {
        match File::open(archive.with_extension("fmt")) {
            Ok(file) => Some(parse_index(BufReader::new(file), archive_len)?),
            Err(error) if error.kind() == ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        }
    };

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
    let game_stem = if name == "albgm" {
        "alcostg".to_owned()
    } else {
        zwav_game_stem(&header)
    };
    let mut archives = match archive_files(folder) {
        Ok(archives) => archives,
        Err(_) if external_tracks.is_some() => Vec::new(),
        Err(error) => return Err(error),
    };
    archives.retain(|path| {
        !is_bgm_filename(path) && path != archive && tasofro::Game::from_archive(path).is_none()
    });
    let candidate_name = |path: &Path| {
        path.file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("")
            .to_ascii_lowercase()
    };
    // Prefer the companion data archive for this soundtrack.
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
        if let Some(tracks) = &mut external_tracks {
            if apply_music_room(&mut data, comments_name, tracks) {
                break;
            }
            continue;
        }
        for bytes in data.music_member(index_name).unwrap_or_default() {
            match parse_index(bytes.as_slice(), archive_len) {
                Ok(mut tracks) => {
                    apply_music_room(&mut data, comments_name, &mut tracks);
                    return Ok(tracks);
                }
                Err(error) => last_error = Some(error),
            }
        }
    }
    if let Some(tracks) = external_tracks {
        return Ok(tracks);
    }
    Err(invalid(match last_error {
        Some(error) => format!("Could not read {index_name} from the game data archive: {error}"),
        None => format!("Could not find {index_name}. Open the original game folder with both the game data archive and the BGM archive."),
    }))
}

fn touhou_midi_data(path: &Path) -> Option<GameData> {
    // Only game data archives can contain these scores. Avoid parsing the PCM archives.
    if !is_archive_path(path) || is_bgm_filename(path) {
        return None;
    }
    let mut data = GameData::open(path).ok()?;
    data.midi_members()
        .into_iter()
        .any(|(index, _)| {
            data.midi_member(index)
                .is_ok_and(|bytes| seihou::midi::has_notes(&bytes))
        })
        .then_some(data)
}

pub(crate) fn midi_archive(folder: &Path) -> Option<PathBuf> {
    find_midi_archive(&archive_files(folder).ok()?).cloned()
}

fn find_midi_archive(files: &[PathBuf]) -> Option<&PathBuf> {
    files
        .iter()
        .find(|path| midi_candidate(path) && touhou_midi_data(path).is_some())
}

fn midi_candidate(path: &Path) -> bool {
    let stem = path
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    stem.starts_with("th06")
        || stem.starts_with("th07")
        || stem.starts_with("th08")
        || stem.starts_with("th09")
        || stem.ends_with("md")
}

fn archive_files(folder: &Path) -> io::Result<Vec<PathBuf>> {
    Ok(std::fs::read_dir(folder)?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let path = entry.path();
            if !is_archive_path(&path) {
                return None;
            }
            // Directory enumeration already supplies the file type. Follow
            // links as before, including when the type could not be read.
            let file = match entry.file_type() {
                Ok(kind) if !kind.is_symlink() => kind.is_file(),
                _ => path.is_file(),
            };
            file.then_some(path)
        })
        .collect())
}

fn is_bgm_filename(path: &Path) -> bool {
    path.file_name().is_some_and(|name| {
        ["thbgm.dat", "thbgm_tr.dat", UWABAMI_BGM]
            .iter()
            .any(|file| name.eq_ignore_ascii_case(file))
    })
}

pub fn find_bgm_archive(path: &Path) -> io::Result<Option<PathBuf>> {
    if let Some(index) = new_classic::find_index(path) {
        return Ok(Some(index));
    }
    if crate::pc98::is_image(path)
        && (path.is_file() || crate::pc98::japanese_counterpart_name(path).is_some())
    {
        return crate::pc98::japanese_source(path).map(Some);
    }
    if seihou::Game::from_source(path).is_some() {
        return Ok(Some(path.to_owned()));
    }
    if malice_eater::is_source(path) {
        return Ok(Some(path.to_owned()));
    }
    if is_archive_path(path) {
        if touhou_midi_data(path).is_some() {
            return Ok(Some(path.to_owned()));
        }
        if let Some(game) = tasofro::Game::from_archive(path) {
            let folder = path.parent().unwrap_or(Path::new("."));
            return Ok(Some(
                game.primary(folder).unwrap_or_else(|| path.to_owned()),
            ));
        }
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
    let is_directory = path.is_dir();
    if !is_directory
        && !is_archive_path(path)
        && !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    {
        return Ok(None);
    }
    let folder = if is_directory {
        path
    } else {
        path.parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
    };
    let files = archive_files(folder)?;
    let mut names = ["thbgm.dat", "thbgm_tr.dat", UWABAMI_BGM];
    if path.file_name().is_some_and(|name| {
        name.eq_ignore_ascii_case("alcostg.exe") || name.eq_ignore_ascii_case("alcostg.dat")
    }) {
        names.rotate_right(1);
    } else if path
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
        .or_else(|| tasofro::find_archive(&files, path))
        .or_else(|| {
            files
                .iter()
                .filter_map(|file| Some((seihou::Game::from_source(file)?.number(), file)))
                .max_by_key(|(number, _)| *number)
                .map(|(_, file)| file.clone())
        })
        .or_else(|| files.iter().find(|file| malice_eater::is_source(file)).cloned())
        .or_else(|| {
            (files.iter().any(|path| midi_candidate(path))
                && !folder.join("bgm/th06_01.wav").is_file()
                && !folder.join("th06_01.wav").is_file())
            .then(|| find_midi_archive(&files).cloned())
            .flatten()
        })
        .or_else(|| is_directory.then(|| malice_eater::nested_source(folder)).flatten())
        .or_else(|| is_archive_path(path).then(|| path.to_owned())))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GameCategory {
    Major,
    Spinoff,
    TwilightFrontier,
    Other,
}

impl GameCategory {
    pub const ALL: [Self; 4] = [
        Self::Major,
        Self::Spinoff,
        Self::TwilightFrontier,
        Self::Other,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Major => "Major",
            Self::Spinoff => "Spinoffs",
            Self::TwilightFrontier => "Twilight Frontier",
            Self::Other => "Others",
        }
    }
}

pub struct LibraryScan {
    pub games: Vec<PathBuf>,
    pub categories: HashMap<PathBuf, GameCategory>,
    pub unavailable: usize,
}

pub fn game_label(path: &Path) -> std::borrow::Cow<'_, str> {
    crate::pc98::image_label(path).map_or_else(
        || {
            path.file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy()
        },
        std::borrow::Cow::Owned,
    )
}

pub fn game_label_in_language(path: &Path, japanese: bool) -> std::borrow::Cow<'_, str> {
    if !japanese {
        let is_malice_eater_name = |name: &std::ffi::OsStr| {
            let text = name.to_string_lossy();
            text.contains("雪晶石") || text.to_ascii_lowercase().contains("malice eater")
        };
        let file_name = path.file_name();
        let is_malice_eater = file_name.is_some_and(is_malice_eater_name)
            || (file_name.is_some_and(|name| {
                name.eq_ignore_ascii_case("sound.dat") || name.eq_ignore_ascii_case("雪晶石.exe")
            }) && path
                .parent()
                .and_then(Path::file_name)
                .is_some_and(is_malice_eater_name));
        if is_malice_eater {
            return std::borrow::Cow::Borrowed("Sesshouseki: Malice Eater");
        }
        return game_label(path);
    }
    if let Some(number) = crate::pc98::game_number(path) {
        let title = match number {
            1 => "靈異伝",
            2 => "封魔録",
            3 => "夢時空",
            4 => "幻想郷",
            5 => "怪綺談",
            _ => return game_label(path),
        };
        let edition = path.file_stem().and_then(|stem| stem.to_str())
            .is_some_and(|stem| stem.to_ascii_lowercase().ends_with('e'));
        return std::borrow::Cow::Owned(format!("東方{number} {title}{}", if edition { " (English)" } else { "" }));
    }
    let folder = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
    let normalized = folder.to_lowercase();
    if let Some((_, title)) = [
        ("uwabami breakers", "黄昏酒場 ～ Uwabami Breakers"),
        ("alcostg", "黄昏酒場 ～ Uwabami Breakers"),
        ("shuusou gyoku", "Seihou 1 - 秋霜玉"),
        ("sh01", "Seihou 1 - 秋霜玉"),
        ("kioh gyoku", "Seihou 2 - 稀翁玉"),
        ("sh02", "Seihou 2 - 稀翁玉"),
        ("banshiryuu", "Seihou 3 - 幡紫竜"),
        ("sh03", "Seihou 3 - 幡紫竜"),
    ]
    .iter()
    .find(|(alias, _)| normalized.contains(alias))
    {
        return std::borrow::Cow::Owned(title.to_string());
    }
    if let Some((number, title)) = [
        ("12.8", "妖精大戦争"),
        ("14.5", "深秘録"),
        ("14.3", "弾幕アマノジャク"),
        ("14", "輝針城"),
        ("17.5", "剛欲異聞"),
    ]
    .iter()
    .find(|(number, _)| {
        normalized
            .strip_prefix(&format!("touhou {number}"))
            .is_some_and(|rest| {
                !rest.chars().next().is_some_and(|character| {
                    character.is_ascii_digit() || character == '.'
                })
            })
    })
    {
        return std::borrow::Cow::Owned(format!("東方{number} {title}"));
    }
    if let Some((code, title)) = [
        ("th01", "靈異伝"),
        ("th02", "封魔録"),
        ("th03", "夢時空"),
        ("th04", "幻想郷"),
        ("th05", "怪綺談"),
        ("th06", "紅魔郷"),
        ("th07", "妖々夢"),
        ("th08", "永夜抄"),
        ("th09", "花映塚"),
        ("th095", "文花帖"),
        ("th10", "風神録"),
        ("th11", "地霊殿"),
        ("th12", "星蓮船"),
        ("th125", "ダブルスポイラー"),
        ("th128", "妖精大戦争"),
        ("th13", "神霊廟"),
        ("th14", "輝針城"),
        ("th143", "弾幕アマノジャク"),
        ("th15", "紺珠伝"),
        ("th16", "天空璋"),
        ("th165", "秘封ナイトメアダイアリー"),
        ("th17", "鬼形獣"),
        ("th18", "虹龍洞"),
        ("th185", "バレットフィリア達の闇市場"),
        ("th19", "獣王園"),
        ("th20", "錦上京"),
        ("th075", "萃夢想"),
        ("th105", "緋想天"),
        ("th123", "非想天則"),
        ("th135", "心綺楼"),
        ("th145", "深秘録"),
        ("th155", "憑依華"),
        ("th175", "剛欲異聞"),
    ]
    .iter()
     .find(|(code, _)| {
        normalized.strip_prefix(code).is_some_and(|rest| {
            !rest.chars().next().is_some_and(|character| character.is_ascii_digit())
        })
    })
    {
        let number = match *code { "th01" => "1", "th02" => "2", "th03" => "3", "th04" => "4", "th05" => "5", "th06" => "6", "th07" => "7", "th08" => "8", "th09" => "9", "th095" => "9.5", "th10" => "10", "th11" => "11", "th12" => "12", "th125" => "12.5", "th128" => "12.8", "th13" => "13", "th14" => "14", "th143" => "14.3", "th15" => "15", "th16" => "16", "th165" => "16.5", "th17" => "17", "th18" => "18", "th185" => "18.5", "th19" => "19", "th20" => "20", "th075" => "7.5", "th105" => "10.5", "th123" => "12.3", "th135" => "13.5", "th145" => "14.5", "th155" => "15.5", "th175" => "17.5", _ => unreachable!() };
        return std::borrow::Cow::Owned(format!("東方{number} {title}"));
    }
    let japanese_title = [
        ("highly responsive to prayers", "靈異伝"), ("story of eastern wonderland", "封魔録"),
        ("phantasmagoria of dim.dream", "夢時空"), ("lotus land story", "幻想郷"),
        ("mystic square", "怪綺談"), ("embodiment of scarlet devil", "紅魔郷"),
        ("perfect cherry blossom", "妖々夢"), ("imperishable night", "永夜抄"),
        ("phantasmagoria of flower view", "花映塚"), ("shoot the bullet", "文花帖"),
        ("mountain of faith", "風神録"), ("subterranean animism", "地霊殿"),
        ("undefined fantastic object", "星蓮船"), ("double spoiler", "ダブルスポイラー"),
        ("great fairy wars", "妖精大戦争"), ("ten desires", "神霊廟"),
        ("double dealing character", "輝針城"), ("impossible spell card", "弾幕アマノジャク"),
        ("legacy of lunatic kingdom", "紺珠伝"), ("hidden star in four seasons", "天空璋"),
        ("violet detector", "秘封ナイトメアダイアリー"), ("wily beast and weakest creature", "鬼形獣"),
        ("unconnected marketeers", "虹龍洞"), ("100th black market", "バレットフィリア達の闇市場"),
        ("unfinished dream of all living ghost", "獣王園"), ("fossilized wonders", "錦上京"),
        ("immaterial and missing power", "萃夢想"), ("scarlet weather rhapsody", "緋想天"),
        ("hisoutensoku", "非想天則"), ("hopeless masquerade", "心綺楼"),
        ("urban legend in limbo", "深秘録"), ("antinomy of common flowers", "憑依華"),
        ("sunken fossil world", "剛欲異聞"),
    ].iter().find(|(english, _)| normalized.contains(english));
    if let Some((_, title)) = japanese_title {
        let number = normalized.strip_prefix("touhou ").and_then(|s| s.split([' ', '-', '~']).next()).unwrap_or("");
        let number = number.trim_end_matches('.');
        return std::borrow::Cow::Owned(if number.is_empty() {
            format!("東方{title}")
        } else {
            format!("東方{number} {title}")
        });
    }
    game_label(path)
}

pub fn game_executable(folder: &Path) -> io::Result<Option<PathBuf>> {
    if crate::pc98::is_image(folder) {
        return Ok(None);
    }
    let archive = find_bgm_archive(folder)?;
    let mut exe_folder = folder;
    let mut preferred = Vec::new();
    if let Some(archive) = &archive {
        if new_classic::is_index(archive) {
            preferred.push("th06nc".to_owned());
        } else if malice_eater::is_source(archive) {
            preferred.push("雪晶石".to_owned());
            if let Some(parent) = archive.parent() {
                exe_folder = parent;
            }
        } else if let Some(game) = tasofro::Game::from_archive(archive) {
            preferred.push(game.code().to_owned());
            if game == tasofro::Game::Th175 {
                preferred.push("game".to_owned());
            }
        } else if archive
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case(UWABAMI_BGM))
        {
            preferred.push("alcostg".to_owned());
        } else if let Ok(header) = archive_header(archive) {
            if &header[..4] == b"ZWAV" {
                let stem = zwav_game_stem(&header);
                if archive
                    .file_name()
                    .is_some_and(|name| name.eq_ignore_ascii_case("thbgm_tr.dat"))
                {
                    preferred.push(format!("{stem}_tr"));
                }
                preferred.push(stem);
            }
        }
    } else if folder.join("bgm").join("th06_01.wav").is_file() {
        preferred.push("th06".to_owned());
        preferred.push("東方紅魔郷".to_owned());
    }

    let mut executables = std::fs::read_dir(exe_folder)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
                && path.is_file()
        })
        .collect::<Vec<_>>();
    executables.sort();
    for stem in preferred {
        if let Some(path) = executables.iter().find(|path| {
            path.file_stem()
                .is_some_and(|name| name.eq_ignore_ascii_case(&stem))
        }) {
            return Ok(Some(path.clone()));
        }
    }
    executables.retain(|path| {
        let stem = path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase();
        !["config", "custom", "setup", "unins", "update"]
            .iter()
            .any(|prefix| stem.starts_with(prefix))
    });
    Ok((executables.len() == 1).then(|| executables.remove(0)))
}

fn zwav_game_stem(header: &[u8; HEADER_SIZE as usize]) -> String {
    let mut stem = format!("th{:02x}{:02x}", header[9], header[8]);
    while stem.len() > 4 && stem.ends_with('0') {
        stem.pop();
    }
    stem
}

pub fn scan_library(root: &Path) -> io::Result<LibraryScan> {
    std::fs::read_dir(root)?;
    let mut games = Vec::new();
    let mut categories = HashMap::new();
    let mut unavailable = 0;
    let mut directories = walkdir::WalkDir::new(root).into_iter();
    while let Some(entry) = directories.next() {
        let Ok(entry) = entry else { continue };
        if entry.file_type().is_file() && crate::pc98::is_image(entry.path()) {
            if crate::pc98::japanese_counterpart_name(entry.path()).is_none() {
                if let Some(game) = crate::pc98::game_number(entry.path()) {
                    let path = entry.into_path();
                    categories.insert(path.clone(), GameCategory::Major);
                    games.push(([game, 0], path));
                }
            }
            continue;
        }
        if !entry.file_type().is_dir() {
            continue;
        }
        let directory = entry.path();
        let classic = directory.join("bgm").join("th06_01.wav").is_file();
        let archive = find_bgm_archive(directory).ok().flatten();
        if let Some(game) = archive.as_deref().and_then(seihou::Game::from_source) {
            games.push((game.number(), directory.to_owned()));
            categories.insert(directory.to_owned(), GameCategory::Other);
            directories.skip_current_dir();
            continue;
        }
        if let Some(folder) = archive.as_deref().and_then(new_classic::game_folder) {
            games.push(([6, 1], folder.to_owned()));
            categories.insert(folder.to_owned(), GameCategory::Major);
            directories.skip_current_dir();
            continue;
        }
        if archive.as_deref().is_some_and(malice_eater::is_source) {
            let folder = archive
                .as_deref()
                .and_then(Path::parent)
                .unwrap_or(directory)
                .to_owned();
            games.push((malice_eater::GAME_NUMBER, folder.clone()));
            categories.insert(folder, GameCategory::Other);
            directories.skip_current_dir();
            continue;
        }
        let uwabami = archive
            .as_deref()
            .and_then(Path::file_name)
            .is_some_and(|name| name.eq_ignore_ascii_case(UWABAMI_BGM));
        if classic {
            // A co-located archive takes precedence when opening the folder.
            let category = if uwabami {
                GameCategory::Other
            } else if archive
                .as_ref()
                .is_some_and(|archive| tasofro::Game::from_archive(archive).is_some())
            {
                GameCategory::TwilightFrontier
            } else if archive
                .as_ref()
                .is_some_and(|archive| archive_header(archive).is_ok_and(|header| header[9] == 0x50))
            {
                GameCategory::Spinoff
            } else {
                GameCategory::Major
            };
            categories.insert(directory.to_owned(), category);
            games.push(([6, 0], directory.to_owned()));
            directories.skip_current_dir();
            continue;
        }
        let Some(archive) = archive else {
            continue;
        };
        if let Some(game) = tasofro::Game::from_archive(&archive) {
            games.push((game.number(), directory.to_owned()));
            categories.insert(directory.to_owned(), GameCategory::TwilightFrontier);
            directories.skip_current_dir();
            continue;
        }
        if let Some(header) = archive_header(&archive)
            .ok()
            .filter(|header| &header[..4] == b"ZWAV")
        {
            // Uwabami Breakers shares TH10's header ID and was released after it.
            let number = if uwabami {
                [0x10, 0x01]
            } else {
                [header[9], header[8]]
            };
            let category = if uwabami {
                GameCategory::Other
            } else if header[9] == 0x50 {
                GameCategory::Spinoff
            } else {
                GameCategory::Major
            };
            games.push((number, directory.to_owned()));
            categories.insert(directory.to_owned(), category);
            // A game folder may also contain installer or backup copies.
            directories.skip_current_dir();
            continue;
        }
        if midi_candidate(&archive) {
            if let Some(mut data) = touhou_midi_data(&archive) {
                if let Some(number) = data.midi_members().iter().find_map(|(index, name)| {
                    let number = name.get(2..4)?.parse::<u8>().ok()?;
                    data.midi_member(*index)
                        .ok()
                        .filter(|bytes| seihou::midi::has_notes(bytes))
                        .map(|_| number)
                }) {
                    games.push(([number, 0], directory.to_owned()));
                    categories.insert(directory.to_owned(), GameCategory::Major);
                    directories.skip_current_dir();
                    continue;
                }
            }
        }
        unavailable += 1;
    }
    games.sort();
    Ok(LibraryScan {
        games: games.into_iter().map(|(_, folder)| folder).collect(),
        categories,
        unavailable,
    })
}

fn archive_header(path: &Path) -> io::Result<[u8; HEADER_SIZE as usize]> {
    let mut header = [0; HEADER_SIZE as usize];
    File::open(path)?.read_exact(&mut header)?;
    Ok(header)
}

fn apply_music_room(data: &mut GameData, name: &str, tracks: &mut [Track]) -> bool {
    data.music_member(name)
        .unwrap_or_default()
        .iter()
        .any(|bytes| apply_music_room_tracks(bytes, tracks))
}

fn apply_music_room_tracks(bytes: &[u8], tracks: &mut [Track]) -> bool {
    let metadata = music_room_tracks(bytes);
    let mut track_found = false;
    for track in tracks {
        let Some((stem, _)) = track.name.rsplit_once('.') else {
            continue;
        };
        let stem = stem.to_ascii_lowercase();
        if let Some(info) = metadata.get(&stem) {
            track.title = Some(info.title.clone());
            track.commentary = info.commentary.clone();
            track.music_room_number = info.number;
            track_found = true;
        } else if let Some(base) = stem
            .strip_suffix('b')
            .filter(|stem| stem.starts_with("th13_"))
        {
            if let Some(info) = metadata.get(base) {
                track.title = Some(format!("{} (Spirit World)", info.title));
                track.commentary = info.commentary.clone();
                track.music_room_number = info.number;
                track_found = true;
            }
        }
    }
    track_found
}

pub struct MusicRoomTrack {
    pub title: String,
    pub commentary: Option<Arc<str>>,
    pub number: Option<u16>,
}

pub fn classic_music_room(folder: &Path) -> HashMap<String, MusicRoomTrack> {
    let folder = if folder.join("bgm").join("th06_01.wav").is_file() {
        folder
    } else if folder.join("th06_01.wav").is_file() {
        folder.parent().unwrap_or(folder)
    } else {
        return HashMap::new();
    };
    for path in archive_files(folder).unwrap_or_default() {
        if let Ok(mut data) = GameData::open(&path) {
            for member in data.music_member("musiccmt.txt").unwrap_or_default() {
                let tracks = music_room_tracks(&member);
                if tracks.contains_key("th06_01") {
                    return tracks;
                }
            }
        }
    }
    HashMap::new()
}

pub fn classic_loop(path: &Path) -> io::Result<Option<(u64, u64)>> {
    let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
        return Ok(None);
    };
    if !stem.to_ascii_lowercase().starts_with("th06_")
        || !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("wav"))
    {
        return Ok(None);
    }
    let parse = |data: &[u8]| {
        let read = |offset| u64::from(LittleEndian::read_u32(&data[offset..]));
        if data.len() == 8 && read(0) < read(4) {
            Ok(Some((read(0), read(4))))
        } else {
            Err(invalid("Invalid Touhou 6 .pos loop points"))
        }
    };
    let sidecar = path.with_extension("pos");
    match File::open(&sidecar) {
        Ok(file) => {
            let mut bytes = Vec::new();
            file.take(9).read_to_end(&mut bytes)?;
            return parse(&bytes);
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let folder = path.parent().unwrap_or(Path::new("."));
    let name = format!("{}.pos", stem.to_ascii_lowercase());
    for folder in std::iter::once(folder).chain(folder.parent().filter(|_| {
        folder
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("bgm"))
    })) {
        for archive in archive_files(folder).unwrap_or_default() {
            if let Ok(mut data) = GameData::open(&archive) {
                if let Some(member) = data.music_member(&name)?.first() {
                    return parse(member);
                }
            }
        }
    }
    Ok(None)
}

fn music_room_tracks(bytes: &[u8]) -> HashMap<String, MusicRoomTrack> {
    let text = if let Ok(utf8) = std::str::from_utf8(bytes) {
        std::borrow::Cow::Borrowed(utf8.trim_start_matches('\u{feff}'))
    } else if let Some(japanese) =
        SHIFT_JIS.decode_without_bom_handling_and_without_replacement(bytes)
    {
        japanese
    } else {
        return HashMap::new();
    };
    let text = text.trim_end_matches(['\0', '\u{1a}']);
    let mut tracks = HashMap::new();
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        let Some(entry) = line.trim().strip_prefix('@') else {
            continue;
        };
        let file = entry.rsplit(['/', '\\']).next().unwrap_or(entry);
        let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
        let mut record = Vec::new();
        while let Some(&line) = lines.peek() {
            if line.trim_start().starts_with('@') {
                break;
            }
            record.push(line);
            lines.next();
        }
        let Some((title_line, number, title)) =
            record.iter().enumerate().find_map(|(index, line)| {
                let numbered = line.trim_start().strip_prefix("No.")?.trim_start();
                let title = numbered.trim_start_matches(|ch: char| ch.is_ascii_digit());
                let number = numbered[..numbered.len() - title.len()]
                    .parse::<u16>()
                    .ok()?;
                (!title.trim().is_empty()).then_some((index, number, title.trim()))
            })
        else {
            continue;
        };
        let body = &record[title_line + 1..];
        // Some releases place a column ruler before the next record.
        let end = body
            .iter()
            .rposition(|line| !line.trim().is_empty() && !is_music_room_ruler(line));
        let commentary = end.map(|end| Arc::from(body[..=end].join("\n")));
        tracks.insert(
            stem.to_ascii_lowercase(),
            MusicRoomTrack {
                title: title.to_owned(),
                commentary,
                number: Some(number),
            },
        );
    }
    tracks
}

fn is_music_room_ruler(line: &str) -> bool {
    let line = line.trim().trim_start_matches('#');
    (line.starts_with("０１２３４５６７８９") || line.starts_with("0１２３４５６７８９"))
        && line.chars().count() >= 20
        && line.chars().all(|ch| matches!(ch, '0'..='9' | '０'..='９'))
}

fn supplemental_title(filename: &str) -> Option<String> {
    // These tracks can be absent from the Music Room or listed under a different filename.
    let title = match filename.to_ascii_lowercase().as_str() {
        // Uwabami Breakers' archive order differs from the order of the stages.
        // https://d.namu.moe/w/%EB%8F%99%EB%B0%A9%20%ED%94%84%EB%A1%9C%EC%A0%9D%ED%8A%B8/%EA%B4%80%EB%A0%A8%20%EC%95%A8%EB%B2%94
        // https://www.thpatch.net/wiki/Alcostg/Images
        "alcostg01.wav" => "step u/b (lazy style)",
        "alcostg02.wav" => "step u/b",
        "alcostg03.wav" => "Valse Alcoholique",
        "alcostg04.wav" => "Festiv-al-coholically",
        "alcostg05.wav" => "chase the Twilight",
        "alcostg06.wav" => "呑んべぇのレムリア",
        "alcostg07.wav" => "絶対大丈夫だよ！！いくら飲んでも朝が来るよ！！",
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
            commentary: None,
            music_room_number: None,
            name,
            offset,
            intro_bytes,
            total_bytes,
            channels,
            sample_rate,
            storage: Storage::Zwav,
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
        || tasofro::Game::from_archive(path).is_some()
        || seihou::is_source_name(path)
}

// Playback creates a source per stream. Keeping PCM inline avoids a heap
// allocation on open and an extra pointer indirection on each sample read.
#[allow(clippy::large_enum_variant)]
pub enum TrackSource {
    Pcm(ArchiveSource),
    Vorbis(Box<archive_vorbis::VorbisSource>),
    NewClassic(Box<new_classic::OpusSource>),
    Midi(Box<seihou::midi::MidiSource>),
}

impl TrackSource {
    pub(crate) fn open_packed_seihou_vorbis(
        data: Arc<[u8]>,
        track: &Track,
        looping: bool,
        frame: u64,
    ) -> io::Result<Self> {
        let repeat = looping.then(|| track.loop_frame().unwrap_or(0));
        let source = archive_vorbis::VorbisSource::from_reader(
            std::io::Cursor::new(data),
            track.frames(),
            repeat,
            frame,
        )?;
        Ok(Self::Vorbis(Box::new(source)))
    }

    pub fn open_at(path: &Path, track: &Track, looping: bool, frame: u64) -> io::Result<Self> {
        let repeat = looping.then(|| track.loop_frame().unwrap_or(0));
        if let Some(loose) = track.loose_audio_path(path) {
            if matches!(track.storage, Storage::SeihouWave) {
                return ArchiveSource::open_at(&loose, track, looping, frame).map(Self::Pcm);
            }
            let reader = BufReader::new(File::open(loose)?);
            let source =
                archive_vorbis::VorbisSource::from_reader(reader, track.frames(), repeat, frame)?;
            return Ok(Self::Vorbis(Box::new(source)));
        }
        if let Storage::SeihouVorbis(Some(member)) = track.storage {
            let data = member.read(&mut File::open(path)?)?;
            let source = archive_vorbis::VorbisSource::from_reader(
                std::io::Cursor::new(data),
                track.frames(),
                repeat,
                frame,
            )?;
            return Ok(Self::Vorbis(Box::new(source)));
        }
        if let Storage::MaliceEater(member) = track.storage {
            return malice_eater::open_source(path, member, track.frames(), repeat, frame)
                .map(|source| Self::Vorbis(Box::new(source)));
        }
        if let Storage::Midi(member) = track.storage {
            return seihou::midi::MidiSource::open(path, member, track.frames(), repeat, frame)
                .map(|source| Self::Midi(Box::new(source)));
        }
        if let Storage::NewClassic(info) = track.storage {
            return new_classic::OpusSource::open(path, track, info, looping, frame)
                .map(|source| Self::NewClassic(Box::new(source)));
        }
        if let Storage::Vorbis(member, secondary) = track.storage {
            Ok(Self::Vorbis(Box::new(archive_vorbis::VorbisSource::open(
                path,
                member,
                secondary,
                track.frames(),
                repeat,
                frame,
            )?)))
        } else {
            ArchiveSource::open_at(path, track, looping, frame).map(Self::Pcm)
        }
    }
}

impl Iterator for TrackSource {
    type Item = i16;

    fn next(&mut self) -> Option<i16> {
        match self {
            Self::Pcm(source) => source.next(),
            Self::Vorbis(source) => source.next(),
            Self::NewClassic(source) => source.next(),
            Self::Midi(source) => source.next(),
        }
    }
}

impl Source for TrackSource {
    fn current_frame_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> u16 {
        match self {
            Self::Pcm(source) => source.channels(),
            Self::Vorbis(source) => source.channels(),
            Self::NewClassic(source) => source.channels(),
            Self::Midi(source) => source.channels(),
        }
    }

    fn sample_rate(&self) -> u32 {
        match self {
            Self::Pcm(source) => source.sample_rate(),
            Self::Vorbis(source) => source.sample_rate(),
            Self::NewClassic(source) => source.sample_rate(),
            Self::Midi(source) => source.sample_rate(),
        }
    }

    fn total_duration(&self) -> Option<Duration> {
        match self {
            Self::Pcm(source) => source.total_duration(),
            Self::Vorbis(source) => source.total_duration(),
            Self::NewClassic(source) => source.total_duration(),
            Self::Midi(source) => source.total_duration(),
        }
    }
}

pub struct ArchiveSource<R = BufReader<File>> {
    reader: R,
    offset: u64,
    total_bytes: u64,
    frames: u64,
    loop_frame: u64,
    channels: u16,
    sample_rate: u32,
    position: u64,
    looping: bool,
}

impl ArchiveSource {
    pub fn open_at(path: &Path, track: &Track, looping: bool, frame: u64) -> io::Result<Self> {
        let mut file = File::open(path)?;
        let valid_header = if matches!(track.storage, Storage::Zwav) {
            // The seek to the selected track would discard a buffered read.
            let mut magic = [0; 4];
            file.read_exact(&mut magic)?;
            &magic == b"ZWAV"
        } else {
            true
        };
        if !valid_header || file.metadata()?.len() < track.offset + track.total_bytes {
            return Err(invalid(
                "The BGM archive changed since the tracks were loaded. Refresh the library.",
            ));
        }
        Self::new(BufReader::new(file), track, looping, frame)
    }
}

impl<R: Read + Seek> ArchiveSource<R> {
    fn new(mut reader: R, track: &Track, looping: bool, frame: u64) -> io::Result<Self> {
        let position = frame.min(track.frames()) * track.frame_bytes();
        reader.seek(SeekFrom::Start(track.offset + position))?;
        Ok(Self {
            reader,
            offset: track.offset,
            total_bytes: track.total_bytes,
            frames: track.frames(),
            loop_frame: track.loop_frame().unwrap_or(0),
            channels: track.channels(),
            sample_rate: track.sample_rate(),
            position,
            looping,
        })
    }

    fn restart_loop(&mut self) -> io::Result<()> {
        let position = self.loop_frame * u64::from(self.channels) * 2;
        self.reader.seek(SeekFrom::Start(self.offset + position))?;
        self.position = position;
        Ok(())
    }

    /// Blocks must fit within a pass. Start the next pass on a block boundary.
    pub(crate) fn read_samples(&mut self, samples: &mut [i16]) -> io::Result<()> {
        if self.position == self.total_bytes && self.looping {
            self.restart_loop()?;
        }
        let bytes = std::mem::size_of_val(samples) as u64;
        if bytes > self.total_bytes - self.position {
            return Err(ErrorKind::UnexpectedEof.into());
        }
        self.reader.read_i16_into::<LittleEndian>(samples)?;
        self.position += bytes;
        Ok(())
    }
}

impl<R: Read + Seek> Iterator for ArchiveSource<R> {
    type Item = i16;

    fn next(&mut self) -> Option<Self::Item> {
        if self.position == self.total_bytes {
            if !self.looping {
                return None;
            }
            if self.restart_loop().is_err() {
                self.looping = false;
                return None;
            }
        }
        match self.reader.read_i16::<LittleEndian>() {
            Ok(sample) => {
                self.position += 2;
                Some(sample)
            }
            Err(_) => {
                self.position = self.total_bytes;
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
        self.channels
    }

    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn total_duration(&self) -> Option<Duration> {
        if self.looping {
            return None;
        }
        Some(Duration::from_secs_f64(
            self.frames as f64 / f64::from(self.sample_rate),
        ))
    }
}

pub struct SpiritSource<R = BufReader<File>> {
    normal: ArchiveSource<R>,
    spirit: ArchiveSource<R>,
    selected: Arc<AtomicBool>,
    mix: f32,
    mix_step: f32,
    half_rate: bool,
    cached: Option<(u64, [i16; 2], [i16; 2])>,
    pending_right: Option<i16>,
}

impl SpiritSource {
    pub fn open(
        path: &Path,
        normal: &Track,
        spirit: &Track,
        selected: Arc<AtomicBool>,
        looping: bool,
        frame: u64,
    ) -> io::Result<Self> {
        Ok(Self::new(
            ArchiveSource::open_at(path, normal, looping, frame)?,
            ArchiveSource::open_at(path, spirit, false, 0)?,
            selected,
        ))
    }
}

impl<R: Read + Seek> SpiritSource<R> {
    fn new(normal: ArchiveSource<R>, spirit: ArchiveSource<R>, selected: Arc<AtomicBool>) -> Self {
        Self {
            mix_step: 1.0 / (normal.sample_rate() as f32 * 0.020).max(1.0),
            half_rate: normal.frames == 2 * spirit.frames
                && normal.loop_frame == 2 * spirit.loop_frame,
            normal,
            spirit,
            mix: f32::from(selected.load(Ordering::Relaxed)),
            selected,
            cached: None,
            pending_right: None,
        }
    }

    fn read_spirit_frame(&mut self, frame: u64) -> Option<[i16; 2]> {
        let position = frame * u64::from(self.spirit.channels) * 2;
        if position != self.spirit.position {
            self.spirit
                .reader
                .seek_relative(position as i64 - self.spirit.position as i64)
                .ok()?;
            self.spirit.position = position;
        }
        if self.spirit.channels == 2 {
            let mut samples = [0; 2];
            self.spirit.read_samples(&mut samples).ok()?;
            Some(samples)
        } else {
            Some([self.spirit.next()?; 2])
        }
    }

    fn spirit_frame(&mut self, frame: u64) -> Option<[f32; 2]> {
        // Map the intro and loop separately so both arrangements line up at
        // the loop boundary, including when their PCM sample rates differ.
        let normal_loop = self.normal.loop_frame;
        let spirit_loop = self.spirit.loop_frame;
        let (index, fraction) = if self.half_rate {
            // Ten Desires stores one alternate frame per two normal frames.
            (frame / 2, if frame.is_multiple_of(2) { 0.0 } else { 0.5 })
        } else {
            let position = if frame < normal_loop {
                frame as f64 * spirit_loop as f64 / normal_loop as f64
            } else {
                spirit_loop as f64
                    + (frame - normal_loop) as f64 * (self.spirit.frames - spirit_loop) as f64
                        / (self.normal.frames - normal_loop) as f64
            };
            (position as u64, position.fract() as f32)
        };
        if self.cached.is_none_or(|(cached, ..)| cached != index) {
            let current = match self.cached {
                Some((previous, _, next)) if previous + 1 == index => next,
                _ => self.read_spirit_frame(index)?,
            };
            let next = if index + 1 < self.spirit.frames {
                self.read_spirit_frame(index + 1)?
            } else {
                current
            };
            self.cached = Some((index, current, next));
        }
        let (_, current, next) = self.cached?;
        Some(std::array::from_fn(|channel| {
            let start = f32::from(current[channel]);
            start + (f32::from(next[channel]) - start) * fraction
        }))
    }
}

impl<R: Read + Seek> Iterator for SpiritSource<R> {
    type Item = i16;

    fn next(&mut self) -> Option<i16> {
        if let Some(right) = self.pending_right.take() {
            return Some(right);
        }
        // Mix a whole frame so a toggle always affects both channels together.
        let stereo = self.normal.channels == 2;
        let mut normal = [0; 2];
        if stereo {
            self.normal.read_samples(&mut normal).ok()?;
        } else {
            normal[0] = self.normal.next()?;
        }
        let target = f32::from(self.selected.load(Ordering::Relaxed));
        if self.mix != target {
            self.mix += (target - self.mix).clamp(-self.mix_step, self.mix_step);
        }
        if self.mix > 0.0 {
            let frame_bytes = if stereo { 4 } else { 2 };
            let [left, right] = self.spirit_frame(self.normal.position / frame_bytes - 1)?;
            let mix = |sample: i16, alternate: f32| {
                (f32::from(sample) * (1.0 - self.mix) + alternate * self.mix).round() as i16
            };
            if stereo {
                normal = [mix(normal[0], left), mix(normal[1], right)];
            } else {
                normal[0] = mix(normal[0], (left + right) * 0.5);
            }
        }
        self.pending_right = stereo.then_some(normal[1]);
        Some(normal[0])
    }
}

impl<R: Read + Seek> Source for SpiritSource<R> {
    fn current_frame_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> u16 {
        self.normal.channels()
    }
    fn sample_rate(&self) -> u32 {
        self.normal.sample_rate()
    }
    fn total_duration(&self) -> Option<Duration> {
        self.normal.total_duration()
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
    fn spirit_world_switches_at_the_current_phase_across_mismatched_sample_rates() {
        let track = |sample_rate, intro_bytes, total_bytes| Track {
            name: String::new(),
            title: None,
            commentary: None,
            music_room_number: None,
            offset: 0,
            channels: 2,
            sample_rate,
            intro_bytes,
            total_bytes,
            storage: Storage::Zwav,
        };
        let pcm = |samples: &[i16]| {
            Cursor::new(
                samples
                    .iter()
                    .flat_map(|sample| sample.to_le_bytes())
                    .collect::<Vec<_>>(),
            )
        };
        let normal = ArchiveSource::new(
            pcm(&[1, -1, 2, -2, 3, -3, 4, -4, 5, -5, 6, -6, 7, -7, 8, -8]),
            &track(100, 8, 32),
            true,
            0,
        )
        .unwrap();
        let spirit = ArchiveSource::new(
            pcm(&[100, -100, 200, -200, 300, -300, 400, -400]),
            &track(50, 4, 16),
            false,
            0,
        )
        .unwrap();
        let selected = Arc::new(AtomicBool::new(false));
        let mut source = SpiritSource::new(normal, spirit, Arc::clone(&selected));

        assert_eq!(
            source.by_ref().take(6).collect::<Vec<_>>(),
            [1, -1, 2, -2, 3, -3]
        );
        selected.store(true, Ordering::Relaxed);
        assert_eq!(
            source.by_ref().take(4).collect::<Vec<_>>(),
            [127, -127, 300, -300]
        );
        assert_eq!(
            source.by_ref().take(8).collect::<Vec<_>>(),
            [350, -350, 400, -400, 400, -400, 200, -200]
        );
        selected.store(false, Ordering::Relaxed);
        assert_eq!(
            source.by_ref().take(4).collect::<Vec<_>>(),
            [127, -127, 5, -5]
        );

        // Even at half the sample rate, the loop can start at a different
        // fraction of the track. Map both regions independently in that case.
        let normal = ArchiveSource::new(pcm(&[0; 16]), &track(100, 16, 32), true, 2).unwrap();
        let spirit = ArchiveSource::new(
            pcm(&[100, -100, 200, -200, 300, -300, 400, -400]),
            &track(50, 4, 16),
            false,
            0,
        )
        .unwrap();
        selected.store(true, Ordering::Relaxed);
        let source = SpiritSource::new(normal, spirit, selected);
        assert_eq!(
            source.take(14).collect::<Vec<_>>(),
            [150, -150, 175, -175, 200, -200, 275, -275, 350, -350, 400, -400, 200, -200]
        );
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
        let looping = ArchiveSource::new(Cursor::new(&archive), &tracks[0], true, 0).unwrap();
        assert_eq!(
            looping.take(12).collect::<Vec<_>>(),
            [1, 2, 3, 4, 5, 6, 3, 4, 5, 6, 3, 4]
        );
        let once = ArchiveSource::new(Cursor::new(&archive), &tracks[0], false, 0).unwrap();
        assert_eq!(once.collect::<Vec<_>>(), [1, 2, 3, 4, 5, 6]);

        let seek = ArchiveSource::new(Cursor::new(&archive), &tracks[0], true, 2).unwrap();
        assert_eq!(seek.take(6).collect::<Vec<_>>(), [5, 6, 3, 4, 5, 6]);

        let mut block = ArchiveSource::new(Cursor::new(&archive), &tracks[0], false, 1).unwrap();
        let mut samples = [0; 4];
        assert_eq!(
            block.read_samples(&mut [0; 5]).unwrap_err().kind(),
            ErrorKind::UnexpectedEof
        );
        block.read_samples(&mut samples).unwrap();
        assert_eq!(samples, [3, 4, 5, 6]);
        assert_eq!(block.next(), None);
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
    #[ignore = "requires THBGM_TEST_UWABAMI pointing to the installed game folder"]
    fn loads_uwabami_breakers_from_the_original_archives() {
        let folder = PathBuf::from(std::env::var_os("THBGM_TEST_UWABAMI").unwrap());
        let archive = folder.join(UWABAMI_BGM);
        for path in [
            folder.clone(),
            folder.join("alcostg.exe"),
            folder.join("alcostg.dat"),
            archive.clone(),
        ] {
            assert_eq!(find_bgm_archive(&path).unwrap(), Some(archive.clone()));
        }
        let scan = scan_library(&folder).unwrap();
        assert_eq!(scan.games, std::slice::from_ref(&folder));
        assert_eq!(scan.categories.get(&folder), Some(&GameCategory::Other));

        let tracks = load_tracks(&archive, None).unwrap();
        assert_eq!(tracks.len(), 7);
        assert_eq!(tracks[2].title.as_deref(), Some("Valse Alcoholique"));
        for (index, track) in tracks.iter().enumerate() {
            assert_eq!(track.name, format!("alcostg{:02}.wav", index + 1));
            assert!(track.title.is_some());
            assert_eq!((track.channels(), track.sample_rate()), (2, 44_100));
            let loop_frame = track.loop_frame().unwrap();
            let expected: Vec<_> = TrackSource::open_at(&archive, track, false, loop_frame)
                .unwrap()
                .take(32)
                .collect();
            assert!(expected.iter().any(|&sample| sample != 0));
            let repeated: Vec<_> = TrackSource::open_at(&archive, track, true, track.frames())
                .unwrap()
                .take(32)
                .collect();
            assert_eq!(repeated, expected);
        }
    }

    #[test]
    fn reads_the_modern_loop_end_and_matches_music_room_titles() {
        let mut entry = record(16, 4, 40);
        entry[2..4].copy_from_slice(b"18");
        LittleEndian::write_u32(&mut entry[20..], 12);
        let mut tracks = parse_index(&entry[..], 28).unwrap();
        assert_eq!(tracks[0].total_bytes, 12);
        assert!(apply_music_room_tracks(
            b"@bgm/th18_01.wav\r\nTitle\r\nNo.7 A Music Room title\r\n",
            &mut tracks,
        ));
        assert_eq!(tracks[0].title.as_deref(), Some("A Music Room title"));
        assert_eq!(tracks[0].music_room_number, Some(7));
    }

    #[test]
    fn preserves_shift_jis_commentary_and_keeps_it_with_its_track() {
        let fixture = concat!(
            "# 曲のコメント\r\n",
            "@bgm/th07_01.mid\r\n",
            "選曲リストの題名\r\n",
            "No.1 春の曲\r\n",
            "♪春の曲\r\n",
            "　最初の段落。\r\n",
            "　\r\n",
            "  次の段落。\r\n",
            "\r\n#0１２３４５６７８９０１２３４５６７８９\r\n",
            "@bgm/th07_02.mid\r\n",
            "No. 2 桜の曲\r\n",
            "　別の曲です。\r\n",
            "@bgm/th07_03.mid\r\n",
            "No.3 題名のみ\r\n",
        );
        let (encoded, _, malformed) = SHIFT_JIS.encode(fixture);
        assert!(!malformed);
        let tracks = music_room_tracks(&encoded);
        assert_eq!(tracks["th07_01"].title, "春の曲");
        assert_eq!(
            tracks["th07_01"].commentary.as_deref(),
            Some("♪春の曲\n　最初の段落。\n　\n  次の段落。")
        );
        assert_eq!(
            tracks["th07_02"].commentary.as_deref(),
            Some("　別の曲です。")
        );
        assert!(tracks["th07_03"].commentary.is_none());
    }

    #[test]
    fn names_spirit_world_tracks_from_their_base_tracks() {
        let mut entry = record(16, 4, 12);
        entry[..12].copy_from_slice(b"th13_01b.wav");
        LittleEndian::write_u32(&mut entry[20..], 12);
        let mut tracks = parse_index(&entry[..], 28).unwrap();
        assert!(apply_music_room_tracks(
            "@bgm/th13_01\nNo.2 Stage theme\n　原文です。\n".as_bytes(),
            &mut tracks
        ));
        assert_eq!(tracks[0].commentary.as_deref(), Some("　原文です。"));
        assert_eq!(
            tracks[0].title.as_deref(),
            Some("Stage theme (Spirit World)")
        );
    }

    #[test]
    #[ignore = "requires THBGM_TEST_COLLECTION with early Windows games"]
    fn early_windows_midi_soundtracks() {
        let root = PathBuf::from(std::env::var_os("THBGM_TEST_COLLECTION").unwrap());
        for entry in std::fs::read_dir(root).unwrap().flatten() {
            let label = entry.file_name().to_string_lossy().into_owned();
            if !["Touhou 6 ", "Touhou 7 ", "Touhou 8 ", "Touhou 9 "]
                .iter()
                .any(|prefix| label.starts_with(prefix))
            {
                continue;
            }
            let path = entry.path();
            let archive = midi_archive(&path);
            assert!(archive.is_some(), "Missing MIDI archive for {label}");
            if let Some(archive) = archive {
                let tracks = load_tracks(&archive, None).unwrap();
                eprintln!("{label}: {} MIDI tracks", tracks.len());
                if label.starts_with("Touhou 6 ") {
                    assert_eq!(tracks.len(), 17);
                } else if label.starts_with("Touhou 7 ") {
                    assert_eq!(tracks.len(), 20);
                } else if label.starts_with("Touhou 8 ") {
                    assert_eq!(tracks.len(), 21);
                } else if label.starts_with("Touhou 9 ") {
                    assert_eq!(tracks.len(), 7);
                }
                let track = &tracks[0];
                assert!(track.is_touhou_midi());
                assert_eq!(track.music_room_number, Some(1));
                assert!(track.title.is_some());
                assert!(track.commentary.is_some());
                let start = track.loop_frame().unwrap();
                let samples: Vec<_> = TrackSource::open_at(&archive, track, false, start)
                    .unwrap()
                    .take(8192)
                    .collect();
                assert_eq!(samples.len(), 8192);
                let wrapped: Vec<_> =
                    TrackSource::open_at(&archive, track, true, track.frames() - 1)
                        .unwrap()
                        .skip(2)
                        .take(8192)
                        .collect();
                assert_eq!(samples, wrapped);
                let source = TrackSource::open_at(&archive, track, false, 0).unwrap();
                let first_sound = source
                    .take(30 * 2 * track.sample_rate() as usize)
                    .position(|sample| sample != 0);
                eprintln!("{} first sound: {first_sound:?}", track.name);
                assert!(first_sound.is_some());
            }
        }
    }

    #[test]
    fn game_label_in_language_handles_malice_eater_and_empty_number_without_io() {
        for path in [
            Path::new("nonexistent/雪晶石 -Malice Eater-"),
            Path::new("nonexistent/雪晶石"),
            Path::new("nonexistent/雪晶石/Sound.dat"),
        ] {
            assert_eq!(
                game_label_in_language(path, false),
                "Sesshouseki: Malice Eater"
            );
        }
        assert_eq!(
            game_label_in_language(Path::new("nonexistent/雪晶石"), true),
            "雪晶石"
        );
        assert_eq!(
            game_label_in_language(Path::new("nonexistent/雪晶石 -Malice Eater-"), true),
            "雪晶石 -Malice Eater-"
        );
        assert_eq!(
            game_label_in_language(Path::new("Embodiment of Scarlet Devil"), true),
            "東方紅魔郷"
        );
        assert_eq!(
            game_label_in_language(Path::new("Touhou 6 - Embodiment of Scarlet Devil"), true),
            "東方6 紅魔郷"
        );
    }
}
