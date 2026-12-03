//! A GPUI platform without a display server, driven by the overlay loop.
//!
//! GPUI's own Linux platform owns the thread it runs on, and its headless
//! mode lays windows out without drawing them. This one hands the thread
//! back: tasks for the main thread wait in a queue that [`VrDispatcher::drain_main`]
//! empties once per frame, and every window draws into memory.

use std::{
    cell::RefCell,
    collections::BinaryHeap,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    thread::{self, ThreadId},
    time::{Duration, Instant},
};

use anyhow::Result;
use futures::channel::oneshot;
use gpui::{
    Action, AnyWindowHandle, BackgroundExecutor, Bounds, Capslock, ClipboardItem,
    CursorStyle, DevicePixels, DispatchEventResult, DummyKeyboardMapper,
    ForegroundExecutor, GpuSpecs, Keymap, Menu, MenuItem, Modifiers, OperatingSystem,
    PathPromptOptions, Pixels, Platform, PlatformAtlas, PlatformDispatcher, PlatformDisplay,
    PlatformHeadlessRenderer, PlatformInfo, PlatformInput, PlatformInputHandler,
    PlatformKeyboardLayout, PlatformKeyboardMapper, PlatformTarget, PlatformTextSystem,
    PlatformWindow, Point, Priority, PromptButton, PromptLevel, RequestFrameOptions,
    RunnableVariant, Scene, Size, Task, ThermalState, WindowAppearance,
    WindowBackgroundAppearance, WindowBounds, WindowControlArea, WindowParams, WindowVisibility,
};
use gpui_wgpu::{CosmicTextSystem, WgpuHeadlessRenderer, wgpu};

// ---------------------------------------------------------------- dispatcher

struct TimerEntry {
    due: Instant,
    seq: u64,
    runnable: RunnableVariant,
}
impl PartialEq for TimerEntry {
    fn eq(&self, o: &Self) -> bool {
        self.due == o.due && self.seq == o.seq
    }
}
impl Eq for TimerEntry {}
impl PartialOrd for TimerEntry {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for TimerEntry {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        o.due.cmp(&self.due).then_with(|| o.seq.cmp(&self.seq))
    }
}

pub struct VrDispatcher {
    main_thread: ThreadId,
    main_tx: Sender<RunnableVariant>,
    main_rx: Mutex<Receiver<RunnableVariant>>,
    bg_tx: Sender<RunnableVariant>,
    timer_tx: Sender<(Duration, RunnableVariant)>,
}

impl VrDispatcher {
    fn new() -> Self {
        let (main_tx, main_rx) = channel();
        let (bg_tx, bg_rx) = channel::<RunnableVariant>();
        let bg_rx = Arc::new(Mutex::new(bg_rx));
        let workers = thread::available_parallelism().map_or(2, |n| n.get().clamp(2, 4));
        for i in 0..workers {
            let rx = bg_rx.clone();
            thread::Builder::new()
                .name(format!("gui-worker-{i}"))
                .spawn(move || {
                    loop {
                        let next = rx.lock().unwrap().recv();
                        match next {
                            Ok(runnable) => {
                                runnable.run();
                            }
                            Err(_) => return,
                        }
                    }
                })
                .expect("spawn gui worker");
        }

        let (timer_tx, timer_rx) = channel::<(Duration, RunnableVariant)>();
        thread::Builder::new()
            .name("gui-timer".into())
            .spawn(move || {
                let mut heap = BinaryHeap::<TimerEntry>::new();
                let mut seq = 0u64;
                loop {
                    let now = Instant::now();
                    while heap.peek().is_some_and(|e| e.due <= now) {
                        heap.pop().unwrap().runnable.run();
                    }
                    let incoming = match heap.peek() {
                        Some(e) => {
                            match timer_rx.recv_timeout(e.due.saturating_duration_since(now)) {
                                Ok(v) => Some(v),
                                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => None,
                                Err(_) => return,
                            }
                        }
                        None => match timer_rx.recv() {
                            Ok(v) => Some(v),
                            Err(_) => return,
                        },
                    };
                    if let Some((after, runnable)) = incoming {
                        seq += 1;
                        heap.push(TimerEntry {
                            due: Instant::now() + after,
                            seq,
                            runnable,
                        });
                    }
                }
            })
            .expect("spawn gui timer");

        Self {
            main_thread: thread::current().id(),
            main_tx,
            main_rx: Mutex::new(main_rx),
            bg_tx,
            timer_tx,
        }
    }

