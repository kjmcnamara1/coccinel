/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The connection to the Hub: launching it, the requests that the prototype makes of it, and the few of its messages
//! that the prototype takes in.

mod codecs;
mod gpu_device;

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow, ensure};
use futures::channel::mpsc::UnboundedSender;
use libipc_rust::transport::{ReceivedMessage, Transport};
use libipc_rust::wire::{
    ABANDONED_REQUEST_MESSAGE_ID, DecodeError, Decoder, Encode, Encoder, MessageHeader, Utf16String,
};

use crate::types::{
    BitmapId, FrameEvent, GpuInfo, HubEvent, KeyEvent, MouseEvent, PageId, SharedImage, Size, ViewId, ViewState,
};
use codecs::{NewViewRequest, RenderNode, UiInfo};

include!(concat!(env!("OUT_DIR"), "/message_ids.rs"));

/// Opening the first view starts the helper processes, which takes a while on a cold disk.
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(30);
/// The Hub ends its helpers and removes a temporary profile in this time.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

pub struct HubConfig {
    pub hub_path: PathBuf,
    /// A temporary profile if there is none.
    pub profile: Option<PathBuf>,
    pub gpu: GpuInfo,
    pub extra_arguments: Vec<String>,
}

struct Shared {
    transport: Transport,
    child: Mutex<Option<Child>>,
    views: Mutex<Vec<ViewId>>,
    /// What waits for the response to each request, or nothing once the Hub is gone.
    waiting: Mutex<Option<HashMap<u64, mpsc::Sender<ReceivedMessage>>>>,
    last_id: AtomicU64,
}

#[derive(Clone)]
pub struct Hub(Arc<Shared>);

struct Message(Encoder);

impl Message {
    fn new(endpoint_magic: u32, message_id: i32, request_id: u64) -> Self {
        Self(Encoder::new()).with(&MessageHeader {
            endpoint_magic,
            message_id,
            request_id,
        })
    }

    fn to_hub(message_id: i32) -> Self {
        Self::new(hub_server::MAGIC, message_id, 0)
    }

