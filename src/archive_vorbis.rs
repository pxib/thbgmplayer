use crate::tasofro::Member;
use byteorder::{ByteOrder, LittleEndian as Le};
use lewton::audio::{read_audio_packet_generic, PreviousWindowRight};
use lewton::header::{read_header_ident, read_header_setup, IdentHeader, SetupHeader};
use lewton::samples::{Sample, Samples};
use ogg::{Packet, PacketReader};
use rodio::Source;
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::time::Duration;

pub(crate) struct Info {
    pub channels: u16,
    pub rate: u32,
    pub frames: u64,
}

pub(crate) fn inspect(
    mut reader: impl Read + Seek,
    size: u64,
    tail: &mut Vec<u8>,
) -> io::Result<Info> {
    let mut header = [0; 27];
    reader.read_exact(&mut header)?;
    if &header[..5] != b"OggS\0" || header[5] & 2 == 0 || header[26] == 0 {
        return Err(invalid("Missing Vorbis identification page"));
    }
    let serial = Le::read_u32(&header[14..]);
    reader.seek(SeekFrom::Current(i64::from(header[26])))?;
    let mut ident = [0; 30];
    reader.read_exact(&mut ident)?;
    let ident = read_header_ident(&ident).map_err(decode_error)?;
    if !(1..=2).contains(&ident.audio_channels) || ident.audio_sample_rate == 0 {
        return Err(invalid("Expected mono or stereo Vorbis audio"));
    }

    // The EOS granule gives the exact PCM length. Read at most one maximum
    // sized Ogg page, sharing the buffer across all tracks in the playlist.
    let mut window = 4096;
    let frames = loop {
        let length = size.min(window);
        reader.seek(SeekFrom::Start(size - length))?;
        tail.resize(length as usize, 0);
        reader.read_exact(tail)?;
        let found = tail.windows(27).rposition(|page| {
            &page[..5] == b"OggS\0" && page[5] & 4 != 0 && Le::read_u32(&page[14..]) == serial
        });
        if let Some(offset) = found {
            let count = usize::from(tail[offset + 26]);
            let table_end = offset + 27 + count;
            if let Some(lacing) = tail.get(offset + 27..table_end) {
                let size: usize = lacing.iter().map(|&length| usize::from(length)).sum();
                let granule = Le::read_u64(&tail[offset + 6..]);
                if table_end + size == tail.len() && granule > 0 && granule != u64::MAX {
                    break granule;
                }
            }
        }
        if length == size || window == 65307 {
            return Err(invalid("Missing Vorbis end-of-stream page"));
        }
        window = (window * 2).min(65307);
    };
    Ok(Info {
        channels: u16::from(ident.audio_channels),
        rate: ident.audio_sample_rate,
        frames,
    })
}

trait AudioReader: Read + Seek + Send {}
impl<T: Read + Seek + Send> AudioReader for T {}

type Packets = PacketReader<Box<dyn AudioReader>>;

struct DecodedPacket(Vec<Vec<f32>>);

impl Samples for DecodedPacket {
    fn num_samples(&self) -> usize {
        self.0[0].len()
    }

    fn truncate(&mut self, limit: usize) {
        for channel in &mut self.0 {
            channel.truncate(limit);
        }
    }

    fn from_floats(channels: Vec<Vec<f32>>) -> Self {
        Self(channels)
    }
}

struct PageAnchor {
    position: u64,
    decoded: u64,
    next_packet: DecodedPacket,
}

pub(crate) struct VorbisSource {
    packets: Packets,
    ident: IdentHeader,
    setup: SetupHeader,
    serial: u32,
    overlap: PreviousWindowRight,
    buffer: Vec<i16>,
    cursor: usize,
    position: u64,
    end: u64,
    repeat: Option<u64>,
    granule_offset: Option<i64>,
}

