//! Read the PMD scores from Touhou PC-98 hard disk images.

use encoding_rs::SHIFT_JIS;
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io;
use std::path::Path;
use std::sync::{Arc, OnceLock};

#[derive(Clone, Debug)]
pub struct Score {
    pub name: String,
    pub title: Option<String>,
    pub commentary: Option<Arc<str>>,
    pub data: Arc<[u8]>,
    pub preview: Arc<OnceLock<crate::pmd::Timing>>,
}

#[derive(Default)]
struct MusicFiles {
    scores: BTreeMap<String, Score>,
    comments: BTreeMap<String, Vec<u8>>,
}

impl MusicFiles {
    fn insert(&mut self, name: String, data: Vec<u8>) {
        let key = name.to_ascii_lowercase();
        if is_music_comment(&key) {
            self.comments.entry(key).or_insert(data);
        } else {
            self.scores.entry(key).or_insert_with(|| Score {
                name,
                title: None,
                commentary: None,
                data: data.into(),
                preview: Arc::default(),
            });
        }
    }
}

fn is_music_comment(name: &str) -> bool {
    matches!(
        name,
        "music.txt"
            | "_music.txt"
            | "_music0.txt"
            | "_music1.txt"
            | "_music2.txt"
            | "_music3.txt"
            | "_music4.txt"
    )
}

pub fn is_image(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("hdi"))
}

pub fn game_number(path: &Path) -> Option<u8> {
    let stem = path.file_stem()?.to_str()?.to_ascii_lowercase();
    let number = stem
        .strip_prefix("th0")?
        .as_bytes()
        .first()?
        .checked_sub(b'0')?;
    (1..=5).contains(&number).then_some(number)
}

pub fn japanese_counterpart_name(path: &Path) -> Option<String> {
    if !is_image(path)
        || !path
            .file_stem()?
            .to_str()?
            .get(4..)?
            .eq_ignore_ascii_case("e")
    {
        return None;
    }
    let game = game_number(path)?;
    (2..=5).contains(&game).then(|| format!("th0{game}j.hdi"))
}

pub fn japanese_source(path: &Path) -> io::Result<std::path::PathBuf> {
    let Some(name) = japanese_counterpart_name(path) else {
        return Ok(path.to_owned());
    };
    let japanese = path.with_file_name(&name);
    if japanese.is_file() {
        return Ok(japanese);
    }
    let folder = path
        .parent()
        .filter(|folder| !folder.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    if let Ok(entries) = fs::read_dir(folder) {
        for entry in entries.flatten() {
            if entry.file_name().eq_ignore_ascii_case(&name) && entry.path().is_file() {
                return Ok(path.with_file_name(entry.file_name()));
            }
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        format!(
            "The Japanese edition, {name}, was not found beside {}.",
            path.display()
        ),
    ))
}

pub fn image_label(path: &Path) -> Option<String> {
    if !is_image(path) {
        return None;
    }
    let stem = path.file_stem()?.to_str()?;
    let game = game_number(path)?;
    let title = match game {
        2 => "Story of Eastern Wonderland",
        3 => "Phantasmagoria of Dim.Dream",
        4 => "Lotus Land Story",
        5 => "Mystic Square",
        _ => return None,
    };
    let edition = match stem.get(4..)?.to_ascii_lowercase().as_str() {
        "" => "",
        "e" => " (English)",
        "j" => "",
        _ => return None,
    };
    Some(format!("Touhou {game} - {title}{edition}"))
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn word(data: &[u8], offset: usize) -> usize {
    u16::from_le_bytes([data[offset], data[offset + 1]]) as usize
}

fn dword(data: &[u8], offset: usize) -> usize {
    u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap()) as usize
}

struct Volume<'a> {
    data: &'a [u8],
    fat: &'a [u8],
    root: &'a [u8],
    cluster_bytes: usize,
    fat12: bool,
}

impl<'a> Volume<'a> {
    fn open(image: &'a [u8]) -> Option<Self> {
        let header = image.get(..32)?;
        let header_size = dword(header, 8);
        let sector_size = dword(header, 16);
        let sectors = dword(header, 20);
        let heads = dword(header, 24);
        if header_size < 32
            || !matches!(sector_size, 256 | 512 | 1024 | 2048 | 4096)
            || !(1..=255).contains(&sectors)
            || !(1..=255).contains(&heads)
        {
            return None;
        }
        let disk = image.get(header_size..)?.get(..dword(header, 12))?;
        let partitions = disk.get(sector_size..sector_size * 2)?;
        partitions.chunks_exact(32).take(16).find_map(|entry| {
            if entry[0] == 0
                || entry[1] == 0
                || usize::from(entry[9]) >= heads
                || usize::from(entry[8]) >= sectors
            {
                return None;
            }
            let track = word(entry, 10) * heads + usize::from(entry[9]);
            let sector = track * sectors + usize::from(entry[8]);
            Self::from_partition(disk.get(sector.checked_mul(sector_size)?..)?)
        })
    }

