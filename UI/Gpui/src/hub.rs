/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The connection to the Hub: launching it, sending to it and reading from it. What the messages mean is in `messages`,
//! by area.

mod codecs;
mod gpu_device;
mod messages;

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
    ABANDONED_REQUEST_MESSAGE_ID, CANCELLED_REQUEST_MESSAGE_ID, Decoder, Encode, Encoder, MessageHeader,
};

use crate::types::{GpuInfo, ViewId};
use codecs::{RenderNode, UiInfo};
use messages::{Area, Inbox};
pub use messages::{
    Cursor, DialogsEvent, Download, DownloadStatus, ExtensionAction, ExtensionsEvent, HubEvent, InteractionEvent,
    MediaSessionAction, MediaSessionEvent, MediaSessionPlaybackState, MediaSessionState, OmniboxEvent, Opening, Origin,
    PageBridgeEvent, PermissionRequest, PipControl, PipEvent, Request, RoutedEvent, SelectItem, SelectMenu,
    SelectOption, SelectedFile, TRANSITION_OMNIBOX, TabsEvent, ViewEvent, interaction,
};
#[cfg(test)]
pub use messages::MediaSessionPositionState;

include!(concat!(env!("OUT_DIR"), "/message_ids.rs"));

/// Opening the first view starts the helper processes, which takes a while on a cold disk.
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(30);
/// The Hub ends its helpers and removes a temporary profile in this time.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

pub enum HubProfile {
    Path(PathBuf),
    /// A Ladybird option in `extra_arguments` chooses it.
    FromArguments,
}

pub struct HubConfig {
    pub hub_path: PathBuf,
    pub profile: HubProfile,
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
    /// Whether the launched Hub binary includes `view_toggle_picture_in_picture` (sending an unknown ID disconnects it).
    supports_pip_toggle: bool,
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

fn hub_has_message(hub_path: &std::path::Path, needle: &[u8]) -> bool {
    use std::io::Read as _;
    let Ok(mut file) = std::fs::File::open(hub_path) else {
        return false;
    };
    let overlap = needle.len().saturating_sub(1);
    let mut buf = vec![0u8; 1024 * 1024 + overlap];
    let mut carry = 0;
    loop {
        let Ok(read) = file.read(&mut buf[carry..]) else {
            return false;
        };
        if read == 0 {
            return false;
        }
        let end = carry + read;
        if buf[..end].windows(needle.len()).any(|w| w == needle) {
            return true;
        }
        if end >= overlap {
            buf.copy_within(end - overlap..end, 0);
            carry = overlap;
        } else {
            carry = end;
        }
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
        supports_picture_in_picture: true,
        presentation_gpu_device: gpu_device,
        presentation_render_node: gpu.render_node.map(|(major, minor)| RenderNode { major, minor }),
        presentation_drm_format_modifiers: gpu.modifiers,
        ..UiInfo::default()
    };
    let (bytes, _) = Message(Encoder::new()).with(&info).0.finish();
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

impl Hub {
    pub fn spawn(config: HubConfig, events: UnboundedSender<RoutedEvent>) -> anyhow::Result<Self> {
        let (ours, theirs) = UnixStream::pair()?;
        let transport = Transport::new(ours.into())?;

        let mut command = Command::new(&config.hub_path);
        match &config.profile {
            HubProfile::Path(profile) => {
                let mut argument = OsString::from("--profile-path=");
                argument.push(std::path::absolute(profile)?);
                command.arg(argument);
            }
            HubProfile::FromArguments => {}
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

        let supports_pip_toggle = hub_has_message(&config.hub_path, b"view_toggle_picture_in_picture");
        let hub = Self(Arc::new(Shared {
            transport,
            child: Mutex::new(Some(child)),
            views: Mutex::default(),
            waiting: Mutex::new(Some(HashMap::new())),
            last_id: AtomicU64::new(0),
            supports_pip_toggle,
        }));
        if let Err(error) = hub.start(events) {
            hub.shut_down();
            return Err(error);
        }
        Ok(hub)
    }

    fn start(&self, events: UnboundedSender<RoutedEvent>) -> anyhow::Result<()> {
        let initialized = events.clone();
        let reader = Reader {
            inbox: Inbox {
                hub: self.clone(),
                events,
                view: None,
            },
            areas: messages::areas(),
            traced: std::env::var("FRET_TRACE")
                .is_ok_and(|value| value == "1")
                .then(HashSet::new),
        };
        thread::Builder::new()
            .name("HubReader".into())
            .spawn(move || reader.run())?;
        let response = self
            .call(hub_server::INITIALIZE, hub_server::INITIALIZE_RESPONSE, |message| {
                message
            })
            .context("could not initialize the Hub, which also ends if a running browser has the profile")?;
        let profile = Decoder::new(&response.bytes()[MessageHeader::SIZE..], [])
            .decode()
            .map_err(|error| anyhow!("the initial state does not decode: {error:?}"))?;
        let _ = initialized.unbounded_send((None, OmniboxEvent::Initialized(Box::new(profile)).into()));
        Ok(())
    }

    pub fn supports_pip_toggle(&self) -> bool {
        self.0.supports_pip_toggle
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
    inbox: Inbox,
    areas: Vec<Box<dyn Area>>,
    /// The names of the messages that no area decodes and that have been traced already.
    traced: Option<HashSet<i32>>,
}

impl Reader {
    fn run(mut self) {
        while let Some(message) = self.inbox.hub.0.transport.receive() {
            self.take(message);
        }
        *lock(&self.inbox.hub.0.waiting) = None;
        self.inbox.emit_for(None, HubEvent::Disconnected);
    }

    fn take(&mut self, message: ReceivedMessage) {
        let Some(header) = MessageHeader::read(message.bytes()) else {
            eprintln!("Hub: Ignoring a message without a header");
            return;
        };
        if header.endpoint_magic == hub_server::MAGIC {
            let sender = lock(&self.inbox.hub.0.waiting)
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

        if header.message_id == CANCELLED_REQUEST_MESSAGE_ID {
            for area in &mut self.areas {
                area.cancelled(&self.inbox, header.request_id);
            }
            return;
        }

        let (bytes, attachments) = message.into_parts();
        let payload = &bytes.bytes()[MessageHeader::SIZE..];
        // NB: Each message about a view names the view first, which routes what it says to the window of the view.
        self.inbox.view = hub_client::name(header.message_id)
            .starts_with("view_")
            .then(|| Some(ViewId::from_ne_bytes(payload.get(..8)?.try_into().ok()?)))
            .flatten();
        let mut decoder = Decoder::new(payload, attachments);
        let mut taken = Ok(false);
        for area in &mut self.areas {
            taken = area.take(&self.inbox, header.message_id, &mut decoder);
            if !matches!(taken, Ok(false)) {
                break;
            }
        }
        match taken {
            Err(error) => eprintln!(
                "Hub: Message {} does not decode: {error:?}",
                hub_client::name(header.message_id)
            ),
            Ok(false) => {
                if let Some(traced) = &mut self.traced
                    && traced.insert(header.message_id)
                {
                    eprintln!("Hub: Not decoding {}", hub_client::name(header.message_id));
                }
            }
            Ok(true) => {}
        }
        if hub_client::expects_response(header.message_id) {
            let hub = &self.inbox.hub;
            if !self.areas.iter_mut().any(|area| area.answer(hub, &header)) {
                hub.post(Message::new(
                    hub_client::MAGIC,
                    ABANDONED_REQUEST_MESSAGE_ID,
                    header.request_id,
                ));
            }
        }
    }
}
