/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Media session updates from the Hub and actions sent back to the active page's media session.

use libipc_rust::wire::{Decode, DecodeError, Decoder};

use super::page_bridge::decode_optional_favicon;
use super::{Area, HubEvent, Inbox};
use crate::contract::FaviconBitmap;
use crate::hub::{Hub, Message, hub_client, hub_server};

/// `Web::MediaSession::artwork_maximum_side` from `MediaSessionState.h`.
const ARTWORK_MAXIMUM_SIDE: u32 = 512;

/// `Web::Bindings::MediaSessionPlaybackState`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum MediaSessionPlaybackState {
    None = 0,
    Paused = 1,
    Playing = 2,
}

impl Decode for MediaSessionPlaybackState {
    fn decode(decoder: &mut Decoder<'_>) -> Result<Self, DecodeError> {
        match decoder.decode::<u8>()? {
            0 => Ok(Self::None),
            1 => Ok(Self::Paused),
            2 => Ok(Self::Playing),
            _ => Err(DecodeError::InvalidValue("media session playback state")),
        }
    }
}

/// `Web::Bindings::MediaSessionAction`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum MediaSessionAction {
    Play = 0,
    Pause = 1,
    SeekBackward = 2,
    SeekForward = 3,
    PreviousTrack = 4,
    NextTrack = 5,
    SkipAd = 6,
    Stop = 7,
    SeekTo = 8,
    ToggleMicrophone = 9,
    ToggleCamera = 10,
    ToggleScreenShare = 11,
    HangUp = 12,
    PreviousSlide = 13,
    NextSlide = 14,
    EnterPictureInPicture = 15,
    VoiceActivity = 16,
}

impl Decode for MediaSessionAction {
    fn decode(decoder: &mut Decoder<'_>) -> Result<Self, DecodeError> {
        match decoder.decode::<u8>()? {
            0 => Ok(Self::Play),
            1 => Ok(Self::Pause),
            2 => Ok(Self::SeekBackward),
            3 => Ok(Self::SeekForward),
            4 => Ok(Self::PreviousTrack),
            5 => Ok(Self::NextTrack),
            6 => Ok(Self::SkipAd),
            7 => Ok(Self::Stop),
            8 => Ok(Self::SeekTo),
            9 => Ok(Self::ToggleMicrophone),
            10 => Ok(Self::ToggleCamera),
            11 => Ok(Self::ToggleScreenShare),
            12 => Ok(Self::HangUp),
            13 => Ok(Self::PreviousSlide),
            14 => Ok(Self::NextSlide),
            15 => Ok(Self::EnterPictureInPicture),
            16 => Ok(Self::VoiceActivity),
            _ => Err(DecodeError::InvalidValue("media session action")),
        }
    }
}

/// `Web::MediaSession::MediaSessionPositionState`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MediaSessionPositionState {
    pub duration: f64,
    pub playback_rate: f64,
    pub position: f64,
    /// `AK::MonotonicTime` nanoseconds (`CLOCK_MONOTONIC` on Linux).
    pub last_position_updated_time_ns: i64,
}

impl Decode for MediaSessionPositionState {
    fn decode(decoder: &mut Decoder<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            duration: decoder.decode()?,
            playback_rate: decoder.decode()?,
            position: decoder.decode()?,
            last_position_updated_time_ns: decoder.decode()?,
        })
    }
}

/// `Web::MediaSession::MediaSessionState`.
#[derive(Clone, Debug, PartialEq)]
pub struct MediaSessionState {
    pub activation_counter: u64,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub playback_state: MediaSessionPlaybackState,
    pub position: Option<MediaSessionPositionState>,
    pub supported_actions: Vec<MediaSessionAction>,
    pub artwork: Option<FaviconBitmap>,
}

impl Decode for MediaSessionState {
    fn decode(decoder: &mut Decoder<'_>) -> Result<Self, DecodeError> {
        let activation_counter = decoder.decode()?;
        let title = decoder.decode()?;
        let artist = decoder.decode()?;
        let album = decoder.decode()?;
        let playback_state = decoder.decode()?;
        let position = decoder.decode()?;
        let supported_actions = decoder.decode()?;
        let artwork = decode_optional_favicon(decoder)?;
        if artwork
            .as_ref()
            .is_some_and(|bitmap| bitmap.width > ARTWORK_MAXIMUM_SIDE || bitmap.height > ARTWORK_MAXIMUM_SIDE)
        {
            return Err(DecodeError::InvalidValue("media session artwork dimensions"));
        }
        Ok(Self {
            activation_counter,
            title,
            artist,
            album,
            playback_state,
            position,
            supported_actions,
            artwork,
        })
    }
}

