//! Read music scores from Touhou PC-98 hard disk images.

use encoding_rs::SHIFT_JIS;
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::{self, Read, Seek, SeekFrom};
use std::ops::Range;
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

impl Score {
    pub fn is_mdt(&self) -> bool {
        self.name
            .rsplit_once('.')
            .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("mdt"))
    }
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
    Some(format!("th0{game}j.hdi"))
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
        1 => "Highly Responsive to Prayers",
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

struct Volume {
    data: Range<u64>,
    fat: Vec<u8>,
    root: Vec<u8>,
    cluster_bytes: usize,
    fat12: bool,
}

fn read_at(image: &mut fs::File, offset: u64, bytes: &mut [u8]) -> io::Result<()> {
    image.seek(SeekFrom::Start(offset))?;
    image.read_exact(bytes)
}

impl Volume {
    fn open(image: &mut fs::File) -> io::Result<Self> {
        let bad_image = || invalid("Expected an HDI image with a FAT12 or FAT16 partition");
        let image_len = image.metadata()?.len();
        if image_len < 32 {
            return Err(bad_image());
        }
        let mut header = [0; 32];
        read_at(image, 0, &mut header)?;
        let disk_start = dword(&header, 8) as u64;
        let disk_len = dword(&header, 12) as u64;
        let sector_size = dword(&header, 16);
        let sectors = dword(&header, 20) as u64;
        let heads = dword(&header, 24) as u64;
        if disk_start < 32
            || disk_start + disk_len > image_len
            || !matches!(sector_size, 256 | 512 | 1024 | 2048 | 4096)
            || disk_len < 2 * sector_size as u64
            || !(1..=255).contains(&sectors)
            || !(1..=255).contains(&heads)
        {
            return Err(bad_image());
        }
        let mut partitions = [0; 16 * 32];
        let partitions = &mut partitions[..sector_size.min(16 * 32)];
        read_at(image, disk_start + sector_size as u64, partitions)?;
        for entry in partitions.as_chunks::<32>().0 {
            if entry[0] == 0
                || entry[1] == 0
                || u64::from(entry[9]) >= heads
                || u64::from(entry[8]) >= sectors
            {
                continue;
            }
            let track = word(entry, 10) as u64 * heads + u64::from(entry[9]);
            let sector = track * sectors + u64::from(entry[8]);
            let offset = sector * sector_size as u64;
            if let Some(length) = disk_len.checked_sub(offset) {
                if let Some(volume) = Self::from_partition(image, disk_start + offset, length)? {
                    return Ok(volume);
                }
            }
        }
        Err(bad_image())
    }

    fn from_partition(image: &mut fs::File, start: u64, length: u64) -> io::Result<Option<Self>> {
        let mut bpb = [0; 36];
        if length < bpb.len() as u64 {
            return Ok(None);
        }
        read_at(image, start, &mut bpb)?;
        let sector_size = word(&bpb, 11);
        let sectors_per_cluster = usize::from(bpb[13]);
        let reserved = word(&bpb, 14);
        let fat_count = usize::from(bpb[16]);
        let root_entries = word(&bpb, 17);
        let fat_sectors = word(&bpb, 22);
        let total_sectors = match word(&bpb, 19) {
            0 => dword(&bpb, 32),
            count => count,
        };
        let volume_bytes = total_sectors as u64 * sector_size as u64;
        if !matches!(sector_size, 256 | 512 | 1024 | 2048 | 4096)
            || !sectors_per_cluster.is_power_of_two()
            || reserved == 0
            || !(1..=2).contains(&fat_count)
            || root_entries == 0
            || fat_sectors == 0
            || volume_bytes > length
        {
            return Ok(None);
        }
        let root_sector = reserved + fat_count * fat_sectors;
        let root_bytes = root_entries * 32;
        let data_sector = root_sector + root_bytes.div_ceil(sector_size);
        let Some(data_sectors) = total_sectors.checked_sub(data_sector) else {
            return Ok(None);
        };
        let clusters = data_sectors / sectors_per_cluster;
        if clusters >= 65_525 {
            return Ok(None);
        }
        let fat12 = clusters < 4085;
        // Only retain FAT bytes reachable by a cluster in this volume.
        let fat_bytes = if fat12 {
            (clusters + 2) * 3 / 2 + 1
        } else {
            (clusters + 2) * 2
        };
        let mut fat = vec![0; (fat_sectors * sector_size).min(fat_bytes)];
        let mut root = vec![0; root_bytes];
        read_at(image, start + (reserved * sector_size) as u64, &mut fat)?;
        read_at(image, start + (root_sector * sector_size) as u64, &mut root)?;
        Ok(Some(Self {
            data: start + (data_sector * sector_size) as u64..start + volume_bytes,
            fat,
            root,
            cluster_bytes: sector_size * sectors_per_cluster,
            fat12,
        }))
    }

