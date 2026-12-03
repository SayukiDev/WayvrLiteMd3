//! Puts a GPUI view on an overlay.

use std::{cell::Cell, rc::Rc, sync::Arc};

use glam::{Affine2, Vec2};
use gpui::{
    AnyWindowHandle, App, AppContext, Context, Entity, IntoElement, Modifiers, MouseButton,
    MouseDownEvent, MouseExitEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels,
    PlatformInput, Point, Render, ScrollDelta, ScrollEvent, Size, Styled, TouchPhase, Window,
    WindowBackgroundAppearance, WindowBounds, WindowOptions, div, point, px, size,
};
use idmap::IdMap;
use wgui::gfx::{
    BLEND_ALPHA, BufferUsage, CommandBufferUsage, Format, ImageLayout, ImageView, Scissor,
    Vert2Uv, WGfx, WGfxPipeline, cmd::WGfxClearMode, pipeline::WPipelineCreateInfo,
    upload_quad_vertices,
};
use wlx_capture::DrmFourcc;
use wlx_common::overlays::{BackendAttrib, BackendAttribValue};

use super::platform::{self, WindowCtl};
use crate::{
    backend::input::{Haptics, HoverResult, PointerHit, PointerMode},
    graphics::{WGfxExtras, dmabuf::export_dmabuf_image},
    state::AppState,
    subsystem::hid::WheelDelta,
    windowing::backend::{
        FrameMeta, OverlayBackend, OverlayEventData, OverlayLifetimeUpdate, RenderResources,
        ShouldRender, ui_transform,
    },
};

/// Device pixels per logical pixel. Views are laid out in Material's
/// density-independent sizes and drawn larger, since an overlay usually
/// covers more of the field of view than a window covers of a monitor.
pub const DEFAULT_SCALE: f32 = 1.5;

/// How a panel's size, in logical pixels, is decided.
#[derive(Clone, Copy)]
pub enum Sizing {
    /// As large as the content wants to be, up to `max`.
    Fit { max: [f32; 2] },
    /// Always this size. The view's root should fill it.
    Fixed([f32; 2]),
}

impl Default for Sizing {
    fn default() -> Self {
        Self::Fit {
            max: [1360.0, 1360.0],
        }
    }
}

/// The root of every panel window. In `Fit` mode it gives the content all
/// the room it may take and reports how much of it was used.
struct PanelRoot {
    content: gpui::AnyView,
    sizing: Sizing,
    measured: Rc<Cell<Option<Size<Pixels>>>>,
}

impl Render for PanelRoot {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        match self.sizing {
            Sizing::Fixed(_) => div().size_full().child(self.content.clone()),
            Sizing::Fit { max } => {
                let measured = self.measured.clone();
                div().size_full().child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .w(px(max[0]))
                        .h(px(max[1]))
                        .flex()
                        .items_start()
                        .justify_start()
                        .on_children_prepainted(move |bounds, _, _| {
                            let mut w = px(0.);
                            let mut h = px(0.);
                            for b in &bounds {
                                w = w.max(b.origin.x + b.size.width);
                                h = h.max(b.origin.y + b.size.height);
                            }
                            measured.set(Some(size(w, h)));
                        })
                        .child(div().flex_none().child(self.content.clone())),
                )
            }
        }
    }
}

struct Pipelines {
    replace: Arc<WGfxPipeline<Vert2Uv>>,
    blend: Arc<WGfxPipeline<Vert2Uv>>,
}

/// Whether GPUI can draw straight into an image of the overlay's device.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Sharing {
    Untried,
    On,
    /// Not possible here. Frames are read back and uploaded instead.
    Off,
}

/// An image that GPUI's device has open as well and draws into.
struct SharedImage {
    view: Arc<ImageView>,
    extent: [u32; 2],
}

/// The parts of the app state a surface needs to get its frames onto the GPU.
#[derive(Clone, Copy)]
pub struct Gfx<'a> {
    pub gfx: &'a Arc<WGfx>,
    pub extras: &'a WGfxExtras,
}

