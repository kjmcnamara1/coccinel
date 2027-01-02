/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Accessibility tree types, IPC wire codecs, sanitization, delta application, and viewport query helpers.

use std::collections::{HashMap, HashSet, VecDeque};

use libipc_rust::wire::{Decode, DecodeError, Decoder, Encode, EncodeError, Encoder, Utf8String, Utf16String};

use crate::contract::CssRect;
use crate::types::{Rect, ViewId};

/// Maximum accepted tree depth, matching `AccessibilityTreeManager.cpp`.
pub const MAX_TREE_DEPTH: usize = 1000;

/// Header length in `AccessibilityTextGeometry::data`: `[line_count, has_character_y]`.
pub const TEXT_GEOMETRY_HEADER_SIZE: usize = 2;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IntPoint {
    pub x: i32,
    pub y: i32,
}

impl Encode for IntPoint {
    fn encode(&self, encoder: &mut Encoder) -> Result<(), EncodeError> {
        encoder.encode(&self.x)?;
        encoder.encode(&self.y)
    }
}

impl Decode for IntPoint {
    const MIN_ENCODED_SIZE: usize = 8;

    fn decode(decoder: &mut Decoder<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            x: decoder.decode()?,
            y: decoder.decode()?,
        })
    }
}

fn encode_rect(rect: &Rect, encoder: &mut Encoder) -> Result<(), EncodeError> {
    encoder.encode(&rect.x)?;
    encoder.encode(&rect.y)?;
    encoder.encode(&rect.width)?;
    encoder.encode(&rect.height)
}

fn encode_ak_string(text: &str, encoder: &mut Encoder) -> Result<(), EncodeError> {
    encoder.encode(text)
}

fn decode_ak_string(decoder: &mut Decoder<'_>) -> Result<String, DecodeError> {
    let utf8: Utf8String = decoder.decode()?;
    Ok(match utf8.into_string() {
        Ok(valid) => valid,
        Err(error) => String::from_utf8_lossy(&error.into_bytes()).into_owned(),
    })
}

fn encode_utf16_fly(text: &str, encoder: &mut Encoder) -> Result<(), EncodeError> {
    encoder.encode(&Utf16String::from(text))
}

fn decode_utf16_fly(decoder: &mut Decoder<'_>) -> Result<String, DecodeError> {
    Ok(decoder.decode::<Utf16String>()?.to_string_lossy())
}

/// `WebView::AccessibilityTextRange`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AccessibilityTextRange {
    pub start: u32,
    pub end: u32,
}

impl Encode for AccessibilityTextRange {
    fn encode(&self, encoder: &mut Encoder) -> Result<(), EncodeError> {
        encoder.encode(&self.start)?;
        encoder.encode(&self.end)
    }
}

impl Decode for AccessibilityTextRange {
    const MIN_ENCODED_SIZE: usize = 8;

    fn decode(decoder: &mut Decoder<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            start: decoder.decode()?,
            end: decoder.decode()?,
        })
    }
}

/// `WebView::AccessibilityActionValue` (`Variant<Empty, double, Utf16String, AccessibilityTextRange>`).
#[derive(Clone, Debug, Default, PartialEq)]
pub enum AccessibilityActionValue {
    #[default]
    Empty,
    Number(f64),
    Text(String),
    TextRange(AccessibilityTextRange),
}

impl Encode for AccessibilityActionValue {
    fn encode(&self, encoder: &mut Encoder) -> Result<(), EncodeError> {
        match self {
            Self::Empty => encoder.encode(&0u8),
            Self::Number(number) => {
                encoder.encode(&1u8)?;
                encoder.encode(number)
            }
            Self::Text(text) => {
                encoder.encode(&2u8)?;
                encoder.encode(&Utf16String::from(text.as_str()))
            }
            Self::TextRange(range) => {
                encoder.encode(&3u8)?;
                encoder.encode(range)
            }
        }
    }
}

impl Decode for AccessibilityActionValue {
    const MIN_ENCODED_SIZE: usize = 1;

    fn decode(decoder: &mut Decoder<'_>) -> Result<Self, DecodeError> {
        match decoder.decode::<u8>()? {
            0 => Ok(Self::Empty),
            1 => Ok(Self::Number(decoder.decode()?)),
            2 => Ok(Self::Text(decoder.decode::<Utf16String>()?.to_string_lossy())),
            3 => Ok(Self::TextRange(decoder.decode()?)),
            _ => Err(DecodeError::InvalidValue("AccessibilityActionValue")),
        }
    }
}

/// `WebView::AccessibilityNodeData::CheckedState`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum CheckedState {
    #[default]
    NotApplicable = 0,
    Unchecked = 1,
    Checked = 2,
    Mixed = 3,
}

impl Encode for CheckedState {
    fn encode(&self, encoder: &mut Encoder) -> Result<(), EncodeError> {
        encoder.encode(&(*self as u8))
    }
}

impl Decode for CheckedState {
    const MIN_ENCODED_SIZE: usize = 1;

    fn decode(decoder: &mut Decoder<'_>) -> Result<Self, DecodeError> {
        match decoder.decode::<u8>()? {
            0 => Ok(Self::NotApplicable),
            1 => Ok(Self::Unchecked),
            2 => Ok(Self::Checked),
            3 => Ok(Self::Mixed),
            _ => Err(DecodeError::InvalidValue("AccessibilityNodeData::CheckedState")),
        }
    }
}

/// `WebView::AccessibilityNodeData::ExpandedState`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum ExpandedState {
    #[default]
    NotApplicable = 0,
    Collapsed = 1,
    Expanded = 2,
}

impl Encode for ExpandedState {
    fn encode(&self, encoder: &mut Encoder) -> Result<(), EncodeError> {
        encoder.encode(&(*self as u8))
    }
}

impl Decode for ExpandedState {
    const MIN_ENCODED_SIZE: usize = 1;

    fn decode(decoder: &mut Decoder<'_>) -> Result<Self, DecodeError> {
        match decoder.decode::<u8>()? {
            0 => Ok(Self::NotApplicable),
            1 => Ok(Self::Collapsed),
            2 => Ok(Self::Expanded),
            _ => Err(DecodeError::InvalidValue("AccessibilityNodeData::ExpandedState")),
        }
    }
}

/// `WebView::AccessibilityNodeData::PressedState`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum PressedState {
    #[default]
    NotApplicable = 0,
    NotPressed = 1,
    Pressed = 2,
    Mixed = 3,
}

impl Encode for PressedState {
    fn encode(&self, encoder: &mut Encoder) -> Result<(), EncodeError> {
        encoder.encode(&(*self as u8))
    }
}

impl Decode for PressedState {
    const MIN_ENCODED_SIZE: usize = 1;

    fn decode(decoder: &mut Decoder<'_>) -> Result<Self, DecodeError> {
        match decoder.decode::<u8>()? {
            0 => Ok(Self::NotApplicable),
            1 => Ok(Self::NotPressed),
            2 => Ok(Self::Pressed),
            3 => Ok(Self::Mixed),
            _ => Err(DecodeError::InvalidValue("AccessibilityNodeData::PressedState")),
        }
    }
}

/// `WebView::AccessibilityNodeDetails`, matching `AccessibilityNodeData.ipc`.
#[derive(Clone, Debug, PartialEq)]
pub struct AccessibilityNodeDetails {
    pub description: String,
    pub value: String,
    pub text_control_selection_utf16: Option<AccessibilityTextRange>,
    pub text_control_origin: IntPoint,
    pub url: String,
    pub language: String,
    pub live: String,
    pub keybinding: String,
    pub column_span: i32,
    pub row_span: i32,
    pub cell_column_index: i32,
    pub table_row_index: i32,
    pub table_row_count: i32,
    pub table_column_count: i32,
    pub table_caption_id: i64,
    pub table_summary: String,
    pub column_header_ids: Vec<i64>,
    pub row_header_ids: Vec<i64>,
    pub value_numeric: Option<f64>,
    pub value_minimum: Option<f64>,
    pub value_maximum: Option<f64>,
    pub value_step: Option<f64>,
}

