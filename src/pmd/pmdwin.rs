use super::{Timing, CHUNK_FRAMES, RATE};
use crate::pc98::Score;
use std::ffi::{c_char, c_void};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::{env, io};
use windows::core::{GUID, HRESULT, PCSTR, PCWSTR};
use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::Globalization::{WideCharToMultiByte, CP_ACP, WC_NO_BEST_FIT_CHARS};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
    LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
};

struct Library(HMODULE);

impl Drop for Library {
    fn drop(&mut self) {
        unsafe {
            let _ = FreeLibrary(self.0);
        }
    }
}

// IFMPMD as declared by PMDWin 0.52 in pcmmusdriver.h. Each worker owns
// an instance, created through the DLL factory without COM registration.
#[repr(C)]
struct DriverVtable {
    query_interface: usize,
    add_ref: usize,
    release: unsafe extern "system" fn(NonNull<Driver>) -> u32,
    init: unsafe extern "system" fn(NonNull<Driver>, *mut c_char) -> bool,
    music_load: usize,
    music_load2: unsafe extern "system" fn(NonNull<Driver>, *mut u8, i32) -> i32,
    getmusicfilename: usize,
    music_start: unsafe extern "system" fn(NonNull<Driver>),
    music_stop: usize,
    getloopcount: unsafe extern "system" fn(NonNull<Driver>) -> i32,
    getlength: usize,
    getpos: usize,
    setpos: usize,
    getpcmdata: unsafe extern "system" fn(NonNull<Driver>, *mut i16, i32),
    loadrhythmsample: usize,
    setpcmdir: usize,
    setpcmrate: unsafe extern "system" fn(NonNull<Driver>, i32),
}

#[repr(C)]
struct Driver {
    vtable: *const DriverVtable,
}

struct Decoder {
    driver: NonNull<Driver>,
    _library: Library,
}

impl Decoder {
    fn vtable(&self) -> &DriverVtable {
        unsafe { &*self.driver.as_ref().vtable }
    }

    fn pcm(&self, block: &mut [i16]) -> i32 {
        unsafe {
            (self.vtable().getpcmdata)(self.driver, block.as_mut_ptr(), (block.len() / 2) as i32);
            (self.vtable().getloopcount)(self.driver)
        }
    }

    fn load(&self, score: &[u8]) -> io::Result<()> {
        let mut score = score.to_vec();
        let length =
            i32::try_from(score.len()).map_err(|_| io::Error::other("PMD score is too large"))?;
        let api = self.vtable();
        let result = unsafe { (api.music_load2)(self.driver, score.as_mut_ptr(), length) };
        if result != 0 {
            return Err(io::Error::other(format!(
                "PMDWin could not load this score (code {result})."
            )));
        }
        unsafe {
            (api.music_start)(self.driver);
        }
        Ok(())
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        unsafe {
            (self.vtable().release)(self.driver);
        }
    }
}

fn ansi_path(path: &Path) -> io::Result<Vec<u8>> {
    let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut encoded = vec![0u8; wide.len() * 4];
    let mut replaced = false.into();
    let length = unsafe {
        WideCharToMultiByte(
            CP_ACP,
            WC_NO_BEST_FIT_CHARS,
            &wide,
            Some(&mut encoded),
            PCSTR::null(),
            Some(&mut replaced),
        )
    };
    if length <= 0 || replaced.as_bool() || length >= 240 {
        return Err(io::Error::other(
            "PMDWin requires shorter paths in the Windows system code page.",
        ));
    }

    encoded.truncate(length as usize);
    Ok(encoded)
}

#[derive(PartialEq, Eq)]
struct AvailabilityCache {
    path: PathBuf,
    len: u64,
    modified: Option<std::time::SystemTime>,
    available: bool,
}

