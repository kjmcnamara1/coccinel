/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The values that go between the UI and the Hub, field by field as HubServer.ipc, HubClient.ipc and the C++ codecs of
//! their types have them.

use std::io::{self, Write};

use libipc_rust::create_anonymous_file;
use libipc_rust::wire::{ByteString, Decode, DecodeError, Decoder, Encode, EncodeError, Encoder, File, Utf16String};

use crate::types::{DmaBufPlane, InputMethodState, KeyEvent, MouseEvent, Rect, SharedImage, Size, ViewState};

/// Web::CSS::PreferredColorScheme::Light
pub const PREFERRED_COLOR_SCHEME_LIGHT: i32 = 2;

#[derive(Encode)]
pub struct RenderNode {
    pub major: u32,
    pub minor: u32,
}

/// Hub::UIInfo. An `Option<()>` stands for a value that the prototype never has.
#[derive(Default, Encode)]
pub struct UiInfo {
    pub browser_shortcuts: Vec<String>,
    pub ui_font_family: Option<String>,
    pub system_font_family: Option<String>,
    pub interface_color_scheme: i32,
    pub supports_picture_in_picture: bool,
    pub has_location_source: bool,
    pub has_translator: bool,
    pub has_spell_checker: bool,
    pub spell_checker_learns_for_every_tag: bool,
    pub spell_checker_can_suggest: bool,
    pub microphone_authorization: Option<()>,
    pub camera_authorization: Option<()>,
    pub location_authorization: Option<()>,
    pub supports_selection_clipboard: bool,
    pub supports_system_menu_bar: bool,
    pub supports_vertical_tabs: bool,
    pub supports_private_browsing_windows: bool,
    pub supports_client_side_window_decorations: bool,
    pub reports_scroll_momentum: bool,
    pub scrolls_elastically: bool,
    pub scrollbar_track_press_jumps: bool,
    pub scrollbars_always_shown: bool,
    pub prefers_reduced_motion: bool,
    pub prefers_more_contrast: bool,
    pub preferred_languages: Vec<String>,
    pub presentation_gpu_device: Option<Vec<u8>>,
    pub presentation_render_node: Option<RenderNode>,
    pub presentation_drm_format_modifiers: Vec<u64>,
}

/// A valid Core::AnonymousBuffer. One that is not valid goes as `None`.
#[derive(Encode)]
pub struct AnonymousBuffer {
    size: u64,
    memory: File,
}

/// Hub::NewViewRequest
#[derive(Encode)]
pub struct NewViewRequest {
    pub is_private: u8,
    pub device_pixel_ratio: f64,
    pub maximum_frames_per_second: f64,
    pub display_id: Option<u64>,
    pub high_dynamic_range_headroom: Option<f32>,
    pub system_theme: Option<AnonymousBuffer>,
    pub screen_rects: Option<()>,
    pub owner_view_id: Option<u64>,
    pub page_host_id: Option<u64>,
    pub websites_prefer_dark: bool,
    pub is_tab: bool,
    pub wait_for_window_report: bool,
    pub restore_extension_values_from: Option<u64>,
    pub duplicate: Option<()>,
}

const DEFAULT_THEME: &str = include_str!("../../../../Base/res/themes/Default.ini");

/// Gfx::ColorRole after NoRole.
#[rustfmt::skip]
const COLOR_ROLES: [&str; 36] = [
    "Accent", "Base", "BaseText", "Black", "Blue", "Button", "ButtonText", "ColorSchemeBackground",
    "ColorSchemeForeground", "Cyan", "Green", "Gutter", "InactiveSelection", "LightSelection", "DarkSelection", "Link",
    "Magenta", "PlaceholderText", "Red", "Selection", "SyntaxComment", "SyntaxControlKeyword", "SyntaxIdentifier",
    "SyntaxKeyword", "SyntaxNumber", "SyntaxOperator", "SyntaxPreprocessorStatement", "SyntaxPunctuation",
    "SyntaxString", "SyntaxType", "ThreedShadow1", "Tooltip", "TooltipText", "White", "Window", "Yellow",
];