impl Default for AccessibilityNodeDetails {
    fn default() -> Self {
        Self {
            description: String::new(),
            value: String::new(),
            text_control_selection_utf16: None,
            text_control_origin: IntPoint::default(),
            url: String::new(),
            language: String::new(),
            live: String::new(),
            keybinding: String::new(),
            column_span: 1,
            row_span: 1,
            cell_column_index: -1,
            table_row_index: -1,
            table_row_count: -1,
            table_column_count: -1,
            table_caption_id: -1,
            table_summary: String::new(),
            column_header_ids: Vec::new(),
            row_header_ids: Vec::new(),
            value_numeric: None,
            value_minimum: None,
            value_maximum: None,
            value_step: None,
        }
    }
}

impl Encode for AccessibilityNodeDetails {
    fn encode(&self, encoder: &mut Encoder) -> Result<(), EncodeError> {
        encode_ak_string(&self.description, encoder)?;
        encode_ak_string(&self.value, encoder)?;
        encoder.encode(&self.text_control_selection_utf16)?;
        encoder.encode(&self.text_control_origin)?;
        encode_ak_string(&self.url, encoder)?;
        encode_ak_string(&self.language, encoder)?;
        encode_ak_string(&self.live, encoder)?;
        encode_ak_string(&self.keybinding, encoder)?;
        encoder.encode(&self.column_span)?;
        encoder.encode(&self.row_span)?;
        encoder.encode(&self.cell_column_index)?;
        encoder.encode(&self.table_row_index)?;
        encoder.encode(&self.table_row_count)?;
        encoder.encode(&self.table_column_count)?;
        encoder.encode(&self.table_caption_id)?;
        encode_ak_string(&self.table_summary, encoder)?;
        encoder.encode(&self.column_header_ids)?;
        encoder.encode(&self.row_header_ids)?;
        encoder.encode(&self.value_numeric)?;
        encoder.encode(&self.value_minimum)?;
        encoder.encode(&self.value_maximum)?;
        encoder.encode(&self.value_step)
    }
}

impl Decode for AccessibilityNodeDetails {
    const MIN_ENCODED_SIZE: usize = 84;

    fn decode(decoder: &mut Decoder<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            description: decode_ak_string(decoder)?,
            value: decode_ak_string(decoder)?,
            text_control_selection_utf16: decoder.decode()?,
            text_control_origin: decoder.decode()?,
            url: decode_ak_string(decoder)?,
            language: decode_ak_string(decoder)?,
            live: decode_ak_string(decoder)?,
            keybinding: decode_ak_string(decoder)?,
            column_span: decoder.decode()?,
            row_span: decoder.decode()?,
            cell_column_index: decoder.decode()?,
            table_row_index: decoder.decode()?,
            table_row_count: decoder.decode()?,
            table_column_count: decoder.decode()?,
            table_caption_id: decoder.decode()?,
            table_summary: decode_ak_string(decoder)?,
            column_header_ids: decoder.decode()?,
            row_header_ids: decoder.decode()?,
            value_numeric: decoder.decode()?,
            value_minimum: decoder.decode()?,
            value_maximum: decoder.decode()?,
            value_step: decoder.decode()?,
        })
    }
}

/// `WebView::AccessibilityTextStyle`, matching `AccessibilityNodeData.ipc`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct AccessibilityTextStyle {
    pub font_family: String,
    pub font_size: String,
    pub font_weight: String,
    pub font_style: String,
    pub color: String,
    pub background_color: String,
    pub text_decoration: String,
}

impl Encode for AccessibilityTextStyle {
    fn encode(&self, encoder: &mut Encoder) -> Result<(), EncodeError> {
        encode_ak_string(&self.font_family, encoder)?;
        encode_ak_string(&self.font_size, encoder)?;
        encode_ak_string(&self.font_weight, encoder)?;
        encode_ak_string(&self.font_style, encoder)?;
        encode_ak_string(&self.color, encoder)?;
        encode_ak_string(&self.background_color, encoder)?;
        encode_ak_string(&self.text_decoration, encoder)
    }
}

impl Decode for AccessibilityTextStyle {
    const MIN_ENCODED_SIZE: usize = 28;

    fn decode(decoder: &mut Decoder<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            font_family: decode_ak_string(decoder)?,
            font_size: decode_ak_string(decoder)?,
            font_weight: decode_ak_string(decoder)?,
            font_style: decode_ak_string(decoder)?,
            color: decode_ak_string(decoder)?,
            background_color: decode_ak_string(decoder)?,
            text_decoration: decode_ak_string(decoder)?,
        })
    }
}

/// `WebView::AccessibilityTextGeometry`, matching `AccessibilityNodeData.cpp`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AccessibilityTextGeometry {
    pub data: Vec<i32>,
    pub line_end_x: Vec<i32>,
}

#[derive(Clone, Copy, Debug, Default)]
struct GeometryLayout {
    line_count: usize,
    character_count: usize,
    has_character_y: bool,
}

impl AccessibilityTextGeometry {
    /// Builds packed geometry from per-line metadata and per-character offsets relative to the node's top-left.
    pub fn from_lines(
        line_breaks: &[i32],
        line_tops: &[i32],
        line_heights: &[i32],
        line_end_x: &[i32],
        character_offsets: &[(i32, i32)],
    ) -> Self {
        assert_eq!(line_breaks.len(), line_tops.len());
        assert_eq!(line_breaks.len(), line_heights.len());
        let has_character_y = character_offsets.iter().enumerate().any(|(idx, &(_, y))| {
            let line = line_index_for_char(line_breaks, idx);
            line_tops.get(line) != Some(&y)
        });
        let coords = if has_character_y { 2 } else { 1 };
        let mut data =
            Vec::with_capacity(TEXT_GEOMETRY_HEADER_SIZE + 3 * line_breaks.len() + coords * character_offsets.len());
        data.push(line_breaks.len() as i32);
        data.push(i32::from(has_character_y));
        data.extend_from_slice(line_breaks);
        data.extend_from_slice(line_tops);
        data.extend_from_slice(line_heights);
        data.extend(character_offsets.iter().map(|&(x, _)| x));
        if has_character_y {
            data.extend(character_offsets.iter().map(|&(_, y)| y));
        }
        Self {
            data,
            line_end_x: line_end_x.to_vec(),
        }
    }

    fn layout(&self) -> GeometryLayout {
        if self.data.len() < TEXT_GEOMETRY_HEADER_SIZE || self.data[0] < 0 || (self.data[1] != 0 && self.data[1] != 1) {
            return GeometryLayout::default();
        }
        let line_count = self.data[0] as usize;
        let has_character_y = self.data[1] == 1;
        let Some(after_header) = self.data.len().checked_sub(TEXT_GEOMETRY_HEADER_SIZE) else {
            return GeometryLayout::default();
        };
        if line_count > after_header / 3 {
            return GeometryLayout::default();
        }
        let rest = after_header - 3 * line_count;
        if has_character_y && !rest.is_multiple_of(2) {
            return GeometryLayout::default();
        }
        let character_count = if has_character_y { rest / 2 } else { rest };
        GeometryLayout {
            line_count,
            character_count,
            has_character_y,
        }
    }

    fn section(&self, index: usize) -> &[i32] {
        let line_count = self.layout().line_count;
        if line_count == 0 {
            return &[];
        }
        let start = TEXT_GEOMETRY_HEADER_SIZE + index * line_count;
        let end = start + line_count;
        self.data.get(start..end).unwrap_or(&[])
    }

    pub fn line_count(&self) -> usize {
        self.layout().line_count
    }

    pub fn character_count(&self) -> usize {
        self.layout().character_count
    }

    pub fn line_break_character_offsets(&self) -> &[i32] {
        self.section(0)
    }

    pub fn line_tops(&self) -> &[i32] {
        self.section(1)
    }

    pub fn line_heights(&self) -> &[i32] {
        self.section(2)
    }

    pub fn line_of(&self, index: usize) -> usize {
        line_index_for_char(self.line_break_character_offsets(), index)
    }