    /// Runs the tasks queued for the main thread. Returns how many ran.
    pub fn drain_main(&self) -> usize {
        let mut n = 0;
        // Tasks may queue more tasks; the cap keeps one frame from spinning forever.
        while n < 4096 {
            let next = self.main_rx.lock().unwrap().try_recv();
            match next {
                Ok(runnable) => {
                    runnable.run();
                    n += 1;
                }
                Err(_) => break,
            }
        }
        n
    }
}

impl PlatformDispatcher for VrDispatcher {
    fn is_main_thread(&self) -> bool {
        thread::current().id() == self.main_thread
    }
    fn dispatch(&self, runnable: RunnableVariant, _priority: Priority) {
        let _ = self.bg_tx.send(runnable);
    }
    fn dispatch_on_main_thread(&self, runnable: RunnableVariant, _priority: Priority) {
        let _ = self.main_tx.send(runnable);
    }
    fn dispatch_after(&self, duration: Duration, runnable: RunnableVariant) {
        let _ = self.timer_tx.send((duration, runnable));
    }
    fn spawn_realtime(&self, f: Box<dyn FnOnce() + Send>) {
        thread::spawn(f);
    }
}

// -------------------------------------------------------------------- window

/// One rendered frame: RGBA8, sRGB encoded and premultiplied by alpha, top row first.
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

struct WindowState {
    bounds: Bounds<Pixels>,
    scale: f32,
    title: String,
    mouse: Point<Pixels>,
    modifiers: Modifiers,
    hovered: bool,
    input_handler: Option<PlatformInputHandler>,
    request_frame: Option<Box<dyn FnMut(RequestFrameOptions)>>,
    input: Option<Box<dyn FnMut(PlatformInput) -> DispatchEventResult>>,
    resize: Option<Box<dyn FnMut(Size<Pixels>, f32)>>,
    hover_change: Option<Box<dyn FnMut(bool)>>,
    close: Option<Box<dyn FnOnce()>>,
    renderer: WgpuHeadlessRenderer,
    atlas: Arc<dyn PlatformAtlas>,
    frame: Option<Frame>,
    serial: u64,
    /// A texture the host can read without a copy. Frames of its size are
    /// drawn into it instead of being read back into `frame`.
    target: Option<SharedTarget>,
    /// Whether the newest frame is in `target`.
    in_target: bool,
    mask: Option<AlphaMask>,
    pending_mask: Option<AlphaMask>,
}

struct SharedTarget {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    extent: [u32; 2],
}

/// A copy of a frame that was drawn into the shared target, kept mapped so
/// that single pixels can be looked at. It is filled in by the GPU some time
/// after the frame was drawn, without the main thread waiting for it.
struct AlphaMask {
    buffer: wgpu::Buffer,
    extent: [u32; 2],
    row_bytes: u32,
    ready: Arc<AtomicBool>,
}

impl AlphaMask {
    fn alpha_at(&self, x: u32, y: u32) -> u8 {
        let offset = u64::from(y) * u64::from(self.row_bytes) + u64::from(x) * 4 + 3;
        self.buffer
            .slice(offset..=offset)
            .get_mapped_range()
            .ok()
            .map_or(255, |range| range[0])
    }
}

struct VrWindow(Rc<RefCell<WindowState>>);

