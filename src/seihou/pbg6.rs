//! Banshiryuu C74 uses an adaptive range coder for both the index and its members.
//! Format reference: https://github.com/jwilins/pbgtk/blob/main/VS2022/pbgtk/pbgtk/pbg6.cpp

use byteorder::{LittleEndian, ReadBytesExt};
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Member {
    offset: u64,
    packed: u64,
    size: usize,
    checksum: u32,
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Invalid Banshiryuu PBG6 archive",
    )
}

pub(super) fn index(file: &mut File) -> io::Result<Vec<(String, Member)>> {
    let mut magic = [0; 4];
    file.read_exact(&mut magic)?;
    let offset = u64::from(file.read_u32::<LittleEndian>()?);
    let size = file.read_u32::<LittleEndian>()? as usize;
    let checksum = file.read_u32::<LittleEndian>()?;
    let end = file.metadata()?.len();
    if &magic != b"PBG6" || offset < 16 || size > 1024 * 1024 {
        return Err(invalid());
    }
    let table = Member {
        offset,
        packed: end.checked_sub(offset).ok_or_else(invalid)?,
        size,
        checksum,
    }
    .read(file)?;
    let mut data = table.as_slice();
    let count = data.read_u32::<LittleEndian>()? as usize;
    if count > data.len() / 18 {
        return Err(invalid());
    }
    let mut members = Vec::with_capacity(count);
    for _ in 0..count {
        let name_end = data
            .iter()
            .position(|&byte| byte == 0)
            .ok_or_else(invalid)?;
        let (name, fields) = data.split_at(name_end);
        data = &fields[1..];
        let packed = u64::from(data.read_u32::<LittleEndian>()?);
        let size = data.read_u32::<LittleEndian>()? as usize;
        let start = u64::from(data.read_u32::<LittleEndian>()?);
        let checksum = data.read_u32::<LittleEndian>()?;
        if start < 16 || start + packed > offset {
            return Err(invalid());
        }
        if let Ok(name) = std::str::from_utf8(name) {
            members.push((
                name.trim_start_matches('/').to_ascii_lowercase(),
                Member {
                    offset: start,
                    packed,
                    size,
                    checksum,
                },
            ));
        }
    }
    Ok(members)
}

impl Member {
    pub(crate) fn read(self, file: &mut File) -> io::Result<Vec<u8>> {
        let mut output = Vec::new();
        self.read_into(file, &mut output)?;
        Ok(output)
    }

    pub(super) fn read_into(self, file: &mut File, output: &mut Vec<u8>) -> io::Result<()> {
        if self.size > 64 * 1024 * 1024 || self.packed < 4 {
            return Err(invalid());
        }
        file.seek(SeekFrom::Start(self.offset))?;
        let mut input = BufReader::new(file.take(self.packed));
        let mut code = input.read_u32::<byteorder::BigEndian>()?;
        let mut low = 0u32;
        let mut range = u32::MAX;
        let mut model = Model::new();
        output.clear();
        output.reserve_exact(self.size);
        while output.len() < self.size {
            let unit = range / model.total;
            if unit == 0 {
                return Err(invalid());
            }
            let (symbol, cumulative) = model.symbol(code.wrapping_sub(low) / unit);
            if symbol >= 256 {
                return Err(invalid());
            }
            output.push(symbol as u8);
            if output.len() == self.size {
                break;
            }
            low = low.wrapping_add(cumulative * unit);
            range = model.counts[symbol] * unit;
            model.increment(symbol);
            while (low.wrapping_add(range) ^ low) < 1 << 24 {
                low <<= 8;
                range <<= 8;
                code = (code << 8) | u32::from(input.read_u8()?);
            }
            while range < 1 << 16 {
                range = ((1 << 16) - (low & 0xffff)) << 8;
                low <<= 8;
                code = (code << 8) | u32::from(input.read_u8()?);
            }
        }
        if crc32fast::hash(output) != self.checksum {
            return Err(invalid());
        }
        Ok(())
    }
}

// A Fenwick tree stores the cumulative symbol weights in O(log alphabet) work
// per byte. The extra symbol is the archive's end marker.
struct Model {
    counts: [u32; 257],
    tree: [u32; 258],
    total: u32,
}

impl Model {
    fn new() -> Self {
        let mut model = Self {
            counts: [1; 257],
            tree: [0; 258],
            total: 0,
        };
        model.rebuild();
        model
    }

    fn rebuild(&mut self) {
        self.tree.fill(0);
        self.total = self.counts.iter().sum();
        for (symbol, &count) in self.counts.iter().enumerate() {
            let index = symbol + 1;
            self.tree[index] += count;
            let parent = index + (1 << index.trailing_zeros());
            if parent < self.tree.len() {
                self.tree[parent] += self.tree[index];
            }
        }
    }

    fn increment(&mut self, symbol: usize) {
        self.counts[symbol] += 1;
        self.total += 1;
        if self.total == 1 << 16 {
            for count in &mut self.counts {
                *count = (*count | 2) >> 1;
            }
            self.rebuild();
            return;
        }
        let mut index = symbol + 1;
        while index < self.tree.len() {
            self.tree[index] += 1;
            index += 1 << index.trailing_zeros();
        }
    }

    fn symbol(&self, value: u32) -> (usize, u32) {
        let mut index = 0;
        let mut cumulative = 0;
        for bit in (0..=8).rev() {
            let next = index + (1 << bit);
            if next < self.tree.len() && cumulative + self.tree[next] <= value {
                index = next;
                cumulative += self.tree[next];
            }
        }
        (index, cumulative)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn rejects_zero_range_corrupt_member_without_panicking() {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("thbgm-pbg6-{}-{id}.bin", std::process::id()));
        let mut file = File::create(&path).unwrap();
        file.write_all(&[0, 0, 0, 0, 0xff, 0xff, 0xff, 0xff]).unwrap();
        drop(file);

        let mut reader = File::open(&path).unwrap();
        let member = Member {
            offset: 0,
            packed: 8,
            size: 16,
            checksum: 0,
        };
        let mut out = Vec::new();
        let result = member.read_into(&mut reader, &mut out);
        let _ = std::fs::remove_file(&path);
        assert!(result.is_err());
    }
}