    fn from_partition(partition: &'a [u8]) -> Option<Self> {
        let bpb = partition.get(..36)?;
        let sector_size = word(bpb, 11);
        let sectors_per_cluster = usize::from(bpb[13]);
        let reserved = word(bpb, 14);
        let fat_count = usize::from(bpb[16]);
        let root_entries = word(bpb, 17);
        let fat_sectors = word(bpb, 22);
        let total_sectors = match word(bpb, 19) {
            0 => dword(bpb, 32),
            count => count,
        };
        if !matches!(sector_size, 256 | 512 | 1024 | 2048 | 4096)
            || !sectors_per_cluster.is_power_of_two()
            || reserved == 0
            || !(1..=2).contains(&fat_count)
            || root_entries == 0
            || fat_sectors == 0
        {
            return None;
        }
        let volume = partition.get(..total_sectors.checked_mul(sector_size)?)?;
        let root_sector = reserved + fat_count * fat_sectors;
        let root_bytes = root_entries * 32;
        let data_sector = root_sector + root_bytes.div_ceil(sector_size);
        let clusters = total_sectors.checked_sub(data_sector)? / sectors_per_cluster;
        if clusters >= 65_525 {
            return None;
        }
        let root_start = root_sector * sector_size;
        Some(Self {
            data: volume.get(data_sector * sector_size..)?,
            fat: volume.get(reserved * sector_size..(reserved + fat_sectors) * sector_size)?,
            root: volume.get(root_start..root_start + root_bytes)?,
            cluster_bytes: sector_size * sectors_per_cluster,
            fat12: clusters < 4085,
        })
    }

    fn chain(&self, mut cluster: usize, length: Option<usize>) -> Option<Vec<u8>> {
        let end = if self.fat12 { 0xff8 } else { 0xfff8 };
        let mut visited = HashSet::new();
        let mut bytes = Vec::new();
        while bytes.len() < length.unwrap_or(self.data.len()) && cluster < end {
            if !visited.insert(cluster) {
                return None;
            }
            let offset = cluster.checked_sub(2)? * self.cluster_bytes;
            let block = self.data.get(offset..offset + self.cluster_bytes)?;
            let remaining = length.map_or(block.len(), |len| len - bytes.len());
            bytes.extend_from_slice(&block[..remaining.min(block.len())]);
            let offset = if self.fat12 {
                cluster + cluster / 2
            } else {
                cluster * 2
            };
            let entry = word(self.fat.get(offset..offset + 2)?, 0);
            cluster = match (self.fat12, cluster % 2) {
                (true, 0) => entry & 0xfff,
                (true, _) => entry >> 4,
                _ => entry,
            };
        }
        length.is_none_or(|len| bytes.len() == len).then_some(bytes)
    }

    fn collect_scores(
        &self,
        directory: &[u8],
        visited: &mut HashSet<usize>,
        files: &mut MusicFiles,
        depth: usize,
    ) {
        for record in directory
            .chunks_exact(32)
            .take_while(|record| record[0] != 0)
        {
            if matches!(record[0], 0xe5 | b'.') || record[11] & 8 != 0 {
                continue;
            }
            let cluster = word(record, 26);
            if record[11] & 16 != 0 {
                if depth < 8 && visited.insert(cluster) {
                    if let Some(child) = self.chain(cluster, None) {
                        self.collect_scores(&child, visited, files, depth + 1);
                    }
                }
                continue;
            }
            let length = dword(record, 28);
            if length < 16 || length > self.data.len() {
                continue;
            }
            let extension = &record[8..11];
            if matches!(extension, b"M  " | b"M2 " | b"M26" | b"M86" | b"TXT") {
                let (stem, _, _) = SHIFT_JIS.decode(&record[..8]);
                let (ext, _, _) = SHIFT_JIS.decode(extension);
                let name = format!("{}.{}", stem.trim_end(), ext.trim_end());
                if extension == b"TXT" && !is_music_comment(&name.to_ascii_lowercase()) {
                    continue;
                }
                if let Some(data) = self.chain(cluster, Some(length)) {
                    files.insert(name, data);
                }
            } else if let Some(data) = self.chain(cluster, Some(length)) {
                collect_archive(&data, files);
            }
        }
    }
}