/// The host's handle to an offscreen window.
#[derive(Clone)]
pub struct WindowCtl(Rc<RefCell<WindowState>>);

impl WindowCtl {
    /// Whether this window can draw into textures of another Vulkan device
    /// on the GPU with the given PCI IDs.
    pub fn can_share_with(&self, vendor_id: u32, device_id: u32) -> bool {
        let st = self.0.borrow();
        st.renderer.adapter_ids() == (vendor_id, device_id)
            // the host's images are RGBA
            && st.renderer.target_format() == wgpu::TextureFormat::Rgba8Unorm
            && st
                .renderer
                .device()
                .features()
                .contains(wgpu::Features::VULKAN_EXTERNAL_MEMORY_DMA_BUF)
    }

    /// Makes frames of `extent` device pixels go into the DMA-buf `fd`, which
    /// must be a single-plane RGBA8 image of that size.
    pub fn set_target(
        &self,
        fd: std::os::fd::OwnedFd,
        extent: [u32; 2],
        modifier: u64,
        stride: u64,
        offset: u64,
    ) -> Result<()> {
        let mut st = self.0.borrow_mut();
        st.target = None;
        let texture =
            st.renderer
                .import_dmabuf_target(fd, extent[0], extent[1], modifier, stride, offset)?;
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        st.target = Some(SharedTarget {
            texture,
            view,
            extent,
        });
        Ok(())
    }

