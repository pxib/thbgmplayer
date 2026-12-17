//! Read the music index and comments from Touhou game data archives.
//! Format reference: https://github.com/thpatch/thtk/tree/master/thtk

use byteorder::{LittleEndian, ReadBytesExt};
use std::fs::File;
use std::io::{self, ErrorKind, Read, Seek, SeekFrom};
use std::path::Path;

const MAX_TABLE_BYTES: usize = 16 * 1024 * 1024;
const MAX_MUSIC_METADATA: usize = 1024 * 1024;

#[derive(Clone, Copy)]
enum Format {
    Pbg3,
    Pbg4,
    Pbgz,
    Tha1,
}

impl Format {
    fn decode_table(self, packed: &mut [u8], size: usize) -> io::Result<Vec<u8>> {
        let length = packed.len();
        match self {
            Self::Pbg3 | Self::Pbg4 => {}
            Self::Pbgz => decipher(packed, (0x3e, 0x9b, 0x80, 0x400)),
            Self::Tha1 => decipher(packed, (0x3e, 0x9b, 0x80, length)),
        }
        decompress(packed, size)
    }
}

type Cipher = (u8, u8, usize, usize);

struct Member {
    name: Vec<u8>,
    offset: u64,
    size: usize,
}

pub struct GameData {
    file: File,
    format: Format,
    members: Vec<Member>,
    table_offset: u64,
}

fn invalid() -> io::Error {
    io::Error::new(ErrorKind::InvalidData, "Invalid Touhou game data archive")
}

fn subtract(value: u32, bias: u32) -> io::Result<u32> {
    value.checked_sub(bias).ok_or_else(invalid)
}

impl GameData {
    pub fn open(path: &Path) -> io::Result<Self> {
        let mut file = File::open(path)?;
        let end = file.metadata()?.len();
        let mut header = [0u8; 16];
        file.read_exact(&mut header)?;

        if &header[..4] == b"PBG3" {
            let mut fields = BitReader::new(&header[4..]);
            let count = fields.packed_u32()?;
            let table_offset = fields.packed_u32()? as u64;
            let table = read_range(&mut file, table_offset, end, MAX_TABLE_BYTES)?;
            let members = read_pbg3_members(&table, count, table_offset)?;
            return Ok(Self {
                file,
                format: Format::Pbg3,
                members,
                table_offset,
            });
        }

        let (format, count, offset, size) = match &header[..4] {
            b"PBG4" => {
                let mut fields = &header[4..];
                let count = fields.read_u32::<LittleEndian>()?;
                let offset = fields.read_u32::<LittleEndian>()?;
                let size = fields.read_u32::<LittleEndian>()?;
                (Format::Pbg4, count, u64::from(offset), size)
            }
            b"PBGZ" => {
                decipher(&mut header[4..], (0x1b, 0x37, 12, 12));
                let mut fields = &header[4..];
                let count = subtract(fields.read_u32::<LittleEndian>()?, 123456)?;
                let offset = subtract(fields.read_u32::<LittleEndian>()?, 345678)?;
                let size = subtract(fields.read_u32::<LittleEndian>()?, 567891)?;
                (Format::Pbgz, count, u64::from(offset), size)
            }
            _ => {
                decipher(&mut header, (0x1b, 0x37, 16, 16));
                if &header[..4] != b"THA1" {
                    return Err(io::Error::new(
                        ErrorKind::InvalidData,
                        "Unsupported Touhou game data archive",
                    ));
                }
                let mut fields = &header[4..];
                let size = subtract(fields.read_u32::<LittleEndian>()?, 123456789)?;
                let compressed = subtract(fields.read_u32::<LittleEndian>()?, 987654321)?;
                let count = subtract(fields.read_u32::<LittleEndian>()?, 135792468)?;
                let offset = end.checked_sub(u64::from(compressed)).ok_or_else(invalid)?;
                (Format::Tha1, count, offset, size)
            }
        };
        let size = size as usize;
        if offset < 16 || offset > end || size > MAX_TABLE_BYTES || count as usize > size / 13 {
            return Err(invalid());
        }
        let mut packed = read_range(&mut file, offset, end, MAX_TABLE_BYTES)?;
        let table = format.decode_table(&mut packed, size)?;
        let members = read_members(&table, count, offset, matches!(format, Format::Tha1))?;
        Ok(Self {
            file,
            format,
            members,
            table_offset: offset,
        })
    }

