//! Seihou soundtrack discovery and indexing.

use crate::{archive_vorbis, bgm::Track, game_data::GameData, tasofro};
use byteorder::{LittleEndian, ReadBytesExt};
use std::fs::{self, File};
use std::io::{self, BufReader, Cursor, Read};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub(crate) mod midi;
pub(crate) mod pbg6;

#[derive(Clone, Copy)]
pub(crate) enum Game {
    Shuusou,
    Kioh,
    BanshiryuuC67,
    BanshiryuuC74,
}

impl Game {
    pub(crate) fn number(self) -> [u8; 2] {
        match self {
            Self::Shuusou => [0x60, 1],
            Self::Kioh => [0x60, 2],
            Self::BanshiryuuC67 => [0x60, 3],
            Self::BanshiryuuC74 => [0x60, 4],
        }
    }

    pub(crate) fn from_source(path: &Path) -> Option<Self> {
        if !is_source_name(path) {
            return None;
        }
        let name = path.file_name()?.to_str()?;
        let mut signature = [0; 4];
        File::open(path).ok()?.read_exact(&mut signature).ok()?;
        match (name.to_ascii_lowercase().as_str(), &signature) {
            ("music.dat", b"PBG\x1a") => Some(Self::Shuusou),
            ("music.dat", b"PBG3") if loose_folder(path, "WAVE").is_dir() => Some(Self::Kioh),
            ("bgdat.ac5", b"PBG5") if loose_folder(path, "music").is_dir() => {
                Some(Self::BanshiryuuC67)
            }
            ("music.ac6", b"PBG6") => Some(Self::BanshiryuuC74),
            _ => None,
        }
    }
}

pub(crate) fn is_source_name(path: &Path) -> bool {
    path.file_name().is_some_and(|name| {
        ["music.dat", "bgdat.ac5", "music.ac6"]
            .iter()
            .any(|candidate| name.eq_ignore_ascii_case(candidate))
    })
}

fn loose_folder(path: &Path, name: &str) -> PathBuf {
    let folder = path.with_file_name(name);
    if folder.is_dir() {
        return folder;
    }
    fs::read_dir(path.parent().unwrap_or(Path::new(".")))
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .find(|entry| entry.file_name().eq_ignore_ascii_case(name) && entry.path().is_dir())
        .map_or(folder, |entry| entry.path())
}

pub(crate) fn loose_track(source: &Path, directory: &str, name: &str) -> PathBuf {
    loose_folder(source, directory).join(name)
}

pub(crate) fn track_game(path: &Path, stem: &str) -> Option<&'static str> {
    let file = path.file_name()?.to_str()?;
    if file.eq_ignore_ascii_case("music.dat") {
        if stem.starts_with("sh01_") {
            return Some("sh01");
        }
        if stem.starts_with("kog_") {
            return Some("sh02");
        }
    }
    if file.eq_ignore_ascii_case("music.ac6") || file.eq_ignore_ascii_case("bgdat.ac5") {
        return Some("sh03");
    }
    None
}

pub(crate) fn load_tracks(path: &Path, game: Game) -> io::Result<Vec<Track>> {
    match game {
        Game::Shuusou => midi::load_tracks(path),
        Game::Kioh => kioh_tracks(path),
        Game::BanshiryuuC67 => banshiryuu_tracks(path, false),
        Game::BanshiryuuC74 => banshiryuu_tracks(path, true),
    }
}

fn kioh_tracks(path: &Path) -> io::Result<Vec<Track>> {
    let mut data = GameData::open(path)?;
    let folder = loose_folder(path, "WAVE");
    let mut tracks = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let lower = name.to_ascii_lowercase();
        let Some(stem) = lower.strip_suffix(".wav") else {
            continue;
        };
        let Some(number) = stem
            .strip_prefix("kog_")
            .and_then(|n| n.parse::<usize>().ok())
        else {
            continue;
        };
        let Some(title) = KIOH_TITLES.get(number) else {
            continue;
        };
        let riff = tasofro::riff(BufReader::new(File::open(entry.path())?), b"WAVE")?;
        let (offset, bytes) = riff.data.ok_or_else(|| invalid("Missing WAVE data"))?;
        let (channels, rate) = riff.format.ok_or_else(|| invalid("Missing WAVE format"))?;
        let metadata = data.music_member(&format!("POS/{stem}"))?;
        let points = metadata.first().and_then(|member| {
            let mut fields = member.as_slice();
            let start = u64::from(fields.read_u32::<LittleEndian>().ok()?);
            let end = u64::from(fields.read_u32::<LittleEndian>().ok()?);
            let frame_bytes = u64::from(channels) * 2;
            (start < end && end <= bytes / frame_bytes).then_some((start, end))
        });
        let mut track = Track::loose_wave(name, offset, bytes, channels, rate, points)?;
        track.title = Some((*title).to_owned());
        tracks.push(track);
    }
    tracks.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(tracks)
}

