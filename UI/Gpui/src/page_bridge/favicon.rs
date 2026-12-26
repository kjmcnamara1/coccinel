/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Safe shared-memory reading and pixel-format conversion for `Gfx::ShareableBitmap` favicons.

use std::fmt;
use std::io;
use std::os::fd::{AsRawFd, OwnedFd};
use std::ptr::{self, NonNull};

use crate::contract::FaviconBitmap;

/// `Gfx::BitmapFormat` values matching `Libraries/LibGfx/Bitmap.h`.
pub const BITMAP_FORMAT_BGRX8888: u32 = 1;
pub const BITMAP_FORMAT_BGRA8888: u32 = 2;
pub const BITMAP_FORMAT_RGBX8888: u32 = 3;
pub const BITMAP_FORMAT_RGBA8888: u32 = 4;

/// `Gfx::AlphaType` values matching `Libraries/LibGfx/Color.h`.
pub const ALPHA_TYPE_PREMULTIPLIED: u32 = 0;
pub const ALPHA_TYPE_UNPREMULTIPLIED: u32 = 1;

/// Upper bound on accepted favicon width or height in pixels.
pub const MAX_FAVICON_DIMENSION: u32 = 2048;
/// Upper bound on accepted favicon raw pixel buffer size in bytes (16 MiB).
pub const MAX_FAVICON_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug)]
pub enum FaviconError {
    InvalidDimensions { width: i32, height: i32 },
    UnsupportedFormat(u32),
    InvalidAlphaType(u32),
    SizeOverflow,
    BufferLengthMismatch { expected: usize, actual: usize },
    SharedMemory(io::Error),
}

impl fmt::Display for FaviconError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidDimensions { width, height } => {
                write!(f, "invalid favicon dimensions: {width}x{height}")
            }
            Self::UnsupportedFormat(format) => write!(f, "unsupported favicon bitmap format: {format}"),
            Self::InvalidAlphaType(alpha_type) => write!(f, "invalid favicon alpha type: {alpha_type}"),
            Self::SizeOverflow => write!(f, "favicon buffer size overflow or limit exceeded"),
            Self::BufferLengthMismatch { expected, actual } => {
                write!(
                    f,
                    "favicon buffer length mismatch: expected {expected} bytes, got {actual}"
                )
            }
            Self::SharedMemory(error) => write!(f, "failed to read favicon shared memory: {error}"),
        }
    }
}

impl std::error::Error for FaviconError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::SharedMemory(error) => Some(error),
            _ => None,
        }
    }
}

struct MmapGuard {
    ptr: NonNull<u8>,
    len: usize,
}

impl MmapGuard {
    fn map_read_only(fd: &OwnedFd, len: usize) -> io::Result<Self> {
        // SAFETY: `fd` is a valid open file descriptor verified by `fstat` to hold at least `len > 0` bytes.
        let addr = unsafe {
            libc::mmap(
                ptr::null_mut(),
                len,
                libc::PROT_READ,
                libc::MAP_SHARED,
                fd.as_raw_fd(),
                0,
            )
        };
        if addr == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        let ptr = NonNull::new(addr.cast::<u8>()).ok_or_else(|| io::Error::other("mmap returned null pointer"))?;
        Ok(Self { ptr, len })
    }
}

impl Drop for MmapGuard {
    fn drop(&mut self) {
        // SAFETY: `self.ptr` and `self.len` come from a successful `mmap` call owned solely by this guard.
        unsafe {
            libc::munmap(self.ptr.as_ptr().cast::<libc::c_void>(), self.len);
        }
    }
}