    /// Top-left position of character `index` relative to the node's bounds.
    pub fn character_offset(&self, index: usize) -> IntPoint {
        let layout = self.layout();
        if index >= layout.character_count {
            return IntPoint::default();
        }
        let x_start = TEXT_GEOMETRY_HEADER_SIZE + 3 * layout.line_count;
        let x = self.data[x_start + index];
        if layout.has_character_y {
            return IntPoint {
                x,
                y: self.data[x_start + layout.character_count + index],
            };
        }
        let line = self.line_of(index);
        let y = self.line_tops().get(line).copied().unwrap_or(0);
        IntPoint { x, y }
    }

    /// Bounding rectangle for character `index` in viewport-relative CSS pixels.
    pub fn character_rect(&self, index: usize, node_bounds: CssRect) -> CssRect {
        let layout = self.layout();
        if index >= layout.character_count {
            return CssRect {
                x: node_bounds.x,
                y: node_bounds.y,
                width: 2.0,
                height: node_bounds.height.max(14.0),
            };
        }
        let offset = self.character_offset(index);
        let line = self.line_of(index);
        let line_height = self
            .line_heights()
            .get(line)
            .copied()
            .filter(|&h| h > 0)
            .map_or(node_bounds.height.max(14.0), |h| h as f32);
        let next_line_start = self
            .line_break_character_offsets()
            .get(line + 1)
            .copied()
            .map(|start| start.max(0) as usize)
            .unwrap_or(layout.character_count);
        let right_x = if index + 1 < next_line_start && index + 1 < layout.character_count {
            self.character_offset(index + 1).x as f32
        } else if let Some(&end_x) = self.line_end_x.get(line) {
            end_x as f32
        } else {
            node_bounds.width.max(offset.x as f32 + 7.0)
        };
        let width = (right_x - offset.x as f32).max(2.0);
        CssRect {
            x: node_bounds.x + offset.x as f32,
            y: node_bounds.y + offset.y as f32,
            width,
            height: line_height,
        }
    }

    /// Character range `[start, end)` belonging to visual line `line`.
    pub fn line_char_range(&self, line: usize, text_len: usize) -> (usize, usize) {
        let breaks = self.line_break_character_offsets();
        if breaks.is_empty() || line >= breaks.len() {
            return (0, text_len);
        }
        let start = (breaks[line].max(0) as usize).min(text_len);
        let end = breaks
            .get(line + 1)
            .map(|&b| (b.max(0) as usize).min(text_len))
            .unwrap_or(text_len)
            .max(start);
        (start, end)
    }
}

fn line_index_for_char(line_starts: &[i32], index: usize) -> usize {
    let mut first_after = 0usize;
    let mut end = line_starts.len();
    while first_after < end {
        let mid = first_after + (end - first_after) / 2;
        if i64::from(line_starts[mid]) <= index as i64 {
            first_after = mid + 1;
        } else {
            end = mid;
        }
    }
    first_after.saturating_sub(1)
}

impl Encode for AccessibilityTextGeometry {
    fn encode(&self, encoder: &mut Encoder) -> Result<(), EncodeError> {
        encoder.encode(&self.data)?;
        encoder.encode(&self.line_end_x)
    }
}

impl Decode for AccessibilityTextGeometry {
    const MIN_ENCODED_SIZE: usize = 8;

    fn decode(decoder: &mut Decoder<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            data: decoder.decode()?,
            line_end_x: decoder.decode()?,
        })
    }
}

/// `WebView::AccessibilityNodeData`, matching `AccessibilityNodeData.cpp` field-for-field.
#[derive(Clone, Debug, PartialEq)]
pub struct AccessibilityNodeData {
    pub id: i64,
    pub parent_id: i64,
    pub child_ids: Vec<i64>,
    pub role: String,
    pub name: String,
    pub display: String,
    pub bounds: Rect,
    pub is_focused: bool,
    pub is_disabled: bool,
    pub has_click_listener: bool,
    pub heading_level: i32,
    pub hierarchical_level: i32,
    pub is_selected: bool,
    pub checked_state: CheckedState,
    pub expanded_state: ExpandedState,
    pub is_editable: bool,
    pub is_multi_line: bool,
    pub is_password: bool,
    pub is_read_only: bool,
    pub is_required: bool,
    pub is_invalid: bool,
    pub is_multi_selectable: bool,
    pub pressed_state: PressedState,
    pub is_visited: bool,
    pub caret_offset: i32,
    pub selection_start: i32,
    pub selection_end: i32,
    pub details: Option<AccessibilityNodeDetails>,
    pub text_style: Option<AccessibilityTextStyle>,
    pub text_geometry: Option<AccessibilityTextGeometry>,
}

impl Default for AccessibilityNodeData {
    fn default() -> Self {
        Self {
            id: 0,
            parent_id: -1,
            child_ids: Vec::new(),
            role: String::new(),
            name: String::new(),
            display: String::new(),
            bounds: Rect::default(),
            is_focused: false,
            is_disabled: false,
            has_click_listener: false,
            heading_level: 0,
            hierarchical_level: 0,
            is_selected: false,
            checked_state: CheckedState::NotApplicable,
            expanded_state: ExpandedState::NotApplicable,
            is_editable: false,
            is_multi_line: false,
            is_password: false,
            is_read_only: false,
            is_required: false,
            is_invalid: false,
            is_multi_selectable: false,
            pressed_state: PressedState::NotApplicable,
            is_visited: false,
            caret_offset: -1,
            selection_start: -1,
            selection_end: -1,
            details: None,
            text_style: None,
            text_geometry: None,
        }
    }
}

impl Encode for AccessibilityNodeData {
    fn encode(&self, encoder: &mut Encoder) -> Result<(), EncodeError> {
        encoder.encode(&self.id)?;
        encoder.encode(&self.parent_id)?;
        encoder.encode(&self.child_ids)?;
        encode_utf16_fly(&self.role, encoder)?;
        encode_ak_string(&self.name, encoder)?;
        encode_utf16_fly(&self.display, encoder)?;
        encode_rect(&self.bounds, encoder)?;
        encoder.encode(&self.is_focused)?;
        encoder.encode(&self.is_disabled)?;
        encoder.encode(&self.has_click_listener)?;
        encoder.encode(&self.heading_level)?;
        encoder.encode(&self.hierarchical_level)?;
        encoder.encode(&self.is_selected)?;
        encoder.encode(&self.checked_state)?;
        encoder.encode(&self.expanded_state)?;
        encoder.encode(&self.is_editable)?;
        encoder.encode(&self.is_multi_line)?;
        encoder.encode(&self.is_password)?;
        encoder.encode(&self.is_read_only)?;
        encoder.encode(&self.is_required)?;
        encoder.encode(&self.is_invalid)?;
        encoder.encode(&self.is_multi_selectable)?;
        encoder.encode(&self.pressed_state)?;
        encoder.encode(&self.is_visited)?;
        encoder.encode(&self.caret_offset)?;
        encoder.encode(&self.selection_start)?;
        encoder.encode(&self.selection_end)?;
        encoder.encode(&self.details)?;
        encoder.encode(&self.text_style)?;
        encoder.encode(&self.text_geometry)
    }
}

impl Decode for AccessibilityNodeData {
    const MIN_ENCODED_SIZE: usize = 87;

    fn decode(decoder: &mut Decoder<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            id: decoder.decode()?,
            parent_id: decoder.decode()?,
            child_ids: decoder.decode()?,
            role: decode_utf16_fly(decoder)?,
            name: decode_ak_string(decoder)?,
            display: decode_utf16_fly(decoder)?,
            bounds: decoder.decode()?,
            is_focused: decoder.decode()?,
            is_disabled: decoder.decode()?,
            has_click_listener: decoder.decode()?,
            heading_level: decoder.decode()?,
            hierarchical_level: decoder.decode()?,
            is_selected: decoder.decode()?,
            checked_state: decoder.decode()?,
            expanded_state: decoder.decode()?,
            is_editable: decoder.decode()?,
            is_multi_line: decoder.decode()?,
            is_password: decoder.decode()?,
            is_read_only: decoder.decode()?,
            is_required: decoder.decode()?,
            is_invalid: decoder.decode()?,
            is_multi_selectable: decoder.decode()?,
            pressed_state: decoder.decode()?,
            is_visited: decoder.decode()?,
            caret_offset: decoder.decode()?,
            selection_start: decoder.decode()?,
            selection_end: decoder.decode()?,
            details: decoder.decode()?,
            text_style: decoder.decode()?,
            text_geometry: decoder.decode()?,
        })
    }
}

