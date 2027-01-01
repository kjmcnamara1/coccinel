/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! MPRIS v2.2 D-Bus service backed by Hub media session updates and actions.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

use futures::StreamExt as _;
use futures::channel::mpsc::{self, UnboundedReceiver, UnboundedSender};
use zbus::object_server::{InterfaceRef, SignalEmitter};
use zbus::{Array, Connection, ObjectPath, OwnedVariant, Str, interface};

use crate::contract::FaviconBitmap;
use crate::hub::{Hub, MediaSessionAction, MediaSessionPlaybackState, MediaSessionState};
use crate::ui::encode_bgra_as_png;

const MPRIS_OBJECT_PATH: &str = "/org/mpris/MediaPlayer2";
const NO_TRACK_PATH: &str = "/org/mpris/MediaPlayer2/TrackList/NoTrack";
const SEEK_JUMP_THRESHOLD_US: i64 = 1_500_000;
const MICROS_PER_SECOND: f64 = 1_000_000.0;
const NANOS_PER_SECOND: f64 = 1_000_000_000.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MprisUiCommand {
    Raise,
    Quit,
}

enum MprisCommand {
    Update(Option<Box<MediaSessionState>>),
    Shutdown,
}

/// Handle to the background MPRIS D-Bus thread.
#[derive(Clone)]
pub struct MprisHandle {
    tx: UnboundedSender<MprisCommand>,
    thread: Arc<Mutex<Option<thread::JoinHandle<()>>>>,
}

impl MprisHandle {
    pub fn start(hub: Hub, ui_tx: UnboundedSender<MprisUiCommand>) -> Self {
        let (tx, rx) = mpsc::unbounded();
        let thread = match thread::Builder::new()
            .name("mpris".into())
            .spawn(move || zbus::block_on(serve(hub, ui_tx, rx)))
        {
            Ok(handle) => Some(handle),
            Err(error) => {
                eprintln!("MPRIS: could not start background thread: {error}");
                None
            }
        };
        Self {
            tx,
            thread: Arc::new(Mutex::new(thread)),
        }
    }

    pub fn update(&self, state: Option<Box<MediaSessionState>>) {
        let _ = self.tx.unbounded_send(MprisCommand::Update(state));
    }

    pub fn shut_down(&self) {
        let _ = self.tx.unbounded_send(MprisCommand::Shutdown);
        if let Some(handle) = lock(&self.thread).take() {
            let _ = handle.join();
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Current monotonic timestamp in nanoseconds, matching `AK::MonotonicTime` (`CLOCK_MONOTONIC`).
fn now_monotonic_ns() -> i64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: `ts` is a valid writable `timespec`.
    if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &raw mut ts) } != 0 {
        return 0;
    }
    ts.tv_sec.saturating_mul(1_000_000_000).saturating_add(ts.tv_nsec)
}

fn seconds_to_micros(seconds: f64) -> Option<i64> {
    if !seconds.is_finite() || seconds < 0.0 {
        return None;
    }
    let micros = seconds * MICROS_PER_SECOND;
    if !micros.is_finite() {
        return None;
    }
    if micros >= i64::MAX as f64 {
        return Some(i64::MAX);
    }
    Some(micros as i64)
}

fn extrapolated_position_seconds(state: &MediaSessionState, now_ns: i64) -> Option<f64> {
    let pos = state.position?;
    let mut elapsed = pos.position;
    if state.playback_state == MediaSessionPlaybackState::Playing {
        let delta_secs = now_ns.saturating_sub(pos.last_position_updated_time_ns) as f64 / NANOS_PER_SECOND;
        elapsed += delta_secs * pos.playback_rate;
    }
    if !elapsed.is_finite() {
        return None;
    }
    elapsed = elapsed.max(0.0);
    if pos.duration.is_finite() && pos.duration >= 0.0 {
        elapsed = elapsed.min(pos.duration);
    }
    Some(elapsed)
}

#[derive(Clone, Debug, PartialEq)]
struct MprisSnapshot {
    active: bool,
    playback_status: &'static str,
    track_id: String,
    title: String,
    artist: String,
    album: String,
    duration_us: Option<i64>,
    position_us: i64,
    rate: f64,
    can_go_next: bool,
    can_go_previous: bool,
    can_play: bool,
    can_pause: bool,
    can_stop: bool,
    can_seek: bool,
    can_seek_forward: bool,
    can_seek_backward: bool,
    can_control: bool,
    art_url: Option<String>,
}

