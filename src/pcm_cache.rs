use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::sync::atomic::{AtomicU64, Ordering};

pub(crate) const MEMORY_BYTES: usize = 64 * 1024;

pub(crate) struct PcmCache {
    // Keep startup audio in memory and spill the rest to retain random access.
    head: Vec<u8>,
    tail: Option<File>,
    memory_limit: usize,
}

impl Default for PcmCache {
    fn default() -> Self {
        Self {
            head: Vec::new(),
            tail: None,
            memory_limit: MEMORY_BYTES,
        }
    }
}

impl PcmCache {
    pub(crate) fn with_spill(bytes: usize) -> io::Result<Self> {
        let mut cache = Self::default();
        if bytes > MEMORY_BYTES {
            cache.tail = Some(Self::open_tail()?);
        }
        Ok(cache)
    }

    pub(crate) fn for_loop(bytes: usize) -> Self {
        // Open the spill file before playback, with an in-memory fallback.
        Self::with_spill(bytes).unwrap_or_else(|_| Self {
            memory_limit: usize::MAX,
            ..Self::default()
        })
    }

    #[cfg(test)]
    pub(crate) fn resident_bytes(&self) -> usize {
        self.head.len()
    }

    #[cfg(test)]
    pub(crate) fn spilled_bytes(&self) -> u64 {
        self.tail.as_ref().unwrap().metadata().unwrap().len()
    }

    pub(crate) fn write(&mut self, offset: usize, bytes: &[u8]) -> io::Result<()> {
        let head = self.memory_limit.saturating_sub(offset).min(bytes.len());
        self.head.extend_from_slice(&bytes[..head]);
        if head < bytes.len() {
            if self.tail.is_none() {
                self.tail = Some(Self::open_tail()?);
            }
            let tail = self.tail.as_mut().unwrap();
            tail.seek(SeekFrom::Start((offset + head - self.memory_limit) as u64))?;
            tail.write_all(&bytes[head..])?;
        }
        Ok(())
    }

    pub(crate) fn read(&mut self, offset: usize, bytes: &mut [u8]) -> io::Result<()> {
        let head = self.memory_limit.saturating_sub(offset).min(bytes.len());
        if head != 0 {
            bytes[..head].copy_from_slice(&self.head[offset..offset + head]);
        }
        if head < bytes.len() {
            let tail = self.tail.as_mut().ok_or(io::ErrorKind::UnexpectedEof)?;
            tail.seek(SeekFrom::Start((offset + head - self.memory_limit) as u64))?;
            tail.read_exact(&mut bytes[head..])?;
        }
        Ok(())
    }

    fn open_tail() -> io::Result<File> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mut options = OpenOptions::new();
        options.read(true).write(true).create_new(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows::Win32::Storage::FileSystem::FILE_FLAG_DELETE_ON_CLOSE;
            options.custom_flags(FILE_FLAG_DELETE_ON_CLOSE.0);
        }
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("thbgm-{}-{id}.pcm", std::process::id()));
            match options.open(&path) {
                Ok(file) => {
                    #[cfg(not(windows))]
                    std::fs::remove_file(path)?;
                    return Ok(file);
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
    }
}