/// `WebView::AccessibilityTreeDelta`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AccessibilityTreeDelta {
    pub changed_nodes: Vec<AccessibilityNodeData>,
    pub removed_ids: Vec<i64>,
}

impl Encode for AccessibilityTreeDelta {
    fn encode(&self, encoder: &mut Encoder) -> Result<(), EncodeError> {
        encoder.encode(&self.changed_nodes)?;
        encoder.encode(&self.removed_ids)
    }
}

impl Decode for AccessibilityTreeDelta {
    const MIN_ENCODED_SIZE: usize = 8;

    fn decode(decoder: &mut Decoder<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            changed_nodes: decoder.decode()?,
            removed_ids: decoder.decode()?,
        })
    }
}

/// `WebView::ContentBlockingState`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum ContentBlockingState {
    #[default]
    Unavailable = 0,
    Disabled = 1,
    SiteDisabled = 2,
    Enabled = 3,
    NoRules = 4,
}

impl Encode for ContentBlockingState {
    fn encode(&self, encoder: &mut Encoder) -> Result<(), EncodeError> {
        encoder.encode(&(*self as u8))
    }
}

impl Decode for ContentBlockingState {
    const MIN_ENCODED_SIZE: usize = 1;

    fn decode(decoder: &mut Decoder<'_>) -> Result<Self, DecodeError> {
        match decoder.decode::<u8>()? {
            0 => Ok(Self::Unavailable),
            1 => Ok(Self::Disabled),
            2 => Ok(Self::SiteDisabled),
            3 => Ok(Self::Enabled),
            4 => Ok(Self::NoRules),
            _ => Err(DecodeError::InvalidValue("ContentBlockingState")),
        }
    }
}

/// `WebView::BlockedResource`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BlockedResource {
    pub host: String,
    pub kind: String,
}

impl Encode for BlockedResource {
    fn encode(&self, encoder: &mut Encoder) -> Result<(), EncodeError> {
        encode_ak_string(&self.host, encoder)?;
        encode_ak_string(&self.kind, encoder)
    }
}

impl Decode for BlockedResource {
    const MIN_ENCODED_SIZE: usize = 8;

    fn decode(decoder: &mut Decoder<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            host: decode_ak_string(decoder)?,
            kind: decode_ak_string(decoder)?,
        })
    }
}

/// `WebView::ContentBlockingSnapshot`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContentBlockingSnapshot {
    pub site: Option<String>,
    pub state: ContentBlockingState,
    pub blocked_resources: Vec<BlockedResource>,
}

impl ContentBlockingSnapshot {
    pub fn blocked_count(&self) -> usize {
        self.blocked_resources.len()
    }

    pub fn is_enabled(&self) -> bool {
        matches!(
            self.state,
            ContentBlockingState::Enabled | ContentBlockingState::NoRules
        )
    }
}

impl Encode for ContentBlockingSnapshot {
    fn encode(&self, encoder: &mut Encoder) -> Result<(), EncodeError> {
        encoder.encode(&self.site)?;
        encoder.encode(&self.state)?;
        encoder.encode(&self.blocked_resources)
    }
}

impl Decode for ContentBlockingSnapshot {
    const MIN_ENCODED_SIZE: usize = 6;

    fn decode(decoder: &mut Decoder<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            site: decoder.decode()?,
            state: decoder.decode()?,
            blocked_resources: decoder.decode()?,
        })
    }
}

/// Converts parent-relative bounds on nodes in tree order to viewport-relative bounds.
///
/// Mirrors `WebView::resolve_accessibility_bounds` in `AccessibilityNodeData.cpp`.
pub fn resolve_accessibility_bounds(nodes_in_tree_order: &mut [AccessibilityNodeData]) {
    let mut origins: HashMap<i64, IntPoint> = HashMap::with_capacity(nodes_in_tree_order.len());
    for node in nodes_in_tree_order {
        let parent_origin = origins.get(&node.parent_id).copied().unwrap_or_default();
        if node.bounds == Rect::default() {
            origins.insert(node.id, parent_origin);
            continue;
        }
        node.bounds.x = node.bounds.x.saturating_add(parent_origin.x);
        node.bounds.y = node.bounds.y.saturating_add(parent_origin.y);
        origins.insert(
            node.id,
            IntPoint {
                x: node.bounds.x,
                y: node.bounds.y,
            },
        );
    }
}

/// Lightweight summary of an accessibility element with viewport-relative CSS pixel bounds.
#[derive(Clone, Debug, PartialEq)]
pub struct A11yElement {
    pub node_id: i64,
    pub role: String,
    pub name: String,
    pub url: Option<String>,
    pub bounds: CssRect,
    pub is_editable: bool,
    pub is_disabled: bool,
    pub heading_level: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeltaApplyResult {
    Applied { removed_ids: Vec<i64> },
    NeedsFullTree,
}

fn rect_to_css(rect: Rect) -> CssRect {
    CssRect {
        x: rect.x as f32,
        y: rect.y as f32,
        width: rect.width as f32,
        height: rect.height as f32,
    }
}

fn is_empty_rect(rect: Rect) -> bool {
    rect == Rect::default()
}

fn sanitize_tree(nodes: Vec<AccessibilityNodeData>) -> (Vec<AccessibilityNodeData>, i64, bool) {
    let mut repaired = false;
    let mut index_by_id: HashMap<i64, usize> = HashMap::with_capacity(nodes.len());
    let mut root_id = -1i64;
    for (idx, node) in nodes.iter().enumerate() {
        if index_by_id.contains_key(&node.id) {
            continue;
        }
        index_by_id.insert(node.id, idx);
        if node.parent_id == -1 && root_id == -1 {
            root_id = node.id;
        }
    }
    if root_id == -1 {
        return (Vec::new(), -1, !nodes.is_empty());
    }

    let mut accepted_children: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut parent_of: HashMap<i64, i64> = HashMap::new();
    let mut visited: HashSet<i64> = HashSet::new();
    let mut queue: VecDeque<(i64, usize)> = VecDeque::new();

    visited.insert(root_id);
    parent_of.insert(root_id, -1);
    queue.push_back((root_id, 0));

    while let Some((id, depth)) = queue.pop_front() {
        let node = &nodes[index_by_id[&id]];
        let mut kept_children = Vec::new();
        if depth < MAX_TREE_DEPTH {
            for &child_id in &node.child_ids {
                if !index_by_id.contains_key(&child_id) || visited.contains(&child_id) {
                    continue;
                }
                visited.insert(child_id);
                parent_of.insert(child_id, id);
                kept_children.push(child_id);
                queue.push_back((child_id, depth + 1));
            }
        }
        accepted_children.insert(id, kept_children);
    }

    let input_len = nodes.len();
    let mut result = Vec::with_capacity(visited.len());
    let mut emitted = HashSet::with_capacity(visited.len());
    for mut node in nodes {
        if !visited.contains(&node.id) || !emitted.insert(node.id) {
            continue;
        }
        let parent_id = parent_of[&node.id];
        let child_ids = accepted_children.remove(&node.id).unwrap_or_default();
        if node.parent_id != parent_id || node.child_ids != child_ids {
            repaired = true;
        }
        node.parent_id = parent_id;
        node.child_ids = child_ids;
        result.push(node);
    }
    if result.len() != input_len {
        repaired = true;
    }
    (result, root_id, repaired)
}

/// Live sanitized accessibility tree for a single view.
///
/// Nodes retain their raw parent-relative bounds so incremental deltas moving an ancestor shift its subtree without
/// double-translating coordinates. Use [`Self::bounds_in_viewport`] to read viewport-relative CSS pixel boxes.
#[derive(Clone, Debug)]
pub struct A11yTree {
    nodes: HashMap<i64, AccessibilityNodeData>,
    root_id: i64,
    sequence: u64,
    whole_tree_was_repaired: bool,
    focused_node_id: Option<i64>,
    generation: u64,
}

impl Default for A11yTree {
    fn default() -> Self {
        Self {
            nodes: HashMap::new(),
            root_id: -1,
            sequence: 0,
            whole_tree_was_repaired: false,
            focused_node_id: None,
            generation: 0,
        }
    }
}

impl A11yTree {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn update_tree(&mut self, nodes: Vec<AccessibilityNodeData>, sequence: u64) {
        let (sanitized, root_id, repaired) = sanitize_tree(nodes);
        self.nodes.clear();
        self.nodes.reserve(sanitized.len());
        self.root_id = root_id;
        self.sequence = sequence;
        self.whole_tree_was_repaired = repaired;
        self.focused_node_id = None;
        self.generation = self.generation.wrapping_add(1);
        for node in sanitized {
            if node.is_focused {
                self.focused_node_id = Some(node.id);
            }
            self.nodes.insert(node.id, node);
        }
    }