pub fn load_scores(path: &Path) -> io::Result<Vec<Score>> {
    if game_number(path) == Some(1) {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "TH01 uses the MDRV98 driver. Open a WAV recording to play its music.",
        ));
    }
    let image = fs::read(path)?;
    let volume = Volume::open(&image)
        .ok_or_else(|| invalid("Expected an HDI image with a FAT12 or FAT16 partition"))?;
    let mut files = MusicFiles::default();
    volume.collect_scores(volume.root, &mut HashSet::new(), &mut files, 0);
    if files.scores.is_empty() {
        return Err(invalid("No Touhou PMD tracks found in the disk image"));
    }
    apply_music_room(&mut files);
    Ok(files.scores.into_values().collect())
}

fn apply_music_room(files: &mut MusicFiles) {
    let mut tracks = BTreeMap::new();
    // Track order and fixed-width comment records follow each game's Music Room.
    // See ReC98's th02–th05 shiftjis/music.hpp tables and th02/formats/musiccmt.hpp.
    if files.comments.contains_key("_music4.txt") {
        for (file, order) in [
            ("_music0.txt", "r_00 r_01 r_02 r_03 r_04 r_05 r_06 r_07 r_08 r_09 r_10 r_11 r_12 r_13"),
            ("_music1.txt", "h_op h_st00 h_st00b h_st01 h_st01b h_st02 h_st02b h_st03 h_st03b h_st04 h_st04b h_st05 h_st05b h_end h_staff h_ng00 h_ng01 h_ng02"),
            ("_music2.txt", "y_op y_select y_00mm y_01mm y_02mm y_03mm y_04mm y_05mm y_06mm y_dec y_07mm y_08mm y_demo1 y_demo2 y_demo3 y_demo4 y_demo5 y_ed y_score y_win y_over y_ng00 y_ng01 y_ng02"),
            ("_music3.txt", "g_op g_st00 g_st10 g_st00b g_st01 g_st01b g_st02 g_st02b g_st03 g_st03c g_st03b g_st04 g_st04b g_st05 g_st05b g_st06 g_st06b g_st06c g_end1 g_end2 g_staff g_name g_ng00 g_ng01 g_ng02 g_ng03 g_ng04 g_ng05"),
            ("_music4.txt", "op st00 st00b st01 st01b st02 st02b st03 st03b st03c st03d st04 st04b st05 st05b st06 st06b ed00 ed01 ed02 staff exed name"),
        ] {
            if let Some(data) = files.comments.get(file) {
                read_music_room(data, 38, 10, order, &mut tracks);
            }
        }
    } else if let Some(data) = files.comments.get("_music.txt") {
        read_music_room(data, 38, 20,
            "op st00 st10 st00b st01 st01b st02 st02b st03 st03c st03b st04 st04b st05 st05b st06 st06b st06c end1 end2 staff name",
            &mut tracks);
    } else if let Some(data) = files.comments.get("music.txt") {
        let order = if files.scores.contains_key("00mm.m") {
            "op select 00mm 01mm 02mm 03mm 04mm 05mm 06mm dec 07mm 08mm demo1 demo2 demo3 demo4 demo5 ed score"
        } else {
            "op stage0 stage1 stage2 stage3 stage4 boss1 boss4 boss2 boss3 mima end1 ending stage5 boss5"
        };
        read_music_room(data, 40, 20, order, &mut tracks);
    }
    let mut variants = BTreeMap::new();
    for name in files.scores.keys() {
        if let Some((stem, _)) = name.rsplit_once('.') {
            *variants.entry(stem.to_owned()).or_insert(0) += 1;
        }
    }
    for (name, score) in &mut files.scores {
        let Some((stem, extension)) = name.rsplit_once('.') else {
            continue;
        };
        let title = if let Some((title, commentary)) = tracks.get(stem) {
            score.commentary = commentary.clone();
            Some(title.as_str())
        } else {
            match stem {
                "logo" => Some("ZUN Soft Logo"),
                "win" => Some("Victory"),
                "over" => Some("Game Over"),
                _ => None,
            }
        };
        score.title = title.map(|title| {
            if variants[stem] <= 1 {
                return title.to_owned();
            }
            let board = match extension {
                "m" | "m26" => "FM 26K",
                "m2" | "m86" => "FM 86",
                _ => extension,
            };
            format!("{title} [{board}]")
        });
    }
}