impl<'a> From<&'a AppState> for Gfx<'a> {
    fn from(app: &'a AppState) -> Self {
        Self {
            gfx: &app.gfx,
            extras: &app.gfx_extras,
        }
    }
}

/// A GPUI window and the texture its frames end up in.
pub struct UiSurface {
    handle: AnyWindowHandle,
    ctl: WindowCtl,
    sizing: Sizing,
    measured: Rc<Cell<Option<Size<Pixels>>>>,
    texture: Option<Arc<ImageView>>,
    texture_extent: [u32; 2],
    uploaded: u64,
    sharing: Sharing,
    shared: Option<SharedImage>,
    pipelines: Option<Pipelines>,
    hovering: [bool; 2],
    /// The hand that is GPUI's pointer. GPUI knows one pointer, and letting
    /// two hands move it in turns would redraw the hover state every frame.
    /// The first hand to arrive owns it until it leaves or the other clicks.
    owner: Option<usize>,
    pressed: Option<MouseButton>,
    /// Whether the pointer was over something clickable at its last move.
    over_control: bool,
    /// Whether the press that is still held made a sound.
    press_sounded: bool,
}

impl UiSurface {
    pub fn open<V: Render>(
        sizing: Sizing,
        scale: f32,
        build: impl FnOnce(&mut Window, &mut App) -> Entity<V>,
    ) -> anyhow::Result<(Self, Entity<V>)> {
        let measured = Rc::new(Cell::new(None));
        let initial = match sizing {
            Sizing::Fixed(s) => size(px(s[0]), px(s[1])),
            // Small until the content has been measured: the first frame is
            // only drawn to find out how large the second one has to be.
            Sizing::Fit { .. } => size(px(32.), px(32.)),
        };

        let mut view = None;
        let handle: AnyWindowHandle = super::with_app(|cx| {
            platform::set_next_window_scale(scale);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(gpui::Bounds {
                        origin: point(px(0.), px(0.)),
                        size: initial,
                    })),
                    window_background: WindowBackgroundAppearance::Transparent,
                    titlebar: None,
                    ..Default::default()
                },
                |window, cx| {
                    let content = build(window, cx);
                    view = Some(content.clone());
                    let root = cx.new(|_| PanelRoot {
                        content: content.into(),
                        sizing,
                        measured: measured.clone(),
                    });
                    cx.new(|cx| {
                        gpui_kit::base::Root::new(root, window, cx).bg(gpui::transparent_black())
                    })
                },
            )
            .map(Into::into)
        })?;

        let ctl = platform::window_ctl(handle)
            .ok_or_else(|| anyhow::anyhow!("the UI platform did not open the window"))?;

        Ok((
            Self {
                handle,
                ctl,
                sizing,
                measured,
                texture: None,
                texture_extent: [0, 0],
                uploaded: 0,
                sharing: Sharing::Untried,
                shared: None,
                pipelines: None,
                hovering: [false; 2],
                owner: None,
                pressed: None,
                over_control: false,
                press_sounded: false,
            },
            view.expect("open_window ran its build closure"),
        ))
    }

    /// Size in logical pixels.
    pub fn logical_size(&self) -> Vec2 {
        let s = self.ctl.size();
        Vec2::new(f32::from(s.width), f32::from(s.height))
    }

    /// Size of the uploaded frame in device pixels.
    pub const fn extent(&self) -> [u32; 2] {
        self.texture_extent
    }

    pub const fn has_frame(&self) -> bool {
        self.texture.is_some()
    }

    /// Changes the size of a `Fixed` panel.
    pub fn set_size(&mut self, logical: [f32; 2]) {
        self.sizing = Sizing::Fixed(logical);
        self.ctl.resize(size(px(logical[0]), px(logical[1])));
    }

    pub fn request_redraw(&self) {
        let handle = self.handle;
        super::with_app(|cx| {
            let _ = handle.update(cx, |_, window, _| window.refresh());
        });
    }

    /// Lets GPUI draw, and follows the content's size in `Fit` mode.
    pub fn tick_window(&mut self) {
        self.ctl.tick();

        if let Sizing::Fit { max } = self.sizing
            && let Some(m) = self.measured.get()
        {
            let want = size(
                px(f32::from(m.width).ceil().clamp(1.0, max[0])),
                px(f32::from(m.height).ceil().clamp(1.0, max[1])),
            );
            if want != self.ctl.size() {
                self.ctl.resize(want);
                self.request_redraw();
                self.ctl.tick();
            }
        }
    }

    /// Writes the newest frame to a PNG file.
    pub fn save_png(&self, path: &std::path::Path) -> anyhow::Result<()> {
        self.ctl.with_frame(|frame| {
            let frame = frame.ok_or_else(|| anyhow::anyhow!("nothing was drawn"))?;
            // PNG holds straight alpha
            let mut pixels = frame.pixels.clone();
            for p in pixels.chunks_exact_mut(4) {
                let a = u32::from(p[3]);
                if a > 0 && a < 255 {
                    for c in &mut p[..3] {
                        *c = ((u32::from(*c) * 255 + a / 2) / a).min(255) as u8;
                    }
                }
            }
            image::RgbaImage::from_raw(frame.width, frame.height, pixels)
                .ok_or_else(|| anyhow::anyhow!("frame has the wrong size"))?
                .save(path)?;
            Ok(())
        })
    }

    /// Lets GPUI draw and gets the result onto the overlay's GPU device.
    /// Returns true if the texture changed.
    pub fn tick(&mut self, app: &mut AppState) -> anyhow::Result<bool> {
        self.tick_gfx(Gfx::from(&*app))
    }

    pub fn tick_gfx(&mut self, g: Gfx) -> anyhow::Result<bool> {
        self.prepare_shared(g);
        self.tick_window();

        if self.ctl.serial() == self.uploaded {
            return Ok(false);
        }
        self.uploaded = self.ctl.serial();

        if self.ctl.frame_in_target()
            && let Some(shared) = self.shared.as_ref()
        {
            self.texture = Some(shared.view.clone());
            self.texture_extent = shared.extent;
            return Ok(true);
        }

        let uploaded = self.ctl.with_frame(|frame| -> anyhow::Result<_> {
            let Some(frame) = frame else { return Ok(None) };
            let mut cmd = g
                .extras
                .gfx_pool
                .create_command_buffer(CommandBufferUsage::OneTimeSubmit)?;
            let image = cmd.upload_image(
                frame.width,
                frame.height,
                Format::R8G8B8A8_UNORM,
                &frame.pixels,
            )?;
            cmd.build_and_execute_now()?;
            Ok(Some((
                g.gfx.create_image_view(image)?,
                [frame.width, frame.height],
            )))
        })?;
        let Some((view, extent)) = uploaded else {
            return Ok(false);
        };
        self.texture = Some(view);
        self.texture_extent = extent;
        Ok(true)
    }

    /// Goes back to reading frames into memory, where `save_png` finds them.
    pub fn stop_sharing(&mut self) {
        self.sharing = Sharing::Off;
        self.shared = None;
        self.ctl.clear_target();
        self.request_redraw();
    }

    /// Whether the newest frame was drawn straight into the texture.
    pub fn frame_is_shared(&self) -> bool {
        self.ctl.frame_in_target() && self.shared.is_some()
    }

    /// Copies the texture to a second image on the overlay's device and
    /// writes that to a PNG file, to check that frames GPUI drew into a
    /// shared image are what the overlay's device reads from it.
    pub fn save_texture_png(&self, g: Gfx, path: &std::path::Path) -> anyhow::Result<()> {
        let texture = self
            .texture
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("nothing was drawn"))?;
        let extent = self.texture_extent;
        let modifier = g
            .extras
            .drm_formats
            .iter()
            .find(|f| f.code == DrmFourcc::Abgr8888)
            .map(|f| f.modifier)
            .ok_or_else(|| anyhow::anyhow!("the device exports no RGBA DMA-buf format"))?;
        let copy = export_dmabuf_image(
            g.gfx,
            [extent[0], extent[1], 1],
            Format::R8G8B8A8_UNORM,
            modifier,
        )?;
        let mut cmd = g
            .extras
            .gfx_pool
            .create_command_buffer(CommandBufferUsage::OneTimeSubmit)?;
        cmd.copy_image(texture.image(), [0, 0, 0], copy.view.image(), [0, 0, 0], None)?;
        cmd.transition_image(texture.image(), ImageLayout::ShaderReadOnly)?;
        cmd.build_and_execute_now()?;

        let mut pixels = self.ctl.read_dmabuf(
            copy.fd.try_clone()?.into(),
            extent,
            modifier.into(),
            u64::try_from(copy.stride)?,
            u64::from(copy.offset),
        )?;
        for p in pixels.chunks_exact_mut(4) {
            let a = u32::from(p[3]);
            if a > 0 && a < 255 {
                for c in &mut p[..3] {
                    *c = ((u32::from(*c) * 255 + a / 2) / a).min(255) as u8;
                }
            }
        }
        image::RgbaImage::from_raw(extent[0], extent[1], pixels)
            .ok_or_else(|| anyhow::anyhow!("frame has the wrong size"))?
            .save(path)?;
        Ok(())
    }

    /// Makes sure GPUI has an image of the window's current size to draw
    /// into, if the two GPU devices can share one.
    fn prepare_shared(&mut self, g: Gfx) {
        if self.sharing == Sharing::Untried {
            let info = g.gfx.device_info();
            self.sharing = if std::env::var_os("WAYVR_UI_NO_SHARED_TEXTURES").is_none()
                && self.ctl.can_share_with(info.vendor_id, info.device_id)
            {
                Sharing::On
            } else {
                log::info!("UI frames are copied through memory: the GPU devices cannot share images");
                Sharing::Off
            };
        }
        if self.sharing != Sharing::On {
            return;
        }
        let extent = self.ctl.device_extent();
        if self.shared.as_ref().is_some_and(|s| s.extent == extent) {
            return;
        }
        match self.share_image(g, extent) {
            Ok(shared) => {
                self.shared = Some(shared);
                // the next frame has to be drawn again, into the new image
                self.request_redraw();
            }
            Err(e) => {
                log::warn!("UI frames are copied through memory: sharing an image failed: {e:?}");
                self.sharing = Sharing::Off;
                self.shared = None;
                self.ctl.clear_target();
            }
        }
    }

    fn share_image(&mut self, g: Gfx, extent: [u32; 2]) -> anyhow::Result<SharedImage> {
        let mut last_error = anyhow::anyhow!("the device exports no RGBA DMA-buf format");
        let modifiers = g
            .extras
            .drm_formats
            .iter()
            .filter(|f| f.code == DrmFourcc::Abgr8888)
            .map(|f| f.modifier);
        for modifier in modifiers.take(8) {
            let attempt = (|| -> anyhow::Result<SharedImage> {
                let exported = export_dmabuf_image(
                    g.gfx,
                    [extent[0], extent[1], 1],
                    Format::R8G8B8A8_UNORM,
                    modifier,
                )?;
                // Sampling needs this layout, and a later transition out of
                // "undefined" would be allowed to discard what GPUI drew.
                let mut cmd = g
                    .extras
                    .gfx_pool
                    .create_command_buffer(CommandBufferUsage::OneTimeSubmit)?;
                cmd.transition_image(exported.view.image(), ImageLayout::ShaderReadOnly)?;
                cmd.build_and_execute_now()?;

                self.ctl.set_target(
                    exported.fd.try_clone()?.into(),
                    extent,
                    modifier.into(),
                    u64::try_from(exported.stride)?,
                    u64::from(exported.offset),
                )?;
                Ok(SharedImage {
                    view: exported.view,
                    extent,
                })
            })();
            match attempt {
                Ok(shared) => return Ok(shared),
                Err(e) => last_error = e,
            }
        }
        Err(last_error)
    }

    fn pipelines(&mut self, g: Gfx) -> anyhow::Result<&Pipelines> {
        if self.pipelines.is_none() {
            let vert = g.extras.shaders.get("vert_quad").unwrap();
            let frag = g.extras.shaders.get("frag_ui").unwrap();
            self.pipelines = Some(Pipelines {
                replace: g.gfx.create_pipeline(
                    vert,
                    frag,
                    WPipelineCreateInfo::new(g.gfx.surface_format()),
                )?,
                blend: g.gfx.create_pipeline(
                    vert,
                    frag,
                    WPipelineCreateInfo::new(g.gfx.surface_format()).use_blend(BLEND_ALPHA),
                )?,
            });
        }
        Ok(self.pipelines.as_ref().unwrap())
    }

    /// Draws the newest frame into `rect` (x, y, width, height in target
    /// pixels). With `blend` it goes on top of what is there, otherwise it
    /// replaces it.
    pub fn draw(
        &mut self,
        app: &mut AppState,
        rdr: &mut RenderResources,
        rect: [f32; 4],
        blend: bool,
    ) -> anyhow::Result<()> {
        self.draw_gfx(Gfx::from(&*app), rdr, rect, blend)
    }

    pub fn draw_gfx(
        &mut self,
        g: Gfx,
        rdr: &mut RenderResources,
        rect: [f32; 4],
        blend: bool,
    ) -> anyhow::Result<()> {
        let Some(texture) = self.texture.clone() else {
            return Ok(());
        };
        let pipelines = self.pipelines(g)?;
        let pipeline = if blend {
            pipelines.blend.clone()
        } else {
            pipelines.replace.clone()
        };

        let extent = [rdr.extent[0] as f32, rdr.extent[1] as f32];
        let vertices = g
            .gfx
            .empty_buffer(BufferUsage::TRANSFER_DST | BufferUsage::VERTEX_BUFFER, 4)?;
        upload_quad_vertices(
            &vertices, extent[0], extent[1], rect[0], rect[1], rect[2], rect[3],
        )?;
        let set0 = pipeline.uniform_sampler(0, texture, wgui::gfx::Filter::Linear)?;
        let pass = pipeline.create_pass(
            extent,
            [0.0, 0.0],
            vertices,
            0..4,
            0..1,
            vec![set0],
            Scissor::from_viewport(extent, [0.0, 0.0]),
        )?;
        for cmd in &mut rdr.cmd_bufs {
            cmd.run_ref(&pass)?;
        }
        Ok(())
    }

    fn pos(&self, uv: Vec2) -> Point<Pixels> {
        let s = self.logical_size();
        point(px(uv.x * s.x), px(uv.y * s.y))
    }

    /// Moves the pointer. Returns true if it is over something the panel drew.
    pub fn hover(&mut self, pointer: usize, uv: Vec2) -> bool {
        let position = self.pos(uv);
        if let Some(h) = self.hovering.get_mut(pointer) {
            *h = true;
        }
        if *self.owner.get_or_insert(pointer) == pointer {
            self.ctl.set_hovered(true);
            self.ctl.input(PlatformInput::MouseMove(MouseMoveEvent {
                position,
                pressed_button: self.pressed,
                modifiers: Modifiers::default(),
            }));
            // Known one frame late: GPUI decides it while drawing.
            let over_control = platform::pointer_over_control();
            if over_control && !self.over_control {
                super::haptic();
            }
            self.over_control = over_control;
        }
        self.ctl.alpha_at(position) > 8
    }

    pub fn leave(&mut self, pointer: usize) {
        if let Some(h) = self.hovering.get_mut(pointer) {
            *h = false;
        }
        if self.owner != Some(pointer) {
            return;
        }
        // The other hand takes over with its next move, if it is still here.
        self.owner = None;
        self.over_control = false;
        if self.hovering.iter().any(|h| *h) {
            return;
        }
        // GPUI keeps its pointer position across an exit event, so hover
        // styles and tooltips would stay. The pointer is moved away first.
        self.ctl.input(PlatformInput::MouseMove(MouseMoveEvent {
            position: point(px(-1.), px(-1.)),
            pressed_button: self.pressed,
            modifiers: Modifiers::default(),
        }));
        self.ctl.input(PlatformInput::MouseExited(MouseExitEvent {
            position: point(px(-1.), px(-1.)),
            pressed_button: self.pressed,
            modifiers: Modifiers::default(),
        }));
        self.ctl.set_hovered(false);
    }

    pub fn button(&mut self, pointer: usize, uv: Vec2, mode: PointerMode, pressed: bool) {
        let button = match mode {
            PointerMode::Left => MouseButton::Left,
            PointerMode::Right => MouseButton::Right,
            PointerMode::Middle => MouseButton::Middle,
            PointerMode::Special => return,
        };
        let position = self.pos(uv);
        // The hand that clicks becomes GPUI's pointer.
        self.owner = Some(pointer);
        self.ctl.input(PlatformInput::MouseMove(MouseMoveEvent {
            position,
            pressed_button: self.pressed,
            modifiers: Modifiers::default(),
        }));
        if pressed {
            self.pressed = Some(button);
            let handled = self.ctl.input(PlatformInput::MouseDown(MouseDownEvent {
                button,
                position,
                modifiers: Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            }));
            // Clicks on empty parts of a panel stay silent.
            self.press_sounded = handled || platform::pointer_over_control();
            if self.press_sounded {
                super::kit::sound(super::SOUND_PRESS);
            }
        } else {
            self.pressed = None;
            self.ctl.input(PlatformInput::MouseUp(MouseUpEvent {
                button,
                position,
                modifiers: Modifiers::default(),
                click_count: 1,
            }));
            if std::mem::take(&mut self.press_sounded) {
                super::kit::sound(super::SOUND_RELEASE);
            }
            // released after the hand had already left
            if !self.hovering.get(pointer).copied().unwrap_or(false) {
                self.leave(pointer);
            }
        }
    }

    pub fn scroll(&mut self, uv: Vec2, delta: WheelDelta) {
        let position = self.pos(uv);
        self.ctl.input(PlatformInput::Scroll(ScrollEvent {
            position,
            delta: ScrollDelta::Pixels(point(px(delta.x * 6.0), px(delta.y * 6.0))),
            modifiers: Modifiers::default(),
            touch_phase: TouchPhase::Moved,
            ..Default::default()
        }));
    }
}