    /// Reads a DMA-buf image back through this window's GPU device, as
    /// premultiplied RGBA rows. Only for checking what the host sees.
    pub fn read_dmabuf(
        &self,
        fd: std::os::fd::OwnedFd,
        extent: [u32; 2],
        modifier: u64,
        stride: u64,
        offset: u64,
    ) -> Result<Vec<u8>> {
        let st = self.0.borrow();
        let texture =
            st.renderer
                .import_dmabuf_target(fd, extent[0], extent[1], modifier, stride, offset)?;
        let device = st.renderer.device();
        let row_bytes = (extent[0] * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(row_bytes) * u64::from(extent[1]),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row_bytes),
                    rows_per_image: Some(extent[1]),
                },
            },
            wgpu::Extent3d {
                width: extent[0],
                height: extent[1],
                depth_or_array_layers: 1,
            },
        );
        st.renderer.queue().submit(std::iter::once(encoder.finish()));
        buffer.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        device
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(Duration::from_secs(5)),
            })
            .map_err(|e| anyhow::anyhow!("waiting for the GPU failed: {e}"))?;
        let mapped = buffer.slice(..).get_mapped_range()?;
        let mut pixels = Vec::with_capacity((extent[0] * extent[1] * 4) as usize);
        for row in mapped.chunks_exact(row_bytes as usize) {
            pixels.extend_from_slice(&row[..(extent[0] * 4) as usize]);
        }
        Ok(pixels)
    }

    pub fn clear_target(&self) {
        self.0.borrow_mut().target = None;
    }

    /// Whether the newest frame was drawn into the shared target.
    pub fn frame_in_target(&self) -> bool {
        self.0.borrow().in_target
    }

    /// The size a frame drawn now would have, in device pixels.
    pub fn device_extent(&self) -> [u32; 2] {
        let st = self.0.borrow();
        let size = device_size(st.bounds, st.scale);
        [size.width.0 as u32, size.height.0 as u32]
    }

    /// Lets GPUI draw if it has anything new. Returns true if a new frame came out.
    pub fn tick(&self) -> bool {
        self.0.borrow_mut().poll_mask();
        let before = self.0.borrow().serial;
        let cb = self.0.borrow_mut().request_frame.take();
        if let Some(mut cb) = cb {
            cb(RequestFrameOptions::default());
            self.0.borrow_mut().request_frame = Some(cb);
        }
        self.0.borrow().serial != before
    }

    pub fn serial(&self) -> u64 {
        self.0.borrow().serial
    }

    pub fn with_frame<R>(&self, f: impl FnOnce(Option<&Frame>) -> R) -> R {
        f(self.0.borrow().frame.as_ref())
    }

    pub fn size(&self) -> Size<Pixels> {
        self.0.borrow().bounds.size
    }

    pub fn scale(&self) -> f32 {
        self.0.borrow().scale
    }

    /// Size of the newest frame in device pixels.
    pub fn frame_extent(&self) -> Option<[u32; 2]> {
        self.0.borrow().frame.as_ref().map(|f| [f.width, f.height])
    }

    /// Opacity of the newest frame at a position in logical pixels. For a
    /// frame in the shared target this can be a frame or two behind.
    pub fn alpha_at(&self, pos: Point<Pixels>) -> u8 {
        let st = self.0.borrow();
        let x = (f32::from(pos.x) * st.scale) as i64;
        let y = (f32::from(pos.y) * st.scale) as i64;
        let inside = |extent: [u32; 2]| {
            x >= 0 && y >= 0 && x < i64::from(extent[0]) && y < i64::from(extent[1])
        };
        if st.in_target {
            return match st.mask.as_ref() {
                Some(mask) if inside(mask.extent) => mask.alpha_at(x as u32, y as u32),
                Some(_) => 0,
                // nothing known yet about the first frame
                None => 255,
            };
        }
        match st.frame.as_ref() {
            Some(frame) if inside([frame.width, frame.height]) => {
                frame.pixels[(y as usize * frame.width as usize + x as usize) * 4 + 3]
            }
            _ => 0,
        }
    }

    pub fn mouse(&self) -> Point<Pixels> {
        self.0.borrow().mouse
    }

    pub fn input(&self, event: PlatformInput) -> bool {
        {
            let mut st = self.0.borrow_mut();
            match &event {
                PlatformInput::MouseMove(e) => st.mouse = e.position,
                PlatformInput::MouseDown(e) => st.mouse = e.position,
                PlatformInput::MouseUp(e) => st.mouse = e.position,
                _ => {}
            }
        }
        let cb = self.0.borrow_mut().input.take();
        let Some(mut cb) = cb else { return false };
        let result = cb(event);
        self.0.borrow_mut().input = Some(cb);
        !result.propagate
    }

    pub fn set_hovered(&self, hovered: bool) {
        if self.0.borrow().hovered == hovered {
            return;
        }
        self.0.borrow_mut().hovered = hovered;
        let cb = self.0.borrow_mut().hover_change.take();
        if let Some(mut cb) = cb {
            cb(hovered);
            self.0.borrow_mut().hover_change = Some(cb);
        }
    }

    pub fn resize(&self, size: Size<Pixels>) {
        let scale = {
            let mut st = self.0.borrow_mut();
            if st.bounds.size == size {
                return;
            }
            st.bounds.size = size;
            st.scale
        };
        let cb = self.0.borrow_mut().resize.take();
        if let Some(mut cb) = cb {
            cb(size, scale);
            self.0.borrow_mut().resize = Some(cb);
        }
    }
}

impl raw_window_handle::HasWindowHandle for VrWindow {
    fn window_handle(
        &self,
    ) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
        Err(raw_window_handle::HandleError::NotSupported)
    }
}
impl raw_window_handle::HasDisplayHandle for VrWindow {
    fn display_handle(
        &self,
    ) -> Result<raw_window_handle::DisplayHandle<'_>, raw_window_handle::HandleError> {
        Err(raw_window_handle::HandleError::NotSupported)
    }
}

fn device_size(bounds: Bounds<Pixels>, scale: f32) -> Size<DevicePixels> {
    Size {
        width: DevicePixels((f32::from(bounds.size.width) * scale).round().max(1.0) as i32),
        height: DevicePixels((f32::from(bounds.size.height) * scale).round().max(1.0) as i32),
    }
}