pub(super) fn available() -> bool {
    static CACHE: parking_lot::Mutex<Option<AvailabilityCache>> = parking_lot::const_mutex(None);

    let Ok(path) = dll_path() else {
        return false;
    };
    let Ok(metadata) = std::fs::metadata(&path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    let key = (
        path.clone(),
        metadata.len(),
        metadata.modified().ok(),
    );
    {
        let cached = CACHE.lock();
        if let Some(entry) = cached.as_ref() {
            if (&entry.path, entry.len, entry.modified) == (&key.0, key.1, key.2) {
                return entry.available;
            }
        }
    }
    let available = create_at(&path).is_ok();
    *CACHE.lock() = Some(AvailabilityCache {
        path: key.0,
        len: key.1,
        modified: key.2,
        available,
    });
    available
}

fn dll_path() -> io::Result<PathBuf> {
    match env::var_os("THBGM_PMDWIN_DLL") {
        Some(path) => std::path::absolute(PathBuf::from(path)),
        None => Ok(env::current_exe()?.with_file_name("PMDWin.dll")),
    }
}

fn create() -> io::Result<Decoder> {
    create_at(&dll_path()?)
}

fn create_at(path: &Path) -> io::Result<Decoder> {
    if !path.is_file() {
        return Err(io::Error::new(io::ErrorKind::NotFound,
            "Install the matching PMDWin 0.52 DLL beside THBGM or set THBGM_PMDWIN_DLL to its path."));
    }
    let wide_path: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    let library = Library(
        unsafe {
            LoadLibraryExW(
                PCWSTR(wide_path.as_ptr()),
                None,
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
            )
        }
        .map_err(|error| {
            io::Error::other(format!(
                "Could not load PMDWin at {} ({error})",
                path.display()
            ))
        })?,
    );
    let decoder = unsafe {
        let factory = GetProcAddress(library.0, PCSTR(c"pmd_CoCreateInstance".as_ptr().cast()))
            .ok_or_else(|| io::Error::other("PMDWin has no instance factory"))?;
        let factory: unsafe extern "system" fn(
            &GUID,
            *mut c_void,
            u32,
            &GUID,
            *mut *mut Driver,
        ) -> HRESULT = std::mem::transmute(factory);
        let class = GUID::from_u128(0x97C7C3F0_35D8_4304_8C1B_AA926E7AEC5C);
        let interface = GUID::from_u128(0x81977D60_9496_4F20_A3BB_19B19943DA6D);
        let mut driver = std::ptr::null_mut();
        factory(&class, std::ptr::null_mut(), 1, &interface, &mut driver).ok()?;
        let driver =
            NonNull::new(driver).ok_or_else(|| io::Error::other("PMDWin returned no decoder"))?;
        Decoder {
            driver,
            _library: library,
        }
    };
    Ok(decoder)
}

fn open(samples_dir: &Path) -> io::Result<Decoder> {
    let mut directory = ansi_path(samples_dir)?;
    let decoder = create()?;
    let driver = decoder.driver;
    let api = decoder.vtable();
    unsafe {
        if !(api.init)(driver, directory.as_mut_ptr().cast()) {
            return Err(io::Error::other(
                "PMDWin could not initialize the YM2608 rhythm samples.",
            ));
        }
        (api.setpcmrate)(driver, RATE as i32);
    }
    Ok(decoder)
}

pub(super) fn stream(
    score: &Score,
    samples_dir: &Path,
    mut write: impl FnMut(&[i16]) -> io::Result<()>,
) -> io::Result<Timing> {
    let decoder = open(samples_dir)?;
    decoder.load(&score.data)?;
    // PMDWin reports a loop only after returning the first frame of the
    // next pass. Count to the second wrap to find the loop start. Keep
    // checking cancellation via the writer while discarding that pass.
    let mut block = [0; CHUNK_FRAMES * 2];
    let mut end = None;
    let mut used = 0;
    for frame in 0..u64::from(RATE) * 60 * 15 {
        let count = decoder.pcm(&mut block[used..used + 2]);
        if count < 0 {
            if end.is_none() {
                write(&block[..used + 2])?;
            }
            return Ok(Timing {
                frames: end.unwrap_or(frame + 1),
                loop_frame: None,
            });
        }
        if let Some(first) = end {
            if count >= 2 {
                return Ok(Timing {
                    frames: first,
                    loop_frame: Some(first.saturating_sub(frame - first)),
                });
            }
            if frame % CHUNK_FRAMES as u64 == 0 {
                write(&[])?;
            }
        } else if count == 1 {
            if used != 0 {
                write(&block[..used])?;
            }
            used = 0;
            end = Some(frame);
        } else {
            used += 2;
            if used == block.len() {
                write(&block)?;
                used = 0;
            }
        }
    }
    Err(io::Error::other(
        "PMDWin did not finish rendering the score",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_missing_or_incompatible_dll() {
        let exe = env::current_exe().unwrap();
        assert!(create_at(&exe.join("missing.dll")).is_err());
        assert!(create_at(&exe).is_err());
    }
}
