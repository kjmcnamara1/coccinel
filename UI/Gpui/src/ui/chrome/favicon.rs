/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Favicon conversion from BGRA8888 bitmaps to GPUI `RenderImage` and monogram badge rendering.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, Weak};

use gpui::prelude::*;
use gpui::{AnyElement, FontWeight, Image, ImageFormat, ObjectFit, RenderImage, SvgRenderer, div, img, px};

use super::BuiltinView;
use crate::contract::{FaviconBitmap, ResolvedTheme};
use crate::ui::theme::{blend_colors, color, color_with_alpha, with_alpha_u32};

thread_local! {
    static BUILTIN_ICON_CACHE: RefCell<HashMap<(u8, u32), Arc<RenderImage>>> = RefCell::new(HashMap::new());
    static CHEVRON_ICON_CACHE: RefCell<HashMap<(bool, u32), Arc<RenderImage>>> = RefCell::new(HashMap::new());
    static GRAYSCALE_FAVICON_CACHE: RefCell<HashMap<usize, (Weak<RenderImage>, Arc<RenderImage>)>> =
        RefCell::new(HashMap::new());
}

/// Caches the grayscale render image for an unloaded tab, keyed by the live color `Arc<RenderImage>`.
fn cached_grayscale_image(color_img: &Arc<RenderImage>, favicon: &FaviconBitmap) -> Option<Arc<RenderImage>> {
    let key = Arc::as_ptr(color_img) as usize;
    let weak = Arc::downgrade(color_img);
    if let Some(gray) = GRAYSCALE_FAVICON_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        cache.retain(|_, (entry_weak, _)| entry_weak.strong_count() > 0);
        cache
            .get(&key)
            .filter(|(entry_weak, _)| entry_weak.ptr_eq(&weak))
            .map(|(_, gray)| gray.clone())
    }) {
        return Some(gray);
    }
    let gray = convert_favicon_to_render_image(&grayscale_favicon(favicon))?;
    GRAYSCALE_FAVICON_CACHE.with(|cache| {
        cache.borrow_mut().insert(key, (weak, gray.clone()));
    });
    Some(gray)
}

/// Converts a BGRA8888 favicon bitmap to grayscale in place while preserving alpha.
fn grayscale_favicon(favicon: &FaviconBitmap) -> FaviconBitmap {
    let mut bgra = favicon.bgra.clone();
    for pixel in bgra.as_chunks_mut::<4>().0 {
        let b = f32::from(pixel[0]);
        let g = f32::from(pixel[1]);
        let r = f32::from(pixel[2]);
        let luma = (0.299 * r + 0.587 * g + 0.114 * b).round().clamp(0.0, 255.0) as u8;
        pixel[0] = luma;
        pixel[1] = luma;
        pixel[2] = luma;
    }
    FaviconBitmap {
        width: favicon.width,
        height: favicon.height,
        bgra,
    }
}

fn builtin_icon_key(view: BuiltinView) -> u8 {
    match view {
        BuiltinView::Settings => 0,
        BuiltinView::History => 1,
        BuiltinView::Bookmarks => 2,
        BuiltinView::Downloads => 3,
        BuiltinView::KeyMap => 4,
        BuiltinView::Help => 5,
        BuiltinView::Plugins => 6,
        BuiltinView::Messages => 7,
        BuiltinView::Version => 8,
        BuiltinView::About => 9,
    }
}

fn builtin_icon_image(view: BuiltinView, fg_rgba: u32) -> Option<Arc<RenderImage>> {
    let key = (builtin_icon_key(view), fg_rgba);
    if let Some(image) = BUILTIN_ICON_CACHE.with(|cache| cache.borrow().get(&key).cloned()) {
        return Some(image);
    }
    let hex = format!("#{:06x}", fg_rgba >> 8);
    let svg = view.icon_svg().replace("currentColor", &hex);
    let image = Image::from_bytes(ImageFormat::Svg, svg.into_bytes());
    let svg_renderer = SvgRenderer::new(Arc::new(()));
    let rendered = image.to_image_data(svg_renderer).ok()?;
    BUILTIN_ICON_CACHE.with(|cache| cache.borrow_mut().insert(key, rendered.clone()));
    Some(rendered)
}

