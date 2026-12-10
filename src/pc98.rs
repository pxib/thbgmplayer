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
    pub data: Arc<[u8]>,
    pub preview: Arc<OnceLock<crate::pmd::Timing>>,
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
        scores: &mut BTreeMap<String, Score>,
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
                        self.collect_scores(&child, visited, scores, depth + 1);
                    }
                }
                continue;
            }
            let length = dword(record, 28);
            if length < 16 || length > self.data.len() {
                continue;
            }
            let extension = &record[8..11];
            if matches!(extension, b"M  " | b"M2 " | b"M26" | b"M86") {
                if let Some(data) = self.chain(cluster, Some(length)) {
                    let (stem, _, _) = SHIFT_JIS.decode(&record[..8]);
                    let (ext, _, _) = SHIFT_JIS.decode(extension);
                    insert_score(
                        scores,
                        format!("{}.{}", stem.trim_end(), ext.trim_end()),
                        data,
                    );
                }
            } else if let Some(data) = self.chain(cluster, Some(length)) {
                collect_archive(&data, scores);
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
    let mut scores = BTreeMap::new();
    volume.collect_scores(volume.root, &mut HashSet::new(), &mut scores, 0);
    if scores.is_empty() {
        return Err(invalid("No Touhou PMD tracks found in the disk image"));
    }
    Ok(scores.into_values().collect())
}

fn insert_score(scores: &mut BTreeMap<String, Score>, name: String, data: Vec<u8>) {
    scores
        .entry(name.to_ascii_lowercase())
        .or_insert_with(|| Score {
            name,
            data: data.into(),
            preview: Arc::default(),
        });
}

// File layout documented by Touhou Toolkit (thtk/thdat02.c and dattypes.h).
fn collect_archive(data: &[u8], scores: &mut BTreeMap<String, Score>) {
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
        if !name.rsplit_once('.').is_some_and(|(_, ext)| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "m" | "m2" | "m26" | "m86"
            )
        }) {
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
            insert_score(scores, name.into_owned(), decoded);
        } else if let Some(score) = expand_runs(&decoded, size) {
            insert_score(scores, name.into_owned(), score);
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