impl VorbisSource {
    pub fn open(
        path: &Path,
        member: Member,
        secondary: Option<&str>,
        frames: u64,
        repeat: Option<u64>,
        frame: u64,
    ) -> io::Result<Self> {
        let file = match secondary {
            Some(name) => File::open(path.with_file_name(name)),
            None => File::open(path),
        }?;
        if file.metadata()?.len() < member.offset + member.size {
            return Err(invalid(
                "The BGM archive changed since the tracks were loaded",
            ));
        }
        let reader = member.open(BufReader::new(file))?;
        Self::from_reader(reader, frames, repeat, frame)
    }

    pub(crate) fn from_reader(
        reader: impl Read + Seek + Send + 'static,
        frames: u64,
        repeat: Option<u64>,
        frame: u64,
    ) -> io::Result<Self> {
        let reader: Box<dyn AudioReader> = Box::new(reader);
        let mut packets = PacketReader::new(reader);
        let identification = packets.read_packet_expected().map_err(decode_error)?;
        let ident = read_header_ident(&identification.data).map_err(decode_error)?;
        let serial = identification.stream_serial();
        let comment = packets.read_packet_expected().map_err(decode_error)?;
        let setup = packets.read_packet_expected().map_err(decode_error)?;
        if comment.stream_serial() != serial
            || setup.stream_serial() != serial
            || !comment.data.starts_with(b"\x03vorbis")
            || !(1..=2).contains(&ident.audio_channels)
            || ident.audio_sample_rate == 0
        {
            return Err(invalid("Invalid Vorbis track headers"));
        }
        // Playback only needs the identification and setup packets. Keep any
        // audio packets sharing the setup page in the reader's queue.
        let setup = read_header_setup(
            &setup.data,
            ident.audio_channels,
            (ident.blocksize_0, ident.blocksize_1),
        )
        .map_err(decode_error)?;
        let mut source = Self {
            packets,
            ident,
            setup,
            serial,
            overlap: PreviousWindowRight::new(),
            buffer: Vec::new(),
            cursor: 0,
            position: 0,
            end: frames,
            repeat,
            granule_offset: None,
        };
        if frame != 0 {
            source.seek_frame(frame.min(frames))?;
        }
        Ok(source)
    }

    fn packet(&mut self) -> io::Result<Option<Packet>> {
        while let Some(packet) = self.packets.read_packet().map_err(decode_error)? {
            if packet.stream_serial() == self.serial
                && packet.data.first().is_some_and(|byte| byte & 1 == 0)
            {
                return Ok(Some(packet));
            }
        }
        Ok(None)
    }

    fn decode(&mut self, packet: &Packet) -> io::Result<DecodedPacket> {
        read_audio_packet_generic(&self.ident, &self.setup, &packet.data, &mut self.overlap)
            .map_err(decode_error)
    }

    fn buffer_packet(&mut self, packet: DecodedPacket, skip: usize) {
        self.buffer.clear();
        self.cursor = 0;
        match packet.0.as_slice() {
            [mono] => self
                .buffer
                .extend(mono[skip..].iter().copied().map(i16::from_float)),
            [left, right] => {
                self.buffer.reserve((left.len() - skip) * 2);
                self.buffer.extend(
                    left[skip..]
                        .iter()
                        .zip(&right[skip..])
                        .flat_map(|(&l, &r)| [i16::from_float(l), i16::from_float(r)]),
                );
            }
            _ => unreachable!("Vorbis headers restrict playback to mono or stereo"),
        }
    }

    fn page_end(&mut self) -> io::Result<Option<PageAnchor>> {
        let short = 1usize << self.ident.blocksize_0;
        let long = 1usize << self.ident.blocksize_1;
        let mut frames = 0;
        while let Some(packet) = self.packet()? {
            let count = self.decode(&packet)?.num_samples();
            frames += count as u64;
            if !packet.last_in_page() || count == 0 || packet.absgp_page() == u64::MAX {
                continue;
            }
            if packet.last_in_stream() {
                break;
            }
            if let Some(next) = self.packet()? {
                let next_packet = self.decode(&next)?;
                // Ogg timestamps are at window centers. Lewton joins packets
                // at the start of the overlap and carries the rest forward.
                let correction = if count > short / 2 && next_packet.num_samples() == short / 2 {
                    ((long - short) / 4) as u64
                } else {
                    0
                };
                return Ok(packet.absgp_page().checked_add(correction).map(|position| {
                    PageAnchor {
                        position,
                        decoded: frames,
                        next_packet,
                    }
                }));
            }
        }
        Ok(None)
    }