impl Drop for UiSurface {
    fn drop(&mut self) {
        let handle = self.handle;
        platform::forget_window(handle);
        super::try_with_app(|cx| {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        });
    }
}

pub type OnTick<V> = Box<dyn FnMut(&mut V, &mut Context<V>, &mut AppState)>;
pub type OnNotify<V> =
    Box<dyn FnMut(&mut V, &mut Context<V>, &mut AppState, &OverlayEventData) -> anyhow::Result<()>>;
pub type OnLifetime<V> = Box<dyn FnMut(&mut V, &mut Context<V>, OverlayLifetimeUpdate)>;

/// An overlay backend that shows one GPUI view.
pub struct UiPanel<V: 'static> {
    pub surface: UiSurface,
    pub view: Entity<V>,
    /// Runs before every frame. Copies what the view shows out of the app state.
    pub on_tick: Option<OnTick<V>>,
    pub on_notify: Option<OnNotify<V>>,
    pub on_lifetime_update: Option<OnLifetime<V>>,
    pub extra_attribs: IdMap<BackendAttrib, BackendAttribValue>,
    interaction_transform: Option<Affine2>,
}

impl<V: Render + 'static> UiPanel<V> {
    pub fn new(
        sizing: Sizing,
        build: impl FnOnce(&mut Window, &mut Context<V>) -> V,
    ) -> anyhow::Result<Self> {
        Self::with_scale(sizing, DEFAULT_SCALE, build)
    }

    pub fn with_scale(
        sizing: Sizing,
        scale: f32,
        build: impl FnOnce(&mut Window, &mut Context<V>) -> V,
    ) -> anyhow::Result<Self> {
        let (surface, view) =
            UiSurface::open(sizing, scale, |window, cx| cx.new(|cx| build(window, cx)))?;
        Ok(Self {
            surface,
            view,
            on_tick: None,
            on_notify: None,
            on_lifetime_update: None,
            extra_attribs: IdMap::new(),
            interaction_transform: None,
        })
    }

    /// Changes the view. Must not be called from inside a view.
    pub fn update<R>(&self, f: impl FnOnce(&mut V, &mut Context<V>) -> R) -> R {
        let view = self.view.clone();
        super::with_app(|cx| view.update(cx, f))
    }

    /// Syncs the view, lets it draw and uploads the frame.
    pub fn tick(&mut self, app: &mut AppState) -> anyhow::Result<bool> {
        if let Some(mut on_tick) = self.on_tick.take() {
            self.update(|view, cx| on_tick(view, cx, app));
            self.on_tick = Some(on_tick);
        }
        super::drain(app);
        let before = self.surface.extent();
        let changed = self.surface.tick(app)?;
        if self.surface.extent() != before || self.interaction_transform.is_none() {
            let e = self.surface.extent();
            if e[0] * e[1] != 0 {
                self.interaction_transform = Some(ui_transform(e));
            }
        }
        Ok(changed)
    }
}