impl WindowState {
    fn render(&mut self, scene: &Scene) -> Result<()> {
        let size = device_size(self.bounds, self.scale);
        let extent = [size.width.0 as u32, size.height.0 as u32];

        if let Some(target) = self.target.as_ref().filter(|t| t.extent == extent) {
            let view = target.view.clone();
            self.renderer.render_scene_to_view(scene, &view, size)?;
            self.frame = None;
            self.in_target = true;
            self.start_mask(extent);
        } else {
            let image = self.renderer.render_scene_to_image(scene, size)?;
            self.frame = Some(Frame {
                width: extent[0],
                height: extent[1],
                pixels: image.into_raw(),
            });
            self.in_target = false;
        }
        self.serial += 1;
        Ok(())
    }

    /// Starts copying the shared target into a buffer for [`AlphaMask`].
    fn start_mask(&mut self, extent: [u32; 2]) {
        let Some(target) = self.target.as_ref() else {
            return;
        };
        let device = self.renderer.device();
        let row_bytes = (extent[0] * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        // A copy that has not arrived yet is dropped: its frame is already outdated.
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ui_alpha_mask"),
            size: u64::from(row_bytes) * u64::from(extent[1]),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &target.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row_bytes),
                    rows_per_image: Some(extent[1]),
                },
            },
            wgpu::Extent3d {
                width: extent[0],
                height: extent[1],
                depth_or_array_layers: 1,
            },
        );
        self.renderer.queue().submit(std::iter::once(encoder.finish()));
        let ready = Arc::new(AtomicBool::new(false));
        let flag = ready.clone();
        buffer.slice(..).map_async(wgpu::MapMode::Read, move |result| {
            if result.is_ok() {
                flag.store(true, Ordering::Release);
            }
        });
        self.pending_mask = Some(AlphaMask {
            buffer,
            extent,
            row_bytes,
            ready,
        });
    }

    /// Takes over the newest alpha mask if the GPU has finished it.
    fn poll_mask(&mut self) {
        if self.pending_mask.is_none() {
            return;
        }
        let _ = self.renderer.device().poll(wgpu::PollType::Poll);
        if self
            .pending_mask
            .as_ref()
            .is_some_and(|m| m.ready.load(Ordering::Acquire))
        {
            self.mask = self.pending_mask.take();
        }
    }
}