/// Safely reads `claimed_size` bytes from an IPC shared-memory file descriptor using `mmap`.
///
/// Validates integer bounds, seals shrinking on Linux so the sender cannot truncate the backing store into `SIGBUS`,
/// checks `fstat` size against `claimed_size`, and copies out into an owned `Vec<u8>` without forming a slice into
/// potentially mutated shared memory.
pub(crate) fn read_shared_memory_fd(fd: &OwnedFd, claimed_size: u64, max_bytes: usize) -> io::Result<Vec<u8>> {
    let size = usize::try_from(claimed_size)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "shared memory size overflows usize"))?;
    if size > max_bytes || size > isize::MAX as usize {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "shared memory size exceeds safety limit",
        ));
    }
    if size == 0 {
        return Ok(Vec::new());
    }

    let raw_fd = fd.as_raw_fd();
    #[cfg(target_os = "linux")]
    {
        // SAFETY: `F_GET_SEALS` only inspects seals on the open file descriptor.
        let seals = unsafe { libc::fcntl(raw_fd, libc::F_GET_SEALS) };
        if seals < 0 {
            return Err(io::Error::last_os_error());
        }
        if (seals & libc::F_SEAL_SHRINK) == 0 {
            // SAFETY: `F_ADD_SEALS` only adds `F_SEAL_SHRINK` to prevent concurrent truncation.
            if unsafe { libc::fcntl(raw_fd, libc::F_ADD_SEALS, libc::F_SEAL_SHRINK) } < 0 {
                return Err(io::Error::last_os_error());
            }
        }
    }

    // SAFETY: A zeroed `libc::stat` is valid for `fstat` to overwrite.
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: `raw_fd` is owned and valid for the duration of the call.
    if unsafe { libc::fstat(raw_fd, &raw mut stat) } < 0 {
        return Err(io::Error::last_os_error());
    }
    let backing_size = u64::try_from(stat.st_size).unwrap_or(0);
    if backing_size < claimed_size {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "shared memory backing file is smaller than claimed size",
        ));
    }

    let guard = MmapGuard::map_read_only(fd, size)?;
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(size)
        .map_err(|_| io::Error::from(io::ErrorKind::OutOfMemory))?;
    // SAFETY: `guard.ptr` is mapped read-only for `size` bytes and `bytes` is a distinct allocation with capacity
    // `size`. We avoid constructing a Rust slice over shared memory to prevent UB if another process mutates it.
    unsafe {
        ptr::copy_nonoverlapping(guard.ptr.as_ptr(), bytes.as_mut_ptr(), size);
        bytes.set_len(size);
    }
    drop(guard);
    Ok(bytes)
}

/// Validates and converts raw 32-bit pixels in one of `Gfx::BitmapFormat`'s layouts into a `FaviconBitmap` (BGRA8888).
pub fn convert_pixels_to_bgra(width: u32, height: u32, format: u32, raw: &[u8]) -> Result<FaviconBitmap, FaviconError> {
    if width == 0 || height == 0 || width > MAX_FAVICON_DIMENSION || height > MAX_FAVICON_DIMENSION {
        return Err(FaviconError::InvalidDimensions {
            width: i32::try_from(width).unwrap_or(i32::MAX),
            height: i32::try_from(height).unwrap_or(i32::MAX),
        });
    }
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .filter(|&bytes| bytes <= MAX_FAVICON_BYTES)
        .ok_or(FaviconError::SizeOverflow)?;
    if raw.len() != expected {
        return Err(FaviconError::BufferLengthMismatch {
            expected,
            actual: raw.len(),
        });
    }

    let bgra = match format {
        BITMAP_FORMAT_BGRA8888 => raw.to_vec(),
        BITMAP_FORMAT_BGRX8888 => {
            let mut out = raw.to_vec();
            for pixel in out.as_chunks_mut::<4>().0 {
                pixel[3] = 0xff;
            }
            out
        }
        BITMAP_FORMAT_RGBA8888 => {
            let mut out = Vec::with_capacity(expected);
            for pixel in raw.as_chunks::<4>().0 {
                out.extend_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
            }
            out
        }
        BITMAP_FORMAT_RGBX8888 => {
            let mut out = Vec::with_capacity(expected);
            for pixel in raw.as_chunks::<4>().0 {
                out.extend_from_slice(&[pixel[2], pixel[1], pixel[0], 0xff]);
            }
            out
        }
        other => return Err(FaviconError::UnsupportedFormat(other)),
    };

    Ok(FaviconBitmap { width, height, bgra })
}

/// Decodes a `Gfx::ShareableBitmap` shared-memory descriptor safely into a `FaviconBitmap` in BGRA8888 pixel order.
pub fn decode_shareable_bitmap_to_favicon(
    fd: OwnedFd,
    width: i32,
    height: i32,
    format: u32,
    alpha_type: u32,
) -> Result<FaviconBitmap, FaviconError> {
    if width <= 0 || height <= 0 {
        return Err(FaviconError::InvalidDimensions { width, height });
    }
    let width_u32 = width as u32;
    let height_u32 = height as u32;
    if width_u32 > MAX_FAVICON_DIMENSION || height_u32 > MAX_FAVICON_DIMENSION {
        return Err(FaviconError::InvalidDimensions { width, height });
    }
    if !matches!(
        format,
        BITMAP_FORMAT_BGRX8888 | BITMAP_FORMAT_BGRA8888 | BITMAP_FORMAT_RGBX8888 | BITMAP_FORMAT_RGBA8888
    ) {
        return Err(FaviconError::UnsupportedFormat(format));
    }
    if !matches!(alpha_type, ALPHA_TYPE_PREMULTIPLIED | ALPHA_TYPE_UNPREMULTIPLIED) {
        return Err(FaviconError::InvalidAlphaType(alpha_type));
    }
    let byte_len = u64::from(width_u32)
        .checked_mul(u64::from(height_u32))
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or(FaviconError::SizeOverflow)?;
    if byte_len > MAX_FAVICON_BYTES as u64 {
        return Err(FaviconError::SizeOverflow);
    }

    let raw = read_shared_memory_fd(&fd, byte_len, MAX_FAVICON_BYTES).map_err(FaviconError::SharedMemory)?;
    convert_pixels_to_bgra(width_u32, height_u32, format, &raw)
}

