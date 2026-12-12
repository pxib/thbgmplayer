use super::{invalid, Cipher, Game, Member};
use crate::bgm::MusicRoomTrack;
use byteorder::{ByteOrder, LittleEndian as Le, ReadBytesExt};
use encoding_rs::SHIFT_JIS;
use std::collections::HashMap;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::Arc;

// TFPK uses public RSA operations to decode its directory records.
// Moduli and record layout are documented by 135tk's th135arc-alt.
const MODULI: [[u64; 8]; 3] = [
    [
        0x401a4dd436375c89,
        0x42e748b19cce7ad9,
        0x9ae1ccee08a2151c,
        0x493b836b8426aa42,
        0xc70935f701f82ee5,
        0x78bbd12cb24df487,
        0xc3e7ae274967628a,
        0xc79a9e9bfbc20cb0,
    ],
    [
        0x5aafc34a3bf3e237,
        0x104dd885153555a3,
        0x3b104cd22cfe7203,
        0xf75d720ac047bdfa,
        0x3625cb65cedd688c,
        0xb8e853f54206373b,
        0xbe636d3a5f840f49,
        0xc643e09d355e981d,
    ],
    [
        0x8bfa8e3348a3027d,
        0x66f0ac4ed7ef9606,
        0xe1f56a0b29cf0bed,
        0x4260a78f88d6fdfe,
        0x9437d2984de47bbf,
        0x6f836181d14e069b,
        0xd75c8297176091dd,
        0xc44d6a2f05782c0f,
    ],
];

pub(super) fn members(
    file: &mut (impl Read + Seek),
    end: u64,
    game: Game,
    titles: &mut HashMap<String, MusicRoomTrack>,
) -> io::Result<HashMap<String, Member>> {
    let mut header = [0; 5];
    file.read_exact(&mut header)?;
    if &header[..4] != b"TFPK" || header[4] > 1 {
        return Err(invalid("Invalid TFPK header"));
    }
    let feedback = header[4] == 1;
    let index = Directory::new(match game {
        Game::Th135 => MODULI[0],
        Game::Th145 => MODULI[1],
        Game::Th155 => MODULI[2],
        _ => unreachable!(),
    });
    let dirs = read_u32(&index.block::<4>(file)?);
    skip(file, u64::from(dirs) * 64, end)?;
    if dirs != 0 {
        let header = index.block::<12>(file)?;
        skip(file, u64::from(read_u32(&header[8..])) * 64, end)?;
    }
    let count = u64::from(read_u32(&index.block::<4>(file)?));
    let start = file.stream_position()?;
    let data = start + count * 192;
    if data > end || count > 1_000_000 {
        return Err(invalid("Invalid TFPK member table size"));
    }

    // Keep only hashes from the directory. Read the offsets and keys for
    // BGM members after the game's music catalog gives us their names.
    let mut hashes = Vec::with_capacity(count as usize);
    let catalog_hash = path_hash("bgm.csv", feedback);
    let mut catalog = None;
    let mut record = [0; 192];
    for _ in 0..count {
        file.read_exact(&mut record)?;
        let hash = if feedback {
            let hash = index.decode::<8>(record[64..128].try_into().unwrap())?;
            let key = index.decode::<16>(record[128..].try_into().unwrap())?;
            read_u32(&hash) ^ read_u32(&key[8..])
        } else {
            read_u32(&index.decode::<4>(record[64..128].try_into().unwrap())?)
        };
        if hash == catalog_hash {
            catalog = Some(read_member(&index, &record, data, end, feedback)?);
        }
        hashes.push(hash);
    }
    if let Some(catalog) = catalog {
        load_catalog(catalog.open(&mut *file)?, titles)?;
    }

    let mut names = HashMap::new();
    for name in titles.keys() {
        if let Some(stem) = name.strip_suffix(".ogg") {
            names.insert(path_hash(name, feedback), name.clone());
            let sidecar = format!("{stem}.sfl");
            names.insert(path_hash(&sidecar, feedback), sidecar);
        }
    }

    let mut members = HashMap::new();
    for (i, hash) in hashes.into_iter().enumerate() {
        let Some(name) = names.remove(&hash) else {
            continue;
        };
        file.seek(SeekFrom::Start(start + i as u64 * 192))?;
        file.read_exact(&mut record)?;
        members.insert(name, read_member(&index, &record, data, end, feedback)?);
    }
    Ok(members)
}