/// Renders a cached crisp SVG chevron pointing down when expanded or right when collapsed.
pub(super) fn render_chevron_icon(expanded: bool, fg_rgba: u32, size: f32) -> AnyElement {
    let key = (expanded, fg_rgba);
    let image = CHEVRON_ICON_CACHE
        .with(|cache| cache.borrow().get(&key).cloned())
        .or_else(|| {
            let hex = format!("#{:06x}", fg_rgba >> 8);
            let points = if expanded { "6 9 12 15 18 9" } else { "9 6 15 12 9 18" };
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="{hex}" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round"><polyline points="{points}"/></svg>"#
            );
            let img_data = Image::from_bytes(ImageFormat::Svg, svg.into_bytes());
            let svg_renderer = SvgRenderer::new(Arc::new(()));
            let rendered = img_data.to_image_data(svg_renderer).ok()?;
            CHEVRON_ICON_CACHE.with(|cache| cache.borrow_mut().insert(key, rendered.clone()));
            Some(rendered)
        });
    match image {
        Some(rendered) => div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(size))
            .child(img(rendered).size(px(size)).object_fit(ObjectFit::Contain))
            .into_any_element(),
        None => div()
            .flex_none()
            .text_size(px(size))
            .text_color(color(fg_rgba))
            .child(if expanded { "⌄" } else { "›" })
            .into_any_element(),
    }
}

const MAX_FAVICON_DIMENSION: u32 = 4096;
const MAX_DEFLATE_BLOCK: usize = 65_535;
const PNG_SIGNATURE: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];

/// Converts a BGRA8888 `FaviconBitmap` into a GPUI `RenderImage`.
///
/// GPUI 0.3 does not re-export the `image` or `smallvec` crates directly, so this encodes an
/// uncompressed 8-bit RGBA PNG in memory and decodes it through `Image::to_image_data`, which
/// swaps RGBA back into GPUI's native BGRA8888 `RenderImage` buffer while preserving alpha.
pub fn convert_favicon_to_render_image(favicon: &FaviconBitmap) -> Option<Arc<RenderImage>> {
    let png = encode_bgra_as_png(favicon)?;
    let image = Image::from_bytes(ImageFormat::Png, png);
    let svg_renderer = SvgRenderer::new(Arc::new(()));
    image.to_image_data(svg_renderer).ok()
}

pub(crate) fn encode_bgra_as_png(favicon: &FaviconBitmap) -> Option<Vec<u8>> {
    if favicon.width == 0
        || favicon.height == 0
        || favicon.width > MAX_FAVICON_DIMENSION
        || favicon.height > MAX_FAVICON_DIMENSION
    {
        return None;
    }
    let width = favicon.width as usize;
    let height = favicon.height as usize;
    let expected_len = width.checked_mul(height)?.checked_mul(4)?;
    if favicon.bgra.len() != expected_len {
        return None;
    }

    let row_bytes = width.checked_mul(4)?;
    let raw_len = height.checked_mul(row_bytes.checked_add(1)?)?;
    let mut raw = Vec::with_capacity(raw_len);
    for row in favicon.bgra.chunks_exact(row_bytes) {
        raw.push(0); // PNG filter type 0 (None).
        for pixel in row.as_chunks::<4>().0 {
            // Convert BGRA to RGBA so GPUI's decoder swaps it back to the original BGRA bytes.
            raw.push(pixel[2]);
            raw.push(pixel[1]);
            raw.push(pixel[0]);
            raw.push(pixel[3]);
        }
    }

    let zlib = wrap_stored_zlib(&raw);
    let mut out = Vec::with_capacity(PNG_SIGNATURE.len() + 25 + zlib.len() + 24);
    out.extend_from_slice(&PNG_SIGNATURE);

    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&favicon.width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&favicon.height.to_be_bytes());
    ihdr[8] = 8; // Bit depth.
    ihdr[9] = 6; // Color type: RGBA.
    write_png_chunk(&mut out, b"IHDR", &ihdr);
    write_png_chunk(&mut out, b"IDAT", &zlib);
    write_png_chunk(&mut out, b"IEND", &[]);
    Some(out)
}