    pub fn apply_delta(
        &mut self,
        delta: AccessibilityTreeDelta,
        base_sequence: u64,
        sequence: u64,
    ) -> DeltaApplyResult {
        if self.whole_tree_was_repaired || base_sequence != self.sequence {
            return DeltaApplyResult::NeedsFullTree;
        }
        match self.apply_delta_unsequenced(delta) {
            Some(removed_ids) => {
                self.sequence = sequence;
                DeltaApplyResult::Applied { removed_ids }
            }
            None => DeltaApplyResult::NeedsFullTree,
        }
    }

    pub fn apply_delta_unsequenced(&mut self, delta: AccessibilityTreeDelta) -> Option<Vec<i64>> {
        if self.root_id == -1 {
            return None;
        }

        let mut changed: HashMap<i64, &AccessibilityNodeData> = HashMap::with_capacity(delta.changed_nodes.len());
        for node in &delta.changed_nodes {
            if node.id < 0 || changed.insert(node.id, node).is_some() {
                return None;
            }
        }

        let mut removed: HashSet<i64> = HashSet::with_capacity(delta.removed_ids.len());
        for &id in &delta.removed_ids {
            if id < 0 || id == self.root_id || !self.nodes.contains_key(&id) || changed.contains_key(&id) {
                return None;
            }
            if !removed.insert(id) {
                return None;
            }
        }

        let final_node = |id: i64| -> Option<&AccessibilityNodeData> {
            if let Some(&node) = changed.get(&id) {
                return Some(node);
            }
            if removed.contains(&id) {
                return None;
            }
            self.nodes.get(&id)
        };

        let mut new_parent: HashMap<i64, i64> = HashMap::new();
        for node in &delta.changed_nodes {
            for &child_id in &node.child_ids {
                if child_id < 0 || child_id == self.root_id || final_node(child_id).is_none() {
                    return None;
                }
                if new_parent.insert(child_id, node.id).is_some() {
                    return None;
                }
            }
        }

        let old_parent_of = |id: i64| self.nodes.get(&id).map(|node| node.parent_id);
        let keeps_child_list = |id: i64| !changed.contains_key(&id) && !removed.contains(&id);

        for node in &delta.changed_nodes {
            if node.id != self.root_id && !self.nodes.contains_key(&node.id) && !new_parent.contains_key(&node.id) {
                return None;
            }
        }
        for (&child_id, &parent_id) in &new_parent {
            if let Some(old_parent) = old_parent_of(child_id)
                && old_parent != parent_id
                && keeps_child_list(old_parent)
            {
                return None;
            }
        }

        let check_left_behind = |id: i64| -> bool {
            self.nodes[&id]
                .child_ids
                .iter()
                .all(|child_id| removed.contains(child_id) || new_parent.contains_key(child_id))
        };
        for node in &delta.changed_nodes {
            if self.nodes.contains_key(&node.id) && !check_left_behind(node.id) {
                return None;
            }
        }
        for &id in &removed {
            let old_parent = old_parent_of(id)?;
            if !check_left_behind(id) || keeps_child_list(old_parent) {
                return None;
            }
        }

        let final_parent_of = |id: i64| -> Option<i64> { new_parent.get(&id).copied().or_else(|| old_parent_of(id)) };

        let mut depth_of: HashMap<i64, usize> = HashMap::new();
        depth_of.insert(self.root_id, 0);
        let mut depth_in_final_tree = |id: i64| -> Option<usize> {
            let mut chain = Vec::new();
            let mut current = id;
            while !depth_of.contains_key(&current) {
                if chain.len() > MAX_TREE_DEPTH {
                    return None;
                }
                chain.push(current);
                let parent = final_parent_of(current)?;
                if parent == -1 {
                    return None;
                }
                current = parent;
            }
            let mut depth = depth_of[&current];
            for node_id in chain.into_iter().rev() {
                depth = depth.checked_add(1)?;
                depth_of.insert(node_id, depth);
            }
            (depth <= MAX_TREE_DEPTH).then_some(depth)
        };

        let mut walked: HashSet<i64> = HashSet::new();
        for (&moved_id, &parent_id) in &new_parent {
            if old_parent_of(moved_id) == Some(parent_id) || walked.contains(&moved_id) {
                continue;
            }
            let depth = depth_in_final_tree(moved_id)?;
            let mut stack = vec![(moved_id, depth)];
            while let Some((id, node_depth)) = stack.pop() {
                if !walked.insert(id) {
                    continue;
                }
                let node = final_node(id)?;
                if !node.child_ids.is_empty() && node_depth >= MAX_TREE_DEPTH {
                    return None;
                }
                for &child_id in &node.child_ids {
                    stack.push((child_id, node_depth + 1));
                }
            }
        }

        // Compute final parents and unchanged-node reparenting before mutating `self.nodes`.
        let computed_parents: HashMap<i64, i64> = delta
            .changed_nodes
            .iter()
            .map(|node| {
                let parent_id = if node.id == self.root_id {
                    -1
                } else {
                    final_parent_of(node.id).unwrap_or(-1)
                };
                (node.id, parent_id)
            })
            .collect();
        let unchanged_reparent: Vec<(i64, i64)> = new_parent
            .iter()
            .filter(|(child_id, _)| !changed.contains_key(child_id))
            .map(|(&child_id, &parent_id)| (child_id, parent_id))
            .collect();
        drop(changed);

        // Mutation phase: all invariants passed.
        let removed_ids = delta.removed_ids;
        for &id in &removed_ids {
            self.nodes.remove(&id);
        }
        for (child_id, parent_id) in unchanged_reparent {
            if let Some(node) = self.nodes.get_mut(&child_id) {
                node.parent_id = parent_id;
            }
        }
        for mut changed_node in delta.changed_nodes {
            let id = changed_node.id;
            let is_focused = changed_node.is_focused;
            changed_node.parent_id = computed_parents[&id];
            self.nodes.insert(id, changed_node);
            if is_focused {
                self.focused_node_id = Some(id);
            } else if self.focused_node_id == Some(id) {
                self.focused_node_id = None;
            }
        }
        if let Some(focused) = self.focused_node_id
            && !self.nodes.contains_key(&focused)
        {
            self.focused_node_id = None;
        }
        self.generation = self.generation.wrapping_add(1);
        Some(removed_ids)
    }

    pub fn set_focused_node(&mut self, node_id: i64) {
        self.focused_node_id = self.nodes.contains_key(&node_id).then_some(node_id);
        for (&id, node) in &mut self.nodes {
            node.is_focused = id == node_id;
        }
        self.generation = self.generation.wrapping_add(1);
    }

    pub fn node(&self, id: i64) -> Option<&AccessibilityNodeData> {
        self.nodes.get(&id)
    }

    pub fn root(&self) -> Option<&AccessibilityNodeData> {
        (self.root_id != -1).then(|| self.nodes.get(&self.root_id)).flatten()
    }

    pub fn root_id(&self) -> i64 {
        self.root_id
    }

    pub fn focused_node_id(&self) -> Option<i64> {
        self.focused_node_id
    }