impl<V: Render + 'static> OverlayBackend for UiPanel<V> {
    fn init(&mut self, app: &mut AppState) -> anyhow::Result<()> {
        self.tick(app)?;
        Ok(())
    }

    fn pause(&mut self, _app: &mut AppState) -> anyhow::Result<()> {
        Ok(())
    }

    fn resume(&mut self, _app: &mut AppState) -> anyhow::Result<()> {
        self.surface.request_redraw();
        Ok(())
    }

    fn on_lifetime_update(&mut self, update: OverlayLifetimeUpdate) {
        if let Some(mut callback) = self.on_lifetime_update.take() {
            self.update(|view, cx| callback(view, cx, update));
            self.on_lifetime_update = Some(callback);
        }
    }

    fn should_render(&mut self, app: &mut AppState) -> anyhow::Result<ShouldRender> {
        let changed = self.tick(app)?;
        Ok(if !self.surface.has_frame() {
            ShouldRender::Unable
        } else if changed {
            ShouldRender::Should
        } else {
            ShouldRender::Can
        })
    }

    fn render(&mut self, app: &mut AppState, rdr: &mut RenderResources) -> anyhow::Result<()> {
        let rect = [0.0, 0.0, rdr.extent[0] as f32, rdr.extent[1] as f32];
        self.surface.draw(app, rdr, rect, false)
    }

    fn frame_meta(&mut self) -> Option<FrameMeta> {
        Some(FrameMeta {
            clear: WGfxClearMode::Clear([0., 0., 0., 0.]),
            extent: self.surface.extent(),
            ..Default::default()
        })
    }

    fn notify(&mut self, app: &mut AppState, data: OverlayEventData) -> anyhow::Result<()> {
        let Some(mut on_notify) = self.on_notify.take() else {
            return Ok(());
        };
        let result = self.update(|view, cx| on_notify(view, cx, app, &data));
        self.on_notify = Some(on_notify);
        super::drain(app);
        result
    }

    fn on_hover(&mut self, app: &mut AppState, hit: &PointerHit) -> HoverResult {
        let consume = self.surface.hover(hit.pointer, hit.uv);
        super::drain(app);
        HoverResult {
            consume,
            haptics: super::take_haptic().then_some(Haptics {
                intensity: 0.1,
                duration: 0.01,
                frequency: 5.0,
            }),
        }
    }

    fn on_left(&mut self, app: &mut AppState, pointer: usize) {
        self.surface.leave(pointer);
        super::drain(app);
    }

    fn on_pointer(&mut self, app: &mut AppState, hit: &PointerHit, pressed: bool) {
        self.surface.button(hit.pointer, hit.uv, hit.mode, pressed);
        super::drain(app);
    }

    fn on_scroll(&mut self, app: &mut AppState, hit: &PointerHit, delta: WheelDelta) {
        self.surface.scroll(hit.uv, delta);
        super::drain(app);
    }

    fn get_interaction_transform(&mut self) -> Option<Affine2> {
        self.interaction_transform
    }

    fn get_attrib(&self, attrib: BackendAttrib) -> Option<BackendAttribValue> {
        self.extra_attribs.get(attrib).cloned()
    }

    fn set_attrib(&mut self, _app: &mut AppState, _value: BackendAttribValue) -> bool {
        false
    }
}