impl PlatformWindow for VrWindow {
    fn bounds(&self) -> Bounds<Pixels> {
        self.0.borrow().bounds
    }
    fn is_maximized(&self) -> bool {
        false
    }
    fn window_bounds(&self) -> WindowBounds {
        WindowBounds::Windowed(self.bounds())
    }
    fn content_size(&self) -> Size<Pixels> {
        self.bounds().size
    }
    fn resize(&mut self, size: Size<Pixels>) {
        WindowCtl(self.0.clone()).resize(size);
    }
    fn scale_factor(&self) -> f32 {
        self.0.borrow().scale
    }
    fn appearance(&self) -> WindowAppearance {
        WindowAppearance::Dark
    }
    fn display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        None
    }
    fn mouse_position(&self) -> Point<Pixels> {
        self.0.borrow().mouse
    }
    fn modifiers(&self) -> Modifiers {
        self.0.borrow().modifiers
    }
    fn capslock(&self) -> Capslock {
        Capslock::default()
    }
    fn set_input_handler(&mut self, input_handler: PlatformInputHandler) {
        self.0.borrow_mut().input_handler = Some(input_handler);
    }
    fn take_input_handler(&mut self) -> Option<PlatformInputHandler> {
        self.0.borrow_mut().input_handler.take()
    }
    fn prompt(
        &self,
        _level: PromptLevel,
        _msg: &str,
        _detail: Option<&str>,
        _answers: &[PromptButton],
    ) -> Option<oneshot::Receiver<usize>> {
        None
    }
    fn activate(&self) {}
    fn is_active(&self) -> bool {
        true
    }
    fn visibility(&self) -> WindowVisibility {
        WindowVisibility::Visible
    }
    fn is_hovered(&self) -> bool {
        self.0.borrow().hovered
    }
    fn background_appearance(&self) -> WindowBackgroundAppearance {
        WindowBackgroundAppearance::Transparent
    }
    fn set_title(&mut self, title: &str) {
        self.0.borrow_mut().title = title.to_owned();
    }
    fn get_title(&self) -> String {
        self.0.borrow().title.clone()
    }
    fn set_background_appearance(&self, _background: WindowBackgroundAppearance) {}
    fn minimize(&self) {}
    fn zoom(&self) {}
    fn toggle_fullscreen(&self) {}
    fn is_fullscreen(&self) -> bool {
        false
    }
    fn on_request_frame(&self, callback: Box<dyn FnMut(RequestFrameOptions)>) {
        self.0.borrow_mut().request_frame = Some(callback);
    }
    fn on_input(&self, callback: Box<dyn FnMut(PlatformInput) -> DispatchEventResult>) {
        self.0.borrow_mut().input = Some(callback);
    }
    fn on_active_status_change(&self, _callback: Box<dyn FnMut(bool)>) {}
    fn on_visibility_change(&self, _callback: Box<dyn FnMut(WindowVisibility)>) {}
    fn on_hover_status_change(&self, callback: Box<dyn FnMut(bool)>) {
        self.0.borrow_mut().hover_change = Some(callback);
    }
    fn on_resize(&self, callback: Box<dyn FnMut(Size<Pixels>, f32)>) {
        self.0.borrow_mut().resize = Some(callback);
    }
    fn on_moved(&self, _callback: Box<dyn FnMut()>) {}
    fn on_display_changed(&self, _callback: Box<dyn FnMut()>) {}
    fn on_should_close(&self, _callback: Box<dyn FnMut() -> bool>) {}
    fn on_hit_test_window_control(&self, _callback: Box<dyn FnMut() -> Option<WindowControlArea>>) {
    }
    fn on_close(&self, callback: Box<dyn FnOnce()>) {
        self.0.borrow_mut().close = Some(callback);
    }
    fn on_appearance_changed(&self, _callback: Box<dyn FnMut()>) {}
    fn draw(&self, scene: &Scene) {
        if let Err(e) = self.0.borrow_mut().render(scene) {
            log::error!("offscreen render failed: {e:?}");
        }
    }
    fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        self.0.borrow().atlas.clone()
    }
    fn is_subpixel_rendering_supported(&self) -> bool {
        false
    }
    fn gpu_specs(&self) -> Option<GpuSpecs> {
        None
    }
    fn update_ime_position(&self, _bounds: Bounds<Pixels>) {}
}

// ------------------------------------------------------------------ platform

thread_local! {
    static WINDOWS: RefCell<Vec<(AnyWindowHandle, WindowCtl)>> = const { RefCell::new(Vec::new()) };
    static NEXT_SCALE: std::cell::Cell<f32> = const { std::cell::Cell::new(1.0) };
}

thread_local! {
    static CURSOR: std::cell::Cell<CursorStyle> = const { std::cell::Cell::new(CursorStyle::Arrow) };
}

/// Whether the pointer was over something that can be clicked when the UI
/// was last drawn. GPUI asks for a hand cursor there, which is the only
/// thing it tells its platform about what is under the pointer.
pub fn pointer_over_control() -> bool {
    CURSOR.get() == CursorStyle::PointingHand
}

/// Sets the scale factor of the next window to be opened on this thread.
pub fn set_next_window_scale(scale: f32) {
    NEXT_SCALE.set(scale);
}

/// The host's handle to the window GPUI opened as `handle`.
pub fn window_ctl(handle: AnyWindowHandle) -> Option<WindowCtl> {
    WINDOWS.with_borrow(|w| w.iter().find(|(h, _)| *h == handle).map(|(_, c)| c.clone()))
}