fn banshiryuu_tracks(path: &Path, packed: bool) -> io::Result<Vec<Track>> {
    let mut tail = Vec::new();
    let mut tracks = if packed {
        packed_banshiryuu_tracks(path)?
    } else {
        let mut tracks = Vec::new();
        for entry in fs::read_dir(loose_folder(path, "music"))? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let lower = name.to_ascii_lowercase();
            if !lower.starts_with("bsr_") || !lower.ends_with(".ogg") {
                continue;
            }
            let file = File::open(entry.path())?;
            let size = file.metadata()?.len();
            let info = archive_vorbis::inspect(BufReader::new(file), size, &mut tail)?;
            let points = banshiryuu_loop(&lower, info.frames);
            tracks.push(Track::seihou_vorbis(name, None, info, points)?);
        }
        tracks
    };
    for track in &mut tracks {
        if let Some((_, title, _, _)) = banshiryuu_metadata(&track.name.to_ascii_lowercase()) {
            track.title = Some((*title).to_owned());
        }
    }
    tracks.sort_by_cached_key(|track| {
        let name = track.name.to_ascii_lowercase();
        let order = BANSHIRYUU.iter().position(|(file, ..)| *file == name);
        (order.unwrap_or(usize::MAX), name)
    });
    Ok(tracks)
}

#[derive(PartialEq, Eq)]
struct PackedArchiveVersion {
    path: PathBuf,
    length: u64,
    modified: SystemTime,
    members: Vec<(String, pbg6::Member)>,
}

fn packed_banshiryuu_tracks(path: &Path) -> io::Result<Vec<Track>> {
    // Search, shuffle and the player can all open the same archive. Share the
    // last verified index without retaining the decompressed audio members or
    // holding the mutex across disk I/O and decompression.
    static LAST_PLAYLIST: parking_lot::Mutex<Option<(PackedArchiveVersion, Vec<Track>)>> =
        parking_lot::const_mutex(None);

    let mut archive = File::open(path)?;
    let metadata = archive.metadata()?;
    let members = pbg6::index(&mut archive)?;
    let version = path
        .canonicalize()
        .ok()
        .zip(metadata.modified().ok())
        .map(|(path, modified)| PackedArchiveVersion {
            path,
            length: metadata.len(),
            modified,
            members: members.clone(),
        });
    if let Some(version) = &version {
        let cached = LAST_PLAYLIST.lock();
        if let Some((key, tracks)) = cached.as_ref() {
            if key == version {
                return Ok(tracks.clone());
            }
        }
    }

    let mut tail = Vec::new();
    let mut data = Vec::new();
    let mut tracks = Vec::new();
    for (name, member) in members
        .into_iter()
        .filter(|(name, _)| name.ends_with(".ogg"))
    {
        member.read_into(&mut archive, &mut data)?;
        let info = archive_vorbis::inspect(Cursor::new(&data), data.len() as u64, &mut tail)?;
        let points = banshiryuu_loop(&name, info.frames);
        tracks.push(Track::seihou_vorbis(name, Some(member), info, points)?);
    }
    if let Some(version) = version {
        let current = archive.metadata()?;
        if current.len() == version.length && current.modified().ok() == Some(version.modified) {
            *LAST_PLAYLIST.lock() = Some((version, tracks.clone()));
        }
    }
    Ok(tracks)
}

fn banshiryuu_metadata(name: &str) -> Option<&'static (&'static str, &'static str, u64, u64)> {
    BANSHIRYUU.iter().find(|(file, ..)| *file == name)
}