fn wrap_stored_zlib(data: &[u8]) -> Vec<u8> {
    let chunk_count = data.len().div_ceil(MAX_DEFLATE_BLOCK).max(1);
    let mut out = Vec::with_capacity(2 + data.len() + chunk_count * 5 + 4);
    out.push(0x78); // CMF: DEFLATE, 32 KiB window.
    out.push(0x01); // FLG: no preset dictionary, fastest level ((0x78 << 8 | 0x01) % 31 == 0).

    if data.is_empty() {
        out.push(0x01);
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0xffffu16.to_le_bytes());
    } else {
        let mut offset = 0;
        while offset < data.len() {
            let end = (offset + MAX_DEFLATE_BLOCK).min(data.len());
            let chunk = &data[offset..end];
            let is_final = end == data.len();
            out.push(if is_final { 0x01 } else { 0x00 });
            let len = chunk.len() as u16;
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(&(!len).to_le_bytes());
            out.extend_from_slice(chunk);
            offset = end;
        }
    }

    out.extend_from_slice(&adler32(data).to_be_bytes());
    out
}

fn write_png_chunk(out: &mut Vec<u8>, chunk_type: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(chunk_type);
    out.extend_from_slice(data);
    let mut crc = crc32_update(0xffff_ffff, chunk_type);
    crc = crc32_update(crc, data);
    out.extend_from_slice(&(!crc).to_be_bytes());
}

fn adler32(data: &[u8]) -> u32 {
    const MOD_ADLER: u32 = 65_521;
    let mut s1 = 1u32;
    let mut s2 = 0u32;
    for &byte in data {
        s1 = (s1 + u32::from(byte)) % MOD_ADLER;
        s2 = (s2 + s1) % MOD_ADLER;
    }
    (s2 << 16) | s1
}

fn crc32_update(mut crc: u32, data: &[u8]) -> u32 {
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    crc
}

/// Returns a single uppercase monogram character derived from a tab title or host name.
pub fn monogram_letter(label: &str) -> String {
    label
        .chars()
        .find(|ch| ch.is_alphanumeric())
        .map(|ch| ch.to_uppercase().collect::<String>())
        .unwrap_or_else(|| "•".to_owned())
}