    pub fn music_member(&mut self, name: &str) -> io::Result<Vec<Vec<u8>>> {
        let Some(index) = self
            .members
            .iter()
            .position(|m| m.name.eq_ignore_ascii_case(name.as_bytes()))
        else {
            return Ok(Vec::new());
        };
        self.read_music_member(index, name)
    }

    pub(crate) fn midi_members(&self) -> Vec<(usize, String)> {
        self.members
            .iter()
            .enumerate()
            .filter_map(|(index, member)| {
                let name = std::str::from_utf8(&member.name).ok()?;
                let filename = name.rsplit(['/', '\\']).next()?;
                let stem = filename.to_ascii_lowercase();
                (stem.ends_with(".mid")
                    && ["th06_", "th07_", "th08_", "th09_"]
                        .iter()
                        .any(|prefix| stem.starts_with(prefix)))
                .then(|| (index, filename.to_owned()))
            })
            .collect()
    }

    pub(crate) fn midi_member(&mut self, index: usize) -> io::Result<Vec<u8>> {
        let name = self.members.get(index).ok_or_else(invalid)?.name.clone();
        let name = std::str::from_utf8(&name).map_err(|_| invalid())?;
        let mut bytes = self
            .read_music_member(index, name)?
            .into_iter()
            .find(|bytes| bytes.starts_with(b"MThd"))
            .ok_or_else(invalid)?;
        repair_empty_key_signatures(&mut bytes)?;
        Ok(bytes)
    }

    fn read_music_member(&mut self, index: usize, name: &str) -> io::Result<Vec<Vec<u8>>> {
        let member = &self.members[index];
        let end = self
            .members
            .get(index + 1)
            .map_or(self.table_offset, |next| next.offset);
        if member.size > MAX_MUSIC_METADATA {
            return Err(invalid());
        }
        let stored = read_range(&mut self.file, member.offset, end, MAX_MUSIC_METADATA)?;
        match self.format {
            Format::Pbg3 | Format::Pbg4 => Ok(vec![decompress(&stored, member.size)?]),
            Format::Pbgz => {
                let mut data = decompress(&stored, member.size)?;
                let cipher = match data.get(..4) {
                    Some(b"edzT") => (0x51, 0xe9, 0x40, 0x3000),
                    Some(b"edz-") => (0x35, 0x97, 0x80, 0x2800),
                    Some(b"edz*") => (0x99, 0x37, 0x400, 0x1000),
                    _ => return Err(invalid()),
                };
                decipher(&mut data[4..], cipher);
                Ok(vec![data.split_off(4)])
            }
            Format::Tha1 => {
                // These names use the four key slots below. Try the key sets used
                // by the different THA1 releases, validating the result as metadata.
                let keys: &[Cipher] = match name {
                    "thbgm.fmt" => &[
                        (0x99, 0x37, 0x400, 0x2000),
                        (0x99, 0x7d, 0x80, 0x2800),
                        (0x99, 0x7d, 0x80, 0x4400),
                    ],
                    "thbgm_tr.fmt" => &[
                        (0xab, 0xcd, 0x200, 0x2800),
                        (0xab, 0xdc, 0x80, 0x6e00),
                        (0xab, 0xdc, 0x80, 0x7000),
                    ],
                    "albgm.fmt" | "musiccmt_tr.txt" => &[
                        (0x1b, 0x37, 0x40, 0x2800),
                        (0x1b, 0x73, 0x40, 0x3800),
                        (0x1b, 0x73, 0x100, 0x3800),
                    ],
                    "musiccmt.txt" => &[(0x03, 0x19, 0x400, 0x7800), (0x03, 0x91, 0x80, 0x6400)],
                    _ => return Err(invalid()),
                };
                let candidates = keys
                    .iter()
                    .filter_map(|&cipher| {
                        let mut data = stored.clone();
                        decipher(&mut data, cipher);
                        if data.len() != member.size {
                            data = decompress(&data, member.size).ok()?;
                        }
                        Some(data)
                    })
                    .collect();
                Ok(candidates)
            }
        }
    }
}