fn theme_color(role: &str) -> u32 {
    const BLACK: u32 = 0xff00_0000;
    let value = DEFAULT_THEME
        .lines()
        .find_map(|line| line.strip_prefix(role)?.strip_prefix('='))
        .unwrap_or("black");
    match value {
        "white" => 0xffff_ffff,
        "blue" => 0xff00_00ff,
        _ => match value
            .strip_prefix('#')
            .map(|digits| (digits.len(), u32::from_str_radix(digits, 16)))
        {
            Some((6, Ok(rgb))) => BLACK | rgb,
            Some((8, Ok(rgba))) => rgba.rotate_right(8),
            _ => BLACK,
        },
    }
}

/// Gfx::SystemTheme as Gfx::load_system_theme() fills it from the default theme.
fn system_theme_bytes() -> Vec<u8> {
    let no_role = 0u32;
    let mut bytes = no_role.to_ne_bytes().to_vec();
    for role in COLOR_ROLES {
        bytes.extend(theme_color(role).to_ne_bytes());
    }
    // The flags NoRole and IsDark, and the padding after them.
    bytes.extend([0; 4]);
    bytes
}

pub fn create_system_theme() -> io::Result<AnonymousBuffer> {
    let bytes = system_theme_bytes();
    let mut file = std::fs::File::from(create_anonymous_file()?);
    file.write_all(&bytes)?;
    Ok(AnonymousBuffer {
        size: bytes.len() as u64,
        memory: File(file.into()),
    })
}

impl Encode for Size {
    fn encode(&self, encoder: &mut Encoder) -> Result<(), EncodeError> {
        encoder.encode(&self.width)?;
        encoder.encode(&self.height)
    }
}

impl Decode for Size {
    fn decode(decoder: &mut Decoder<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            width: decoder.decode()?,
            height: decoder.decode()?,
        })
    }
}

impl Decode for Rect {
    fn decode(decoder: &mut Decoder<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            x: decoder.decode()?,
            y: decoder.decode()?,
            width: decoder.decode()?,
            height: decoder.decode()?,
        })
    }
}

/// Web::MouseEvent
impl Encode for MouseEvent {
    fn encode(&self, encoder: &mut Encoder) -> Result<(), EncodeError> {
        encoder.encode(&(self.kind as u8))?;
        // The position in the view, and the one on the screen, which Wayland does not tell.
        for _ in 0..2 {
            encoder.encode(&self.x)?;
            encoder.encode(&self.y)?;
        }
        encoder.encode(&self.button)?;
        encoder.encode(&self.buttons)?;
        encoder.encode(&u32::from(self.modifiers))?;
        encoder.encode(&self.wheel_delta_x)?;
        encoder.encode(&self.wheel_delta_y)?;
        encoder.encode(&self.wheel_tick_120ths_x)?;
        encoder.encode(&self.wheel_tick_120ths_y)?;
        encoder.encode(&self.is_precise)?; // wheel_delta_precision, where Precise is 1
        encoder.encode(&0u8)?; // scroll_gesture_phase: None
        encoder.encode(&self.click_count)?;
        encoder.encode(&false)?; // async_scroll_performed_default_action
        encoder.encode(&0u64)?; // id
        encoder.encode(&None::<()>)?; // scrollbar_dragged_by_compositor
        encoder.encode(&None::<()>)?; // pointer_data
        encoder.encode(&None::<()>)?; // wheel_gesture_mark
        encoder.encode(&None::<()>)?; // locked_pointer_movement
        encoder.encode(&false) // ends_middle_button_scroll
    }
}