/// Renders a built-in page icon, a decoded favicon image, or a crisp theme-driven monogram badge.
#[allow(clippy::too_many_arguments)]
pub fn render_favicon_badge(
    favicon: Option<&FaviconBitmap>,
    cached: Option<&Arc<RenderImage>>,
    builtin_view: Option<BuiltinView>,
    fallback_title: &str,
    size_px: f32,
    theme: &ResolvedTheme,
    is_active: bool,
    is_unloaded: bool,
    accent: u32,
) -> AnyElement {
    let radius = (size_px * 0.28).clamp(3.0, 8.0);
    if let Some(view) = builtin_view {
        let fg = if is_unloaded {
            theme.muted
        } else if is_active {
            theme.tab_selected_fg
        } else {
            theme.icon
        };
        if let Some(image) = builtin_icon_image(view, fg) {
            return div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(size_px))
                .rounded(px(radius))
                .overflow_hidden()
                .when(is_unloaded, |el| el.opacity(0.55))
                .child(img(image).size(px(size_px)).object_fit(ObjectFit::Contain))
                .into_any_element();
        }
    }
    let owned_image = if is_unloaded {
        match (cached, favicon) {
            (Some(color_img), Some(bitmap)) => cached_grayscale_image(color_img, bitmap),
            (None, Some(bitmap)) => convert_favicon_to_render_image(&grayscale_favicon(bitmap)),
            _ => None,
        }
        .or_else(|| cached.cloned())
    } else {
        cached
            .cloned()
            .or_else(|| favicon.and_then(convert_favicon_to_render_image))
    };
    if let Some(image) = owned_image {
        return div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(size_px))
            .rounded(px(radius))
            .overflow_hidden()
            .when(is_unloaded, |el| el.opacity(0.55))
            .child(img(image).size(px(size_px)).object_fit(ObjectFit::Contain))
            .into_any_element();
    }

    let badge_accent = if is_unloaded { theme.muted } else { accent };
    let bg = if is_active && !is_unloaded {
        blend_colors(theme.tab_selected_bg, badge_accent, 0.26)
    } else {
        color_with_alpha(badge_accent, 0.14)
    };
    let border = with_alpha_u32(badge_accent, if is_active && !is_unloaded { 0x66 } else { 0x2e });
    let fg = if is_active && !is_unloaded {
        theme.tab_selected_fg
    } else {
        badge_accent
    };
    let font_size = (size_px * 0.56).clamp(9.0, 16.0);

    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size_px))
        .rounded(px(radius))
        .bg(bg)
        .border_1()
        .border_color(color(border))
        .when(is_unloaded, |el| el.opacity(0.55))
        .text_size(px(font_size))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(color(fg))
        .child(monogram_letter(fallback_title))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_small_bgra_round_trip_with_alpha() {
        let bitmap = FaviconBitmap {
            width: 2,
            height: 2,
            bgra: vec![
                0x11, 0x22, 0x33, 0xff, // pixel (0, 0)
                0xaa, 0xbb, 0xcc, 0x80, // pixel (1, 0) partial alpha
                0x00, 0xff, 0x00, 0x40, // pixel (0, 1)
                0xff, 0x00, 0x00, 0x00, // pixel (1, 1) transparent
            ],
        };
        let render_image = convert_favicon_to_render_image(&bitmap).expect("valid favicon converts");
        assert_eq!(render_image.frame_count(), 1);
        assert_eq!(render_image.size(0).width.0, 2);
        assert_eq!(render_image.size(0).height.0, 2);
        assert_eq!(render_image.as_bytes(0), Some(bitmap.bgra.as_slice()));
    }

    #[test]
    fn converts_larger_bitmap_across_pixel_grid() {
        let width = 64u32;
        let height = 64u32;
        let mut bgra = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            for x in 0..width {
                bgra.push((x * 4) as u8);
                bgra.push((y * 4) as u8);
                bgra.push(((x + y) * 2) as u8);
                bgra.push(0xff);
            }
        }
        let bitmap = FaviconBitmap { width, height, bgra };
        let render_image = convert_favicon_to_render_image(&bitmap).expect("64x64 favicon converts");
        assert_eq!(render_image.size(0).width.0, 64);
        assert_eq!(render_image.size(0).height.0, 64);
        assert_eq!(render_image.as_bytes(0), Some(bitmap.bgra.as_slice()));
    }

    #[test]
    fn rejects_invalid_dimensions_and_buffers() {
        assert!(
            convert_favicon_to_render_image(&FaviconBitmap {
                width: 0,
                height: 16,
                bgra: Vec::new(),
            })
            .is_none()
        );
        assert!(
            convert_favicon_to_render_image(&FaviconBitmap {
                width: 16,
                height: 0,
                bgra: Vec::new(),
            })
            .is_none()
        );
        assert!(
            convert_favicon_to_render_image(&FaviconBitmap {
                width: 2,
                height: 2,
                bgra: vec![0; 12],
            })
            .is_none()
        );
        assert!(
            convert_favicon_to_render_image(&FaviconBitmap {
                width: MAX_FAVICON_DIMENSION + 1,
                height: 1,
                bgra: Vec::new(),
            })
            .is_none()
        );
    }

    #[test]
    fn monogram_picks_first_alphanumeric_uppercase() {
        assert_eq!(monogram_letter("github.com"), "G");
        assert_eq!(monogram_letter("  (ladybird)"), "L");
        assert_eq!(monogram_letter("---"), "•");
    }

    #[test]
    fn builtin_view_icons_rasterize_via_svg_renderer() {
        for view in BuiltinView::ALL {
            let rendered = builtin_icon_image(view, 0xd8d0_c8ff)
                .unwrap_or_else(|| panic!("expected SVG icon to rasterize for {view:?}"));
            assert!(rendered.frame_count() >= 1);
            assert!(rendered.size(0).width.0 > 0);
            assert!(rendered.size(0).height.0 > 0);
        }
    }

    #[test]
    fn grayscale_favicon_desaturates_while_preserving_alpha() {
        let color_icon = FaviconBitmap {
            width: 1,
            height: 1,
            bgra: vec![0, 0, 255, 128], // pure red with half alpha
        };
        let gray = grayscale_favicon(&color_icon);
        assert_eq!(gray.bgra[0], gray.bgra[1]);
        assert_eq!(gray.bgra[1], gray.bgra[2]);
        assert_eq!(gray.bgra[3], 128);
        assert!(gray.bgra[0] > 60 && gray.bgra[0] < 90);
    }

    #[test]
    fn cached_grayscale_image_reuses_arc_for_same_color_image() {
        let bitmap = FaviconBitmap {
            width: 1,
            height: 1,
            bgra: vec![0, 0, 255, 255],
        };
        let color = convert_favicon_to_render_image(&bitmap).unwrap();
        let first = cached_grayscale_image(&color, &bitmap).unwrap();
        let second = cached_grayscale_image(&color, &bitmap).unwrap();
        assert!(Arc::ptr_eq(&first, &second));
    }
}