// TH08 and TH09 omit the two bytes of the key-signature meta event. The
// games accept it, but midly stops parsing the rest of that track. Treat the
// empty metadata as an empty text event, preserving its delta and byte count.
fn repair_empty_key_signatures(bytes: &mut [u8]) -> io::Result<()> {
    loop {
        let (_, tracks) = midly::parse(bytes).map_err(|_| invalid())?;
        let mut repair = None;
        for track in tracks {
            let mut track = track.map_err(|_| invalid())?;
            while !track.unread().is_empty() {
                let unread = track.unread();
                match track.next() {
                    Some(Ok(_)) => continue,
                    _ => {}
                }
                let delta_bytes = unread
                    .iter()
                    .take(4)
                    .position(|byte| byte & 0x80 == 0)
                    .ok_or_else(invalid)?
                    + 1;
                if !unread[delta_bytes..].starts_with(&[0xff, 0x59, 0]) {
                    return Err(invalid());
                }
                repair = Some(unread.as_ptr() as usize - bytes.as_ptr() as usize + delta_bytes + 1);
                break;
            }
            if repair.is_some() {
                break;
            }
        }
        match repair {
            Some(offset) => bytes[offset] = 0x01,
            None => return Ok(()),
        }
    }
}

fn read_pbg3_members(data: &[u8], count: usize, table_offset: u64) -> io::Result<Vec<Member>> {
    let mut reader = BitReader::new(data);
    let mut members = Vec::new();
    let mut previous = 3;
    for _ in 0..count {
        // Three packed fields precede the member's offset and unpacked length.
        for _ in 0..3 {
            reader.packed_u32()?;
        }
        let offset = reader.packed_u32()? as u64;
        let size = reader.packed_u32()?;
        let mut name = Vec::new();
        loop {
            let byte = reader.read(8)? as u8;
            if byte == 0 {
                break;
            }
            if name.len() == 255 {
                return Err(invalid());
            }
            name.push(byte);
        }
        if name.is_empty() || offset < previous || offset > table_offset {
            return Err(invalid());
        }
        previous = offset;
        members.push(Member { name, offset, size });
    }
    Ok(members)
}

fn read_members(
    mut data: &[u8],
    count: u32,
    table_offset: u64,
    padded: bool,
) -> io::Result<Vec<Member>> {
    let mut members = Vec::new();
    let mut previous = 15;
    for _ in 0..count {
        let end = data
            .iter()
            .position(|&byte| byte == 0)
            .ok_or_else(invalid)?;
        if end == 0 || end > 255 {
            return Err(invalid());
        }
        let name = data[..end].to_vec();
        let fields = if padded { (end + 4) & !3 } else { end + 1 };
        data = data.get(fields..).ok_or_else(invalid)?;
        let offset = u64::from(data.read_u32::<LittleEndian>()?);
        let size = data.read_u32::<LittleEndian>()? as usize;
        data.read_u32::<LittleEndian>()?;
        if offset < previous || offset > table_offset {
            return Err(invalid());
        }
        previous = offset;
        members.push(Member { name, offset, size });
    }
    Ok(members)
}

fn read_range(file: &mut File, start: u64, end: u64, limit: usize) -> io::Result<Vec<u8>> {
    let length = end.checked_sub(start).ok_or_else(invalid)?;
    if length > limit as u64 {
        return Err(invalid());
    }
    let mut data = vec![0; length as usize];
    file.seek(SeekFrom::Start(start))?;
    file.read_exact(&mut data)?;
    Ok(data)
}

fn decipher(data: &mut [u8], (mut key, step, block, limit): Cipher) {
    if data.len() < block / 4 {
        return;
    }
    let remainder = data.len() % block;
    let short_tail = if remainder < block / 4 { remainder } else { 0 };
    let length = data.len() - short_tail - (data.len() % 2);
    let end = length.min(limit.div_ceil(block) * block);
    let mut plain = vec![0; block];
    for chunk in data[..end].chunks_mut(block) {
        let len = chunk.len();
        let first_half = len.div_ceil(2);
        for (index, &byte) in chunk.iter().enumerate() {
            let reverse_index = if index < first_half {
                index * 2
            } else {
                (index - first_half) * 2 + 1
            };
            plain[len - 1 - reverse_index] = byte ^ key;
            key = key.wrapping_add(step);
        }
        if len % 2 != 0 {
            key = key.wrapping_add(step);
        }
        chunk.copy_from_slice(&plain[..len]);
    }
}

