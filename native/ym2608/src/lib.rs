//! One independent, statically linked ymfm YM2608 per render.
use std::{ffi::c_void, io, ptr::NonNull};

unsafe extern "C" {
    fn opna_create() -> *mut c_void;
    fn opna_destroy(chip: *mut c_void);
    fn opna_write(chip: *mut c_void, reg: u16, value: u8);
    fn opna_key_on(chip: *mut c_void, value: u8);
    fn opna_render(chip: *mut c_void, out: *mut f32, frames: u32);
}

pub struct Chip(NonNull<c_void>);

impl Chip {
    pub fn new() -> io::Result<Self> {
        // SAFETY: the bridge returns a fresh instance or null on failure.
        NonNull::new(unsafe { opna_create() })
            .map(Self)
            .ok_or_else(|| io::Error::other("YM2608 allocation failed"))
    }

    pub fn write(&mut self, reg: u16, value: u8) {
        // SAFETY: the chip is exclusively owned until Drop.
        unsafe { opna_write(self.0.as_ptr(), reg, value) }
    }

    /// Queue one combined key-on per channel after clocking the key-offs.
    pub fn key_on(&mut self, value: u8) {
        // SAFETY: the bridge copies the byte into this live chip's bounded queue.
        unsafe { opna_key_on(self.0.as_ptr(), value) }
    }

    /// Add stereo output to the existing 44.1 kHz mix.
    pub fn mix(&mut self, frames: &mut [[f32; 2]]) {
        // SAFETY: each frame contains exactly two adjacent floats. The bridge
        // adds to the provided slice synchronously without keeping a pointer.
        unsafe {
            opna_render(
                self.0.as_ptr(),
                frames.as_mut_ptr().cast(),
                frames.len().try_into().unwrap(),
            )
        }
    }
}

impl Drop for Chip {
    fn drop(&mut self) {
        // SAFETY: the only owner frees the instance created by opna_create.
        unsafe { opna_destroy(self.0.as_ptr()) }
    }
}