    fn cluster_offset(&self, cluster: usize) -> Option<u64> {
        let start = self.data.start + cluster.checked_sub(2)? as u64 * self.cluster_bytes as u64;
        (start + self.cluster_bytes as u64 <= self.data.end).then_some(start)
    }

    fn chain(
        &self,
        image: &mut fs::File,
        mut cluster: usize,
        length: Option<usize>,
    ) -> io::Result<Option<Vec<u8>>> {
        let end = if self.fat12 { 0xff8 } else { 0xfff8 };
        let mut visited = HashSet::new();
        let mut bytes = Vec::new();
        let limit = length.unwrap_or_else(|| (self.data.end - self.data.start) as usize);
        while bytes.len() < limit && cluster < end {
            if !visited.insert(cluster) {
                return Ok(None);
            }
            let Some(start) = self.cluster_offset(cluster) else {
                return Ok(None);
            };
            let previous = bytes.len();
            bytes.resize(previous + (limit - previous).min(self.cluster_bytes), 0);
            read_at(image, start, &mut bytes[previous..])?;
            let offset = if self.fat12 {
                cluster + cluster / 2
            } else {
                cluster * 2
            };
            let Some(entry) = self.fat.get(offset..offset + 2) else {
                return Ok(None);
            };
            let entry = word(entry, 0);
            cluster = match (self.fat12, cluster % 2) {
                (true, 0) => entry & 0xfff,
                (true, _) => entry >> 4,
                _ => entry,
            };
        }
        Ok(length.is_none_or(|len| bytes.len() == len).then_some(bytes))
    }

    fn collect_scores(
        &self,
        image: &mut fs::File,
        directory: &[u8],
        visited: &mut HashSet<usize>,
        files: &mut MusicFiles,
        depth: usize,
    ) -> io::Result<()> {
        for record in directory.as_chunks::<32>().0 {
            if record[0] == 0 {
                break;
            }
            if matches!(record[0], 0xe5 | b'.') || record[11] & 8 != 0 {
                continue;
            }
            let cluster = word(record, 26);
            if record[11] & 16 != 0 {
                if depth < 8 && visited.insert(cluster) {
                    if let Some(child) = self.chain(image, cluster, None)? {
                        self.collect_scores(image, &child, visited, files, depth + 1)?;
                    }
                }
                continue;
            }
            let length = dword(record, 28);
            if length < 16 || length as u64 > self.data.end - self.data.start {
                continue;
            }
            let extension = &record[8..11];
            if matches!(
                extension,
                b"M  " | b"M2 " | b"M26" | b"M86" | b"MDT" | b"TXT"
            ) {
                let (stem, _, _) = SHIFT_JIS.decode(&record[..8]);
                let (ext, _, _) = SHIFT_JIS.decode(extension);
                let name = format!("{}.{}", stem.trim_end(), ext.trim_end());
                if extension == b"TXT" && !is_music_comment(&name.to_ascii_lowercase()) {
                    continue;
                }
                if let Some(data) = self.chain(image, cluster, Some(length))? {
                    files.insert(name, data);
                }
            } else if length >= 32 {
                let Some(start) = self.cluster_offset(cluster) else {
                    continue;
                };
                let mut header = [0; 32];
                read_at(image, start, &mut header)?;
                if let Some(index) = archive_index(&header).filter(|index| index.end <= length) {
                    if let Some(data) = self.chain(image, cluster, Some(length))? {
                        collect_archive(&data, index, files);
                    }
                }
            }
        }
        Ok(())
    }
}