    pub fn sequence(&self) -> u64 {
        self.sequence
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// Computes viewport-relative CSS pixel bounds for `node_id` by summing ancestor origins.
    pub fn bounds_in_viewport(&self, node_id: i64) -> CssRect {
        let Some(node) = self.node(node_id) else {
            return CssRect::default();
        };
        self.bounds_in_viewport_of(node)
    }

    pub fn bounds_in_viewport_of(&self, node: &AccessibilityNodeData) -> CssRect {
        let mut bounds = node.bounds;
        if is_empty_rect(bounds) {
            return CssRect::default();
        }
        let mut parent_id = node.parent_id;
        let mut steps = 0usize;
        while parent_id != -1 && steps <= MAX_TREE_DEPTH {
            let Some(ancestor) = self.nodes.get(&parent_id) else {
                break;
            };
            bounds.x = bounds.x.saturating_add(ancestor.bounds.x);
            bounds.y = bounds.y.saturating_add(ancestor.bounds.y);
            parent_id = ancestor.parent_id;
            steps += 1;
        }
        rect_to_css(bounds)
    }

    /// All reachable node IDs in DFS document order.
    pub fn nodes_in_dfs_order(&self) -> Vec<i64> {
        let mut out = Vec::with_capacity(self.nodes.len());
        if self.root_id == -1 || !self.nodes.contains_key(&self.root_id) {
            return out;
        }
        let mut stack = vec![self.root_id];
        while let Some(id) = stack.pop() {
            let Some(node) = self.nodes.get(&id) else {
                continue;
            };
            out.push(id);
            for &child_id in node.child_ids.iter().rev() {
                stack.push(child_id);
            }
        }
        out
    }

    pub fn clickable_elements(&self) -> Vec<A11yElement> {
        self.filter_elements(is_clickable_node)
    }

    pub fn links(&self) -> Vec<A11yElement> {
        self.filter_elements(is_link_node)
    }

    pub fn editable_inputs(&self) -> Vec<A11yElement> {
        self.filter_elements(is_editable_node)
    }

    pub fn images(&self) -> Vec<A11yElement> {
        self.filter_elements(is_image_node)
    }

    pub fn media(&self) -> Vec<A11yElement> {
        self.filter_elements(is_media_node)
    }

    pub fn headings(&self) -> Vec<A11yElement> {
        self.filter_elements(is_heading_node)
    }

    pub fn text_leaf_ids(&self) -> Vec<i64> {
        self.nodes_in_dfs_order()
            .into_iter()
            .filter(|&id| self.nodes.get(&id).is_some_and(is_text_leaf_node))
            .collect()
    }

    pub fn text_leaves(&self) -> Vec<&AccessibilityNodeData> {
        self.nodes_in_dfs_order()
            .into_iter()
            .filter_map(|id| self.nodes.get(&id).filter(|node| is_text_leaf_node(node)))
            .collect()
    }

    /// Estimates the current viewport scroll offset `(scroll_x, scroll_y)` in CSS pixels
    /// from the root document node and its top-level children (`boundingClientRect` coordinates).
    pub fn scroll_offset(&self) -> (f64, f64) {
        let mut min_x = 0.0_f64;
        let mut min_y = 0.0_f64;
        let mut inspect = |node: &AccessibilityNodeData| {
            if !is_empty_rect(node.bounds) {
                min_x = min_x.min(f64::from(node.bounds.x));
                min_y = min_y.min(f64::from(node.bounds.y));
            }
        };
        if let Some(root) = self.node(self.root_id) {
            inspect(root);
            for &child_id in &root.child_ids {
                if let Some(child) = self.node(child_id) {
                    inspect(child);
                    for &grandchild_id in &child.child_ids {
                        if let Some(grandchild) = self.node(grandchild_id) {
                            inspect(grandchild);
                        }
                    }
                }
            }
        }
        ((-min_x).max(0.0), (-min_y).max(0.0))
    }

    /// Estimates the rendered document content `(width, height)` in CSS pixels from node bounds.
    pub fn document_extent(&self) -> (f64, f64) {
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for node in self.nodes.values() {
            let rect = self.bounds_in_viewport_of(node);
            if rect.width <= 0.0 && rect.height <= 0.0 {
                continue;
            }
            min_x = min_x.min(rect.x);
            min_y = min_y.min(rect.y);
            max_x = max_x.max(rect.x + rect.width);
            max_y = max_y.max(rect.y + rect.height);
        }
        if !min_x.is_finite() || !min_y.is_finite() {
            return (0.0, 0.0);
        }
        (
            f64::from((max_x - min_x).max(0.0)),
            f64::from((max_y - min_y).max(0.0)),
        )
    }

    /// Resolves the enclosing link URL for the `match_index`-th case-insensitive match of `query` in DFS text order.
    pub fn link_url_for_search_match(&self, query: &str, match_index: usize) -> Option<String> {
        let needle = query.to_lowercase();
        if needle.is_empty() {
            return None;
        }
        let mut seen = 0usize;
        for node in self.text_leaves() {
            let haystack = node.name.to_lowercase();
            let mut count = 0usize;
            let mut start = 0usize;
            while let Some(pos) = haystack[start..].find(&needle) {
                count += 1;
                start += pos + needle.len();
            }
            if count == 0 {
                continue;
            }
            if match_index < seen + count {
                let mut current = Some(node.id);
                let mut steps = 0usize;
                while let Some(id) = current
                    && steps <= MAX_TREE_DEPTH
                {
                    let ancestor = self.nodes.get(&id)?;
                    if is_link_node(ancestor)
                        && let Some(url) = ancestor
                            .details
                            .as_ref()
                            .map(|d| d.url.trim())
                            .filter(|u| !u.is_empty())
                    {
                        return Some(url.to_owned());
                    }
                    current = (ancestor.parent_id != -1).then_some(ancestor.parent_id);
                    steps += 1;
                }
                return None;
            }
            seen += count;
        }
        None
    }

    /// Returns the node's own name if non-empty, or concatenates descendant text leaf names.
    pub fn accessible_text(&self, node_id: i64) -> String {
        let Some(node) = self.nodes.get(&node_id) else {
            return String::new();
        };
        if !node.name.is_empty() {
            return node.name.clone();
        }
        let mut parts = Vec::new();
        let mut stack = node.child_ids.iter().rev().copied().collect::<Vec<_>>();
        while let Some(id) = stack.pop() {
            let Some(child) = self.nodes.get(&id) else {
                continue;
            };
            if is_text_leaf_node(child) {
                parts.push(child.name.as_str());
            } else {
                for &grandchild in child.child_ids.iter().rev() {
                    stack.push(grandchild);
                }
            }
        }
        parts.join(" ")
    }

    /// Walks up from `node_id` (inclusive) to find the nearest link ancestor's non-empty URL.
    pub fn enclosing_link_url(&self, node_id: i64) -> Option<String> {
        let mut current = node_id;
        let mut steps = 0usize;
        while current != -1 && steps <= MAX_TREE_DEPTH {
            let node = self.nodes.get(&current)?;
            if node.role == "link"
                && let Some(url) = node.details.as_ref().map(|d| d.url.as_str()).filter(|u| !u.is_empty())
            {
                return Some(url.to_owned());
            }
            current = node.parent_id;
            steps += 1;
        }
        None
    }

    /// Hit-tests viewport-relative CSS pixel coordinates, returning the deepest node containing `(x, y)`.
    pub fn hit_test(&self, x: f32, y: f32) -> Option<&AccessibilityNodeData> {
        if self.root_id == -1 {
            return None;
        }
        self.hit_test_recursive(self.root_id, x, y, 0)
    }

    fn hit_test_recursive(&self, node_id: i64, x: f32, y: f32, depth: usize) -> Option<&AccessibilityNodeData> {
        if depth > MAX_TREE_DEPTH {
            return None;
        }
        let current = self.nodes.get(&node_id)?;
        let (child_x, child_y) = if is_empty_rect(current.bounds) {
            (x, y)
        } else {
            (x - current.bounds.x as f32, y - current.bounds.y as f32)
        };
        for &child_id in current.child_ids.iter().rev() {
            if let Some(hit) = self.hit_test_recursive(child_id, child_x, child_y, depth + 1) {
                return Some(hit);
            }
        }
        let rect = rect_to_css(current.bounds);
        if rect.width > 0.0
            && rect.height > 0.0
            && x >= rect.x
            && x < rect.x + rect.width
            && y >= rect.y
            && y < rect.y + rect.height
        {
            return Some(current);
        }
        None
    }

    fn filter_elements(&self, predicate: fn(&AccessibilityNodeData) -> bool) -> Vec<A11yElement> {
        let mut out = Vec::new();
        for id in self.nodes_in_dfs_order() {
            let Some(node) = self.nodes.get(&id) else {
                continue;
            };
            if !predicate(node) {
                continue;
            }
            let name = if node.name.is_empty() {
                self.accessible_text(id)
            } else {
                node.name.clone()
            };
            let url = node
                .details
                .as_ref()
                .map(|d| d.url.clone())
                .filter(|u| !u.is_empty())
                .or_else(|| {
                    if node.role == "link" {
                        None
                    } else {
                        self.enclosing_link_url(node.parent_id)
                    }
                });
            out.push(A11yElement {
                node_id: id,
                role: node.role.clone(),
                name,
                url,
                bounds: self.bounds_in_viewport_of(node),
                is_editable: node.is_editable,
                is_disabled: node.is_disabled,
                heading_level: node.heading_level,
            });
        }
        out
    }
}

pub(crate) fn is_text_leaf_node(node: &AccessibilityNodeData) -> bool {
    node.role == "text leaf" && !node.name.is_empty()
}

pub(crate) fn is_link_node(node: &AccessibilityNodeData) -> bool {
    node.role == "link" || node.details.as_ref().is_some_and(|details| !details.url.is_empty())
}

pub(crate) fn is_editable_node(node: &AccessibilityNodeData) -> bool {
    node.is_editable && !node.is_disabled && !node.is_read_only
}

pub(crate) fn is_image_node(node: &AccessibilityNodeData) -> bool {
    matches!(node.role.as_str(), "image" | "img")
}

pub(crate) fn is_media_node(node: &AccessibilityNodeData) -> bool {
    if matches!(
        node.role.as_str(),
        "audio" | "video" | "application" | "graphics-document" | "graphics-object"
    ) {
        return true;
    }
    node.details.as_ref().is_some_and(|details| {
        let lower = details.url.to_ascii_lowercase();
        [".mp4", ".webm", ".ogg", ".ogv", ".mp3", ".wav", ".flac", ".m3u8"]
            .iter()
            .any(|ext| lower.contains(ext))
    })
}

pub(crate) fn is_heading_node(node: &AccessibilityNodeData) -> bool {
    node.role == "heading" || node.heading_level > 0
}

pub(crate) fn is_clickable_node(node: &AccessibilityNodeData) -> bool {
    if node.is_disabled {
        return false;
    }
    node.has_click_listener
        || node.is_editable
        || is_link_node(node)
        || matches!(
            node.role.as_str(),
            "button"
                | "checkbox"
                | "combobox"
                | "listbox"
                | "menuitem"
                | "menuitemcheckbox"
                | "menuitemradio"
                | "option"
                | "radio"
                | "searchbox"
                | "slider"
                | "spinbutton"
                | "switch"
                | "tab"
                | "textbox"
                | "treeitem"
        )
}

/// Per-`ViewId` storage of live accessibility trees.
#[derive(Debug, Default)]
pub struct A11yTreeStore {
    trees: HashMap<ViewId, A11yTree>,
}

impl A11yTreeStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn update_tree(&mut self, view: ViewId, nodes: Vec<AccessibilityNodeData>, sequence: u64) {
        self.trees.entry(view).or_default().update_tree(nodes, sequence);
    }