impl Hub {
    pub fn media_session_action(
        &self,
        action: MediaSessionAction,
        seek_offset: Option<f64>,
        seek_time: Option<f64>,
        fast_seek: Option<bool>,
    ) {
        self.post(
            Message::to_hub(hub_server::MEDIA_SESSION_ACTION)
                .with(&(action as u8))
                .with(&seek_offset)
                .with(&seek_time)
                .with(&fast_seek),
        );
    }
}

#[derive(Debug)]
pub enum MediaSessionEvent {
    Updated(Option<Box<MediaSessionState>>),
}

impl From<MediaSessionEvent> for HubEvent {
    fn from(event: MediaSessionEvent) -> Self {
        Self::MediaSession(event)
    }
}

#[derive(Default)]
pub(super) struct MediaSession;

impl Area for MediaSession {
    fn take(&mut self, inbox: &Inbox, message_id: i32, decoder: &mut Decoder<'_>) -> Result<bool, DecodeError> {
        if message_id != hub_client::MEDIA_SESSION_UPDATE {
            return Ok(false);
        }
        let state: Option<MediaSessionState> = decoder.decode()?;
        inbox.emit_for(None, MediaSessionEvent::Updated(state.map(Box::new)));
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use libipc_rust::Attachment;
    use libipc_rust::create_anonymous_file;
    use libipc_rust::wire::Encoder;
    use std::io::Write as _;

    fn encode_state(
        playback_state: u8,
        position: Option<(f64, f64, f64, i64)>,
        actions: &[u8],
        artwork: Option<(i32, i32, u32, u32, &[u8])>,
    ) -> (Vec<u8>, Vec<Attachment>) {
        let mut enc = Encoder::new();
        enc.encode(&7u64).unwrap(); // activation_counter
        enc.encode("Track").unwrap();
        enc.encode("Artist").unwrap();
        enc.encode("Album").unwrap();
        enc.encode(&playback_state).unwrap();
        match position {
            Some((duration, rate, pos, ts)) => {
                enc.encode(&true).unwrap();
                enc.encode(&duration).unwrap();
                enc.encode(&rate).unwrap();
                enc.encode(&pos).unwrap();
                enc.encode(&ts).unwrap();
            }
            None => enc.encode(&false).unwrap(),
        }
        enc.encode_size(actions.len()).unwrap();
        for action in actions {
            enc.encode(action).unwrap();
        }
        match artwork {
            Some((width, height, format, alpha, pixels)) => {
                let mut file = std::fs::File::from(create_anonymous_file().unwrap());
                file.write_all(pixels).unwrap();
                enc.encode(&true).unwrap(); // Optional present
                enc.encode(&true).unwrap(); // ShareableBitmap valid
                enc.encode_owned(libipc_rust::wire::File(file.into())).unwrap();
                enc.encode(&width).unwrap();
                enc.encode(&height).unwrap();
                enc.encode(&format).unwrap();
                enc.encode(&alpha).unwrap();
            }
            None => enc.encode(&false).unwrap(),
        }
        enc.finish()
    }

    #[test]
    fn decodes_full_media_session_state() {
        let pixels = [10u8, 20, 30, 255];
        let (bytes, attachments) = encode_state(
            2,
            Some((180.0, 1.25, 42.5, 1_000_000)),
            &[0, 1, 5, 8],
            Some((1, 1, 2, 0, &pixels)),
        );
        let state: MediaSessionState = Decoder::new(&bytes, attachments).decode().unwrap();
        assert_eq!(state.activation_counter, 7);
        assert_eq!(state.title, "Track");
        assert_eq!(state.artist, "Artist");
        assert_eq!(state.album, "Album");
        assert_eq!(state.playback_state, MediaSessionPlaybackState::Playing);
        assert_eq!(
            state.position,
            Some(MediaSessionPositionState {
                duration: 180.0,
                playback_rate: 1.25,
                position: 42.5,
                last_position_updated_time_ns: 1_000_000,
            })
        );
        assert_eq!(
            state.supported_actions,
            vec![
                MediaSessionAction::Play,
                MediaSessionAction::Pause,
                MediaSessionAction::NextTrack,
                MediaSessionAction::SeekTo,
            ]
        );
        let art = state.artwork.unwrap();
        assert_eq!((art.width, art.height, art.bgra.as_slice()), (1, 1, &pixels[..]));
    }

    #[test]
    fn rejects_invalid_enums_and_oversized_artwork() {
        let (bad_state, atts) = encode_state(3, None, &[], None);
        assert!(Decoder::new(&bad_state, atts).decode::<MediaSessionState>().is_err());

        let (bad_action, atts) = encode_state(1, None, &[17], None);
        assert!(Decoder::new(&bad_action, atts).decode::<MediaSessionState>().is_err());

        let big_pixels = vec![0u8; 513 * 4];
        let (too_wide, atts) = encode_state(1, None, &[], Some((513, 1, 2, 0, &big_pixels)));
        assert!(Decoder::new(&too_wide, atts).decode::<MediaSessionState>().is_err());
    }
}
