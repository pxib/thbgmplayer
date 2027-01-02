//! Soundtrack discovery, DXArchive v4 streaming, and Music Room metadata for 雪晶石 -Malice Eater-.

use crate::archive_vorbis;
use crate::bgm::Track;
use byteorder::{ByteOrder, LittleEndian as Le};
use encoding_rs::SHIFT_JIS;
use std::fs::{self, File};
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const ARCHIVE_NAME: &str = "Sound.dat";
pub(crate) const GAME_CODE: &str = "malice_eater";
pub(crate) const GAME_NUMBER: [u8; 2] = [0x61, 0];

const DXA_HEADER_SIZE: usize = 28;
const DXA_VERSION: u16 = 4;
const DXA_FILE_RECORD_SIZE: usize = 44;
const DXA_DIR_RECORD_SIZE: usize = 16;
const DXA_ATTR_DIRECTORY: u32 = 0x10;
const DXA_UNCOMPRESSED: u32 = u32::MAX;
const MAX_HEADER_SIZE: usize = 16 * 1024 * 1024;

const DXA_KEY: [u8; 12] = [
    0x55, 0xAA, 0x20, 0x55, 0x55, 0x06, 0x55, 0xAA, 0x55, 0xD5, 0x7C, 0x66,
];

#[derive(Clone, Copy, Debug)]
struct Header {
    head_size: u32,
    data_start: u32,
    head_start: u32,
    file_table_off: u32,
    dir_table_off: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Member {
    pub(crate) offset: u64,
    pub(crate) size: u64,
}

impl Member {
    pub(crate) fn open<R: Read + Seek>(self, mut file: R) -> io::Result<MemberReader<R>> {
        file.seek(SeekFrom::Start(self.offset))?;
        Ok(MemberReader {
            file,
            member: self,
            position: 0,
        })
    }
}

pub(crate) struct MemberReader<R> {
    file: R,
    member: Member,
    position: u64,
}

impl<R: Read> Read for MemberReader<R> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        let limit = output
            .len()
            .min((self.member.size - self.position) as usize);
        let count = self.file.read(&mut output[..limit])?;
        decrypt(&mut output[..count], self.member.offset + self.position);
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
        if position != self.position {
            self.file
                .seek(SeekFrom::Start(self.member.offset + position))?;
            self.position = position;
        }
        Ok(position)
    }
}

fn decrypt(bytes: &mut [u8], file_offset: u64) {
    for (i, byte) in bytes.iter_mut().enumerate() {
        let key_index = ((file_offset + i as u64) % DXA_KEY.len() as u64) as usize;
        *byte ^= DXA_KEY[key_index];
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn parse_header<R: Read + Seek>(file: &mut R) -> io::Result<Header> {
    let file_len = file.seek(SeekFrom::End(0))?;
    if file_len < DXA_HEADER_SIZE as u64 {
        return Err(invalid("Archive is shorter than a DXArchive v4 header"));
    }
    file.seek(SeekFrom::Start(0))?;
    let mut hdr = [0u8; DXA_HEADER_SIZE];
    file.read_exact(&mut hdr)?;
    decrypt(&mut hdr, 0);

    if &hdr[..2] != b"DX" {
        return Err(invalid("Missing DXArchive signature"));
    }
    if Le::read_u16(&hdr[2..4]) != DXA_VERSION {
        return Err(invalid("Unsupported DXArchive version"));
    }
    let head_size = Le::read_u32(&hdr[4..8]);
    let data_start = Le::read_u32(&hdr[8..12]);
    let head_start = Le::read_u32(&hdr[12..16]);
    let file_table_off = Le::read_u32(&hdr[16..20]);
    let dir_table_off = Le::read_u32(&hdr[20..24]);

    if (data_start as usize) < DXA_HEADER_SIZE
        || (head_size as usize) < DXA_DIR_RECORD_SIZE
        || (head_size as usize) > MAX_HEADER_SIZE
        || head_start < data_start
        || u64::from(head_start).checked_add(u64::from(head_size)) != Some(file_len)
        || file_table_off > dir_table_off
        || dir_table_off > head_size
        || head_size - dir_table_off < DXA_DIR_RECORD_SIZE as u32
    {
        return Err(invalid("Invalid DXArchive v4 header layout"));
    }

    Ok(Header {
        head_size,
        data_start,
        head_start,
        file_table_off,
        dir_table_off,
    })
}

pub(crate) fn is_source(path: &Path) -> bool {
    if !path
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case(ARCHIVE_NAME))
    {
        return false;
    }
    File::open(path)
        .and_then(|mut file| parse_header(&mut file))
        .is_ok()
}

pub(crate) fn nested_source(folder: &Path) -> Option<PathBuf> {
    if !folder.join("はじめにお読みください.txt").is_file() {
        return None;
    }
    let inner = folder.join("雪晶石");
    let direct = inner.join(ARCHIVE_NAME);
    if is_source(&direct) {
        return Some(direct);
    }
    fs::read_dir(&inner)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|path| path.is_file() && is_source(path))
}