// Keep the slice iteration here to avoid release executable growth.
#[allow(clippy::chunks_exact_to_as_chunks)]
fn read_member(
    index: &Directory,
    record: &[u8; 192],
    data: u64,
    end: u64,
    feedback: bool,
) -> io::Result<Member> {
    let location = index.decode::<8>(record[..64].try_into().unwrap())?;
    let mut key = index.decode::<16>(record[128..].try_into().unwrap())?;
    let (mut size, mut offset) = (read_u32(&location), read_u32(&location[4..]));
    if feedback {
        size ^= read_u32(&key);
        offset ^= read_u32(&key[4..]);
        for word in key.chunks_exact_mut(4) {
            let value = read_u32(word).wrapping_neg();
            word.copy_from_slice(&value.to_le_bytes());
        }
    }
    Member::checked(
        data + u64::from(offset),
        u64::from(size),
        Cipher::Pak { key, feedback },
        end,
    )
}

fn path_hash(name: &str, feedback: bool) -> u32 {
    let mut hash = 0x811c9dc5u32;
    for byte in br"data\bgm\".iter().copied().chain(name.bytes()) {
        let ch = u32::from(byte.to_ascii_lowercase());
        hash = if feedback {
            (hash ^ ch).wrapping_mul(0x1000193)
        } else {
            hash.wrapping_mul(0x1000193) ^ ch
        };
    }
    if feedback {
        hash.wrapping_neg()
    } else {
        hash
    }
}

fn load_catalog(
    mut reader: impl Read,
    titles: &mut HashMap<String, MusicRoomTrack>,
) -> io::Result<()> {
    const MAX_CATALOG: u64 = 1024 * 1024;
    let mut header = [0; 13];
    reader.read_exact(&mut header)?;
    let packed = u64::from(read_u32(&header[5..]));
    let size = u64::from(read_u32(&header[9..]));
    if &header[..5] != b"TFCS\0" || packed > MAX_CATALOG || size > MAX_CATALOG {
        return Err(invalid("Invalid TFPK music catalog"));
    }
    let mut bytes = Vec::with_capacity(size as usize);
    flate2::read::ZlibDecoder::new(reader.take(packed))
        .take(size + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 != size {
        return Err(invalid("Invalid TFPK music catalog length"));
    }
    let mut bytes = bytes.as_slice();
    let rows = bytes.read_u32::<Le>()?;
    if rows == 0 {
        return Err(invalid("Empty TFPK music catalog"));
    }
    let mut fields = Vec::new();
    read_row(&mut bytes, &mut fields)?;
    let column = |name: &[u8]| fields.iter().position(|&field| field == name);
    let paths = [column(b"path"), column(b"path2")];
    let title = column(b"title");
    let comments = [column(b"author"), column(b"comment"), column(b"comment2")];

    for _ in 1..rows {
        read_row(&mut bytes, &mut fields)?;
        let field = |index: Option<usize>| {
            index
                .and_then(|i| fields.get(i).copied())
                .unwrap_or_default()
        };
        for path in paths.map(field) {
            let Ok(path) = std::str::from_utf8(path) else {
                continue;
            };
            let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
            if !name.ends_with(".ogg") || name.ends_with("_20.ogg") {
                continue;
            }
            let title = SHIFT_JIS.decode(field(title)).0.into_owned();
            let mut body = String::new();
            for comment in comments
                .map(field)
                .into_iter()
                .filter(|field| !field.is_empty())
            {
                if !body.is_empty() {
                    body.push('\n');
                }
                body.push_str(&SHIFT_JIS.decode(comment).0.replace("\\n", "\n"));
            }
            let info = MusicRoomTrack {
                title: if title.is_empty() {
                    name.to_owned()
                } else {
                    title
                },
                commentary: (!body.is_empty()).then(|| Arc::from(body)),
                number: None,
            };
            // Some catalog rows reuse the same file for practice or alternate
            // modes. Prefer the first titled entry within each catalog.
            let entry = titles
                .entry(name.to_owned())
                .or_insert_with(|| MusicRoomTrack {
                    title: String::new(),
                    commentary: None,
                    number: None,
                });
            if entry.title.is_empty() || (entry.title == name && info.title != name) {
                *entry = info;
            }
        }
    }
    Ok(())
}

fn read_row<'a>(bytes: &mut &'a [u8], fields: &mut Vec<&'a [u8]>) -> io::Result<()> {
    let columns = bytes.read_u32::<Le>()?;
    if columns > 128 {
        return Err(invalid("Invalid TFPK music catalog columns"));
    }
    fields.clear();
    for _ in 0..columns {
        let length = bytes.read_u32::<Le>()? as usize;
        let (field, remaining) = bytes
            .split_at_checked(length)
            .ok_or_else(|| invalid("Short TFPK music catalog field"))?;
        fields.push(field);
        *bytes = remaining;
    }
    Ok(())
}

fn skip(file: &mut impl Seek, bytes: u64, end: u64) -> io::Result<()> {
    let target = file.stream_position()? + bytes;
    if target > end {
        return Err(invalid("TFPK directory extends beyond its container"));
    }
    file.seek(SeekFrom::Start(target))?;
    Ok(())
}

