/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Shows the frames of pages in subsurfaces below the transparent window that GPUI draws, on GPUI's own connection to
//! the desktop's compositor. That way whatever GPUI draws appears above the page.

use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{self, PipeReader, PipeWriter};
use std::mem;
use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::os::unix::fs::FileExt;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};

use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use wayland_backend::client::{Backend, ObjectId, WaylandError};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{
    wl_buffer::{self, WlBuffer},
    wl_compositor::WlCompositor,
    wl_region::WlRegion,
    wl_registry::{self, WlRegistry},
    wl_shm::{self, WlShm},
    wl_shm_pool::WlShmPool,
    wl_subcompositor::WlSubcompositor,
    wl_subsurface::WlSubsurface,
    wl_surface::WlSurface,
};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, delegate_noop, event_created_child};
use wayland_protocols::wp::linux_dmabuf::zv1::client::{
    zwp_linux_buffer_params_v1::{self, ZwpLinuxBufferParamsV1},
    zwp_linux_dmabuf_feedback_v1::{self, ZwpLinuxDmabufFeedbackV1},
    zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1,
};
use wayland_protocols::wp::viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter};

use crate::types::{BitmapId, DmaBufPlane, FrameEvent, GpuInfo, PageId, SharedImage, Size};

const DRM_FORMAT_ARGB8888: u32 = u32::from_le_bytes(*b"AR24");
const DRM_FORMAT_XRGB8888: u32 = u32::from_le_bytes(*b"XR24");

#[derive(Default)]
struct DmaBufFeedback {
    format_table: Vec<u8>,
    main_device: Option<u64>,
    tranche_device: Option<u64>,
    tranche_modifiers: Vec<u64>,
    modifiers: Vec<u64>,
}

fn device_from_bytes(bytes: Vec<u8>) -> Option<u64> {
    Some(u64::from_ne_bytes(bytes.try_into().ok()?))
}

impl DmaBufFeedback {
    /// Each entry of the format table is a 32-bit format, 32 bits of padding and a 64-bit modifier.
    fn xrgb8888_modifier(&self, index: u16) -> Option<u64> {
        let entry = self.format_table.chunks_exact(16).nth(index.into())?;
        let format = u32::from_ne_bytes(entry[..4].try_into().ok()?);
        (format == DRM_FORMAT_XRGB8888).then_some(u64::from_ne_bytes(entry[8..].try_into().ok()?))
    }
}