/// Web::KeyEvent
impl Encode for KeyEvent {
    fn encode(&self, encoder: &mut Encoder) -> Result<(), EncodeError> {
        const KEY_INVALID: u8 = 0;
        encoder.encode(&u8::from(!self.is_down))?;
        encoder.encode(&self.key)?;
        encoder.encode(&u32::from(self.modifiers))?;
        encoder.encode(&self.code_point)?;
        encoder.encode(&self.repeat)?;
        encoder.encode(&self.should_insert_text)?;
        encoder.encode(&false)?; // async_scroll_performed_default_action
        encoder.encode(&None::<()>)?; // user_input_scroll_count_with_nothing_to_scroll
        encoder.encode(&0u64)?; // id
        encoder.encode_size(0)?; // editing_commands
        encoder.encode(&false)?; // native_editing_binding_resolved
        encoder.encode(&KEY_INVALID)?; // physical_key
        encoder.encode(&KEY_INVALID) // unmodified_key
    }
}

/// Gfx::SharedImage
impl Decode for SharedImage {
    fn decode(decoder: &mut Decoder<'_>) -> Result<Self, DecodeError> {
        match decoder.decode::<u8>()? {
            0 => decode_shareable_bitmap(decoder),
            1 => decode_dma_buf(decoder),
            _ => Err(DecodeError::InvalidValue("shared image backing type")),
        }
    }
}

fn decode_shareable_bitmap(decoder: &mut Decoder<'_>) -> Result<SharedImage, DecodeError> {
    const BGRX8888: u32 = 1;
    const BGRA8888: u32 = 2;
    if !decoder.decode::<bool>()? {
        return Err(DecodeError::InvalidValue("empty shared bitmap"));
    }
    let File(fd) = decoder.decode()?;
    let size: Size = decoder.decode()?;
    let format: u32 = decoder.decode()?;
    let _alpha_type: u32 = decoder.decode()?;
    if ![BGRX8888, BGRA8888].contains(&format) {
        return Err(DecodeError::InvalidValue("shared bitmap format"));
    }
    let byte_count = match (u64::try_from(size.width), u64::try_from(size.height)) {
        (Ok(width @ 1..), Ok(height @ 1..)) => width.checked_mul(height).and_then(|count| count.checked_mul(4)),
        _ => None,
    };
    let byte_count = byte_count.ok_or(DecodeError::InvalidValue("shared bitmap size"))?;
    // NB: Reading a mapping past the end of its file raises SIGBUS.
    let file = std::fs::File::from(fd);
    let metadata = file
        .metadata()
        .map_err(|error| DecodeError::Attachment(error.to_string()))?;
    if metadata.len() < byte_count {
        return Err(DecodeError::InvalidValue("shared bitmap memory"));
    }
    Ok(SharedImage::Memory { size, fd: file.into() })
}

impl Decode for DmaBufPlane {
    fn decode(decoder: &mut Decoder<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            object_index: decoder.decode()?,
            offset: decoder.decode()?,
            pitch: decoder.decode()?,
        })
    }
}

/// Gfx::LinuxDmaBufHandle
fn decode_dma_buf(decoder: &mut Decoder<'_>) -> Result<SharedImage, DecodeError> {
    let size = decoder.decode()?;
    let drm_format = decoder.decode()?;
    let modifier = decoder.decode()?;
    let planes: Vec<DmaBufPlane> = decode_dma_buf_parts(decoder)?;
    let objects: Vec<File> = decode_dma_buf_parts(decoder)?;
    if planes.iter().any(|plane| plane.object_index as usize >= objects.len()) {
        return Err(DecodeError::InvalidValue("dma-buf plane"));
    }
    Ok(SharedImage::DmaBuf {
        size,
        drm_format,
        modifier,
        objects: objects.into_iter().map(|File(fd)| fd).collect(),
        planes,
    })
}

/// Planes and objects go after a size_t rather than after the 32-bit size of a Vector.
fn decode_dma_buf_parts<T: Decode>(decoder: &mut Decoder<'_>) -> Result<Vec<T>, DecodeError> {
    let count: usize = decoder.decode()?;
    if !(1..=4).contains(&count) {
        return Err(DecodeError::InvalidValue("number of dma-buf planes or objects"));
    }
    (0..count).map(|_| decoder.decode()).collect()
}