fn read_u32(bytes: &[u8]) -> u32 {
    Le::read_u32(bytes)
}

struct Directory {
    modulus: [u64; 8],
    negative_inverse: u64,
    r_squared: [u64; 8],
}

const ONE: [u64; 8] = [1, 0, 0, 0, 0, 0, 0, 0];

impl Directory {
    fn new(modulus: [u64; 8]) -> Self {
        // R = 2^512. R^2 mod N converts a value into Montgomery form.
        let mut r_squared = ONE;
        for _ in 0..1024 {
            let mut carry = 0;
            for word in &mut r_squared {
                let high = *word >> 63;
                *word = (*word << 1) | carry;
                carry = high;
            }
            reduce(&mut r_squared, &modulus, carry);
        }
        let mut inverse = 1u64;
        for _ in 0..6 {
            inverse = inverse.wrapping_mul(2u64.wrapping_sub(modulus[0].wrapping_mul(inverse)));
        }
        Self {
            modulus,
            negative_inverse: inverse.wrapping_neg(),
            r_squared,
        }
    }

    fn block<const N: usize>(&self, file: &mut impl Read) -> io::Result<[u8; N]> {
        let mut block = [0; 64];
        file.read_exact(&mut block)?;
        self.decode(&block)
    }

    // Keep the slice iteration here to avoid release executable growth.
    #[allow(clippy::chunks_exact_to_as_chunks)]
    fn decode<const N: usize>(&self, block: &[u8; 64]) -> io::Result<[u8; N]> {
        // Some translation patches store the directory blocks in plaintext.
        if block[32..] == [0; 32] {
            return Ok(block[..N].try_into().unwrap());
        }
        let mut value = [0; 8];
        for (word, bytes) in value.iter_mut().rev().zip(block.chunks_exact(8)) {
            *word = u64::from_be_bytes(bytes.try_into().unwrap());
        }
        if value.iter().rev().cmp(self.modulus.iter().rev()).is_ge() {
            return Err(invalid("Invalid TFPK directory block"));
        }
        let base = self.multiply(&value, &self.r_squared);
        value = base;
        for _ in 0..16 {
            value = self.multiply(&value, &value);
        }
        value = self.multiply(&value, &base);
        value = self.multiply(&value, &ONE);
        let mut bytes = [0; 64];
        for (output, word) in bytes.chunks_exact_mut(8).zip(value.iter().rev()) {
            output.copy_from_slice(&word.to_be_bytes());
        }
        let payload = bytes[2..]
            .iter()
            .position(|&byte| byte != 0xff)
            .map_or(64, |i| i + 2);
        if bytes[..2] != [0, 1] || payload < 31 || payload + 1 + N > 64 || bytes[payload] != 0 {
            return Err(invalid("Invalid TFPK directory padding"));
        }
        Ok(bytes[payload + 1..payload + 1 + N].try_into().unwrap())
    }

    fn multiply(&self, left: &[u64; 8], right: &[u64; 8]) -> [u64; 8] {
        let mut product = [0; 17];
        for (i, &word) in right.iter().enumerate() {
            product[i + 8] = multiply_add(&mut product[i..][..8], left, word);
        }
        // Cancel one low word per step using a multiple of the modulus.
        for i in 0..8 {
            let factor = product[i].wrapping_mul(self.negative_inverse);
            let mut carry = multiply_add(&mut product[i..][..8], &self.modulus, factor);
            for word in &mut product[i + 8..] {
                let (sum, overflow) = word.overflowing_add(carry);
                *word = sum;
                if !overflow {
                    break;
                }
                carry = 1;
            }
        }
        let mut value: [u64; 8] = product[8..16].try_into().unwrap();
        reduce(&mut value, &self.modulus, product[16]);
        value
    }
}

#[inline]
fn multiply_add(output: &mut [u64], input: &[u64; 8], factor: u64) -> u64 {
    let mut carry = 0;
    for (word, &value) in output.iter_mut().zip(input) {
        let sum = u128::from(value) * u128::from(factor) + u128::from(*word) + carry;
        *word = sum as u64;
        carry = sum >> 64;
    }
    carry as u64
}

fn reduce(value: &mut [u64; 8], modulus: &[u64; 8], high: u64) {
    if high != 0 || value.iter().rev().cmp(modulus.iter().rev()).is_ge() {
        let mut borrow = false;
        for (word, &n) in value.iter_mut().zip(modulus) {
            let (difference, first) = word.overflowing_sub(n);
            let (difference, second) = difference.overflowing_sub(u64::from(borrow));
            *word = difference;
            borrow = first || second;
        }
    }
}