    pub fn apply_delta(
        &mut self,
        view: ViewId,
        delta: AccessibilityTreeDelta,
        base_sequence: u64,
        sequence: u64,
    ) -> DeltaApplyResult {
        let Some(tree) = self.trees.get_mut(&view) else {
            return DeltaApplyResult::NeedsFullTree;
        };
        tree.apply_delta(delta, base_sequence, sequence)
    }

    pub fn set_focused_node(&mut self, view: ViewId, node_id: i64) {
        if let Some(tree) = self.trees.get_mut(&view) {
            tree.set_focused_node(node_id);
        }
    }

    pub fn tree(&self, view: ViewId) -> Option<&A11yTree> {
        self.trees.get(&view)
    }

    pub fn tree_mut(&mut self, view: ViewId) -> Option<&mut A11yTree> {
        self.trees.get_mut(&view)
    }

    pub fn remove_view(&mut self, view: ViewId) -> Option<A11yTree> {
        self.trees.remove(&view)
    }
}

#[cfg(test)]
mod a11y_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn node(
        id: i64,
        parent_id: i64,
        child_ids: Vec<i64>,
        role: &str,
        name: &str,
        bounds: Rect,
    ) -> AccessibilityNodeData {
        AccessibilityNodeData {
            id,
            parent_id,
            child_ids,
            role: role.to_owned(),
            name: name.to_owned(),
            bounds,
            ..AccessibilityNodeData::default()
        }
    }

    fn round_trip<T: Encode + Decode + PartialEq + std::fmt::Debug>(value: &T) {
        let mut encoder = Encoder::new();
        encoder.encode(value).unwrap();
        let (bytes, attachments) = encoder.finish();
        assert!(attachments.is_empty());
        let mut decoder = Decoder::new(&bytes, []);
        let decoded: T = decoder.decode().unwrap();
        assert_eq!(&decoded, value);
        assert!(decoder.is_at_end());
    }

    #[test]
    fn accessibility_node_data_round_trip_with_all_optional_sections() {
        let geometry = AccessibilityTextGeometry::from_lines(
            &[0, 6],
            &[0, 18],
            &[18, 20],
            &[48, 40],
            &[
                (0, 0),
                (8, 0),
                (16, 0),
                (24, 0),
                (32, 0),
                (40, 0),
                (0, 19), // triggers per-character y array
                (8, 18),
                (16, 18),
                (24, 18),
                (32, 18),
            ],
        );
        let full = AccessibilityNodeData {
            id: 42,
            parent_id: 1,
            child_ids: vec![43, 44],
            role: "link".to_owned(),
            name: "Hello world".to_owned(),
            display: "inline-block".to_owned(),
            bounds: Rect {
                x: 10,
                y: 20,
                width: 120,
                height: 38,
            },
            is_focused: true,
            is_disabled: false,
            has_click_listener: true,
            heading_level: 2,
            hierarchical_level: 3,
            is_selected: true,
            checked_state: CheckedState::Mixed,
            expanded_state: ExpandedState::Expanded,
            is_editable: false,
            is_multi_line: true,
            is_password: false,
            is_read_only: true,
            is_required: true,
            is_invalid: true,
            is_multi_selectable: true,
            pressed_state: PressedState::Pressed,
            is_visited: true,
            caret_offset: 4,
            selection_start: 1,
            selection_end: 5,
            details: Some(AccessibilityNodeDetails {
                description: "desc".to_owned(),
                value: "val".to_owned(),
                text_control_selection_utf16: Some(AccessibilityTextRange { start: 2, end: 7 }),
                text_control_origin: IntPoint { x: -3, y: 9 },
                url: "https://example.com/next".to_owned(),
                language: "en-US".to_owned(),
                live: "polite".to_owned(),
                keybinding: "Alt+N".to_owned(),
                column_span: 2,
                row_span: 3,
                cell_column_index: 1,
                table_row_index: 0,
                table_row_count: 5,
                table_column_count: 4,
                table_caption_id: 99,
                table_summary: "summary".to_owned(),
                column_header_ids: vec![10, 11],
                row_header_ids: vec![20],
                value_numeric: Some(0.5),
                value_minimum: Some(0.0),
                value_maximum: Some(1.0),
                value_step: Some(0.1),
            }),
            text_style: Some(AccessibilityTextStyle {
                font_family: "Inter".to_owned(),
                font_size: "16".to_owned(),
                font_weight: "700".to_owned(),
                font_style: "italic".to_owned(),
                color: "#112233".to_owned(),
                background_color: "#ffffff".to_owned(),
                text_decoration: "underline".to_owned(),
            }),
            text_geometry: Some(geometry),
        };
        round_trip(&full);

        // Also check geometry without per-character y array.
        let compact_geo = AccessibilityTextGeometry::from_lines(
            &[0, 3],
            &[0, 16],
            &[16, 16],
            &[24, 24],
            &[(0, 0), (8, 0), (16, 0), (0, 16), (8, 16), (16, 16)],
        );
        assert_eq!(compact_geo.data[1], 0);
        assert_eq!(compact_geo.character_count(), 6);
        assert_eq!(compact_geo.character_offset(4), IntPoint { x: 8, y: 16 });
        round_trip(&compact_geo);
    }