#[cfg(test)]
mod favicon_tests;

#[cfg(test)]
mod tests {
    use std::io::Write;

    use libipc_rust::create_anonymous_file;

    use super::*;

    fn memfd_with(bytes: &[u8]) -> OwnedFd {
        let mut file = std::fs::File::from(create_anonymous_file().expect("memfd_create succeeds"));
        file.write_all(bytes).expect("write succeeds");
        file.into()
    }

    #[test]
    fn converts_all_supported_pixel_formats_to_bgra() {
        let bgra_src = [10, 20, 30, 128];
        let bgra = convert_pixels_to_bgra(1, 1, BITMAP_FORMAT_BGRA8888, &bgra_src).unwrap();
        assert_eq!(bgra.bgra, vec![10, 20, 30, 128]);

        let bgrx_src = [10, 20, 30, 0];
        let bgrx = convert_pixels_to_bgra(1, 1, BITMAP_FORMAT_BGRX8888, &bgrx_src).unwrap();
        assert_eq!(bgrx.bgra, vec![10, 20, 30, 255]);

        let rgba_src = [30, 20, 10, 200];
        let rgba = convert_pixels_to_bgra(1, 1, BITMAP_FORMAT_RGBA8888, &rgba_src).unwrap();
        assert_eq!(rgba.bgra, vec![10, 20, 30, 200]);

        let rgbx_src = [30, 20, 10, 0];
        let rgbx = convert_pixels_to_bgra(1, 1, BITMAP_FORMAT_RGBX8888, &rgbx_src).unwrap();
        assert_eq!(rgbx.bgra, vec![10, 20, 30, 255]);
    }

    #[test]
    fn rejects_invalid_dimensions_formats_and_lengths() {
        assert!(matches!(
            convert_pixels_to_bgra(0, 16, BITMAP_FORMAT_BGRA8888, &[]),
            Err(FaviconError::InvalidDimensions { .. })
        ));
        assert!(matches!(
            convert_pixels_to_bgra(MAX_FAVICON_DIMENSION + 1, 1, BITMAP_FORMAT_BGRA8888, &[]),
            Err(FaviconError::InvalidDimensions { .. })
        ));
        assert!(matches!(
            convert_pixels_to_bgra(1, 1, 99, &[0, 0, 0, 0]),
            Err(FaviconError::UnsupportedFormat(99))
        ));
        assert!(matches!(
            convert_pixels_to_bgra(2, 1, BITMAP_FORMAT_BGRA8888, &[0, 0, 0, 0]),
            Err(FaviconError::BufferLengthMismatch { expected: 8, actual: 4 })
        ));
    }

    #[test]
    fn reads_shared_memory_fd_and_rejects_short_backing_file() {
        let pixels = [1u8, 2, 3, 255, 4, 5, 6, 128];
        let fd = memfd_with(&pixels);
        let favicon =
            decode_shareable_bitmap_to_favicon(fd, 2, 1, BITMAP_FORMAT_BGRA8888, ALPHA_TYPE_PREMULTIPLIED).unwrap();
        assert_eq!((favicon.width, favicon.height), (2, 1));
        assert_eq!(favicon.bgra, pixels);

        let short_fd = memfd_with(&[1, 2, 3, 4]);
        assert!(matches!(
            decode_shareable_bitmap_to_favicon(short_fd, 2, 1, BITMAP_FORMAT_BGRA8888, ALPHA_TYPE_PREMULTIPLIED),
            Err(FaviconError::SharedMemory(_))
        ));

        let bad_alpha = memfd_with(&[1, 2, 3, 4]);
        assert!(matches!(
            decode_shareable_bitmap_to_favicon(bad_alpha, 1, 1, BITMAP_FORMAT_BGRA8888, 7),
            Err(FaviconError::InvalidAlphaType(7))
        ));
    }
}