pub(in crate::hub) use view_state::Url;

/// The start of Hub::ViewState, up to the last field that the prototype needs.
#[expect(dead_code, reason = "fields are decoded to get to the ones after them")]
pub(super) mod view_state {
    use super::{ByteString, Decode, Rect, Utf16String};

    #[derive(Decode)]
    pub struct State {
        url: Url,
        pub displayed_url: Url,
        deferred_first_load: Option<Url>,
        extension_document_url: Option<Url>,
        pub title: Utf16String,
        handle: ByteString,
        pub is_loading: bool,
        crash_overlay_active: bool,
        crash_overlay_failed_url: ByteString,
        crash_overlay_is_for_memory_limit: bool,
        crash_report_name: Option<ByteString>,
        crash_report_website: Option<ByteString>,
        pub zoom_level: f64,
        host_for_settings: ByteString,
        web_content_pid: i32,
        can_report_website_issue: bool,
        can_undo: bool,
        can_redo: bool,
        can_view_source: bool,
        pub can_navigate_back: bool,
        pub can_navigate_forward: bool,
        is_node_picker_active: bool,
        is_translated: bool,
        translation_offered: bool,
        translation_targets: Vec<TranslationTarget>,
        translation_target_language: Option<ByteString>,
        translation_prefers_higher_quality: bool,
        content_blocking_snapshot: ContentBlockingSnapshot,
        pub input_method_state: InputMethod,
    }

    #[derive(Decode)]
    pub struct Url {
        pub serialization: ByteString,
        blob_url_entry: Option<BlobUrlEntry>,
    }

    impl std::fmt::Debug for Url {
        fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str(&String::from_utf8_lossy(&self.serialization.0))
        }
    }

    #[derive(Decode)]
    struct BlobUrlEntry {
        blob_token: Option<u64>,
        origin: Origin,
    }

    /// Goes as whether it is opaque, then the fields, just as this enum does.
    #[derive(Decode)]
    pub enum Origin {
        Tuple(OriginTuple),
        Opaque {
            nonce: [u8; 16],
            kind: u8,
            precursor: Option<OriginTuple>,
        },
    }

    #[derive(Decode)]
    pub struct OriginTuple {
        scheme: Option<ByteString>,
        host: Host,
        port: Option<u16>,
        domain: Option<Host>,
    }

    #[derive(Decode)]
    pub enum Host {
        Ipv4(u32),
        Ipv6([u8; 16]),
        Domain(ByteString),
        Opaque(ByteString),
    }

    #[derive(Decode)]
    struct TranslationTarget {
        language: ByteString,
        needs_download: bool,
        faster_after_download: bool,
        higher_quality_available: bool,
        downloading: bool,
        languages_to_download: Vec<ByteString>,
    }

    #[derive(Decode)]
    struct ContentBlockingSnapshot {
        site: Option<ByteString>,
        state: u8,
        blocked_resources: Vec<BlockedResource>,
    }

    #[derive(Decode)]
    struct BlockedResource {
        host: ByteString,
        kind: ByteString,
    }

    #[derive(Decode)]
    pub struct InputMethod {
        pub is_enabled: bool,
        is_sensitive: bool,
        cursor_position: i32,
        anchor_position: i32,
        pub text_before_cursor: Utf16String,
        pub text_after_cursor: Utf16String,
        pub caret_rect: Option<Rect>,
    }
}