    #[test]
    fn action_value_and_content_blocking_round_trip() {
        for value in [
            AccessibilityActionValue::Empty,
            AccessibilityActionValue::Number(42.5),
            AccessibilityActionValue::Text("hello é".to_owned()),
            AccessibilityActionValue::TextRange(AccessibilityTextRange { start: 3, end: 9 }),
        ] {
            round_trip(&value);
        }

        let snapshot = ContentBlockingSnapshot {
            site: Some("example.com".to_owned()),
            state: ContentBlockingState::Enabled,
            blocked_resources: vec![
                BlockedResource {
                    host: "ads.example".to_owned(),
                    kind: "script".to_owned(),
                },
                BlockedResource {
                    host: "track.example".to_owned(),
                    kind: "image".to_owned(),
                },
            ],
        };
        assert_eq!(snapshot.blocked_count(), 2);
        assert!(snapshot.is_enabled());
        round_trip(&snapshot);
    }

    #[test]
    fn resolves_parent_relative_bounds_and_applies_deltas() {
        let mut nodes = vec![
            node(
                1,
                -1,
                vec![2],
                "document",
                "",
                Rect {
                    x: 10,
                    y: 20,
                    width: 800,
                    height: 600,
                },
            ),
            node(2, 1, vec![3], "generic", "", Rect::default()), // empty bounds inherit origin
            node(
                3,
                2,
                vec![4],
                "link",
                "Next",
                Rect {
                    x: 5,
                    y: 15,
                    width: 60,
                    height: 24,
                },
            ),
            node(
                4,
                3,
                vec![],
                "text leaf",
                "Next",
                Rect {
                    x: 2,
                    y: 3,
                    width: 40,
                    height: 18,
                },
            ),
        ];

        let mut resolved = nodes.clone();
        resolve_accessibility_bounds(&mut resolved);
        assert_eq!(
            resolved[2].bounds,
            Rect {
                x: 15,
                y: 35,
                width: 60,
                height: 24
            }
        );
        assert_eq!(
            resolved[3].bounds,
            Rect {
                x: 17,
                y: 38,
                width: 40,
                height: 18
            }
        );

        let mut tree = A11yTree::new();
        nodes[2].details = Some(AccessibilityNodeDetails {
            url: "https://example.com/p2".to_owned(),
            ..AccessibilityNodeDetails::default()
        });
        tree.update_tree(nodes, 1);
        assert_eq!(
            tree.bounds_in_viewport(4),
            CssRect {
                x: 17.0,
                y: 38.0,
                width: 40.0,
                height: 18.0
            }
        );
        assert_eq!(tree.enclosing_link_url(4).as_deref(), Some("https://example.com/p2"));

        // Delta moves node 3; child 4 shifts automatically without double translation.
        let moved = node(
            3,
            2,
            vec![4],
            "link",
            "Next",
            Rect {
                x: 25,
                y: 15,
                width: 60,
                height: 24,
            },
        );
        let result = tree.apply_delta(
            AccessibilityTreeDelta {
                changed_nodes: vec![moved],
                removed_ids: vec![],
            },
            1,
            2,
        );
        assert_eq!(result, DeltaApplyResult::Applied { removed_ids: vec![] });
        assert_eq!(tree.bounds_in_viewport(4).x, 37.0);

        // Wrong base_sequence forces full tree request.
        assert_eq!(
            tree.apply_delta(AccessibilityTreeDelta::default(), 99, 100),
            DeltaApplyResult::NeedsFullTree
        );
    }

    #[test]
    fn sanitizes_cycles_and_queries_elements_by_role() {
        let mut nodes = vec![
            node(
                1,
                -1,
                vec![2, 3, 4, 5, 6, 999],
                "document",
                "",
                Rect {
                    x: 0,
                    y: 0,
                    width: 800,
                    height: 600,
                },
            ),
            node(
                2,
                1,
                vec![1],
                "button",
                "Submit",
                Rect {
                    x: 10,
                    y: 10,
                    width: 80,
                    height: 30,
                },
            ), // cycle back to 1
            node(
                3,
                1,
                vec![],
                "image",
                "Logo",
                Rect {
                    x: 10,
                    y: 50,
                    width: 40,
                    height: 40,
                },
            ),
            node(
                4,
                1,
                vec![],
                "video",
                "Clip",
                Rect {
                    x: 10,
                    y: 100,
                    width: 320,
                    height: 180,
                },
            ),
            AccessibilityNodeData {
                is_editable: true,
                ..node(
                    5,
                    1,
                    vec![],
                    "textbox",
                    "Search",
                    Rect {
                        x: 10,
                        y: 300,
                        width: 200,
                        height: 28,
                    },
                )
            },
            AccessibilityNodeData {
                heading_level: 1,
                ..node(
                    6,
                    1,
                    vec![],
                    "heading",
                    "Title",
                    Rect {
                        x: 10,
                        y: 350,
                        width: 300,
                        height: 36,
                    },
                )
            },
        ];
        nodes[2].details = Some(AccessibilityNodeDetails {
            url: "https://example.com/logo.png".to_owned(),
            ..AccessibilityNodeDetails::default()
        });

        let mut tree = A11yTree::new();
        tree.update_tree(nodes, 7);
        assert_eq!(tree.len(), 6);
        assert_eq!(tree.node(2).unwrap().child_ids, Vec::<i64>::new());
        assert_eq!(tree.images().len(), 1);
        assert_eq!(tree.media().len(), 1);
        assert_eq!(tree.editable_inputs().len(), 1);
        assert_eq!(tree.headings().len(), 1);
        assert_eq!(tree.links().len(), 1);
        assert!(tree.clickable_elements().iter().any(|el| el.node_id == 2));

        // Repaired whole tree rejects deltas until a clean full tree arrives.
        assert_eq!(
            tree.apply_delta(AccessibilityTreeDelta::default(), 7, 8),
            DeltaApplyResult::NeedsFullTree
        );
    }

    #[test]
    fn document_extent_and_search_match_link_lookup() {
        let mut link = node(
            2,
            1,
            vec![3],
            "link",
            "",
            Rect {
                x: 0,
                y: 1200,
                width: 200,
                height: 20,
            },
        );
        link.details = Some(AccessibilityNodeDetails {
            url: "https://example.com/target".to_owned(),
            ..AccessibilityNodeDetails::default()
        });
        let nodes = vec![
            node(
                1,
                -1,
                vec![2, 4],
                "document",
                "",
                Rect {
                    x: 0,
                    y: 0,
                    width: 800,
                    height: 600,
                },
            ),
            link,
            node(
                3,
                2,
                vec![],
                "text leaf",
                "Read the fret docs",
                Rect {
                    x: 0,
                    y: 0,
                    width: 200,
                    height: 20,
                },
            ),
            node(
                4,
                1,
                vec![],
                "text leaf",
                "Plain fret text",
                Rect {
                    x: 0,
                    y: 2400,
                    width: 200,
                    height: 20,
                },
            ),
        ];
        let mut tree = A11yTree::new();
        tree.update_tree(nodes, 1);
        assert_eq!(tree.document_extent(), (800.0, 2420.0));
        assert_eq!(
            tree.link_url_for_search_match("FRET", 0).as_deref(),
            Some("https://example.com/target")
        );
        assert_eq!(tree.link_url_for_search_match("FRET", 1), None);
    }

    #[test]
    fn scroll_offset_reads_negative_top_level_bounds() {
        let root = node(
            1,
            -1,
            vec![2],
            "document",
            "",
            Rect {
                x: 0,
                y: 0,
                width: 800,
                height: 600,
            },
        );
        let html = node(
            2,
            1,
            vec![],
            "generic",
            "",
            Rect {
                x: -40,
                y: -650,
                width: 900,
                height: 2400,
            },
        );
        let mut tree = A11yTree::default();
        tree.update_tree(vec![root, html], 1);
        assert_eq!(tree.scroll_offset(), (40.0, 650.0));
    }
}