pub fn forget_window(handle: AnyWindowHandle) {
    WINDOWS.with_borrow_mut(|w| w.retain(|(h, _)| *h != handle));
}

pub struct VrPlatform {
    pub dispatcher: Arc<VrDispatcher>,
    background: BackgroundExecutor,
    foreground: ForegroundExecutor,
    text_system: Arc<CosmicTextSystem>,
    main_loop: RefCell<Option<Box<dyn FnOnce()>>>,
}

impl VrPlatform {
    /// `main_loop` runs on this thread once GPUI has finished launching, and
    /// the app lives until it returns.
    pub fn new(main_loop: Box<dyn FnOnce()>) -> Rc<Self> {
        let dispatcher = Arc::new(VrDispatcher::new());
        Rc::new(Self {
            background: BackgroundExecutor::new(dispatcher.clone()),
            foreground: ForegroundExecutor::new(dispatcher.clone()),
            dispatcher,
            text_system: Arc::new(CosmicTextSystem::new("Noto Sans")),
            main_loop: RefCell::new(Some(main_loop)),
        })
    }
}

struct KeyboardLayout;
impl PlatformKeyboardLayout for KeyboardLayout {
    fn id(&self) -> &str {
        "vr"
    }
    fn name(&self) -> &str {
        "vr"
    }
}