impl Default for MprisSnapshot {
    fn default() -> Self {
        Self {
            active: false,
            playback_status: "Stopped",
            track_id: NO_TRACK_PATH.to_owned(),
            title: String::new(),
            artist: String::new(),
            album: String::new(),
            duration_us: None,
            position_us: 0,
            rate: 1.0,
            can_go_next: false,
            can_go_previous: false,
            can_play: false,
            can_pause: false,
            can_stop: false,
            can_seek: false,
            can_seek_forward: false,
            can_seek_backward: false,
            can_control: false,
            art_url: None,
        }
    }
}

impl MprisSnapshot {
    fn from_state(state: Option<&MediaSessionState>, now_ns: i64, art_url: Option<String>) -> Self {
        let Some(state) = state else {
            return Self::default();
        };

        let playback_status = match state.playback_state {
            MediaSessionPlaybackState::Playing => "Playing",
            MediaSessionPlaybackState::Paused => "Paused",
            MediaSessionPlaybackState::None => "Stopped",
        };
        let duration_secs = state
            .position
            .map(|p| p.duration)
            .filter(|d| d.is_finite() && *d >= 0.0);
        let duration_us = duration_secs.and_then(seconds_to_micros);
        let position_us = extrapolated_position_seconds(state, now_ns)
            .and_then(seconds_to_micros)
            .unwrap_or(0);
        let rate = match (state.playback_state, state.position) {
            (MediaSessionPlaybackState::Playing, Some(pos))
                if pos.playback_rate.is_finite() && pos.playback_rate > 0.0 =>
            {
                pos.playback_rate
            }
            _ => 1.0,
        };
        let has = |action| state.supported_actions.contains(&action);
        let can_seek = duration_secs.is_some() && has(MediaSessionAction::SeekTo);

        Self {
            active: true,
            playback_status,
            track_id: format!("/org/fret/MediaSession/track_{}", state.activation_counter),
            title: state.title.clone(),
            artist: state.artist.clone(),
            album: state.album.clone(),
            duration_us,
            position_us,
            rate,
            can_go_next: has(MediaSessionAction::NextTrack),
            can_go_previous: has(MediaSessionAction::PreviousTrack),
            can_play: has(MediaSessionAction::Play),
            can_pause: has(MediaSessionAction::Pause),
            can_stop: has(MediaSessionAction::Stop),
            can_seek,
            can_seek_forward: has(MediaSessionAction::SeekForward),
            can_seek_backward: has(MediaSessionAction::SeekBackward),
            can_control: true,
            art_url,
        }
    }

    fn metadata_map(&self) -> HashMap<String, OwnedVariant> {
        let mut map = HashMap::new();
        if !self.active {
            return map;
        }
        if let Ok(path) = ObjectPath::try_from(self.track_id.as_str()) {
            map.insert("mpris:trackid".to_owned(), OwnedVariant::from(path));
        }
        if !self.title.is_empty() {
            map.insert(
                "xesam:title".to_owned(),
                OwnedVariant::from(Str::from(self.title.as_str())),
            );
        }
        if !self.artist.is_empty()
            && let Ok(artists) = OwnedVariant::try_from(Array::from(vec![Str::from(self.artist.as_str())]))
        {
            map.insert("xesam:artist".to_owned(), artists);
        }
        if !self.album.is_empty() {
            map.insert(
                "xesam:album".to_owned(),
                OwnedVariant::from(Str::from(self.album.as_str())),
            );
        }
        if let Some(length) = self.duration_us {
            map.insert("mpris:length".to_owned(), OwnedVariant::from(length));
        }
        if let Some(art_url) = &self.art_url {
            map.insert(
                "mpris:artUrl".to_owned(),
                OwnedVariant::from(Str::from(art_url.as_str())),
            );
        }
        map
    }