    fn seek_frame(&mut self, frame: u64) -> io::Result<()> {
        let channels = u64::from(self.channels());
        self.buffer.clear();
        self.cursor = 0;
        if frame == self.end {
            self.position = frame * channels;
            return Ok(());
        }

        // Start before the destination so a complete decoded page can prime
        // the overlap and give us an absolute position for the next packet.
        let preroll = 2 * u64::from(self.sample_rate());
        let mut cursor = 0;
        let mut next_packet = None;
        if frame > preroll {
            if self.granule_offset.is_none() {
                self.packets.seek_bytes(SeekFrom::Start(0))?;
                self.overlap = PreviousWindowRight::new();
                if let Some(anchor) = self.page_end()? {
                    self.granule_offset = i64::try_from(anchor.position)
                        .ok()
                        .map(|position| anchor.decoded as i64 - position);
                }
            }
            if let Some(offset) = self.granule_offset {
                if self
                    .packets
                    .seek_absgp(Some(self.serial), frame - preroll)
                    .unwrap_or(false)
                {
                    self.overlap = PreviousWindowRight::new();
                    if let Some(anchor) = self.page_end()? {
                        if let Some(position) = anchor
                            .position
                            .checked_add_signed(offset)
                            .filter(|&pos| pos <= frame)
                        {
                            cursor = position;
                            next_packet = Some(anchor.next_packet);
                        }
                    }
                }
            }
        }
        if next_packet.is_none() {
            self.packets.seek_bytes(SeekFrom::Start(0))?;
            self.overlap = PreviousWindowRight::new();
        }
        while cursor < frame || next_packet.is_some() {
            let decoded = if let Some(packet) = next_packet.take() {
                packet
            } else {
                let packet = self
                    .packet()?
                    .ok_or_else(|| invalid("Seek past Vorbis audio"))?;
                self.decode(&packet)?
            };
            let count = decoded.num_samples() as u64;
            if cursor + count > frame {
                self.buffer_packet(decoded, (frame - cursor) as usize);
                break;
            }
            cursor += count;
        }
        self.position = frame * channels;
        Ok(())
    }

    fn sample(&mut self) -> io::Result<Option<i16>> {
        let end = self.end * u64::from(self.channels());
        if self.position == end {
            let Some(frame) = self.repeat else {
                return Ok(None);
            };
            self.seek_frame(frame)?;
        }
        loop {
            if let Some(&sample) = self.buffer.get(self.cursor) {
                self.cursor += 1;
                self.position += 1;
                return Ok(Some(sample));
            }
            let Some(packet) = self.packet()? else {
                return Err(invalid("Unexpected end of Vorbis audio"));
            };
            let decoded = self.decode(&packet)?;
            self.buffer_packet(decoded, 0);
        }
    }
}

impl Iterator for VorbisSource {
    type Item = i16;

    fn next(&mut self) -> Option<i16> {
        match self.sample() {
            Ok(sample) => sample,
            Err(_) => {
                self.position = self.end * u64::from(self.channels());
                self.repeat = None;
                None
            }
        }
    }
}

impl Source for VorbisSource {
    fn current_frame_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> u16 {
        u16::from(self.ident.audio_channels)
    }
    fn sample_rate(&self) -> u32 {
        self.ident.audio_sample_rate
    }
    fn total_duration(&self) -> Option<Duration> {
        self.repeat
            .is_none()
            .then(|| Duration::from_secs_f64(self.end as f64 / f64::from(self.sample_rate())))
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn decode_error(error: impl std::error::Error + Send + Sync + 'static) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error)
}