fn read_name(name_table: &[u8], name_off: usize) -> io::Result<String> {
    let entry = name_table
        .get(name_off..)
        .ok_or_else(|| invalid("Invalid DXArchive name offset"))?;
    let header = entry
        .get(..4)
        .ok_or_else(|| invalid("Truncated DXArchive name entry"))?;
    let dword_len = usize::from(Le::read_u16(&header[..2]));
    let section_len = dword_len
        .checked_mul(4)
        .ok_or_else(|| invalid("DXArchive name length overflow"))?;
    let orig_start = 4usize
        .checked_add(section_len)
        .ok_or_else(|| invalid("DXArchive name offset overflow"))?;
    let orig_end = orig_start
        .checked_add(section_len)
        .ok_or_else(|| invalid("DXArchive name offset overflow"))?;
    let raw = entry
        .get(orig_start..orig_end)
        .ok_or_else(|| invalid("Truncated DXArchive name bytes"))?;
    let raw = raw.split(|&byte| byte == 0).next().unwrap_or(raw);
    let (decoded, _, _) = SHIFT_JIS.decode(raw);
    Ok(decoded.into_owned())
}

fn parse_bgm_members(file: &mut (impl Read + Seek)) -> io::Result<Vec<(String, Member)>> {
    let header = parse_header(file)?;
    file.seek(SeekFrom::Start(u64::from(header.head_start)))?;
    let mut table = vec![0u8; header.head_size as usize];
    file.read_exact(&mut table)?;
    decrypt(&mut table, u64::from(header.head_start));

    let name_table = &table[..header.file_table_off as usize];
    let file_table = &table[header.file_table_off as usize..header.dir_table_off as usize];
    let dir_table = &table[header.dir_table_off as usize..];

    let read_dir = |dir_off: usize| -> io::Result<(usize, usize)> {
        let entry = dir_table
            .get(dir_off..dir_off.checked_add(DXA_DIR_RECORD_SIZE).ok_or_else(|| invalid("DXArchive dir offset overflow"))?)
            .ok_or_else(|| invalid("Invalid DXArchive directory offset"))?;
        let file_count = Le::read_u32(&entry[8..12]) as usize;
        let file_rel_off = Le::read_u32(&entry[12..16]) as usize;
        Ok((file_count, file_rel_off))
    };

    let (root_count, root_files_off) = read_dir(0)?;
    let mut bgm_dir_off = None;
    for i in 0..root_count {
        let rec_off = root_files_off
            .checked_add(i.checked_mul(DXA_FILE_RECORD_SIZE).ok_or_else(|| invalid("DXArchive record offset overflow"))?)
            .ok_or_else(|| invalid("DXArchive record offset overflow"))?;
        let rec = file_table
            .get(rec_off..rec_off.checked_add(DXA_FILE_RECORD_SIZE).ok_or_else(|| invalid("DXArchive record offset overflow"))?)
            .ok_or_else(|| invalid("Invalid DXArchive file record"))?;
        let attr = Le::read_u32(&rec[4..8]);
        if attr & DXA_ATTR_DIRECTORY == 0 {
            continue;
        }
        let name = read_name(name_table, Le::read_u32(&rec[0..4]) as usize)?;
        if name.eq_ignore_ascii_case("BGM") {
            bgm_dir_off = Some(Le::read_u32(&rec[32..36]) as usize);
            break;
        }
    }

    let bgm_dir_off = bgm_dir_off.ok_or_else(|| invalid("Missing BGM directory in Sound.dat"))?;
    let (bgm_count, bgm_files_off) = read_dir(bgm_dir_off)?;
    let data_end = u64::from(header.head_start);
    let data_start = u64::from(header.data_start);

    let mut members = Vec::new();
    for i in 0..bgm_count {
        let rec_off = bgm_files_off
            .checked_add(i.checked_mul(DXA_FILE_RECORD_SIZE).ok_or_else(|| invalid("DXArchive record offset overflow"))?)
            .ok_or_else(|| invalid("DXArchive record offset overflow"))?;
        let rec = file_table
            .get(rec_off..rec_off.checked_add(DXA_FILE_RECORD_SIZE).ok_or_else(|| invalid("DXArchive record offset overflow"))?)
            .ok_or_else(|| invalid("Invalid DXArchive file record"))?;
        let attr = Le::read_u32(&rec[4..8]);
        if attr & DXA_ATTR_DIRECTORY != 0 {
            continue;
        }
        let name = read_name(name_table, Le::read_u32(&rec[0..4]) as usize)?;
        if !name.to_ascii_lowercase().ends_with(".ogg") {
            continue;
        }
        let data_off = u64::from(Le::read_u32(&rec[32..36]));
        let data_size = u64::from(Le::read_u32(&rec[36..40]));
        let press_size = Le::read_u32(&rec[40..44]);
        if press_size != DXA_UNCOMPRESSED {
            return Err(invalid("Compressed BGM entries in Sound.dat are unsupported"));
        }
        let offset = data_start
            .checked_add(data_off)
            .ok_or_else(|| invalid("DXArchive member offset overflow"))?;
        let end = offset
            .checked_add(data_size)
            .ok_or_else(|| invalid("DXArchive member size overflow"))?;
        if end > data_end {
            return Err(invalid("DXArchive member extends past data region"));
        }
        members.push((name, Member { offset, size: data_size }));
    }
    Ok(members)
}