pub fn load_scores(path: &Path) -> io::Result<Vec<Score>> {
    let mut image = fs::File::open(path)?;
    let volume = Volume::open(&mut image)?;
    let mut files = MusicFiles::default();
    volume.collect_scores(&mut image, &volume.root, &mut HashSet::new(), &mut files, 0)?;
    let th01 = game_number(path) == Some(1) || files.scores.contains_key("reimu.mdt");
    if th01 {
        let scores = th01_tracks(&mut files.scores);
        if !scores.is_empty() {
            return Ok(scores);
        }
    }
    files.scores.retain(|_, score| !score.is_mdt());
    if files.scores.is_empty() {
        return Err(invalid("No Touhou music tracks found in the disk image"));
    }
    apply_music_room(&mut files);
    Ok(files.scores.into_values().collect())
}

fn th01_tracks(scores: &mut BTreeMap<String, Score>) -> Vec<Score> {
    // Original Music Room order. ST6 duplicates ST0, ST7 duplicates ZIPANGU,
    // and INIT initializes the driver. KAMI2 is used in-game outside the Music Room.
    [
        ("reimu.mdt", "A Sacred Lot"),
        ("zipangu.mdt", "風の神社"),
        ("st0.mdt", "永遠の巫女"),
        ("st1.mdt", "Highly Responsive to Prayers"),
        ("st2.mdt", "東方怪奇談"),
        ("st3.mdt", "Oriental Magician"),
        ("st4.mdt", "破邪の小太刀"),
        ("st5.mdt", "The Legend of KAGE"),
        ("positive.mdt", "The Positive and Negative"),
        ("legend.mdt", "天使伝説"),
        ("kami.mdt", "魔鏡"),
        ("tensi.mdt", "いざ、倒れ逝くその時まで"),
        ("syugen.mdt", "死なばもろとも"),
        ("alice.mdt", "星幽剣士"),
        ("iris.mdt", "アイリス"),
        ("kami2.mdt", "魔鏡 [Makai]"),
    ]
    .into_iter()
    .filter_map(|(name, title)| {
        let mut score = scores.remove(name).or_else(|| {
            (name == "syugen.mdt")
                .then(|| scores.remove("shugen.mdt"))
                .flatten()
        })?;
        score.title = Some(title.to_owned());
        Some(score)
    })
    .collect()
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
fn archive_index(header: &[u8; 32]) -> Option<Range<usize>> {
    let older = matches!(word(header, 0), 0xf388 | 0x9595);
    let (start, count) = if older {
        let first_offset = dword(header, 24);
        if !first_offset.is_multiple_of(32) || first_offset < 64 {
            return None;
        }
        (0, first_offset / 32 - 1)
    } else {
        let count = word(header, 4);
        if word(header, 2) != 2 || count == 0 || word(header, 0) != (count + 1) * 32 {
            return None;
        }
        (16, count)
    };
    Some(start..start + count * 32)
}

#[cold]
fn collect_archive(data: &[u8], index: Range<usize>, files: &mut MusicFiles) {
    let older = matches!(word(data, 0), 0xf388 | 0x9595);
    let mut key = data[6];
    let (records, _) = data[index].as_chunks::<32>();
    for mut record in records.iter().copied() {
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
                    "m" | "m2" | "m26" | "m86" | "mdt"
                )
            })
        {
            continue;
        }
        let mdt = name.to_ascii_lowercase().ends_with(".mdt");
        let (stored, size, offset, key) = if older {
            (
                dword(&record, 16),
                dword(&record, 20),
                dword(&record, 24),
                if mdt { 0x76 } else { 0x12 },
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
        if stored == size && (!mdt || word(&record, 0) == 0xf388) {
            files.insert(name.into_owned(), decoded);
        } else if let Some(score) = expand_runs(&decoded, size, mdt) {
            files.insert(name.into_owned(), score);
        }
    }
}