    fn metadata_differs(&self, other: &Self) -> bool {
        self.active != other.active
            || self.track_id != other.track_id
            || self.title != other.title
            || self.artist != other.artist
            || self.album != other.album
            || self.duration_us != other.duration_us
            || self.art_url != other.art_url
    }

    fn seek_action_for_offset(
        &self,
        offset_us: i64,
        current_pos_us: i64,
    ) -> Option<(MediaSessionAction, Option<f64>, Option<f64>)> {
        if !self.active || offset_us == 0 {
            return None;
        }
        let offset_secs = (offset_us as f64) / MICROS_PER_SECOND;
        if offset_us > 0 && self.can_seek_forward {
            return Some((MediaSessionAction::SeekForward, Some(offset_secs), None));
        }
        if offset_us < 0 && self.can_seek_backward {
            return Some((MediaSessionAction::SeekBackward, Some(-offset_secs), None));
        }
        if self.can_seek {
            let mut target_secs = (current_pos_us as f64 / MICROS_PER_SECOND + offset_secs).max(0.0);
            if let Some(duration_us) = self.duration_us {
                target_secs = target_secs.min(duration_us as f64 / MICROS_PER_SECOND);
            }
            return Some((MediaSessionAction::SeekTo, None, Some(target_secs)));
        }
        None
    }

    fn set_position_action(
        &self,
        track_id: &str,
        position_us: i64,
    ) -> Option<(MediaSessionAction, Option<f64>, Option<f64>)> {
        if !self.active || !self.can_seek || track_id != self.track_id || position_us < 0 {
            return None;
        }
        let mut target_secs = position_us as f64 / MICROS_PER_SECOND;
        if let Some(duration_us) = self.duration_us {
            target_secs = target_secs.min(duration_us as f64 / MICROS_PER_SECOND);
        }
        Some((MediaSessionAction::SeekTo, None, Some(target_secs)))
    }
}

fn did_position_jump(
    prev_state: Option<&MediaSessionState>,
    prev_snapshot: &MprisSnapshot,
    next_state: Option<&MediaSessionState>,
    next_snapshot: &MprisSnapshot,
    now_ns: i64,
) -> bool {
    let (Some(prev), Some(next)) = (prev_state, next_state) else {
        return false;
    };
    if prev_snapshot.track_id != next_snapshot.track_id || next.position.is_none() {
        return false;
    }
    let Some(expected_secs) = extrapolated_position_seconds(prev, now_ns) else {
        return false;
    };
    let Some(expected_us) = seconds_to_micros(expected_secs) else {
        return false;
    };
    let diff = next_snapshot.position_us.saturating_sub(expected_us).abs();
    if next.playback_state == MediaSessionPlaybackState::Playing {
        diff > SEEK_JUMP_THRESHOLD_US
    } else {
        diff > 0
    }
}

struct SharedState {
    raw: Option<MediaSessionState>,
    snapshot: MprisSnapshot,
}

impl SharedState {
    fn current_position_us(&self, now_ns: i64) -> i64 {
        self.raw
            .as_ref()
            .and_then(|state| extrapolated_position_seconds(state, now_ns))
            .and_then(seconds_to_micros)
            .unwrap_or(self.snapshot.position_us)
    }
}

struct ArtworkFile {
    base_dir: PathBuf,
    pid: u32,
    generation: u64,
    last_bitmap: Option<FaviconBitmap>,
    path: Option<PathBuf>,
}