struct BitReader<'a> {
    data: &'a [u8],
    buffered: u64,
    bits: usize,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            buffered: 0,
            bits: 0,
        }
    }

    fn read(&mut self, width: usize) -> io::Result<usize> {
        // Fields are MSB-first and at most 32 bits wide. Keep the unused
        // low bits for the next field, including across byte boundaries.
        while self.bits < width {
            let (&byte, rest) = self.data.split_first().ok_or_else(invalid)?;
            self.data = rest;
            self.buffered = (self.buffered << 8) | u64::from(byte);
            self.bits += 8;
        }
        self.bits -= width;
        Ok(((self.buffered >> self.bits) & ((1u64 << width) - 1)) as usize)
    }

    fn packed_u32(&mut self) -> io::Result<usize> {
        let bytes = self.read(2)? + 1;
        self.read(bytes * 8)
    }
}

pub(crate) fn decompress(data: &[u8], size: usize) -> io::Result<Vec<u8>> {
    const WINDOW: usize = 8192;
    let mut output = Vec::new();
    let mut window = [0; WINDOW];
    let mut cursor = 1;
    let mut reader = BitReader::new(data);

    let mut append = |byte, window: &mut [u8; WINDOW], output: &mut Vec<u8>| {
        window[cursor] = byte;
        cursor = (cursor + 1) % WINDOW;
        output.push(byte);
    };
    while output.len() < size {
        if reader.read(1)? == 1 {
            append(reader.read(8)? as u8, &mut window, &mut output);
        } else {
            let offset = reader.read(13)?;
            if offset == 0 {
                break;
            }
            let length = reader.read(4)? + 3;
            for i in 0..length.min(size - output.len()) {
                append(window[(offset + i) % WINDOW], &mut window, &mut output);
            }
        }
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repairs_empty_key_signature_before_note_events() {
        let mut bytes = b"MThd\0\0\0\x06\0\0\0\x01\0\x60MTrk\0\0\0\x10\0\xff\x59\0\0\x90\x3c\x64\x60\x80\x3c\0\0\xff\x2f\0".to_vec();
        assert!(!crate::seihou::midi::has_notes(&bytes));
        repair_empty_key_signatures(&mut bytes).unwrap();
        assert!(crate::seihou::midi::has_notes(&bytes));
    }

    #[test]
    fn reads_unaligned_archive_fields_through_the_last_bit() {
        let data = [0xb6, 0x8d, 0xea, 0x28, 0x1f, 0xc3];
        let mut reader = BitReader::new(&data);
        let mut bits = data
            .iter()
            .flat_map(|byte| (0..8).rev().map(move |i| (byte >> i) & 1));
        for width in [1, 32, 13, 2] {
            let expected = bits
                .by_ref()
                .take(width)
                .fold(0usize, |v, bit| (v << 1) | usize::from(bit));
            assert_eq!(reader.read(width).unwrap(), expected);
        }
        assert!(reader.read(1).is_err());
    }

    #[test]
    fn decodes_the_encrypted_pbgz_member_table() {
        // Synthetic encrypted LZSS table with one member and trailing padding.
        let mut packed = [
            62, 217, 116, 15, 170, 69, 224, 123, 18, 161, 12, 231, 128, 21, 154, 233, 35, 229, 114,
            229, 90, 245, 144, 43, 198, 97, 252, 151, 58, 237, 232, 106, 154, 41, 148, 2, 176, 222,
            108, 97,
        ];
        let table = Format::Pbgz.decode_table(&mut packed, 22).unwrap();
        let members = read_members(&table, 1, 48, false).unwrap();
        assert_eq!(members[0].name, b"thbgm.fmt");
        assert_eq!(members[0].offset, 16);
        assert_eq!(members[0].size, 52);
    }

    #[test]
    fn leaves_short_odd_cipher_tail_untouched() {
        let mut table = [0; 129];
        decipher(&mut table, (0x3e, 0x9b, 128, 256));
        assert_eq!(table[126], 0x3e);
        assert_eq!(&table[127..], &[0, 0]);
    }
}