fn expand_runs(data: &[u8], size: usize, stop_at_size: bool) -> Option<Vec<u8>> {
    let mut output = Vec::with_capacity(size);
    let mut previous = None;
    let mut input = data.iter().copied();
    while let Some(byte) = input.next() {
        output.push(byte);
        if stop_at_size && output.len() == size {
            break;
        }
        if previous == Some(byte) {
            let count = usize::from(input.next()?);
            output.resize(output.len() + count, byte);
        }
        if stop_at_size && output.len() >= size {
            output.truncate(size);
            break;
        }
        if output.len() > size {
            return None;
        }
        previous = Some(byte);
    }
    (output.len() == size).then_some(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_fragmented_scores_and_archived_scores_from_fat12_and_fat16() {
        const SECTOR: usize = 512;
        const HEADER: usize = 32;
        for fat12 in [true, false] {
            let (volume_sectors, fat_sectors) = if fat12 { (128, 1) } else { (4200, 17) };
            let disk_bytes = (2 + volume_sectors) * SECTOR;
            let mut image = vec![0; HEADER + disk_bytes];
            image[8..12].copy_from_slice(&(HEADER as u32).to_le_bytes());
            image[12..16].copy_from_slice(&(disk_bytes as u32).to_le_bytes());
            image[16..20].copy_from_slice(&(SECTOR as u32).to_le_bytes());
            image[20..24].copy_from_slice(&32u32.to_le_bytes());
            image[24..28].copy_from_slice(&1u32.to_le_bytes());
            image[HEADER + SECTOR..][..9].copy_from_slice(&[1, 1, 0, 0, 0, 0, 0, 0, 2]);

            let volume = &mut image[HEADER + 2 * SECTOR..];
            volume[11..13].copy_from_slice(&(SECTOR as u16).to_le_bytes());
            volume[13] = 1;
            volume[14..16].copy_from_slice(&1u16.to_le_bytes());
            volume[16] = 1;
            volume[17..19].copy_from_slice(&16u16.to_le_bytes());
            volume[19..21].copy_from_slice(&(volume_sectors as u16).to_le_bytes());
            volume[22..24].copy_from_slice(&(fat_sectors as u16).to_le_bytes());

            let end = if fat12 { 0xfff } else { 0xffff };
            let fat = &mut volume[SECTOR..][..fat_sectors * SECTOR];
            for (cluster, next) in [(2, end), (3, 5), (4, 4), (5, end), (6, end)] {
                if fat12 {
                    let offset = cluster + cluster / 2;
                    let entry = word(fat, offset);
                    let entry = if cluster % 2 == 0 {
                        (entry & 0xf000) | next
                    } else {
                        (entry & 0x000f) | (next << 4)
                    };
                    fat[offset..offset + 2].copy_from_slice(&(entry as u16).to_le_bytes());
                } else {
                    fat[cluster * 2..cluster * 2 + 2].copy_from_slice(&(next as u16).to_le_bytes());
                }
            }

            fn record(record: &mut [u8], name: &[u8; 11], flags: u8, cluster: u16, size: u32) {
                record[..11].copy_from_slice(name);
                record[11] = flags;
                record[26..28].copy_from_slice(&cluster.to_le_bytes());
                record[28..32].copy_from_slice(&size.to_le_bytes());
            }

            let root = &mut volume[(1 + fat_sectors) * SECTOR..];
            record(&mut root[..32], b"MUSIC      ", 16, 2, 0);
            let data = &mut root[SECTOR..];
            record(&mut data[..32], b"FRAGMENTM86", 0, 3, 528);
            record(&mut data[32..64], b"BROKEN  M  ", 0, 4, 528);
            record(&mut data[64..96], b"GAME    DAT", 0, 6, 80);
            data[SECTOR..2 * SECTOR].fill(0x12);
            data[3 * SECTOR..][..16].fill(0x34);

            let archive = &mut data[4 * SECTOR..];
            archive[..2].copy_from_slice(&0xf388u16.to_le_bytes());
            for (byte, &name) in archive[3..].iter_mut().zip(b"PACKED.M2") {
                *byte = name ^ 0xff;
            }
            archive[16..20].copy_from_slice(&16u32.to_le_bytes());
            archive[20..24].copy_from_slice(&16u32.to_le_bytes());
            archive[24..28].copy_from_slice(&64u32.to_le_bytes());
            archive[64..80].fill(0x56 ^ 0x12);

            let path =
                std::env::temp_dir().join(format!("thbgm-fat-{}-{fat12}.hdi", std::process::id()));
            fs::write(&path, image).unwrap();
            let scores = load_scores(&path);
            fs::remove_file(path).unwrap();
            let scores = scores.unwrap();
            assert_eq!(scores.len(), 2);
            assert_eq!(scores[0].name, "FRAGMENT.M86");
            assert_eq!(scores[0].data[..512], [0x12; 512]);
            assert_eq!(scores[0].data[512..], [0x34; 16]);
            assert_eq!(scores[1].name, "PACKED.M2");
            assert_eq!(scores[1].data.as_ref(), &[0x56; 16]);
        }
    }
}
