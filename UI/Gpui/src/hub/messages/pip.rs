/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Hub messages for floating Picture-in-Picture windows.

use libipc_rust::wire::{Decode, DecodeError, Decoder};

use super::{Area, HubEvent, Inbox};
use crate::hub::{Hub, Message, hub_client, hub_server};
use crate::types::{Size, ViewId};

/// Compositing::PictureInPictureControl, in its declaration order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Decode)]
#[repr(u8)]
pub enum PipControl {
    BackToTab = 0,
    Close = 1,
}

#[derive(Clone, Debug)]
pub enum PipEvent {
    Open {
        view: ViewId,
        owner_view: ViewId,
        video_size: Size,
    },
    Hide,
    SetVideoSize {
        video_size: Size,
    },
    Close {
        view: ViewId,
    },
    ControlActivated {
        control: PipControl,
    },
    MouseDownHandled {
        cancelled: bool,
    },
}

impl From<PipEvent> for HubEvent {
    fn from(event: PipEvent) -> Self {
        Self::Pip(event)
    }
}

impl Hub {
    pub fn pip_did_resize(&self, view: ViewId, size: Size) {
        self.post(Message::to_hub(hub_server::PIP_DID_RESIZE).with(&view).with(&size));
    }

    pub fn pip_did_close(&self, view: ViewId, video_keeps_playing: bool) {
        self.post(
            Message::to_hub(hub_server::PIP_DID_CLOSE)
                .with(&view)
                .with(&video_keeps_playing),
        );
    }

    pub fn enable_picture_in_picture_controls(&self, view: ViewId) {
        self.post(Message::to_hub(hub_server::VIEW_ENABLE_PICTURE_IN_PICTURE_CONTROLS).with(&view));
    }

    pub fn set_scales_frames_to_fit(&self, view: ViewId, enabled: bool) {
        self.post(
            Message::to_hub(hub_server::VIEW_SET_SCALES_FRAMES_TO_FIT)
                .with(&view)
                .with(&enabled),
        );
    }
}

#[derive(Default)]
pub(super) struct Pip;

impl Area for Pip {
    fn take(&mut self, inbox: &Inbox, message_id: i32, decoder: &mut Decoder<'_>) -> Result<bool, DecodeError> {
        let (target_view, event) = match message_id {
            hub_client::PIP_OPEN => {
                let view = decoder.decode()?;
                let owner_view = decoder.decode()?;
                let video_size = decoder.decode()?;
                (
                    Some(owner_view),
                    PipEvent::Open {
                        view,
                        owner_view,
                        video_size,
                    },
                )
            }
            hub_client::PIP_HIDE => {
                let view = decoder.decode()?;
                (Some(view), PipEvent::Hide)
            }
            hub_client::PIP_SET_VIDEO_SIZE => {
                let view = decoder.decode()?;
                let video_size = decoder.decode()?;
                (Some(view), PipEvent::SetVideoSize { video_size })
            }
            hub_client::PIP_CLOSE => {
                let view = decoder.decode()?;
                (Some(view), PipEvent::Close { view })
            }
            hub_client::VIEW_PICTURE_IN_PICTURE_CONTROL_ACTIVATED => {
                let view = decoder.decode()?;
                let control = decoder.decode()?;
                (Some(view), PipEvent::ControlActivated { control })
            }
            hub_client::VIEW_FINISH_HANDLING_MOUSE_EVENT => {
                const MOUSE_DOWN: u8 = 0;
                const EVENT_RESULT_CANCELLED: i32 = 3;
                let view = decoder.decode()?;
                let _input_id: u64 = decoder.decode()?;
                let event_type: u8 = decoder.decode()?;
                let rest = decoder.read_bytes(decoder.remaining_bytes())?;
                if event_type != MOUSE_DOWN || rest.len() < 4 {
                    return Ok(true);
                }
                let tail: [u8; 4] = rest[rest.len() - 4..].try_into().unwrap();
                let cancelled = i32::from_ne_bytes(tail) == EVENT_RESULT_CANCELLED;
                (Some(view), PipEvent::MouseDownHandled { cancelled })
            }
            _ => return Ok(false),
        };
        inbox.emit_for(target_view, event);
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use libipc_rust::wire::{Decoder, Encoder};

    use super::*;

    #[test]
    fn decodes_pip_control_and_open_fields() {
        let mut enc = Encoder::new();
        enc.encode(&0u8).unwrap();
        enc.encode(&1u8).unwrap();
        let bytes = enc.finish().0;
        let mut dec = Decoder::new(&bytes, []);
        assert_eq!(dec.decode::<PipControl>().unwrap(), PipControl::BackToTab);
        assert_eq!(dec.decode::<PipControl>().unwrap(), PipControl::Close);

        let mut enc = Encoder::new();
        enc.encode(&42u64).unwrap();
        enc.encode(&7u64).unwrap();
        enc.encode(&Size {
            width: 1280,
            height: 720,
        })
        .unwrap();
        let bytes = enc.finish().0;
        let mut dec = Decoder::new(&bytes, []);
        assert_eq!(dec.decode::<ViewId>().unwrap(), 42);
        assert_eq!(dec.decode::<ViewId>().unwrap(), 7);
        assert_eq!(
            dec.decode::<Size>().unwrap(),
            Size {
                width: 1280,
                height: 720,
            }
        );

        let mut enc = Encoder::new();
        enc.encode(&9u64).unwrap(); // view_id
        enc.encode(&12u64).unwrap(); // input_id
        enc.encode(&0u8).unwrap(); // MouseDown
        enc.encode(&0u64).unwrap(); // dummy event body
        enc.encode(&3i32).unwrap(); // EventResult::Cancelled
        let bytes = enc.finish().0;
        let mut dec = Decoder::new(&bytes, []);
        let view: ViewId = dec.decode().unwrap();
        let _input_id: u64 = dec.decode().unwrap();
        let event_type: u8 = dec.decode().unwrap();
        let rest = dec.read_bytes(dec.remaining_bytes()).unwrap();
        let tail: [u8; 4] = rest[rest.len() - 4..].try_into().unwrap();
        assert_eq!((view, event_type, i32::from_ne_bytes(tail)), (9, 0, 3));
    }
}