impl Platform for VrPlatform {
    fn platform_info(&self) -> PlatformInfo {
        PlatformInfo {
            os: OperatingSystem::Linux,
            target: PlatformTarget::Native,
        }
    }
    fn background_executor(&self) -> BackgroundExecutor {
        self.background.clone()
    }
    fn foreground_executor(&self) -> ForegroundExecutor {
        self.foreground.clone()
    }
    fn text_system(&self) -> Arc<dyn PlatformTextSystem> {
        self.text_system.clone()
    }
    fn run(&self, on_finish_launching: Box<dyn 'static + FnOnce()>) {
        on_finish_launching();
        if let Some(main_loop) = self.main_loop.borrow_mut().take() {
            main_loop();
        }
    }
    fn quit(&self) {}
    fn restart(&self, _binary_path: Option<PathBuf>, _arguments: Vec<std::ffi::OsString>) {}
    fn activate(&self, _ignoring_other_apps: bool) {}
    fn hide(&self) {}
    fn hide_other_apps(&self) {}
    fn unhide_other_apps(&self) {}
    fn displays(&self) -> Vec<Rc<dyn PlatformDisplay>> {
        Vec::new()
    }
    fn primary_display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        None
    }
    fn on_displays_changed(&self, _callback: Box<dyn FnMut()>) {}
    fn active_window(&self) -> Option<AnyWindowHandle> {
        None
    }
    fn open_window(
        &self,
        handle: AnyWindowHandle,
        options: WindowParams,
    ) -> Result<Box<dyn PlatformWindow>> {
        let renderer = WgpuHeadlessRenderer::new()?;
        let atlas = renderer.sprite_atlas();
        let state = Rc::new(RefCell::new(WindowState {
            bounds: options.bounds,
            scale: NEXT_SCALE.get(),
            title: String::new(),
            mouse: Point::default(),
            modifiers: Modifiers::default(),
            hovered: false,
            input_handler: None,
            request_frame: None,
            input: None,
            resize: None,
            hover_change: None,
            close: None,
            renderer,
            atlas,
            frame: None,
            serial: 0,
            target: None,
            in_target: false,
            mask: None,
            pending_mask: None,
        }));
        WINDOWS.with_borrow_mut(|w| w.push((handle, WindowCtl(state.clone()))));
        Ok(Box::new(VrWindow(state)))
    }
    fn window_appearance(&self) -> WindowAppearance {
        WindowAppearance::Dark
    }
    fn open_url(&self, _url: &str) {}
    fn on_open_urls(&self, _callback: Box<dyn FnMut(Vec<String>)>) {}
    fn register_url_scheme(&self, _url: &str) -> Task<Result<()>> {
        Task::ready(Ok(()))
    }
    fn prompt_for_paths(
        &self,
        _options: PathPromptOptions,
    ) -> oneshot::Receiver<Result<Option<Vec<PathBuf>>>> {
        let (tx, rx) = oneshot::channel();
        let _ = tx.send(Ok(None));
        rx
    }
    fn prompt_for_new_path(
        &self,
        _directory: &Path,
        _suggested_name: Option<&str>,
    ) -> oneshot::Receiver<Result<Option<PathBuf>>> {
        let (tx, rx) = oneshot::channel();
        let _ = tx.send(Ok(None));
        rx
    }
    fn can_select_mixed_files_and_dirs(&self) -> bool {
        false
    }
    fn reveal_path(&self, _path: &Path) {}
    fn open_with_system(&self, _path: &Path) {}
    fn on_quit(&self, _callback: Box<dyn FnMut() -> bool>) {}
    fn on_reopen(&self, _callback: Box<dyn FnMut()>) {}
    fn on_system_sleep(&self, _callback: Box<dyn FnMut()>) {}
    fn on_system_wake(&self, _callback: Box<dyn FnMut()>) {}
    fn set_menus(&self, _menus: Vec<Menu>, _keymap: &Keymap) {}
    fn set_dock_menu(&self, _menu: Vec<MenuItem>, _keymap: &Keymap) {}
    fn on_app_menu_action(&self, _callback: Box<dyn FnMut(&dyn Action)>) {}
    fn on_will_open_app_menu(&self, _callback: Box<dyn FnMut()>) {}
    fn on_validate_app_menu_command(&self, _callback: Box<dyn FnMut(&dyn Action) -> bool>) {}
    fn thermal_state(&self) -> ThermalState {
        ThermalState::Nominal
    }
    fn on_thermal_state_change(&self, _callback: Box<dyn FnMut()>) {}
    fn prevent_idle_sleep(&self, _reason: &str) -> Task<Result<gpui::ActivityGuard>> {
        Task::ready(Ok(gpui::ActivityGuard::noop()))
    }
    fn app_path(&self) -> Result<PathBuf> {
        Ok(std::env::current_exe()?)
    }
    fn path_for_auxiliary_executable(&self, _name: &str) -> Result<PathBuf> {
        anyhow::bail!("no auxiliary executables")
    }
    fn set_cursor_style(&self, style: CursorStyle) {
        CURSOR.set(style);
    }
    fn hide_cursor_until_mouse_moves(&self) {}
    fn is_cursor_visible(&self) -> bool {
        true
    }
    fn should_auto_hide_scrollbars(&self) -> bool {
        false
    }
    fn read_from_clipboard(&self) -> Option<ClipboardItem> {
        None
    }
    fn write_to_clipboard(&self, _item: ClipboardItem) {}
    fn read_from_primary(&self) -> Option<ClipboardItem> {
        None
    }
    fn write_to_primary(&self, _item: ClipboardItem) {}
    fn write_credentials(&self, _url: &str, _username: &str, _password: &[u8]) -> Task<Result<()>> {
        Task::ready(Ok(()))
    }
    fn read_credentials(&self, _url: &str) -> Task<Result<Option<(String, Vec<u8>)>>> {
        Task::ready(Ok(None))
    }
    fn delete_credentials(&self, _url: &str) -> Task<Result<()>> {
        Task::ready(Ok(()))
    }
    fn keyboard_layout(&self) -> Box<dyn PlatformKeyboardLayout> {
        Box::new(KeyboardLayout)
    }
    fn keyboard_mapper(&self) -> Rc<dyn PlatformKeyboardMapper> {
        Rc::new(DummyKeyboardMapper)
    }
    fn on_keyboard_layout_change(&self, _callback: Box<dyn FnMut()>) {}
}