pub(crate) fn load_tracks(path: &Path) -> io::Result<Vec<Track>> {
    let mut file = BufReader::new(File::open(path)?);
    let members = parse_bgm_members(&mut file)?;
    let mut tail = Vec::new();
    let mut tracks = Vec::new();

    for (name, member) in members {
        let info = archive_vorbis::inspect(member.open(&mut file)?, member.size, &mut tail)?;
        let lower = name.to_ascii_lowercase();
        let meta = TRACKS.iter().find(|meta| meta.file == lower);
        let points = meta
            .and_then(|meta| meta.loop_ms)
            .and_then(|ms| {
                let start = (ms * u64::from(info.rate)) / 1000;
                (start < info.frames).then_some((start, info.frames))
            });
        let mut track = Track::malice_eater(name, member, info, points)?;
        if let Some(meta) = meta {
            track.title = Some(meta.title.to_owned());
            track.commentary = meta.commentary.map(Arc::from);
            track.music_room_number = meta.number;
        }
        tracks.push(track);
    }

    if tracks.is_empty() {
        return Err(invalid("Sound.dat contains no BGM tracks"));
    }

    tracks.sort_by_cached_key(|track| {
        let lower = track.name.to_ascii_lowercase();
        let order = TRACKS.iter().position(|meta| meta.file == lower);
        (order.unwrap_or(usize::MAX), lower)
    });
    Ok(tracks)
}

pub(crate) fn open_source(
    path: &Path,
    member: Member,
    frames: u64,
    repeat: Option<u64>,
    frame: u64,
) -> io::Result<archive_vorbis::VorbisSource> {
    let file = File::open(path)?;
    let end = member
        .offset
        .checked_add(member.size)
        .ok_or_else(|| invalid("DXArchive member range overflow"))?;
    if file.metadata()?.len() < end {
        return Err(invalid(
            "Sound.dat changed since the tracks were loaded. Refresh the library.",
        ));
    }
    let reader = member.open(BufReader::new(file))?;
    archive_vorbis::VorbisSource::from_reader(reader, frames, repeat, frame)
}