fn banshiryuu_loop(name: &str, frames: u64) -> Option<(u64, u64)> {
    let &(_, _, start, end) = banshiryuu_metadata(name)?;
    (end <= frames).then_some((start, end))
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

const KIOH_TITLES: &[&str] = &[
    "稀翁玉 ～ Fairy Dance",
    "天鵞絨少女戦 ～ Velvet Battle",
    "Castle Explorer -in the Sky-",
    "オルフェの詩 ～ Pseudoclassic",
    "新幻想 ～ New Fantasy",
    "オルレアンの聖騎士",
    "My Maid, Sweet Maid",
    "桜花之恋塚 ～ Flower of Japan",
    "乙女戦士 ～ Heart of Valkyrie",
    "エニグマティクドール ～ God Knows",
];

// Music Room order and loop frames, cross-checked with foo_thbgm's Banshiryuu
// track indexes (https://github.com/nyfair/foo_thbgm/tree/master/thxml).
const BANSHIRYUU: &[(&str, &str, u64, u64)] = &[
    ("bsr_16.ogg", "はじまりの前に", 0, 1880064),
    ("bsr_00.ogg", "戦闘空域", 589824, 6348800),
    ("bsr_00r.ogg", "エーリッヒを探せ！", 1188224, 3768320),
    ("bsr_01.ogg", "Shocking Assailant", 1826816, 4728832),
    ("bsr_02.ogg", "Endless Night View", 2252800, 5603328),
    ("bsr_03.ogg", "Flamethrower", 309248, 3692544),
    ("bsr_04.ogg", "Overtake!", 1372160, 3178496),
    ("bsr_04r.ogg", "ワープゲートにたどりつけ", 106752, 3528704),
    ("bsr_05.ogg", "Tri-Star Attack", 1622016, 4694016),
    ("bsr_05r.ogg", "無敵シールド！", 9344, 978368),
    ("bsr_05r2.ogg", "ika-ika geso-geso", 8448, 1136768),
    ("bsr_06.ogg", "参拝者歓迎", 2779136, 3086336),
    ("bsr_07.ogg", "巫術乱声", 161792, 3473408),
    (
        "bsr_08.ogg",
        "お出迎えさせて頂きます......",
        2119680,
        3080192,
    ),
    ("bsr_09.ogg", "THE STRENGTH", 358400, 3813376),
    ("bsr_19.ogg", "異空間の決闘", 703488, 2571264),
    ("bsr_10.ogg", "強攻", 294912, 2598912),
    ("bsr_10r.ogg", "中央突破！", 2014464, 2671872),
    ("bsr_10r2.ogg", "不屈の闘志", 84480, 1071552),
    ("bsr_11.ogg", "give him a roasting", 3735552, 6295552),
    ("bsr_12.ogg", "Don't call me.", 1126400, 6504448),
    ("bsr_13.ogg", "The agonies of death", 516096, 4612096),
    ("bsr_14.ogg", "おしまい", 307200, 1736704),
    ("bsr_15.ogg", "さようなら", 774144, 1540096),
    ("bsr_17.ogg", "trans--", 8728576, 10260992),
    (
        "bsr_18.ogg",
        "struggle for only existence",
        1875456,
        5908480,
    ),
    ("ex_ssg1.ogg", "Miria the Sylphid", 7168, 2865664),
    ("ex_ssg2.ogg", "Death Twins", 4096, 2895104),
    ("ex_ssg3.ogg", "黒いゲイツ", 714560, 5040640),
    ("ex_kogm.ogg", "ほっとけーき実験室", 606208, 2421376),
    ("ex_kogl.ogg", "Muse", 6096, 2276304),
    ("ex_ika.ogg", "Super I.I.G.G", 320256, 2829568),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bgm::{self, TrackSource};

    #[test]
    #[ignore = "requires a local Seihou Project installation"]
    fn installed_soundtracks() -> Result<(), Box<dyn std::error::Error>> {
        let root = PathBuf::from(std::env::var_os("THBGM_SEIHOU_TEST_ROOT").unwrap());
        let library = bgm::scan_library(&root)?;
        assert_eq!(library.games.len(), 4);
        assert_eq!(library.unavailable, 0);
        for (folder, count) in library.games.into_iter().zip([20, 10, 19, 32]) {
            assert_eq!(library.categories.get(&folder), Some(&bgm::GameCategory::Other));
            let archive = bgm::find_bgm_archive(&folder)?.unwrap();
            let tracks = bgm::load_tracks(&archive, None)?;
            assert_eq!(tracks.len(), count, "{}", folder.display());
            println!("{}: {count} tracks", folder.display());
            for track in &tracks {
                assert!(track.loop_frame().is_some(), "{}", track.name);
                let frame = u64::from(track.sample_rate()) * 3;
                let samples: Vec<_> =
                    TrackSource::open_at(&archive, track, false, frame.min(track.frames() / 2))?
                        .take(16_384)
                        .collect();
                assert!(samples.iter().any(|&sample| sample != 0), "{}", track.name);
                assert!(track.title.is_some(), "{}", track.name);
            }
            let track = &tracks[1];
            let start = track.loop_frame().unwrap();
            let check_len = if track.name.ends_with(".mid") {
                // Compare beyond the memory head and through several spilled PCM blocks.
                crate::pcm_cache::MEMORY_BYTES / 2 + 4096
            } else {
                2048
            };
            let expected: Vec<_> = TrackSource::open_at(&archive, track, false, start)?
                .take(check_len)
                .collect();
            let wrapped: Vec<_> = TrackSource::open_at(&archive, track, true, track.frames() - 1)?
                .skip(usize::from(track.channels()))
                .take(check_len)
                .collect();
            assert_eq!(expected.len(), check_len);
            assert!(
                expected == wrapped,
                "{} did not resume at the loop point",
                track.name
            );
            if track.is_midi() {
                use crate::pmd::{self, PmdSource, Timing};
                use std::sync::{atomic::AtomicU64, Arc};
                use std::time::{Duration, Instant};

                let timing = Timing {
                    frames: track.frames(),
                    loop_frame: Some(start),
                };
                let audio =
                    pmd::buffer_source(|| TrackSource::open_at(&archive, track, false, 0), timing)?
                        .expect("the MIDI fixture needs a writable temporary directory");
                let deadline = Instant::now() + Duration::from_secs(10);
                while audio.progress.timing().is_none() && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(10));
                }
                assert_eq!(audio.progress.timing().unwrap().frames, timing.frames);
                assert!(audio.progress.error().is_none());

                let buffered =
                    PmdSource::new(audio, timing.frames - 1, true, Arc::new(AtomicU64::new(0)));
                let buffered: Vec<_> = buffered.skip(2).take(check_len).collect();
                assert!(
                    buffered == expected,
                    "buffered MIDI loop differs from linear decode"
                );
            }
        }
        Ok(())
    }
}