impl ArtworkFile {
    fn new() -> Self {
        let base_dir = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|dir| dir.is_dir())
            .unwrap_or_else(std::env::temp_dir);
        Self {
            base_dir,
            pid: std::process::id(),
            generation: 0,
            last_bitmap: None,
            path: None,
        }
    }

    fn update(&mut self, artwork: Option<&FaviconBitmap>) -> Option<String> {
        let Some(bitmap) = artwork else {
            self.clear();
            return None;
        };
        if self.last_bitmap.as_ref() == Some(bitmap)
            && let Some(path) = &self.path
        {
            return Some(format!("file://{}", path.display()));
        }
        let png = encode_bgra_as_png(bitmap)?;
        self.generation += 1;
        let new_path = self
            .base_dir
            .join(format!("fret-mpris-art-{}-{}.png", self.pid, self.generation));
        if std::fs::write(&new_path, png).is_err() {
            return None;
        }
        if let Some(old_path) = self.path.replace(new_path.clone()) {
            let _ = std::fs::remove_file(old_path);
        }
        self.last_bitmap = Some(bitmap.clone());
        Some(format!("file://{}", new_path.display()))
    }

    fn clear(&mut self) {
        self.last_bitmap = None;
        if let Some(path) = self.path.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

impl Drop for ArtworkFile {
    fn drop(&mut self) {
        self.clear();
    }
}

struct MprisRoot {
    ui_tx: UnboundedSender<MprisUiCommand>,
}

#[interface(name = "org.mpris.MediaPlayer2")]
impl MprisRoot {
    fn raise(&self) {
        let _ = self.ui_tx.unbounded_send(MprisUiCommand::Raise);
    }

    fn quit(&self) {
        let _ = self.ui_tx.unbounded_send(MprisUiCommand::Quit);
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn can_quit(&self) -> bool {
        true
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn can_raise(&self) -> bool {
        true
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn has_track_list(&self) -> bool {
        false
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn identity(&self) -> &'static str {
        "Fret"
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn desktop_entry(&self) -> &'static str {
        "fret-gpui"
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn supported_uri_schemes(&self) -> Vec<String> {
        Vec::new()
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn supported_mime_types(&self) -> Vec<String> {
        Vec::new()
    }
}

struct MprisPlayer {
    hub: Hub,
    shared: Arc<Mutex<SharedState>>,
}

#[interface(name = "org.mpris.MediaPlayer2.Player")]
impl MprisPlayer {
    fn next(&self) {
        if lock(&self.shared).snapshot.can_go_next {
            self.hub
                .media_session_action(MediaSessionAction::NextTrack, None, None, None);
        }
    }

    fn previous(&self) {
        if lock(&self.shared).snapshot.can_go_previous {
            self.hub
                .media_session_action(MediaSessionAction::PreviousTrack, None, None, None);
        }
    }

    fn pause(&self) {
        if lock(&self.shared).snapshot.can_pause {
            self.hub
                .media_session_action(MediaSessionAction::Pause, None, None, None);
        }
    }

    fn play_pause(&self) {
        let action = {
            let shared = lock(&self.shared);
            if shared.snapshot.playback_status == "Playing" {
                shared.snapshot.can_pause.then_some(MediaSessionAction::Pause)
            } else {
                shared.snapshot.can_play.then_some(MediaSessionAction::Play)
            }
        };
        if let Some(action) = action {
            self.hub.media_session_action(action, None, None, None);
        }
    }

    fn stop(&self) {
        if lock(&self.shared).snapshot.can_stop {
            self.hub
                .media_session_action(MediaSessionAction::Stop, None, None, None);
        }
    }

    fn play(&self) {
        if lock(&self.shared).snapshot.can_play {
            self.hub
                .media_session_action(MediaSessionAction::Play, None, None, None);
        }
    }

    fn seek(&self, offset: i64) {
        let now_ns = now_monotonic_ns();
        let command = {
            let shared = lock(&self.shared);
            let current_pos_us = shared.current_position_us(now_ns);
            shared.snapshot.seek_action_for_offset(offset, current_pos_us)
        };
        if let Some((action, seek_offset, seek_time)) = command {
            self.hub
                .media_session_action(action, seek_offset, seek_time, Some(false));
        }
    }

    fn set_position(&self, track_id: ObjectPath<'_>, position: i64) {
        let command = {
            let shared = lock(&self.shared);
            shared.snapshot.set_position_action(track_id.as_str(), position)
        };
        if let Some((action, seek_offset, seek_time)) = command {
            self.hub
                .media_session_action(action, seek_offset, seek_time, Some(false));
        }
    }

    fn open_uri(&self, _uri: &str) {}

    #[zbus(signal)]
    async fn seeked(emitter: SignalEmitter<'_>, position: i64) -> zbus::Result<()>;

    #[zbus(property)]
    fn playback_status(&self) -> String {
        lock(&self.shared).snapshot.playback_status.to_owned()
    }

    #[zbus(property)]
    fn rate(&self) -> f64 {
        lock(&self.shared).snapshot.rate
    }

    #[zbus(property)]
    fn metadata(&self) -> HashMap<String, OwnedVariant> {
        lock(&self.shared).snapshot.metadata_map()
    }

    #[zbus(property)]
    fn volume(&self) -> f64 {
        1.0
    }

    #[zbus(property)]
    fn set_volume(&mut self, _volume: f64) {}

    #[zbus(property(emits_changed_signal = "false"))]
    fn position(&self) -> i64 {
        lock(&self.shared).current_position_us(now_monotonic_ns())
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn minimum_rate(&self) -> f64 {
        1.0
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn maximum_rate(&self) -> f64 {
        1.0
    }

    #[zbus(property)]
    fn can_go_next(&self) -> bool {
        lock(&self.shared).snapshot.can_go_next
    }

    #[zbus(property)]
    fn can_go_previous(&self) -> bool {
        lock(&self.shared).snapshot.can_go_previous
    }

    #[zbus(property)]
    fn can_play(&self) -> bool {
        lock(&self.shared).snapshot.can_play
    }

    #[zbus(property)]
    fn can_pause(&self) -> bool {
        lock(&self.shared).snapshot.can_pause
    }

    #[zbus(property)]
    fn can_seek(&self) -> bool {
        lock(&self.shared).snapshot.can_seek
    }

    #[zbus(property)]
    fn can_control(&self) -> bool {
        lock(&self.shared).snapshot.can_control
    }
}

async fn emit_changed_properties(
    iface_ref: &InterfaceRef<MprisPlayer>,
    prev: &MprisSnapshot,
    next: &MprisSnapshot,
    seeked_position: Option<i64>,
) {
    let iface = iface_ref.get().await;
    let emitter = iface_ref.signal_emitter();
    if prev.playback_status != next.playback_status {
        let _ = iface.playback_status_changed(emitter).await;
    }
    if (prev.rate - next.rate).abs() > f64::EPSILON {
        let _ = iface.rate_changed(emitter).await;
    }
    if prev.metadata_differs(next) {
        let _ = iface.metadata_changed(emitter).await;
    }
    if prev.can_go_next != next.can_go_next {
        let _ = iface.can_go_next_changed(emitter).await;
    }
    if prev.can_go_previous != next.can_go_previous {
        let _ = iface.can_go_previous_changed(emitter).await;
    }
    if prev.can_play != next.can_play {
        let _ = iface.can_play_changed(emitter).await;
    }
    if prev.can_pause != next.can_pause {
        let _ = iface.can_pause_changed(emitter).await;
    }
    if prev.can_seek != next.can_seek {
        let _ = iface.can_seek_changed(emitter).await;
    }
    if prev.can_control != next.can_control {
        let _ = iface.can_control_changed(emitter).await;
    }
    if let Some(position) = seeked_position {
        let _ = MprisPlayer::seeked(emitter.to_owned(), position).await;
    }
}

struct ActiveBus {
    connection: Connection,
    bus_name: String,
    name_acquired: bool,
    iface_ref: InterfaceRef<MprisPlayer>,
}

impl ActiveBus {
    async fn connect(
        hub: Hub,
        ui_tx: UnboundedSender<MprisUiCommand>,
        shared: Arc<Mutex<SharedState>>,
    ) -> zbus::Result<Self> {
        let connection = Connection::session().await?;
        let object_server = connection.object_server();
        object_server.at(MPRIS_OBJECT_PATH, MprisRoot { ui_tx }).await?;
        object_server.at(MPRIS_OBJECT_PATH, MprisPlayer { hub, shared }).await?;
        let iface_ref = object_server.interface::<_, MprisPlayer>(MPRIS_OBJECT_PATH).await?;
        let bus_name = format!("org.mpris.MediaPlayer2.fret.instance{}", std::process::id());
        Ok(Self {
            connection,
            bus_name,
            name_acquired: false,
            iface_ref,
        })
    }

    async fn acquire_name(&mut self) {
        if self.name_acquired {
            return;
        }
        match self.connection.request_name(self.bus_name.as_str()).await {
            Ok(()) => self.name_acquired = true,
            Err(error) => eprintln!("MPRIS: could not acquire {}: {error}", self.bus_name),
        }
    }

    async fn release_name(&mut self) {
        if !self.name_acquired {
            return;
        }
        let _ = self.connection.release_name(self.bus_name.as_str()).await;
        self.name_acquired = false;
    }
}

async fn serve(hub: Hub, ui_tx: UnboundedSender<MprisUiCommand>, mut rx: UnboundedReceiver<MprisCommand>) {
    let shared = Arc::new(Mutex::new(SharedState {
        raw: None,
        snapshot: MprisSnapshot::default(),
    }));
    let mut artwork_file = ArtworkFile::new();
    let mut bus: Option<ActiveBus> = None;
    let mut bus_unavailable = false;

    while let Some(command) = rx.next().await {
        match command {
            MprisCommand::Shutdown => break,
            MprisCommand::Update(next_raw) => {
                let next_raw = next_raw.map(|state| *state);
                let art_url = artwork_file.update(next_raw.as_ref().and_then(|state| state.artwork.as_ref()));
                let now_ns = now_monotonic_ns();
                let next_snapshot = MprisSnapshot::from_state(next_raw.as_ref(), now_ns, art_url);
                let (prev_snapshot, jumped) = {
                    let mut guard = lock(&shared);
                    let jumped = did_position_jump(
                        guard.raw.as_ref(),
                        &guard.snapshot,
                        next_raw.as_ref(),
                        &next_snapshot,
                        now_ns,
                    );
                    let prev_snapshot = std::mem::replace(&mut guard.snapshot, next_snapshot.clone());
                    guard.raw = next_raw;
                    (prev_snapshot, jumped)
                };

                if next_snapshot.active {
                    if bus.is_none() && !bus_unavailable {
                        match ActiveBus::connect(hub.clone(), ui_tx.clone(), shared.clone()).await {
                            Ok(active) => bus = Some(active),
                            Err(error) => {
                                eprintln!("MPRIS: unavailable on session bus: {error}");
                                bus_unavailable = true;
                            }
                        }
                    }
                    if let Some(active) = bus.as_mut() {
                        active.acquire_name().await;
                        emit_changed_properties(
                            &active.iface_ref,
                            &prev_snapshot,
                            &next_snapshot,
                            jumped.then_some(next_snapshot.position_us),
                        )
                        .await;
                    }
                } else if let Some(active) = bus.as_mut() {
                    emit_changed_properties(&active.iface_ref, &prev_snapshot, &next_snapshot, None).await;
                    active.release_name().await;
                }
            }
        }
    }

    if let Some(active) = bus.as_mut() {
        active.release_name().await;
    }
    artwork_file.clear();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::MediaSessionPositionState;

    fn sample_state(playback_state: MediaSessionPlaybackState, position: f64, updated_ns: i64) -> MediaSessionState {
        MediaSessionState {
            activation_counter: 42,
            title: "Song".to_owned(),
            artist: "Band".to_owned(),
            album: "Record".to_owned(),
            playback_state,
            position: Some(MediaSessionPositionState {
                duration: 100.0,
                playback_rate: 1.5,
                position,
                last_position_updated_time_ns: updated_ns,
            }),
            supported_actions: vec![
                MediaSessionAction::Play,
                MediaSessionAction::Pause,
                MediaSessionAction::NextTrack,
                MediaSessionAction::PreviousTrack,
                MediaSessionAction::SeekForward,
                MediaSessionAction::SeekBackward,
                MediaSessionAction::SeekTo,
                MediaSessionAction::Stop,
            ],
            artwork: None,
        }
    }

    #[test]
    fn snapshot_extrapolates_and_clamps_position() {
        let state = sample_state(MediaSessionPlaybackState::Playing, 10.0, 1_000_000_000);
        // 4 seconds elapsed at 1.5x -> 10 + 6 = 16s.
        let snap = MprisSnapshot::from_state(Some(&state), 5_000_000_000, None);
        assert_eq!(snap.playback_status, "Playing");
        assert_eq!(snap.track_id, "/org/fret/MediaSession/track_42");
        assert_eq!(snap.duration_us, Some(100_000_000));
        assert_eq!(snap.position_us, 16_000_000);
        assert_eq!(snap.rate, 1.5);
        assert!(snap.can_play && snap.can_pause && snap.can_seek && snap.can_go_next && snap.can_control);

        // Far past duration clamps to 100s.
        let clamped = MprisSnapshot::from_state(Some(&state), 100_000_000_000, None);
        assert_eq!(clamped.position_us, 100_000_000);

        // Paused does not extrapolate and reports rate 1.0.
        let paused = sample_state(MediaSessionPlaybackState::Paused, 10.0, 1_000_000_000);
        let paused_snap = MprisSnapshot::from_state(Some(&paused), 5_000_000_000, None);
        assert_eq!(paused_snap.playback_status, "Paused");
        assert_eq!(paused_snap.position_us, 10_000_000);
        assert_eq!(paused_snap.rate, 1.0);
    }

    #[test]
    fn seek_and_set_position_map_to_hub_actions() {
        let state = sample_state(MediaSessionPlaybackState::Paused, 20.0, 0);
        let snap = MprisSnapshot::from_state(Some(&state), 0, None);
        assert_eq!(
            snap.seek_action_for_offset(5_000_000, 20_000_000),
            Some((MediaSessionAction::SeekForward, Some(5.0), None))
        );
        assert_eq!(
            snap.seek_action_for_offset(-10_000_000, 20_000_000),
            Some((MediaSessionAction::SeekBackward, Some(10.0), None))
        );
        assert_eq!(
            snap.set_position_action("/org/fret/MediaSession/track_42", 150_000_000),
            Some((MediaSessionAction::SeekTo, None, Some(100.0)))
        );
        assert_eq!(
            snap.set_position_action("/org/fret/MediaSession/track_99", 10_000_000),
            None
        );
        assert_eq!(snap.set_position_action("/org/fret/MediaSession/track_42", -1), None);

        // Without SeekForward/SeekBackward, Seek falls back to clamped SeekTo.
        let mut seek_to_only = state.clone();
        seek_to_only.supported_actions = vec![MediaSessionAction::SeekTo];
        let snap2 = MprisSnapshot::from_state(Some(&seek_to_only), 0, None);
        assert_eq!(
            snap2.seek_action_for_offset(-30_000_000, 20_000_000),
            Some((MediaSessionAction::SeekTo, None, Some(0.0)))
        );
    }

    #[test]
    fn detects_position_jumps() {
        let prev = sample_state(MediaSessionPlaybackState::Playing, 10.0, 0);
        let prev_snap = MprisSnapshot::from_state(Some(&prev), 0, None);

        let smooth = sample_state(MediaSessionPlaybackState::Playing, 11.6, 1_000_000_000);
        let smooth_snap = MprisSnapshot::from_state(Some(&smooth), 1_000_000_000, None);
        assert!(!did_position_jump(
            Some(&prev),
            &prev_snap,
            Some(&smooth),
            &smooth_snap,
            1_000_000_000
        ));

        let jumped = sample_state(MediaSessionPlaybackState::Playing, 50.0, 1_000_000_000);
        let jumped_snap = MprisSnapshot::from_state(Some(&jumped), 1_000_000_000, None);
        assert!(did_position_jump(
            Some(&prev),
            &prev_snap,
            Some(&jumped),
            &jumped_snap,
            1_000_000_000
        ));
    }

    #[test]
    fn artwork_file_writes_replaces_and_cleans_up() {
        let mut art = ArtworkFile::new();
        let red = FaviconBitmap {
            width: 1,
            height: 1,
            bgra: vec![0, 0, 255, 255],
        };
        let url1 = art.update(Some(&red)).unwrap();
        let path1 = PathBuf::from(url1.strip_prefix("file://").unwrap());
        assert!(path1.exists());
        // Same bitmap reuses the same file.
        assert_eq!(art.update(Some(&red)).as_deref(), Some(url1.as_str()));

        let blue = FaviconBitmap {
            width: 1,
            height: 1,
            bgra: vec![255, 0, 0, 255],
        };
        let url2 = art.update(Some(&blue)).unwrap();
        let path2 = PathBuf::from(url2.strip_prefix("file://").unwrap());
        assert_ne!(path1, path2);
        assert!(!path1.exists());
        assert!(path2.exists());

        art.clear();
        assert!(!path2.exists());
    }
}