    fn with(mut self, value: &(impl Encode + ?Sized)) -> Self {
        self.0
            .encode(value)
            .expect("only a size past 32 bits or running out of descriptors fails to encode");
        self
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The hexadecimal form of the bare encoding of Hub::UIInfo.
fn encode_ui_info(gpu: GpuInfo) -> String {
    // NB: Without the identity, the Compositor only allocates linear buffers. With it, it falls back to any modifier
    //     the GPU has if it is told of none that the desktop takes, so it only gets both or neither.
    let gpu_device = gpu
        .render_node
        .filter(|_| !gpu.modifiers.is_empty())
        .and_then(gpu_device::identity_of);
    let info = UiInfo {
        interface_color_scheme: codecs::PREFERRED_COLOR_SCHEME_LIGHT,
        presentation_gpu_device: gpu_device,
        presentation_render_node: gpu.render_node.map(|(major, minor)| RenderNode { major, minor }),
        presentation_drm_format_modifiers: gpu.modifiers,
        ..UiInfo::default()
    };
    let (bytes, _) = Message(Encoder::new()).with(&info).0.finish();
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

impl Hub {
    pub fn spawn(config: HubConfig, events: UnboundedSender<HubEvent>) -> anyhow::Result<Self> {
        let (ours, theirs) = UnixStream::pair()?;
        let transport = Transport::new(ours.into())?;

        let mut command = Command::new(&config.hub_path);
        match &config.profile {
            Some(profile) => {
                let mut argument = OsString::from("--profile-path=");
                argument.push(std::path::absolute(profile)?);
                command.arg(argument);
            }
            None => {
                command.arg("--temporary-profile");
            }
        }
        let inherited_fd = theirs.as_raw_fd();
        command
            .arg(format!("--ui-info={}", encode_ui_info(config.gpu)))
            .arg(format!("--ui-pid={}", std::process::id()))
            .args(config.extra_arguments)
            .env("INHERITED_HANDLES", format!("ipc:socket:{inherited_fd}"));
        // SAFETY: Between fork and exec, this only calls fcntl(), which is async-signal-safe. Clearing the flag there
        //         keeps the socket from any other child of this process.
        unsafe {
            command.pre_exec(move || {
                if libc::fcntl(inherited_fd, libc::F_SETFD, 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = command
            .spawn()
            .with_context(|| format!("could not launch {}", config.hub_path.display()))?;
        // NB: Only the Hub may hold its end, or this end would not hear of it going away.
        drop(theirs);

        let hub = Self(Arc::new(Shared {
            transport,
            child: Mutex::new(Some(child)),
            views: Mutex::default(),
            waiting: Mutex::new(Some(HashMap::new())),
            last_id: AtomicU64::new(0),
        }));
        if let Err(error) = hub.start(events) {
            hub.shut_down();
            return Err(error);
        }
        Ok(hub)
    }

    fn start(&self, events: UnboundedSender<HubEvent>) -> anyhow::Result<()> {
        let reader = Reader {
            hub: self.clone(),
            events,
            refusing_backing_stores: HashSet::new(),
            keeping_front_as_backup: HashSet::new(),
        };
        thread::Builder::new()
            .name("HubReader".into())
            .spawn(move || reader.run())?;
        self.call(hub_server::INITIALIZE, hub_server::INITIALIZE_RESPONSE, |message| {
            message
        })
        .context("could not initialize the Hub, which also ends if a running browser has the profile")?;
        Ok(())
    }

    fn next_id(&self) -> u64 {
        self.0.last_id.fetch_add(1, Ordering::Relaxed) + 1
    }

    fn post(&self, message: Message) {
        let (bytes, attachments) = message.0.finish();
        // NB: This only fails once the Hub is gone, which the reader reports.
        let _ = self.0.transport.post_message(bytes, attachments);
    }

    fn call(
        &self,
        message_id: i32,
        response_id: i32,
        fill: impl FnOnce(Message) -> Message,
    ) -> anyhow::Result<ReceivedMessage> {
        let request_id = self.next_id();
        let (sender, receiver) = mpsc::channel();
        lock(&self.0.waiting)
            .as_mut()
            .context("the Hub is gone")?
            .insert(request_id, sender);
        self.post(fill(Message::new(hub_server::MAGIC, message_id, request_id)));
        let response = receiver.recv_timeout(RESPONSE_TIMEOUT).map_err(|error| {
            if let Some(waiting) = lock(&self.0.waiting).as_mut() {
                waiting.remove(&request_id);
            }
            match error {
                RecvTimeoutError::Timeout => anyhow!("the Hub did not answer in time"),
                RecvTimeoutError::Disconnected => anyhow!("the Hub went away"),
            }
        })?;
        ensure!(
            MessageHeader::read(response.bytes()).is_some_and(|header| header.message_id == response_id),
            "the Hub let go of the request"
        );
        Ok(response)
    }

    pub fn create_view(&self, scale: f64, frames_per_second: f64) -> anyhow::Result<(ViewId, ViewState)> {
        let request = NewViewRequest {
            is_private: 0,
            device_pixel_ratio: scale,
            maximum_frames_per_second: frames_per_second,
            display_id: None,
            high_dynamic_range_headroom: None,
            system_theme: Some(codecs::create_system_theme().context("could not share the theme")?),
            screen_rects: None,
            owner_view_id: None,
            page_host_id: None,
            websites_prefer_dark: false,
            is_tab: true,
        };
        let response = self.call(hub_server::CREATE_VIEW, hub_server::CREATE_VIEW_RESPONSE, |message| {
            message.with(&request)
        })?;
        let mut decoder = Decoder::new(&response.bytes()[MessageHeader::SIZE..], []);
        let malformed = |error: DecodeError| anyhow!("the new view does not decode: {error:?}");
        let view: ViewId = decoder.decode().map_err(malformed)?;
        ensure!(view != 0, "the Hub could not open a page");
        lock(&self.0.views).push(view);
        Ok((view, decoder.decode().map_err(malformed)?))
    }

    pub fn did_start(&self) {
        self.post(Message::to_hub(hub_server::UI_DID_START));
    }

    /// The Hub closes the connection over a URL that does not parse, so the caller must only pass one that does.
    pub fn load(&self, view: ViewId, url: &str) {
        const HISTORY_BEHAVIOR_AUTO: u8 = 0;
        self.post(
            Message::to_hub(hub_server::VIEW_LOAD)
                .with(&view)
                .with(&true)
                .with(url)
                .with(&None::<()>)
                .with(&HISTORY_BEHAVIOR_AUTO),
        );
    }

    pub fn set_viewport(&self, view: ViewId, size: Size, scale: f64) {
        self.post(
            Message::to_hub(hub_server::VIEW_SET_VIEWPORT)
                .with(&view)
                .with(&size)
                .with(&scale),
        );
    }

    pub fn set_visible(&self, view: ViewId, visible: bool) {
        const VISIBLE: u8 = 0;
        const HIDDEN: u8 = 1;
        self.post(
            Message::to_hub(hub_server::VIEW_SET_SYSTEM_VISIBILITY_STATE)
                .with(&view)
                .with(&if visible { VISIBLE } else { HIDDEN }),
        );
    }

    pub fn set_current_tab(&self, view: ViewId, current: bool) {
        self.post(
            Message::to_hub(hub_server::VIEW_SET_CURRENT_TAB_OF_WINDOW)
                .with(&view)
                .with(&current),
        );
    }

    pub fn set_focused(&self, view: ViewId, focused: bool) {
        self.post(
            Message::to_hub(hub_server::VIEW_SET_HAS_SYSTEM_FOCUS)
                .with(&view)
                .with(&focused),
        );
    }

    pub fn set_active_view(&self, view: Option<ViewId>) {
        self.post(Message::to_hub(hub_server::ACTIVE_VIEW_CHANGED).with(&view));
    }

    pub fn set_presents_from_cpu_memory(&self, view: ViewId, enabled: bool) {
        self.post(
            Message::to_hub(hub_server::VIEW_SET_PRESENTS_FROM_CPU_MEMORY)
                .with(&view)
                .with(&enabled),
        );
    }

    fn traverse_history(&self, view: ViewId, delta: i32) {
        self.post(
            Message::to_hub(hub_server::VIEW_TRAVERSE_THE_HISTORY_BY_DELTA)
                .with(&view)
                .with(&delta),
        );
    }

    pub fn go_back(&self, view: ViewId) {
        self.traverse_history(view, -1);
    }

    pub fn go_forward(&self, view: ViewId) {
        self.traverse_history(view, 1);
    }

    pub fn reload(&self, view: ViewId) {
        let bypass_cache = false;
        self.post(Message::to_hub(hub_server::VIEW_RELOAD).with(&view).with(&bypass_cache));
    }

    pub fn mouse_event(&self, view: ViewId, event: &MouseEvent) {
        self.post(
            Message::to_hub(hub_server::VIEW_ENQUEUE_MOUSE_EVENT)
                .with(&view)
                .with(&self.next_id())
                .with(event),
        );
    }

    pub fn key_event(&self, view: ViewId, event: &KeyEvent) {
        self.post(
            Message::to_hub(hub_server::VIEW_ENQUEUE_KEY_EVENT)
                .with(&view)
                .with(&self.next_id())
                .with(event),
        );
    }

    pub fn set_marked_text(&self, view: ViewId, text: &str) {
        self.post(
            Message::to_hub(hub_server::VIEW_SET_MARKED_TEXT_FROM_INPUT_METHOD)
                .with(&view)
                .with(&Utf16String::from(text)),
        );
    }

    pub fn commit_text(&self, view: ViewId, text: &str) {
        let (replacement_start, replacement_length) = (0i32, 0i32);
        self.post(
            Message::to_hub(hub_server::VIEW_COMMIT_TEXT_FROM_INPUT_METHOD)
                .with(&view)
                .with(&Utf16String::from(text))
                .with(&replacement_start)
                .with(&replacement_length),
        );
    }

    pub fn release_backing_store(&self, page: PageId, bitmap: BitmapId) {
        self.post(
            Message::to_hub(hub_server::RELEASE_BACKING_STORE)
                .with(&page)
                .with(&bitmap),
        );
    }

    fn destroy_view(&self, view: ViewId) {
        self.post(Message::to_hub(hub_server::DESTROY_VIEW).with(&view));
    }

    pub fn shut_down(&self) {
        let Some(mut child) = lock(&self.0.child).take() else {
            return;
        };
        for view in std::mem::take(&mut *lock(&self.0.views)) {
            self.destroy_view(view);
        }
        // NB: A Hub that is stuck does not read what is left to send, so this must not hold up ending it.
        let hub = self.clone();
        thread::spawn(move || hub.0.transport.close_after_sending_all_pending_messages());

        let deadline = Instant::now() + SHUTDOWN_TIMEOUT;
        while Instant::now() < deadline {
            if !matches!(child.try_wait(), Ok(None)) {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// Takes in what the Hub sends, on a thread of its own.
struct Reader {
    hub: Hub,
    events: UnboundedSender<HubEvent>,
    /// The views whose last backing stores did not decode, so what follows about them goes back to the Compositor.
    refusing_backing_stores: HashSet<ViewId>,
    /// The views that go on showing their frame when their backing stores are cleared, until the next ones are there.
    keeping_front_as_backup: HashSet<ViewId>,
}

impl Reader {
    fn run(mut self) {
        while let Some(message) = self.hub.0.transport.receive() {
            self.take(message);
        }
        *lock(&self.hub.0.waiting) = None;
        self.emit(HubEvent::Disconnected);
    }

    fn emit(&self, event: HubEvent) {
        let _ = self.events.unbounded_send(event);
    }

    fn take(&mut self, message: ReceivedMessage) {
        let Some(header) = MessageHeader::read(message.bytes()) else {
            eprintln!("Hub: Ignoring a message without a header");
            return;
        };
        if header.endpoint_magic == hub_server::MAGIC {
            let sender = lock(&self.hub.0.waiting)
                .as_mut()
                .and_then(|waiting| waiting.remove(&header.request_id));
            if let Some(sender) = sender {
                let _ = sender.send(message);
            }
            return;
        }
        if header.endpoint_magic != hub_client::MAGIC {
            eprintln!("Hub: Ignoring a message of an unknown endpoint");
            return;
        }

        let (bytes, attachments) = message.into_parts();
        let mut decoder = Decoder::new(&bytes.bytes()[MessageHeader::SIZE..], attachments);
        if let Err(error) = self.handle(header.message_id, &mut decoder) {
            eprintln!("Hub: Message {} does not decode: {error:?}", header.message_id);
        }
        if hub_client::expects_response(header.message_id) {
            self.answer(header);
        }
    }

    // NB: A page waits for the answer to what it asks the user, so every request gets one.
    fn answer(&self, request: MessageHeader) {
        let respond = |message_id| Message::new(hub_client::MAGIC, message_id, request.request_id);
        self.hub.post(match request.message_id {
            hub_client::VIEW_REQUEST_BEFORE_UNLOAD => {
                respond(hub_client::VIEW_REQUEST_BEFORE_UNLOAD_RESPONSE).with(&true)
            }
            hub_client::VIEW_REQUEST_ALERT => respond(hub_client::VIEW_REQUEST_ALERT_RESPONSE),
            _ => respond(ABANDONED_REQUEST_MESSAGE_ID),
        });
    }

    fn handle(&mut self, message_id: i32, decoder: &mut Decoder<'_>) -> Result<(), DecodeError> {
        match message_id {
            hub_client::VIEW_STATE_CHANGED => {
                let view = decoder.decode()?;
                self.emit(HubEvent::State(view, decoder.decode()?));
            }
            hub_client::VIEW_CURSOR_CHANGE => {
                let view = decoder.decode()?;
                self.emit(HubEvent::Cursor(view, decoder.decode()?));
            }
            // NB: The prototype has no tabs for the views that pages open.
            hub_client::VIEW_OPEN_NEW_VIEW => {
                let _opener: ViewId = decoder.decode()?;
                self.hub.destroy_view(decoder.decode()?);
            }
            hub_client::APP_OPEN_VIEW_IN_NEW_TAB => self.hub.destroy_view(decoder.decode()?),
            hub_client::VIEW_INSTALL_BACKING_STORES
            | hub_client::VIEW_ADD_BACKING_STORES
            | hub_client::VIEW_RETIRE_BACKING_STORES
            | hub_client::VIEW_PRESENT_BACKING_STORE
            | hub_client::VIEW_KEEP_FRONT_BACKING_STORE_AS_BACKUP
            | hub_client::VIEW_CLEAR_BACKING_STORES => self.handle_backing_stores(message_id, decoder)?,
            _ => {}
        }
        Ok(())
    }

    fn handle_backing_stores(&mut self, message_id: i32, decoder: &mut Decoder<'_>) -> Result<(), DecodeError> {
        let view: ViewId = decoder.decode()?;
        let is_refusing = self.refusing_backing_stores.contains(&view);
        let event = match message_id {
            hub_client::VIEW_INSTALL_BACKING_STORES => {
                let page_id = decoder.decode()?;
                let bitmap_ids: Vec<BitmapId> = decoder.decode()?;
                let front = bitmap_ids.first().copied();
                match decode_stores(bitmap_ids, decoder) {
                    Ok(stores) => {
                        self.refusing_backing_stores.remove(&view);
                        FrameEvent::Install { page_id, stores }
                    }
                    Err(error) => {
                        self.refusing_backing_stores.insert(view);
                        if let Some(front) = front {
                            self.hub.release_backing_store(page_id, front);
                        }
                        return Err(error);
                    }
                }
            }
            hub_client::VIEW_ADD_BACKING_STORES => {
                let bitmap_ids = decoder.decode()?;
                let stores = decode_stores(bitmap_ids, decoder)?;
                if is_refusing {
                    return Ok(());
                }
                FrameEvent::Add { stores }
            }
            hub_client::VIEW_RETIRE_BACKING_STORES => {
                if is_refusing {
                    return Ok(());
                }
                FrameEvent::Retire {
                    bitmap_ids: decoder.decode()?,
                }
            }
            hub_client::VIEW_PRESENT_BACKING_STORE => {
                let page_id = decoder.decode()?;
                let bitmap_id = decoder.decode()?;
                if is_refusing {
                    self.hub.release_backing_store(page_id, bitmap_id);
                    return Ok(());
                }
                FrameEvent::Present {
                    page_id,
                    bitmap_id,
                    size: decoder.decode()?,
                }
            }
            hub_client::VIEW_KEEP_FRONT_BACKING_STORE_AS_BACKUP => {
                self.keeping_front_as_backup.insert(view);
                return Ok(());
            }
            _ => {
                if self.keeping_front_as_backup.remove(&view) {
                    return Ok(());
                }
                FrameEvent::Clear
            }
        };
        self.emit(HubEvent::Frame(view, event));
        Ok(())
    }
}

fn decode_stores(
    bitmap_ids: Vec<BitmapId>,
    decoder: &mut Decoder<'_>,
) -> Result<Vec<(BitmapId, SharedImage)>, DecodeError> {
    let images: Vec<SharedImage> = decoder.decode()?;
    if images.is_empty() || images.len() != bitmap_ids.len() {
        return Err(DecodeError::InvalidValue("number of backing stores"));
    }
    Ok(bitmap_ids.into_iter().zip(images).collect())
}