impl Decode for ViewState {
    fn decode(decoder: &mut Decoder<'_>) -> Result<Self, DecodeError> {
        let state: view_state::State = decoder.decode()?;
        let input_method = state.input_method_state;
        Ok(Self {
            url: String::from_utf8_lossy(&state.displayed_url.serialization.0).into_owned(),
            title: state.title.to_string_lossy(),
            is_loading: state.is_loading,
            can_navigate_back: state.can_navigate_back,
            can_navigate_forward: state.can_navigate_forward,
            zoom_level: state.zoom_level,
            input_method: InputMethodState {
                is_enabled: input_method.is_enabled,
                text_before_cursor: input_method.text_before_cursor.to_string_lossy(),
                text_after_cursor: input_method.text_after_cursor.to_string_lossy(),
                caret_rect: input_method.caret_rect,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::MouseEventType;
    use libipc_rust::Attachment;

    fn encoded(value: &impl Encode) -> Vec<u8> {
        let mut encoder = Encoder::new();
        encoder.encode(value).unwrap();
        encoder.finish().0
    }

    fn string(value: &str) -> Vec<u8> {
        [&(value.len() as u32).to_ne_bytes()[..], value.as_bytes()].concat()
    }

    fn latin1(value: &[u8]) -> Vec<u8> {
        [&[1][..], &(value.len() as u32).to_ne_bytes(), value].concat()
    }

    #[test]
    fn ui_info_layout() {
        let info = UiInfo {
            interface_color_scheme: PREFERRED_COLOR_SCHEME_LIGHT,
            presentation_gpu_device: Some(vec![5, 6]),
            presentation_render_node: Some(RenderNode { major: 226, minor: 128 }),
            presentation_drm_format_modifiers: vec![7],
            ..UiInfo::default()
        };
        let expected = [
            &[0; 4 + 1 + 1][..],
            &2i32.to_ne_bytes(),
            &[0; 6 + 3 + 11 + 4],
            &[1],
            &2u32.to_ne_bytes(),
            &[5, 6],
            &[1],
            &226u32.to_ne_bytes(),
            &128u32.to_ne_bytes(),
            &1u32.to_ne_bytes(),
            &7u64.to_ne_bytes(),
        ]
        .concat();
        assert_eq!(encoded(&info), expected);
    }

    #[test]
    fn mouse_event_layout() {
        let event = MouseEvent {
            kind: MouseEventType::Wheel,
            x: 10,
            y: -1,
            button: 1,
            buttons: 3,
            modifiers: 4,
            wheel_delta_x: 0.5,
            wheel_delta_y: 1.5,
            wheel_tick_120ths_x: 2.5,
            wheel_tick_120ths_y: 3.5,
            is_precise: true,
            click_count: 2,
        };
        let position = [10i32.to_ne_bytes(), (-1i32).to_ne_bytes()].concat();
        let expected = [
            &[5][..],
            &position,
            &position,
            &[1, 3],
            &4u32.to_ne_bytes(),
            &0.5f64.to_ne_bytes(),
            &1.5f64.to_ne_bytes(),
            &2.5f64.to_ne_bytes(),
            &3.5f64.to_ne_bytes(),
            &[1, 0],
            &2i32.to_ne_bytes(),
            &[0; 1 + 8 + 4 + 1],
        ]
        .concat();
        assert_eq!(encoded(&event), expected);
    }

    #[test]
    fn key_event_layout() {
        let event = KeyEvent {
            is_down: false,
            key: 0x41,
            modifiers: 2,
            code_point: 0x61,
            repeat: true,
            should_insert_text: false,
        };
        let expected = [
            &[1, 0x41][..],
            &2u32.to_ne_bytes(),
            &0x61u32.to_ne_bytes(),
            &[1, 0],
            &[0; 1 + 1 + 8 + 4 + 1 + 1 + 1],
        ]
        .concat();
        assert_eq!(encoded(&event), expected);
    }

    #[test]
    fn utf16_strings_go_as_latin1_where_they_can() {
        assert_eq!(encoded(&Utf16String::from("a\u{e9}")), latin1(&[0x61, 0xe9]));
        let expected = [
            &[0][..],
            &2u32.to_ne_bytes(),
            &0xd83du16.to_ne_bytes(),
            &0xde00u16.to_ne_bytes(),
        ]
        .concat();
        assert_eq!(encoded(&Utf16String::from("\u{1f600}")), expected);
    }

    #[test]
    fn view_state_decodes_up_to_the_caret() {
        let blob_origin = [
            &[1, 1][..], // It has a blob URL entry, which is of a blob.
            &9u64.to_ne_bytes(),
            &[1], // The origin is opaque.
            &16u32.to_ne_bytes(),
            &[3; 16],
            &[0, 1, 1], // The type, and that there is a precursor with a scheme.
            &string("https"),
            &[2], // The host is a domain.
            &string("example.com"),
            &[1],
            &8080u16.to_ne_bytes(),
            &[0],
        ]
        .concat();
        let bytes = [
            &string("about:blank")[..],
            &[0],
            &string("blob:https://example.com/1"),
            &blob_origin,
            &[0], // deferred_first_load
            &[0], // extension_document_url
            &latin1(b"Title"),
            &string("handle"),
            &[1, 0],
            &string(""),
            &[0, 1],
            &string("report"),
            &[0],
            &1.5f64.to_ne_bytes(),
            &string("example.com"),
            &42i32.to_ne_bytes(),
            &[0, 0, 0, 0, 1, 0, 0, 0, 1],
            &1u32.to_ne_bytes(),
            &string("fr"),
            &[1, 0, 0, 0],
            &1u32.to_ne_bytes(),
            &string("fr"),
            &[0, 0],
            &[1],
            &string("example.com"),
            &[1],
            &1u32.to_ne_bytes(),
            &string("ads.example"),
            &string("script"),
            &[1, 0],
            &1i32.to_ne_bytes(),
            &1i32.to_ne_bytes(),
            &encoded(&Utf16String::from("\u{3042}")),
            &latin1(b"z"),
            &[1],
            &1i32.to_ne_bytes(),
            &2i32.to_ne_bytes(),
            &3i32.to_ne_bytes(),
            &4i32.to_ne_bytes(),
            &[0xff; 8], // The fields that are left out.
        ]
        .concat();
        let state: ViewState = Decoder::new(&bytes, []).decode().unwrap();
        let expected = ViewState {
            url: "blob:https://example.com/1".into(),
            title: "Title".into(),
            is_loading: true,
            can_navigate_back: true,
            can_navigate_forward: false,
            zoom_level: 1.5,
            input_method: InputMethodState {
                is_enabled: true,
                text_before_cursor: "\u{3042}".into(),
                text_after_cursor: "z".into(),
                caret_rect: Some(Rect {
                    x: 1,
                    y: 2,
                    width: 3,
                    height: 4,
                }),
            },
        };
        assert_eq!(state, expected);
    }

    #[test]
    fn dma_bufs_only_decode_with_the_objects_of_their_planes() {
        let decode = |object_index: u32| {
            let bytes = [
                &[1][..],
                &64i32.to_ne_bytes(),
                &32i32.to_ne_bytes(),
                &0x3432_5241u32.to_ne_bytes(),
                &7u64.to_ne_bytes(),
                &1u64.to_ne_bytes(),
                &object_index.to_ne_bytes(),
                &0u32.to_ne_bytes(),
                &256u32.to_ne_bytes(),
                &1u64.to_ne_bytes(),
            ]
            .concat();
            let object = Attachment::from(create_anonymous_file().unwrap());
            Decoder::new(&bytes, [object]).decode::<SharedImage>()
        };
        let Ok(SharedImage::DmaBuf {
            size,
            modifier,
            objects,
            planes,
            ..
        }) = decode(0)
        else {
            panic!("a dma-buf decodes");
        };
        assert_eq!((size.width, size.height, modifier), (64, 32, 7));
        assert_eq!((objects.len(), planes.len(), planes[0].pitch), (1, 1, 256));
        assert!(decode(1).is_err());
    }

    #[test]
    fn system_theme_layout() {
        let bytes = system_theme_bytes();
        assert_eq!(bytes.len(), 152);
        assert_eq!(bytes[4..8], 0xffab_6e4au32.to_ne_bytes());
        assert_eq!(theme_color("DarkSelection"), 0x803d_aee9);
        assert_eq!(theme_color("Base"), 0xffff_ffff);
        assert_eq!(theme_color("Link"), 0xff00_00ff);
    }
}
