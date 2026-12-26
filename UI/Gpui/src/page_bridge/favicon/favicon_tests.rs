/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Favicon decoding: every `Gfx::BitmapFormat`, dimension and size limits, alpha types, and shared-memory checks.

use std::io::Write;

use libipc_rust::create_anonymous_file;

use super::*;

fn memfd_with(bytes: &[u8]) -> OwnedFd {
    let mut file = std::fs::File::from(create_anonymous_file().expect("memfd_create succeeds"));
    file.write_all(bytes).expect("write succeeds");
    file.into()
}

#[test]
fn converts_multi_pixel_buffers_per_format() {
    let raw = [1, 2, 3, 4, 5, 6, 7, 8];
    let cases = [
        (BITMAP_FORMAT_BGRA8888, vec![1, 2, 3, 4, 5, 6, 7, 8]),
        (BITMAP_FORMAT_BGRX8888, vec![1, 2, 3, 255, 5, 6, 7, 255]),
        (BITMAP_FORMAT_RGBA8888, vec![3, 2, 1, 4, 7, 6, 5, 8]),
        (BITMAP_FORMAT_RGBX8888, vec![3, 2, 1, 255, 7, 6, 5, 255]),
    ];
    for (format, expected) in cases {
        let bitmap = convert_pixels_to_bgra(2, 1, format, &raw).unwrap();
        assert_eq!((bitmap.width, bitmap.height), (2, 1));
        assert_eq!(bitmap.bgra, expected, "format {format}");
    }
}

#[test]
fn rejects_bad_dimensions_formats_and_lengths() {
    assert!(matches!(
        convert_pixels_to_bgra(16, 0, BITMAP_FORMAT_BGRA8888, &[]),
        Err(FaviconError::InvalidDimensions { width: 16, height: 0 })
    ));
    assert!(matches!(
        convert_pixels_to_bgra(MAX_FAVICON_DIMENSION + 1, 1, BITMAP_FORMAT_BGRA8888, &[]),
        Err(FaviconError::InvalidDimensions { .. })
    ));
    assert!(matches!(
        convert_pixels_to_bgra(1, 1, 0, &[0; 4]),
        Err(FaviconError::UnsupportedFormat(0))
    ));
    assert!(matches!(
        convert_pixels_to_bgra(2, 2, BITMAP_FORMAT_BGRA8888, &[0; 12]),
        Err(FaviconError::BufferLengthMismatch {
            expected: 16,
            actual: 12
        })
    ));
    assert!(matches!(
        convert_pixels_to_bgra(1, 1, BITMAP_FORMAT_BGRA8888, &[0; 8]),
        Err(FaviconError::BufferLengthMismatch { expected: 4, actual: 8 })
    ));
}

#[test]
fn largest_allowed_favicon_fits_the_byte_limit() {
    let side = MAX_FAVICON_DIMENSION;
    let bytes = vec![0u8; (side * side * 4) as usize];
    assert!(bytes.len() <= MAX_FAVICON_BYTES);
    let bitmap = convert_pixels_to_bgra(side, side, BITMAP_FORMAT_RGBX8888, &bytes).unwrap();
    assert_eq!(bitmap.bgra.len(), bytes.len());
}

#[test]
fn decodes_from_shared_memory_with_both_alpha_types() {
    for alpha in [ALPHA_TYPE_PREMULTIPLIED, ALPHA_TYPE_UNPREMULTIPLIED] {
        let fd = memfd_with(&[9, 8, 7, 6]);
        let bitmap = decode_shareable_bitmap_to_favicon(fd, 1, 1, BITMAP_FORMAT_RGBA8888, alpha).unwrap();
        assert_eq!(bitmap.bgra, vec![7, 8, 9, 6]);
    }
}

#[test]
fn decode_accepts_a_backing_file_larger_than_the_bitmap() {
    let fd = memfd_with(&[1, 2, 3, 4, 0xee, 0xee]);
    let bitmap =
        decode_shareable_bitmap_to_favicon(fd, 1, 1, BITMAP_FORMAT_BGRA8888, ALPHA_TYPE_PREMULTIPLIED).unwrap();
    assert_eq!(bitmap.bgra, vec![1, 2, 3, 4]);
}

#[test]
fn decode_validates_before_reading_shared_memory() {
    let cases: [(i32, i32, u32, u32); 5] = [
        (-1, 1, BITMAP_FORMAT_BGRA8888, ALPHA_TYPE_PREMULTIPLIED),
        (1, 0, BITMAP_FORMAT_BGRA8888, ALPHA_TYPE_PREMULTIPLIED),
        (4096, 1, BITMAP_FORMAT_BGRA8888, ALPHA_TYPE_PREMULTIPLIED),
        (1, 1, 99, ALPHA_TYPE_PREMULTIPLIED),
        (1, 1, BITMAP_FORMAT_BGRA8888, 2),
    ];
    for (width, height, format, alpha) in cases {
        let result = decode_shareable_bitmap_to_favicon(memfd_with(&[0; 4]), width, height, format, alpha);
        assert!(
            !matches!(result, Ok(_) | Err(FaviconError::SharedMemory(_))),
            "{width}x{height} format {format} alpha {alpha}: {result:?}"
        );
    }
}

#[test]
fn decode_reports_a_short_backing_file_as_a_shared_memory_error() {
    let result = decode_shareable_bitmap_to_favicon(
        memfd_with(&[0; 4]),
        2,
        2,
        BITMAP_FORMAT_BGRA8888,
        ALPHA_TYPE_PREMULTIPLIED,
    );
    assert!(matches!(result, Err(FaviconError::SharedMemory(_))));
    let error = result.unwrap_err();
    assert!(std::error::Error::source(&error).is_some());
    assert!(error.to_string().starts_with("failed to read favicon shared memory"));
}

#[test]
fn read_shared_memory_enforces_limits_and_handles_empty_buffers() {
    let fd = memfd_with(&[1, 2, 3]);
    assert_eq!(read_shared_memory_fd(&fd, 0, 16).unwrap(), Vec::<u8>::new());
    assert_eq!(read_shared_memory_fd(&fd, 3, 16).unwrap(), vec![1, 2, 3]);
    assert_eq!(read_shared_memory_fd(&fd, 2, 16).unwrap(), vec![1, 2]);
    assert_eq!(
        read_shared_memory_fd(&fd, 17, 16).unwrap_err().kind(),
        io::ErrorKind::InvalidData,
        "claimed size above the cap"
    );
    assert_eq!(
        read_shared_memory_fd(&fd, 4, 16).unwrap_err().kind(),
        io::ErrorKind::InvalidData,
        "claimed size above the backing file"
    );
}

#[test]
fn error_messages_describe_the_failure() {
    assert_eq!(
        FaviconError::InvalidDimensions { width: 0, height: 5 }.to_string(),
        "invalid favicon dimensions: 0x5"
    );
    assert_eq!(
        FaviconError::UnsupportedFormat(9).to_string(),
        "unsupported favicon bitmap format: 9"
    );
    assert_eq!(
        FaviconError::InvalidAlphaType(7).to_string(),
        "invalid favicon alpha type: 7"
    );
    assert!(FaviconError::SizeOverflow.to_string().contains("overflow"));
    assert!(
        FaviconError::BufferLengthMismatch { expected: 4, actual: 2 }
            .to_string()
            .contains('4')
    );
}