struct TrackMeta {
    file: &'static str,
    title: &'static str,
    loop_ms: Option<u64>,
    number: Option<u16>,
    commentary: Option<&'static str>,
}

// Track titles, order, and composer commentary from Script/title/musicroom.lua.
// Loop points (milliseconds) from SetLoopPosSoundMem calls in Script/load.lua.
const TRACKS: &[TrackMeta] = &[
    TrackMeta {
        file: "00.ogg",
        title: "雪晶石",
        loop_ms: Some(0),
        number: Some(1),
        commentary: Some("雪晶石のタイトルテーマです。\n雪の降り積もる小さな村をイメージしています。一見静かに舞う雪も時に荒々しい表情を見せるものです。"),
    },
    TrackMeta {
        file: "01.ogg",
        title: "最果ての大地",
        loop_ms: Some(0),
        number: Some(2),
        commentary: Some("雪が深く積もる大地をイメージして作曲しました。個人的にヴァイオリンの音色からは冬の雰囲気を連想します。"),
    },
    TrackMeta {
        file: "02.ogg",
        title: "Sylph Step",
        loop_ms: Some(0),
        number: Some(3),
        commentary: Some("シルフィのテーマです。一面という事もあり、彼女は死んでも復活するようにしています。洞窟から遠いし悪霊の影響が小さかったんです。"),
    },
    TrackMeta {
        file: "03.ogg",
        title: "ムクロミチ",
        loop_ms: Some(0),
        number: Some(4),
        commentary: Some("このステージでは、雰囲気の切替えを特に意識してます。ちなみに大どくろは、結界使ったときに出てくる中の人が本体です。"),
    },
    TrackMeta {
        file: "04.ogg",
        title: "雪上の射手",
        loop_ms: Some(0),
        number: Some(5),
        commentary: Some("霜野与一のテーマです。彼は雪晶洞を守護する「雪守」という役職に任命されています。北封寮とは、所謂陰陽寮のようなものですね。"),
    },
    TrackMeta {
        file: "05.ogg",
        title: "蠱独宮サンクチュアリ",
        loop_ms: Some(67_669),
        number: Some(6),
        commentary: Some("雪晶洞に迷い込んだ虫達は、洞窟内部で\"悪意\"を喰らい巨大化します。立ち入り禁止の洞窟は、彼らにとっても聖域だったのかもしれない。"),
    },
    TrackMeta {
        file: "06.ogg",
        title: "Infected Quintet",
        loop_ms: Some(49_655),
        number: Some(7),
        commentary: Some("ヴェロニカ=ペルシアールのテーマです。悪霊とヴェロニカ、そしてラスボスの関係を思い浮かべながら書きました。悲しく、激しく。"),
    },
    TrackMeta {
        file: "07.ogg",
        title: "九泉に響く鬼哭",
        loop_ms: Some(0),
        number: Some(8),
        commentary: Some("じわじわと優しく首を絞めていくような雰囲気の曲を目指しました。物語の核心部分はもうすぐです。希望と絶望の渦巻く九泉へようこそ！！"),
    },
    TrackMeta {
        file: "08.ogg",
        title: "破られた誓い",
        loop_ms: Some(56_534),
        number: Some(9),
        commentary: Some("神前銀継のテーマです。雄大で力強く、それでいて物悲しい雰囲気を目指しました。物語は殺生石伝説など色々なものをモチーフにしてます。"),
    },
    TrackMeta {
        file: "09.ogg",
        title: "摂瘴堰 -MaliceEater-",
        loop_ms: Some(24_000),
        number: Some(10),
        commentary: Some("霜野晴庵戦のBGMです。風華送りのアレンジに全ボステーマを追加した構成になっています。弾幕との同期は想像力でカバーしよう!(ぉ"),
    },
    TrackMeta {
        file: "10.ogg",
        title: "風の行きつく果て",
        loop_ms: Some(0),
        number: Some(11),
        commentary: Some("最果ての大地のエンディング版です。小アイコンにもこっそり書かれていますが、今回は風がテーマになっていました。"),
    },
    TrackMeta {
        file: "11.ogg",
        title: "白魔の帳",
        loop_ms: Some(0),
        number: Some(12),
        commentary: Some("Aエンドに辿り着けなかったときに流れる曲です。結界を使って悪霊を退け、ボスが死なないよう気をつけましょう。"),
    },
    TrackMeta {
        file: "12.ogg",
        title: "明日の風",
        loop_ms: Some(0),
        number: Some(13),
        commentary: Some("スタッフロール曲です。この曲は私がAMで初めて書いた曲を再アレンジしたものです。奇しくも、AM在籍中最後の曲は最初の曲で締めることに。"),
    },
    TrackMeta {
        file: "13.ogg",
        title: "北風の志",
        loop_ms: Some(0),
        number: Some(14),
        commentary: Some("チュートリアル中のBGMです。最果ての大地をアレンジしました。\nなお、ストーリーの都合上ここでは主人公は出ません(ぉ"),
    },
    TrackMeta {
        file: "14.ogg",
        title: "風華送り",
        loop_ms: Some(0),
        number: Some(15),
        commentary: Some("チュートリアル最後の戦闘時に流れる曲です。戦闘がすぐ終わるので、かなり短いです。それにしてもこの青年、一体何者なんだ(棒読み"),
    },
    TrackMeta {
        file: "15.ogg",
        title: "昊天へ続く光風",
        loop_ms: Some(85_845),
        number: Some(16),
        commentary: Some("雪晶石EXでは、AMの先輩方の作品の二次創作をさせて頂きました。演出や音楽などを通して先輩方へのリスペクトが少しでも伝われば幸いです。"),
    },
    TrackMeta {
        file: "16.ogg",
        title: "九霄の神水",
        loop_ms: Some(6_486),
        number: Some(17),
        commentary: Some("高校時代に五月雨に触れたことで、同人ゲーム開発に興味を持ちました。\n先輩方の作品無しには雪晶石も生まれなかったかもしれません。"),
    },
    TrackMeta {
        file: "17.ogg",
        title: "蒼天の十字星",
        loop_ms: Some(49_655),
        number: Some(18),
        commentary: Some("私がAMに入ったのは先輩方の作品がきっかけでした。雪晶石も誰かの心に届くといいなと願いつつ、一度筆を置く事にします。それではまた。"),
    },
    TrackMeta {
        file: "pre.ogg",
        title: "Ending Prelude",
        loop_ms: None,
        number: None,
        commentary: None,
    },
    TrackMeta {
        file: "b.ogg",
        title: "Ending B",
        loop_ms: None,
        number: None,
        commentary: None,
    },
    TrackMeta {
        file: "b2.ogg",
        title: "Ending B (Part 2)",
        loop_ms: None,
        number: None,
        commentary: None,
    },
    TrackMeta {
        file: "c.ogg",
        title: "Ending C",
        loop_ms: None,
        number: None,
        commentary: None,
    },
    TrackMeta {
        file: "cc.ogg",
        title: "Ending C-",
        loop_ms: None,
        number: None,
        commentary: None,
    },
    TrackMeta {
        file: "sp.ogg",
        title: "Special",
        loop_ms: None,
        number: None,
        commentary: None,
    },
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn member_reader_decrypts_and_seeks_across_key_boundaries() {
        let offset = 7u64;
        let plain: Vec<u8> = (0u8..40).collect();
        let mut container = vec![0xEEu8; offset as usize + plain.len() + 10];
        container[offset as usize..offset as usize + plain.len()].copy_from_slice(&plain);
        decrypt(&mut container[offset as usize..offset as usize + plain.len()], offset);

        let member = Member {
            offset,
            size: plain.len() as u64,
        };
        let mut reader = member.open(Cursor::new(container)).unwrap();

        let mut head = [0u8; 15];
        reader.read_exact(&mut head).unwrap();
        assert_eq!(&head, &plain[..15]);

        assert_eq!(reader.seek(SeekFrom::Start(23)).unwrap(), 23);
        let mut mid = [0u8; 10];
        reader.read_exact(&mut mid).unwrap();
        assert_eq!(&mid, &plain[23..33]);

        assert_eq!(reader.seek(SeekFrom::Current(-20)).unwrap(), 13);
        let mut back = [0u8; 5];
        reader.read_exact(&mut back).unwrap();
        assert_eq!(&back, &plain[13..18]);

        assert_eq!(reader.seek(SeekFrom::End(-4)).unwrap(), 36);
        let mut tail = [0u8; 10];
        let n = reader.read(&mut tail).unwrap();
        assert_eq!(n, 4);
        assert_eq!(&tail[..4], &plain[36..40]);

        assert!(reader.seek(SeekFrom::Start(41)).is_err());
        assert!(reader.seek(SeekFrom::Current(-100)).is_err());
    }

    #[test]
    fn header_validation_rejects_invalid_and_non_dxa_archives() {
        // Too short.
        assert!(parse_header(&mut Cursor::new(vec![0u8; 10])).is_err());

        // Plain PBG-style header (like Seihou SOUND.DAT).
        let mut pbg = b"PBG\x1a".to_vec();
        pbg.resize(64, 0);
        assert!(parse_header(&mut Cursor::new(pbg)).is_err());

        // Valid magic/version but head_start + head_size != file_len.
        let mut bad = vec![0u8; 64];
        bad[..2].copy_from_slice(b"DX");
        Le::write_u16(&mut bad[2..4], DXA_VERSION);
        Le::write_u32(&mut bad[4..8], 16);
        Le::write_u32(&mut bad[8..12], 28);
        Le::write_u32(&mut bad[12..16], 32);
        Le::write_u32(&mut bad[16..20], 0);
        Le::write_u32(&mut bad[20..24], 0);
        decrypt(&mut bad, 0);
        assert!(parse_header(&mut Cursor::new(bad)).is_err());
    }

    #[test]
    fn metadata_table_has_complete_music_room_entries() {
        assert_eq!(TRACKS.len(), 24);
        for (i, meta) in TRACKS[..18].iter().enumerate() {
            assert_eq!(meta.file, format!("{i:02}.ogg"));
            assert!(!meta.title.is_empty());
            assert_eq!(meta.number, Some((i + 1) as u16));
            assert!(meta.commentary.is_some());
            assert!(meta.loop_ms.is_some());
        }
        for meta in &TRACKS[18..] {
            assert!(!meta.title.is_empty());
            assert!(meta.number.is_none());
            assert!(meta.loop_ms.is_none());
        }
    }

    #[test]
    #[ignore = "requires THBGM_TEST_MALICE_EATER pointing to the installed game folder"]
    fn installed_soundtrack() -> Result<(), Box<dyn std::error::Error>> {
        use crate::bgm::{find_bgm_archive, game_executable, scan_library, GameCategory, TrackSource};
        use crate::export::{Event, Format, Job, Options};
        use crate::player::{archive_playlist, PlaylistEntry};
        use rodio::Source;
        use std::num::NonZeroU32;
        use std::time::{Duration, SystemTime, UNIX_EPOCH};

        let outer = PathBuf::from(std::env::var_os("THBGM_TEST_MALICE_EATER").unwrap());
        let game = outer.join("雪晶石");
        let exe = game.join("雪晶石.exe");
        let archive = game.join("Sound.dat");

        for path in [&outer, &game, &exe, &archive] {
            assert_eq!(
                find_bgm_archive(path)?.as_deref(),
                Some(archive.as_path()),
                "find_bgm_archive failed for {}",
                path.display()
            );
        }

        let scan = scan_library(&outer)?;
        assert_eq!(scan.games, std::slice::from_ref(&game));
        assert_eq!(scan.categories.get(&game), Some(&GameCategory::Other));
        assert_eq!(scan.unavailable, 0);
        assert_eq!(game_executable(&game)?, Some(exe));

        let playlist = archive_playlist(&archive, None)?;
        assert_eq!(playlist.len(), 24);
        let expected_loops = [
            ("05.ogg", 67_669u64),
            ("06.ogg", 49_655),
            ("08.ogg", 56_534),
            ("09.ogg", 24_000),
            ("15.ogg", 85_845),
            ("16.ogg", 6_486),
            ("17.ogg", 49_655),
        ];

        for (index, entry) in playlist.iter().enumerate() {
            let PlaylistEntry::Archive { track, .. } = entry else {
                panic!("Expected archive track");
            };
            assert_eq!(track.name, TRACKS[index].file);
            assert!(track.title.is_some(), "missing title for {}", track.name);
            assert_eq!(
                entry.original_key().as_ref().map(|(g, _)| g.as_str()),
                Some(GAME_CODE)
            );
            if index < 18 {
                assert!(track.commentary.is_some(), "missing commentary for {}", track.name);
                assert_eq!(track.music_room_number, Some((index + 1) as u16));
                assert!(track.loop_frame().is_some(), "missing loop for {}", track.name);
                if let Some(&(_, ms)) = expected_loops.iter().find(|&&(f, _)| f == track.name) {
                    assert_eq!(
                        track.loop_frame(),
                        Some((ms * u64::from(track.sample_rate())) / 1000),
                        "loop frame mismatch for {}",
                        track.name
                    );
                }
            } else {
                assert!(track.loop_frame().is_none(), "unexpected loop for {}", track.name);
            }

            let mut beginning = TrackSource::open_at(&archive, track, false, 0)?;
            let channels = usize::from(beginning.channels());
            let rate = u64::from(beginning.sample_rate());
            let start_samples: Vec<_> = beginning.by_ref().take(8192).collect();
            assert_eq!(start_samples.len(), 8192, "early EOF for {}", track.name);
            assert!(
                start_samples.iter().any(|&s| s != 0),
                "silent opening for {}",
                track.name
            );

            let frame = (track.frames() / 2).min(5 * rate);
            let mut seek = TrackSource::open_at(&archive, track, false, frame)?;
            let skip = frame as usize * channels - 8192;
            let expected: Vec<_> = beginning.skip(skip).take(128).collect();
            assert_eq!(expected.len(), 128, "{}", track.name);
            assert!(
                seek.by_ref().take(128).eq(expected),
                "page seek differs from linear decode for {}",
                track.name
            );

            let last = track.frames() - 1;
            assert_eq!(
                TrackSource::open_at(&archive, track, false, last)?
                    .take(channels + 1)
                    .count(),
                channels,
                "incorrect end boundary for {}",
                track.name
            );

            if let Some(loop_frame) = track.loop_frame() {
                let mut looping = TrackSource::open_at(&archive, track, true, last)?;
                let mut restarted = TrackSource::open_at(&archive, track, false, loop_frame)?;
                let mut wrapped = vec![0i16; 128];
                for _ in 0..channels {
                    assert!(looping.next().is_some(), "early EOF before loop: {}", track.name);
                }
                for slot in &mut wrapped {
                    *slot = looping.next().expect("early EOF after loop");
                }
                let expected_restart: Vec<_> = restarted.by_ref().take(128).collect();
                assert_eq!(wrapped, expected_restart, "incorrect loop restart for {}", track.name);
            }
        }

        // Export 05.ogg (non-zero loop point) as WAV and verify exact frame count & sample rate.
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)?
            .as_nanos();
        let output = std::env::temp_dir().join(format!("thbgm-malice-{}-{unique}", std::process::id()));
        fs::create_dir(&output)?;
        let entry05 = &playlist[5];
        let PlaylistEntry::Archive { track: track05, .. } = entry05 else {
            unreachable!()
        };
        let job = Job::start(
            Arc::from([entry05.clone()]),
            output.clone(),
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
            if let Event::Finished(report) = job.events.recv_timeout(Duration::from_secs(30))? {
                break report;
            }
        };
        let wav = fs::read_dir(&output)?
            .next()
            .ok_or("missing exported WAV")??;
        let audio = hound::WavReader::open(wav.path())?;
        let duration = u64::from(audio.duration());
        let rate = audio.spec().sample_rate;
        drop(audio);
        let _ = fs::remove_dir_all(&output);
        assert_eq!(report.written, 1, "export errors: {:?}", report.errors);
        assert_eq!(duration, track05.frames());
        assert_eq!(rate, track05.sample_rate());
        Ok(())
    }
}