impl Dispatch<ZwpLinuxDmabufFeedbackV1, ()> for DmaBufFeedback {
    fn event(
        feedback: &mut Self,
        _: &ZwpLinuxDmabufFeedbackV1,
        event: zwp_linux_dmabuf_feedback_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use zwp_linux_dmabuf_feedback_v1::Event;
        match event {
            Event::FormatTable { fd, size } => {
                let mut table = vec![0; size as usize];
                if File::from(fd).read_exact_at(&mut table, 0).is_ok() {
                    feedback.format_table = table;
                }
            }
            Event::MainDevice { device } => feedback.main_device = device_from_bytes(device),
            Event::TrancheTargetDevice { device } => feedback.tranche_device = device_from_bytes(device),
            Event::TrancheFormats { indices } => {
                for index in indices.chunks_exact(2) {
                    let modifier = feedback.xrgb8888_modifier(u16::from_ne_bytes([index[0], index[1]]));
                    feedback.tranche_modifiers.extend(modifier);
                }
            }
            Event::TrancheDone => {
                let modifiers = mem::take(&mut feedback.tranche_modifiers);
                if feedback.tranche_device.take() == feedback.main_device {
                    for modifier in modifiers {
                        if !feedback.modifiers.contains(&modifier) {
                            feedback.modifiers.push(modifier);
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for DmaBufFeedback {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(DmaBufFeedback: ignore ZwpLinuxDmabufV1);

/// The main device may be the primary node of a GPU, but the Compositor opens the render node.
fn render_node_of(device: u64) -> Option<(u32, u32)> {
    let nodes = format!(
        "/sys/dev/char/{}:{}/device/drm",
        libc::major(device),
        libc::minor(device)
    );
    let node = fs::read_dir(nodes)
        .ok()?
        .flatten()
        .find(|node| node.file_name().to_string_lossy().starts_with("renderD"))?;
    let numbers = fs::read_to_string(node.path().join("dev")).ok()?;
    let (major, minor) = numbers.trim().split_once(':')?;
    Some((major.parse().ok()?, minor.parse().ok()?))
}

fn try_probe_gpu() -> Option<GpuInfo> {
    let connection = Connection::connect_to_env().ok()?;
    let (globals, mut queue) = registry_queue_init::<DmaBufFeedback>(&connection).ok()?;
    let dmabuf: ZwpLinuxDmabufV1 = globals.bind(&queue.handle(), 4..=4, ()).ok()?;
    dmabuf.get_default_feedback(&queue.handle(), ());
    let mut feedback = DmaBufFeedback::default();
    queue.roundtrip(&mut feedback).ok()?;
    Some(GpuInfo {
        render_node: Some(render_node_of(feedback.main_device?)?),
        modifiers: feedback.modifiers,
    })
}

/// Asks the desktop's compositor, over a connection of its own, which GPU it draws with and which modifiers it takes.
pub fn probe_gpu() -> GpuInfo {
    try_probe_gpu().unwrap_or_default()
}

/// Bitmap IDs start over in a new Compositor process, so a store is known by a key that is never used again.
type StoreKey = u64;

struct Store {
    page_id: PageId,
    bitmap_id: BitmapId,
    /// Whether the page can still present the store.
    is_pooled: bool,
    is_importing: bool,
    /// Whether another frame took its place, so that the page waits to get it back.
    is_replaced: bool,
    /// Whether the desktop's compositor may read from it.
    is_held: bool,
}

/// Tracks who still uses which store, apart from any Wayland object. Each change is followed by `settle`.
#[derive(Default)]
struct Lifecycle {
    stores: BTreeMap<StoreKey, Store>,
    next_key: StoreKey,
    page_id: PageId,
    /// The store that the page considers to be shown.
    front: Option<StoreKey>,
    /// The store that was presented last, until its import is done.
    incoming: Option<StoreKey>,
    /// The store that the surface shows, or shows again once it is visible. It can be one of an earlier pool.
    displayed: Option<StoreKey>,
}

#[derive(Debug, Default, PartialEq)]
struct Settled {
    released: Vec<(PageId, BitmapId)>,
    dropped: Vec<StoreKey>,
}

impl Lifecycle {
    /// The page does not expect any store of the old pool back. One that comes back late could even be mistaken for a
    /// store with the same ID that a new Compositor process made.
    fn clear_pool(&mut self) {
        self.front = None;
        for store in self.stores.values_mut() {
            store.is_pooled = false;
            store.is_replaced = false;
        }
    }

    fn add(&mut self, bitmap_id: BitmapId) -> StoreKey {
        let key = self.next_key;
        self.next_key += 1;
        let store = Store {
            page_id: self.page_id,
            bitmap_id,
            is_pooled: true,
            is_importing: true,
            is_replaced: false,
            is_held: false,
        };
        self.stores.insert(key, store);
        key
    }

    fn retire(&mut self, bitmap_ids: &[BitmapId]) {
        for (key, store) in &mut self.stores {
            if store.is_pooled && bitmap_ids.contains(&store.bitmap_id) {
                store.is_pooled = false;
                store.is_replaced = false;
                self.front.take_if(|front| front == key);
            }
        }
    }

    fn did_import(&mut self, key: StoreKey) {
        if let Some(store) = self.stores.get_mut(&key) {
            store.is_importing = false;
        }
    }

    fn did_fail_to_import(&mut self, key: StoreKey) {
        let was_front = self.front.take_if(|front| *front == key).is_some();
        self.incoming.take_if(|incoming| *incoming == key);
        if let Some(store) = self.stores.get_mut(&key) {
            store.is_importing = false;
            store.is_pooled = false;
            store.is_replaced |= was_front;
        }
    }

    /// Answers nothing for a store that is not in the pool, which the page has to get back at once.
    fn present(&mut self, page_id: PageId, bitmap_id: BitmapId) -> Option<StoreKey> {
        let (&key, store) = self
            .stores
            .iter_mut()
            .find(|(_, store)| store.is_pooled && store.page_id == page_id && store.bitmap_id == bitmap_id)?;
        store.is_replaced = false;
        if let Some(previous) = self.front.replace(key).filter(|previous| *previous != key)
            && let Some(previous) = self.stores.get_mut(&previous)
        {
            previous.is_replaced = true;
        }
        self.incoming = Some(key);
        Some(key)
    }

    /// Answers whether there is a new frame to commit.
    fn show_incoming(&mut self) -> bool {
        let imported = self
            .incoming
            .take_if(|key| self.stores.get(&*key).is_some_and(|store| !store.is_importing));
        if imported.is_some() {
            self.displayed = imported;
        }
        imported.is_some()
    }

    /// Leaves only the stores that the desktop's compositor still uses.
    fn close(&mut self) {
        self.front = None;
        self.incoming = None;
        self.displayed = None;
        for store in self.stores.values_mut() {
            store.is_pooled = false;
        }
    }

    fn set_held(&mut self, key: StoreKey, is_held: bool) {
        if let Some(store) = self.stores.get_mut(&key) {
            store.is_held = is_held;
        }
    }

    /// Answers what became free. The displayed store does not, as the surface may attach it again when it is resized.
    fn settle(&mut self) -> Settled {
        let mut settled = Settled::default();
        self.stores.retain(|key, store| {
            if store.is_held || self.displayed == Some(*key) {
                return true;
            }
            if mem::take(&mut store.is_replaced) {
                settled.released.push((store.page_id, store.bitmap_id));
            }
            let is_kept = store.is_pooled || store.is_importing || self.incoming == Some(*key);
            if !is_kept {
                settled.dropped.push(*key);
            }
            is_kept
        });
        settled
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
struct Placement {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    scale: f64,
}

/// The part of a buffer to show, in its pixels, and the size to show it at, in logical units.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Crop {
    source: Size,
    destination: Size,
}

/// The source has to lie within the buffer, or the desktop's compositor disconnects the whole application.
fn crop(frame: Size, buffer: Size, placement: &Placement) -> Option<Crop> {
    let axis = |frame: i32, buffer: i32, logical: i32| {
        let device = (f64::from(logical) * placement.scale).round() as i32;
        let source = frame.min(buffer).min(device);
        (source >= 1 && logical >= 1).then(|| {
            let destination = (f64::from(source) / placement.scale).round() as i32;
            (source, destination.clamp(1, logical))
        })
    };
    let (source_width, width) = axis(frame.width, buffer.width, placement.width)?;
    let (source_height, height) = axis(frame.height, buffer.height, placement.height)?;
    Some(Crop {
        source: Size {
            width: source_width,
            height: source_height,
        },
        destination: Size { width, height },
    })
}

type PageKey = u64;
type BufferKey = (PageKey, StoreKey);

struct Buffer {
    /// Missing until the desktop's compositor imported the dma-buf.
    buffer: Option<WlBuffer>,
    size: Size,
    frame_size: Size,
}

struct Page {
    key: PageKey,
    surface: WlSurface,
    subsurface: WlSubsurface,
    viewport: WpViewport,
    lifecycle: Lifecycle,
    buffers: HashMap<StoreKey, Buffer>,
    placement: Placement,
    is_visible: bool,
    /// What the surface shows, if anything is attached to it.
    committed: Option<Crop>,
    import_failed: bool,
    is_closed: bool,
}

impl Page {
    fn add_store(&mut self, shared: &Shared, bitmap_id: BitmapId, image: SharedImage, is_front: bool) {
        let store = self.lifecycle.add(bitmap_id);
        if is_front {
            self.lifecycle.front = Some(store);
        }
        let key = (self.key, store);
        let (size, buffer, is_requested) = match image {
            SharedImage::Memory { size, fd } => {
                let buffer = shared.create_memory_buffer(size, fd, key);
                if buffer.is_some() {
                    self.lifecycle.did_import(store);
                }
                let is_created = buffer.is_some();
                (size, buffer, is_created)
            }
            SharedImage::DmaBuf {
                size,
                drm_format,
                modifier,
                objects,
                planes,
            } => {
                let is_requested = shared.request_dma_buf(size, drm_format, modifier, &objects, &planes, key);
                self.import_failed |= !is_requested;
                (size, None, is_requested)
            }
        };
        if !is_requested {
            self.lifecycle.did_fail_to_import(store);
        }
        self.buffers.insert(
            store,
            Buffer {
                buffer,
                size,
                frame_size: Size::default(),
            },
        );
    }

    fn crop(&self) -> Option<Crop> {
        let buffer = self.buffers.get(&self.lifecycle.displayed?)?;
        self.is_visible
            .then(|| crop(buffer.frame_size, buffer.size, &self.placement))?
    }

    fn commit(&mut self, shared: &Shared) {
        let displayed = self.lifecycle.displayed;
        let buffer = displayed.and_then(|store| self.buffers.get(&store)?.buffer.as_ref());
        if let (Some(store), Some(buffer), Some(crop)) = (displayed, buffer, self.crop()) {
            let Crop { source, destination } = crop;
            self.viewport
                .set_source(0.0, 0.0, source.width.into(), source.height.into());
            self.viewport.set_destination(destination.width, destination.height);
            let opaque_region = shared.compositor.create_region(&shared.queue, ());
            opaque_region.add(0, 0, destination.width, destination.height);
            self.surface.set_opaque_region(Some(&opaque_region));
            opaque_region.destroy();
            self.surface.attach(Some(buffer), 0, 0);
            self.surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
            self.surface.commit();
            self.lifecycle.set_held(store, true);
            self.committed = Some(crop);
        } else if self.committed.take().is_some() {
            self.surface.attach(None, 0, 0);
            self.surface.commit();
        }
    }

    /// The desktop's compositor can read from a buffer for a while after its surface is gone, so the page stays around
    /// until every store is let go.
    fn close(&mut self) {
        if !mem::replace(&mut self.is_closed, true) {
            self.viewport.destroy();
            self.subsurface.destroy();
            self.surface.destroy();
            self.lifecycle.close();
        }
    }
}

/// What the main thread and the dispatch thread share. Wayland objects only refer weakly to the connection, so using
/// them once the `PageCompositor` is gone does nothing.
struct Shared {
    parent: WlSurface,
    compositor: WlCompositor,
    subcompositor: WlSubcompositor,
    viewporter: WpViewporter,
    shm: WlShm,
    dmabuf: Option<ZwpLinuxDmabufV1>,
    queue: QueueHandle<Dispatcher>,
    release: Arc<dyn Fn(PageId, BitmapId) + Send + Sync>,
    next_page_key: AtomicU64,
    unanswered_imports: AtomicUsize,
    pages: Mutex<HashMap<PageKey, Page>>,
}

impl Shared {
    fn flush(&self) {
        if let Some(backend) = self.compositor.backend().upgrade() {
            // A full socket is flushed again by whoever uses the connection next, and a broken one shows on reading.
            let _ = backend.flush();
        }
    }

    /// `change` answers whether it changed anything, and can add stores for the page to get back at once.
    fn with_page(&self, key: PageKey, change: impl FnOnce(&mut Page, &mut Vec<(PageId, BitmapId)>) -> bool) {
        let mut released = Vec::new();
        {
            let mut pages = self.pages.lock().unwrap();
            let Some(page) = pages.get_mut(&key) else { return };
            if !change(page, &mut released) {
                return;
            }
            let settled = page.lifecycle.settle();
            released.extend(settled.released);
            for store in settled.dropped {
                if let Some(buffer) = page.buffers.remove(&store).and_then(|buffer| buffer.buffer) {
                    buffer.destroy();
                }
            }
            if page.is_closed && page.lifecycle.stores.is_empty() {
                pages.remove(&key);
            }
        }
        self.flush();
        self.release_all(released);
    }

    /// Must be called without the lock on the pages, as the callback may use a page surface.
    fn release_all(&self, stores: Vec<(PageId, BitmapId)>) {
        for (page_id, bitmap_id) in stores {
            (self.release)(page_id, bitmap_id);
        }
    }

    fn create_memory_buffer(&self, size: Size, fd: OwnedFd, key: BufferKey) -> Option<WlBuffer> {
        let stride = size.width.checked_mul(4)?;
        let byte_count = stride.checked_mul(size.height)?;
        let file = File::from(fd);
        if size.width < 1 || size.height < 1 || file.metadata().ok()?.len() < byte_count as u64 {
            return None;
        }
        let pool = self.shm.create_pool(file.as_fd(), byte_count, &self.queue, ());
        let format = wl_shm::Format::Xrgb8888;
        let buffer = pool.create_buffer(
            0,
            size.width,
            size.height,
            stride,
            format,
            &self.queue,
            OnceLock::from(key),
        );
        pool.destroy();
        Some(buffer)
    }

    /// Answers whether the desktop's compositor was asked, which it answers with an event.
    fn request_dma_buf(
        &self,
        size: Size,
        drm_format: u32,
        modifier: u64,
        objects: &[OwnedFd],
        planes: &[DmaBufPlane],
        key: BufferKey,
    ) -> bool {
        let Some(dmabuf) = &self.dmabuf else { return false };
        let has_every_object = planes.iter().all(|plane| (plane.object_index as usize) < objects.len());
        if size.width < 1 || size.height < 1 || !(1..=4).contains(&planes.len()) || !has_every_object {
            return false;
        }
        let params = dmabuf.create_params(&self.queue, key);
        for (index, plane) in planes.iter().enumerate() {
            let object = objects[plane.object_index as usize].as_fd();
            params.add(
                object,
                index as u32,
                plane.offset,
                plane.pitch,
                (modifier >> 32) as u32,
                modifier as u32,
            );
        }
        // A page is opaque, and says so to spare the desktop's compositor from blending it.
        let format = if drm_format == DRM_FORMAT_ARGB8888 {
            DRM_FORMAT_XRGB8888
        } else {
            drm_format
        };
        self.unanswered_imports.fetch_add(1, Ordering::Relaxed);
        params.create(
            size.width,
            size.height,
            format,
            zwp_linux_buffer_params_v1::Flags::empty(),
        );
        true
    }
}

/// Receives the events of the page surfaces on the dispatch thread.
struct Dispatcher(Arc<Shared>);

impl Dispatch<ZwpLinuxBufferParamsV1, BufferKey> for Dispatcher {
    fn event(
        dispatcher: &mut Self,
        params: &ZwpLinuxBufferParamsV1,
        event: zwp_linux_buffer_params_v1::Event,
        key: &BufferKey,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use zwp_linux_buffer_params_v1::Event;
        let shared = &dispatcher.0;
        let (page, store) = *key;
        params.destroy();
        shared.unanswered_imports.fetch_sub(1, Ordering::Relaxed);
        match event {
            Event::Created { buffer: created } => {
                if let Some(buffer_key) = created.data::<OnceLock<BufferKey>>() {
                    let _ = buffer_key.set(*key);
                }
                let mut created = Some(created);
                shared.with_page(page, |page, _| {
                    if let Some(buffer) = page.buffers.get_mut(&store) {
                        buffer.buffer = created.take();
                    }
                    page.lifecycle.did_import(store);
                    if page.lifecycle.show_incoming() {
                        page.commit(shared);
                    }
                    true
                });
                // The page surface went away in the meantime.
                if let Some(created) = created {
                    created.destroy();
                    shared.flush();
                }
            }
            Event::Failed => {
                eprintln!("The desktop's compositor cannot show the dma-buf of a page");
                shared.with_page(page, |page, _| {
                    page.import_failed = true;
                    page.lifecycle.did_fail_to_import(store);
                    true
                });
            }
            _ => {}
        }
    }

    event_created_child!(Dispatcher, ZwpLinuxBufferParamsV1, [
        zwp_linux_buffer_params_v1::EVT_CREATED_OPCODE => (WlBuffer, OnceLock::<BufferKey>::new()),
    ]);
}

impl Dispatch<WlBuffer, OnceLock<BufferKey>> for Dispatcher {
    fn event(
        dispatcher: &mut Self,
        _: &WlBuffer,
        event: wl_buffer::Event,
        key: &OnceLock<BufferKey>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let (wl_buffer::Event::Release, Some(&(page, store))) = (event, key.get()) {
            dispatcher.0.with_page(page, |page, _| {
                page.lifecycle.set_held(store, false);
                true
            });
        }
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for Dispatcher {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(Dispatcher: WlCompositor);
delegate_noop!(Dispatcher: WlSubcompositor);
delegate_noop!(Dispatcher: WlSubsurface);
delegate_noop!(Dispatcher: WlRegion);
delegate_noop!(Dispatcher: WlShmPool);
delegate_noop!(Dispatcher: WpViewporter);
delegate_noop!(Dispatcher: WpViewport);
delegate_noop!(Dispatcher: ignore WlSurface);
delegate_noop!(Dispatcher: ignore WlShm);
delegate_noop!(Dispatcher: ignore ZwpLinuxDmabufV1);

/// Dispatches events until the other end of `stop` is closed. This is `blocking_dispatch` with a second thing to wait
/// for, so that ending the thread does not depend on an answer from the desktop's compositor.
fn dispatch_events(mut queue: EventQueue<Dispatcher>, mut dispatcher: Dispatcher, stop: PipeReader) {
    loop {
        if queue.dispatch_pending(&mut dispatcher).is_err() {
            return;
        }
        let _ = queue.flush();
        let Some(guard) = queue.prepare_read() else { continue };
        let mut fds = [
            libc::pollfd {
                fd: guard.connection_fd().as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: stop.as_raw_fd(),
                events: 0,
                revents: 0,
            },
        ];
        // SAFETY: The array outlives the call, and its length is the one passed.
        if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, -1) } < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return;
        }
        if fds[1].revents != 0 {
            break;
        }
        match guard.read() {
            Err(WaylandError::Io(error)) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(_) => return,
            Ok(_) => {}
        }
    }
    // The answer to an import creates an object. If nobody is there to take it, libwayland loses count of the objects
    // and breaks GPUI's connection when the next one is created, so this one case waits for the desktop's compositor.
    if dispatcher.0.unanswered_imports.load(Ordering::Relaxed) > 0 {
        let _ = queue.roundtrip(&mut dispatcher);
    }
}

/// The page surfaces of one GPUI window. It has to be dropped before GPUI closes its connection.
pub struct PageCompositor {
    shared: Arc<Shared>,
    stop: Option<PipeWriter>,
    thread: Option<JoinHandle<()>>,
}

impl PageCompositor {
    /// `release` is called, from any thread, exactly once each time the UI is done with a presented store. It must not
    /// wait for the main thread, which waits for the dispatch thread when this is dropped.
    pub fn new(
        window: &gpui::Window,
        release: Arc<dyn Fn(PageId, BitmapId) + Send + Sync>,
    ) -> anyhow::Result<PageCompositor> {
        let display = HasDisplayHandle::display_handle(window)
            .map_err(anyhow::Error::msg)?
            .as_raw();
        let surface = HasWindowHandle::window_handle(window)
            .map_err(anyhow::Error::msg)?
            .as_raw();
        let (RawDisplayHandle::Wayland(display), RawWindowHandle::Wayland(surface)) = (display, surface) else {
            anyhow::bail!("The window is not on Wayland");
        };

        // SAFETY: GPUI keeps its connection for as long as it has a window, and dropping this ends every use of it.
        let backend = unsafe { Backend::from_foreign_display(display.display.as_ptr().cast()) };
        let connection = Connection::from_backend(backend);
        // SAFETY: The window that the surface belongs to is borrowed, so the surface exists.
        let parent = unsafe { ObjectId::from_ptr(WlSurface::interface(), surface.surface.as_ptr().cast()) }?;
        let parent = WlSurface::from_id(&connection, parent)?;

        let (globals, queue) = registry_queue_init::<Dispatcher>(&connection)?;
        let handle = queue.handle();
        let shared = Arc::new(Shared {
            parent,
            compositor: globals.bind(&handle, 4..=4, ())?,
            subcompositor: globals.bind(&handle, 1..=1, ())?,
            viewporter: globals.bind(&handle, 1..=1, ())?,
            shm: globals.bind(&handle, 1..=1, ())?,
            dmabuf: globals.bind(&handle, 3..=3, ()).ok(),
            queue: handle,
            release,
            next_page_key: AtomicU64::new(0),
            unanswered_imports: AtomicUsize::new(0),
            pages: Mutex::default(),
        });

        let (stop_reader, stop) = io::pipe()?;
        let dispatcher = Dispatcher(shared.clone());
        let thread = thread::Builder::new()
            .name("page-surfaces".into())
            .spawn(move || dispatch_events(queue, dispatcher, stop_reader))?;
        Ok(PageCompositor {
            shared,
            stop: Some(stop),
            thread: Some(thread),
        })
    }

    /// The surface appears with the first frame that GPUI commits after this.
    pub fn create_page(&self) -> anyhow::Result<PageSurface> {
        let shared = &self.shared;
        anyhow::ensure!(shared.parent.is_alive(), "The window is closed");
        let surface = shared.compositor.create_surface(&shared.queue, ());
        let subsurface = shared
            .subcompositor
            .get_subsurface(&surface, &shared.parent, &shared.queue, ());
        subsurface.place_below(&shared.parent);
        // shortcut: while the window is resized, the page and GPUI's frame can be one refresh apart at their edges.
        // Synchronize the subsurface from the change until GPUI committed once that shows.
        subsurface.set_desync();
        let empty_region = shared.compositor.create_region(&shared.queue, ());
        surface.set_input_region(Some(&empty_region));
        empty_region.destroy();
        let viewport = shared.viewporter.get_viewport(&surface, &shared.queue, ());

        let key = shared.next_page_key.fetch_add(1, Ordering::Relaxed);
        let page = Page {
            key,
            surface,
            subsurface,
            viewport,
            lifecycle: Lifecycle::default(),
            buffers: HashMap::new(),
            placement: Placement::default(),
            is_visible: true,
            committed: None,
            import_failed: false,
            is_closed: false,
        };
        shared.pages.lock().unwrap().insert(key, page);
        Ok(PageSurface {
            shared: shared.clone(),
            key,
        })
    }
}

impl Drop for PageCompositor {
    fn drop(&mut self) {
        let pages = mem::take(&mut *self.shared.pages.lock().unwrap());
        let mut released = Vec::new();
        for mut page in pages.into_values() {
            page.close();
            // Nobody hears about a store that is still held here, so the page does not get that one back.
            released.extend(page.lifecycle.settle().released);
            for buffer in page.buffers.into_values().filter_map(|buffer| buffer.buffer) {
                buffer.destroy();
            }
        }
        self.shared.flush();
        drop(self.stop.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        self.shared.release_all(released);
    }
}

/// Shows the frames of one page. Nothing is shown before `set_placement` gave it a size.
pub struct PageSurface {
    shared: Arc<Shared>,
    key: PageKey,
}

impl PageSurface {
    /// Takes a frame event of this page, and shows a frame that it presents right away.
    pub fn handle(&self, event: FrameEvent) {
        let shared = &self.shared;
        shared.with_page(self.key, |page, released| {
            match event {
                FrameEvent::Install { page_id, stores } => {
                    page.lifecycle.clear_pool();
                    page.lifecycle.page_id = page_id;
                    for (index, (bitmap_id, image)) in stores.into_iter().enumerate() {
                        page.add_store(shared, bitmap_id, image, index == 0);
                    }
                }
                FrameEvent::Add { stores } => {
                    for (bitmap_id, image) in stores {
                        page.add_store(shared, bitmap_id, image, false);
                    }
                }
                FrameEvent::Retire { bitmap_ids } => page.lifecycle.retire(&bitmap_ids),
                FrameEvent::Present {
                    page_id,
                    bitmap_id,
                    size,
                } => {
                    let Some(store) = page.lifecycle.present(page_id, bitmap_id) else {
                        released.push((page_id, bitmap_id));
                        return true;
                    };
                    if let Some(buffer) = page.buffers.get_mut(&store) {
                        buffer.frame_size = size;
                    }
                    if page.lifecycle.show_incoming() {
                        page.commit(shared);
                    }
                }
                // The Hub clears the stores when the view shows another page, whose first frame is still to come. The
                // last frame stays until then.
                FrameEvent::Clear => page.lifecycle.clear_pool(),
            }
            true
        });
    }

    /// Places the page in logical coordinates of the window's surface. To be called while GPUI paints, as the position
    /// takes effect with what GPUI commits next.
    pub fn set_placement(&self, x: i32, y: i32, width: i32, height: i32, scale: f64) {
        let placement = Placement {
            x,
            y,
            width,
            height,
            scale,
        };
        self.shared.with_page(self.key, |page, _| {
            if page.placement == placement {
                return false;
            }
            if (page.placement.x, page.placement.y) != (x, y) {
                page.subsurface.set_position(x, y);
            }
            page.placement = placement;
            if page.crop() != page.committed {
                page.commit(&self.shared);
            }
            true
        });
    }

    pub fn set_visible(&self, is_visible: bool) {
        self.shared.with_page(self.key, |page, _| {
            if page.is_visible == is_visible {
                return false;
            }
            page.is_visible = is_visible;
            page.commit(&self.shared);
            true
        });
    }

    /// Whether the desktop's compositor refused a dma-buf of this page, so that the Hub should be asked to present from
    /// CPU memory.
    pub fn import_failed(&self) -> bool {
        self.shared
            .pages
            .lock()
            .unwrap()
            .get(&self.key)
            .is_some_and(|page| page.import_failed)
    }
}

impl Drop for PageSurface {
    fn drop(&mut self) {
        self.shared.with_page(self.key, |page, _| {
            page.close();
            true
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: PageId = 7;

    fn install(lifecycle: &mut Lifecycle, bitmap_ids: &[BitmapId]) -> Vec<StoreKey> {
        lifecycle.clear_pool();
        lifecycle.page_id = PAGE;
        let keys: Vec<_> = bitmap_ids.iter().map(|id| lifecycle.add(*id)).collect();
        lifecycle.front = keys.first().copied();
        for key in &keys {
            lifecycle.did_import(*key);
        }
        keys
    }

    /// Presents a store and attaches it, as a visible page surface does.
    fn show(lifecycle: &mut Lifecycle, bitmap_id: BitmapId) -> Settled {
        let key = lifecycle.present(PAGE, bitmap_id).unwrap();
        assert!(lifecycle.show_incoming());
        lifecycle.set_held(key, true);
        lifecycle.settle()
    }

    fn released(bitmap_id: BitmapId) -> Settled {
        Settled {
            released: vec![(PAGE, bitmap_id)],
            dropped: vec![],
        }
    }

    #[test]
    fn the_first_frame_releases_the_front_store_of_the_installation() {
        let mut lifecycle = Lifecycle::default();
        install(&mut lifecycle, &[0, 1, 2]);
        assert_eq!(lifecycle.settle(), Settled::default());
        assert_eq!(show(&mut lifecycle, 1), released(0));
        assert_eq!(lifecycle.settle(), Settled::default());
    }

    #[test]
    fn a_store_replaced_while_it_is_held_is_released_once() {
        let mut lifecycle = Lifecycle::default();
        let keys = install(&mut lifecycle, &[0, 1, 2]);
        show(&mut lifecycle, 1);
        assert_eq!(show(&mut lifecycle, 2), Settled::default());
        lifecycle.set_held(keys[1], false);
        assert_eq!(lifecycle.settle(), released(1));
        lifecycle.set_held(keys[1], false);
        assert_eq!(lifecycle.settle(), Settled::default());
    }

    #[test]
    fn a_store_let_go_before_it_is_replaced_is_released_once() {
        let mut lifecycle = Lifecycle::default();
        let keys = install(&mut lifecycle, &[0, 1, 2]);
        show(&mut lifecycle, 1);
        lifecycle.set_held(keys[1], false);
        assert_eq!(lifecycle.settle(), Settled::default());
        assert_eq!(show(&mut lifecycle, 2), released(1));
        assert_eq!(lifecycle.settle(), Settled::default());
    }

    #[test]
    fn an_unknown_store_is_not_presented() {
        let mut lifecycle = Lifecycle::default();
        install(&mut lifecycle, &[0, 1]);
        assert_eq!(lifecycle.present(PAGE, 5), None);
        assert_eq!(lifecycle.present(PAGE + 1, 1), None);
        lifecycle.retire(&[1]);
        assert_eq!(lifecycle.present(PAGE, 1), None);
    }

    #[test]
    fn a_store_presented_again_is_not_released() {
        let mut lifecycle = Lifecycle::default();
        let keys = install(&mut lifecycle, &[0, 1, 2]);
        show(&mut lifecycle, 1);
        show(&mut lifecycle, 2);
        assert_eq!(show(&mut lifecycle, 1), Settled::default());
        lifecycle.set_held(keys[1], false);
        assert_eq!(lifecycle.settle(), Settled::default());
        lifecycle.set_held(keys[2], false);
        assert_eq!(lifecycle.settle(), released(2));
    }

    #[test]
    fn an_installation_keeps_the_displayed_store_until_the_next_frame() {
        let mut lifecycle = Lifecycle::default();
        let old = install(&mut lifecycle, &[0, 1, 2]);
        show(&mut lifecycle, 1);
        show(&mut lifecycle, 2);

        // The store with the ID 1 is held and replaced, and the one with the ID 2 is on screen.
        install(&mut lifecycle, &[3, 4]);
        assert_eq!(
            lifecycle.settle(),
            Settled {
                released: vec![],
                dropped: vec![old[0]]
            }
        );
        lifecycle.set_held(old[1], false);
        assert_eq!(
            lifecycle.settle(),
            Settled {
                released: vec![],
                dropped: vec![old[1]]
            }
        );
        assert_eq!(lifecycle.displayed, Some(old[2]));

        assert_eq!(show(&mut lifecycle, 4), released(3));
        lifecycle.set_held(old[2], false);
        assert_eq!(
            lifecycle.settle(),
            Settled {
                released: vec![],
                dropped: vec![old[2]]
            }
        );
    }

    #[test]
    fn a_frame_waits_for_its_import_and_a_failed_import_releases_it() {
        let mut lifecycle = Lifecycle::default();
        install(&mut lifecycle, &[0, 1]);
        show(&mut lifecycle, 1);
        let added = lifecycle.add(2);
        assert_eq!(lifecycle.present(PAGE, 2), Some(added));
        assert!(!lifecycle.show_incoming());
        assert_eq!(lifecycle.settle(), Settled::default());
        lifecycle.did_fail_to_import(added);
        assert!(!lifecycle.show_incoming());
        assert_eq!(
            lifecycle.settle(),
            Settled {
                released: vec![(PAGE, 2)],
                dropped: vec![added]
            }
        );
    }

    #[test]
    fn a_closed_page_releases_a_replaced_store_only_once_it_is_let_go() {
        let mut lifecycle = Lifecycle::default();
        let keys = install(&mut lifecycle, &[0, 1, 2]);
        show(&mut lifecycle, 1);
        show(&mut lifecycle, 2);
        lifecycle.close();
        assert_eq!(
            lifecycle.settle(),
            Settled {
                released: vec![],
                dropped: vec![keys[0]]
            }
        );
        lifecycle.set_held(keys[1], false);
        assert_eq!(
            lifecycle.settle(),
            Settled {
                released: vec![(PAGE, 1)],
                dropped: vec![keys[1]]
            }
        );
        lifecycle.set_held(keys[2], false);
        assert_eq!(
            lifecycle.settle(),
            Settled {
                released: vec![],
                dropped: vec![keys[2]]
            }
        );
        assert!(lifecycle.stores.is_empty());
    }

    #[test]
    fn the_crop_stays_within_the_buffer_and_the_placement() {
        let size = |width, height| Size { width, height };
        let placement = Placement {
            x: 0,
            y: 0,
            width: 101,
            height: 50,
            scale: 1.5,
        };
        let whole = Crop {
            source: size(152, 75),
            destination: size(101, 50),
        };
        assert_eq!(crop(size(152, 75), size(256, 256), &placement), Some(whole));
        assert_eq!(crop(size(900, 900), size(256, 256), &placement), Some(whole));
        let small = Crop {
            source: size(1, 30),
            destination: size(1, 20),
        };
        assert_eq!(crop(size(1, 90), size(256, 30), &placement), Some(small));
        assert_eq!(crop(size(0, 90), size(256, 256), &placement), None);
        assert_eq!(crop(size(90, 90), size(256, 256), &Placement::default()), None);
    }
}