fn read_music_room<'a>(
    data: &[u8],
    width: usize,
    lines: usize,
    order: &'a str,
    tracks: &mut BTreeMap<&'a str, (String, Option<Arc<str>>)>,
) {
    for (stem, record) in order
        .split_ascii_whitespace()
        .zip(data.chunks_exact((width + 2) * lines))
    {
        let mut fields = record.chunks_exact(width + 2).map(|line| {
            let text = line[..width]
                .split(|byte| *byte == 0)
                .next()
                .unwrap_or_default();
            SHIFT_JIS.decode_without_bom_handling_and_without_replacement(text)
        });
        let Some(Some(title)) = fields.next() else {
            continue;
        };
        let title = clean_title(&title);
        if !title.is_empty() && !title.starts_with(';') {
            let commentary = fields.collect::<Option<Vec<_>>>().and_then(|lines| {
                let lines: Vec<_> = lines
                    .iter()
                    .map(|line| {
                        // TH04 and TH05 skip lines marked with a semicolon.
                        if width == 38 && line.starts_with(';') {
                            ""
                        } else {
                            line.trim_end_matches(' ')
                        }
                    })
                    .collect();
                let end = lines.iter().rposition(|line| !line.trim().is_empty())?;
                Some(Arc::from(lines[..=end].join("\n")))
            });
            tracks.insert(stem, (title.to_owned(), commentary));
        }
    }
}

fn clean_title(line: &str) -> &str {
    let line = line.trim();
    let Some((number, title)) = line.split_once(['<', '＜']) else {
        return line;
    };
    let number = number.trim();
    if !number
        .get(..3)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("no."))
        || !number[3..].bytes().all(|byte| byte.is_ascii_digit())
    {
        return line;
    }
    title
        .trim_start_matches(['<', '＜'])
        .trim_end_matches(['>', '＞'])
        .trim()
}

// File layout documented by Touhou Toolkit (thtk/thdat02.c and dattypes.h).
fn collect_archive(data: &[u8], files: &mut MusicFiles) {
    let Some(header) = data.get(..32) else { return };
    let older = matches!(word(header, 0), 0xf388 | 0x9595);
    let (start, count) = if older {
        let first_offset = dword(header, 24);
        if first_offset % 32 != 0 || first_offset < 64 {
            return;
        }
        (0, first_offset / 32 - 1)
    } else {
        let count = word(header, 4);
        if word(header, 2) != 2 || count == 0 || word(header, 0) != (count + 1) * 32 {
            return;
        }
        (16, count)
    };
    let Some(index) = data.get(start..start + count * 32) else {
        return;
    };
    let mut key = header[6];
    for raw in index.chunks_exact(32) {
        let mut record: [u8; 32] = raw.try_into().unwrap();
        if !older {
            for byte in &mut record {
                *byte ^= key;
                key = key.wrapping_sub(*byte);
            }
        }
        if !matches!(word(&record, 0), 0xf388 | 0x9595) {
            continue;
        }
        let mut name = record[3..16]
            .split(|&byte| byte == 0)
            .next()
            .unwrap()
            .to_vec();
        if older {
            name.iter_mut().for_each(|byte| *byte ^= 0xff);
        }
        let (name, _, _) = SHIFT_JIS.decode(&name);
        if !is_music_comment(&name.to_ascii_lowercase())
            && !name.rsplit_once('.').is_some_and(|(_, ext)| {
                matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "m" | "m2" | "m26" | "m86"
                )
            })
        {
            continue;
        }
        let (stored, size, offset, key) = if older {
            (
                dword(&record, 16),
                dword(&record, 20),
                dword(&record, 24),
                0x12,
            )
        } else {
            (
                word(&record, 16),
                word(&record, 18),
                dword(&record, 20),
                record[2],
            )
        };
        if !(16..=65_535).contains(&size) {
            continue;
        }
        let Some(bytes) = data.get(offset..).and_then(|tail| tail.get(..stored)) else {
            continue;
        };
        let decoded: Vec<_> = bytes.iter().map(|byte| byte ^ key).collect();
        if stored == size {
            files.insert(name.into_owned(), decoded);
        } else if let Some(score) = expand_runs(&decoded, size) {
            files.insert(name.into_owned(), score);
        }
    }
}

fn expand_runs(data: &[u8], size: usize) -> Option<Vec<u8>> {
    let mut output = Vec::with_capacity(size);
    let mut previous = None;
    let mut input = data.iter().copied();
    while let Some(byte) = input.next() {
        output.push(byte);
        if previous == Some(byte) {
            let count = usize::from(input.next()?);
            output.resize(output.len() + count, byte);
        }
        if output.len() > size {
            return None;
        }
        previous = Some(byte);
    }
    (output.len() == size).then_some(output)
}
