use std::{
    any::Any,
    cell::Cell,
    mem,
    rc::Rc,
    time::{Duration, Instant},
};

use glam::Vec2;
use gpui::{AppContext, Entity};
use slotmap::Key;
use wlx_common::overlays::{BackendAttrib, BackendAttribValue};

use crate::{
    attrib_value,
    backend::{
        input::{Haptics, HoverResult, PointerHit},
        task::{OverlayTask, TaskType},
    },
    state::AppState,
    subsystem::hid::WheelDelta,
    ui::{
        self,
        panel::{Sizing, UiSurface},
        views::edit::{EditValues, EditView, MIN_SIZE},
    },
    windowing::{
        OverlayID, OverlaySelector,
        backend::{
            DummyBackend, FrameMeta, OverlayBackend, OverlayEventData, RenderResources,
            ShouldRender,
        },
        window::OverlayWindowConfig,
    },
};

/// Device pixels per logical pixel of the panel's texture. The texture is
/// stretched over the overlay, whatever the overlay's own resolution is.
const PANEL_SCALE: f32 = 2.0;

/// Upper bound for the panel's logical size, so that the texture of a very
/// wide or very tall overlay stays within reason.
const MAX_LOGICAL: f32 = 3072.0;

/// The edit controls: a view and the surface it is drawn to.
struct EditPanel {
    surface: UiSurface,
    view: Entity<EditView>,
    /// Set by the view when the resize corner is pressed.
    resize_pressed: Rc<Cell<bool>>,
}

impl EditPanel {
    fn new() -> anyhow::Result<Self> {
        let (surface, view) = UiSurface::open(Sizing::Fixed(MIN_SIZE), PANEL_SCALE, |_, cx| {
            cx.new(|cx| EditView::new(OverlayID::null(), EditValues::default(), cx))
        })?;
        let resize_pressed = ui::with_app(|cx| view.read(cx).resize_pressed.clone());
        Ok(Self {
            surface,
            view,
            resize_pressed,
        })
    }

    /// Points the controls at an overlay.
    fn reset(&self, id: OverlayID, values: EditValues) {
        let view = self.view.clone();
        ui::with_app(|cx| view.update(cx, |view, cx| view.reset(id, values, cx)));
    }

    /// Gives the panel the proportions of an overlay of `extent` pixels.
    ///
    /// The controls keep their size relative to the overlay: the panel is
    /// laid out as if the overlay were just large enough to hold them in
    /// one direction, and has room to spare in the other.
    fn fit(&mut self, extent: [u32; 2]) {
        let size = Vec2::new(extent[0].max(1) as f32, extent[1].max(1) as f32);
        let scale = (size.x / MIN_SIZE[0]).min(size.y / MIN_SIZE[1]);
        let logical = (size / scale).round().min(Vec2::splat(MAX_LOGICAL));
        if !self.surface.logical_size().abs_diff_eq(logical, 0.5) {
            log::debug!("EditWrapperGui size → {logical} for {extent:?}");
            self.surface.set_size(logical.into());
        }
    }

    /// Forgets the pointers, so that nothing stays hovered or pressed while
    /// the panel waits for its next overlay.
    fn release(&mut self) {
        self.surface.leave(0);
        self.surface.leave(1);
        self.resize_pressed.set(false);
    }
}

/// What the panel shows of an overlay when its editing starts.
fn edit_values(owc: &OverlayWindowConfig) -> Option<EditValues> {
    let state = owc.active_state.as_ref()?;
    Some(EditValues {
        interactable: state.interactable,
        grabbable: state.grabbable,
        positioning: state.positioning,
        alpha: state.alpha,
        curvature: state.curvature.unwrap_or(0.0),
        additive: state.additive,
        align_to_hmd: state.align_to_hmd,
        global: owc.global,
        angle_fade: state.angle_fade,
        block_input: state.block_input,
        mouse: attrib_value!(
            owc.backend.get_attrib(BackendAttrib::MouseTransform),
            BackendAttribValue::MouseTransform
        ),
        resizable: attrib_value!(
            owc.backend.get_attrib(BackendAttrib::Resizable),
            BackendAttribValue::Resizable
        )
        .unwrap_or(false),
    })
}

#[derive(Default)]
pub struct EditWrapperManager {
    /// Panels that are not on an overlay at the moment.
    panel_pool: Vec<EditPanel>,
}

impl EditWrapperManager {
    pub fn wrap_edit_mode(
        &mut self,
        id: OverlayID,
        owc: &mut OverlayWindowConfig,
        app: &mut AppState,
    ) -> anyhow::Result<()> {
        if owc.editing {
            return Ok(());
        }
        let Some(values) = edit_values(owc) else {
            log::warn!("EditMode wrap on {}: overlay is not active", owc.name);
            return Ok(());
        };

        log::debug!("EditMode wrap on {}", owc.name);
        let mut panel = match self.panel_pool.pop() {
            Some(panel) => panel,
            None => EditPanel::new()?,
        };
        panel.reset(id, values);

        // Draw the controls for this overlay right away, so that the first
        // frame does not show what the panel looked like on its last one.
        let extent = owc.backend.frame_meta().map(|meta| meta.extent);
        if let Some(extent) = extent {
            panel.fit(extent);
        }
        panel.surface.tick(app)?;

        let inner = mem::replace(&mut owc.backend, Box::new(DummyBackend {}));

        owc.backend = Box::new(EditModeBackendWrapper {
            inner,
            panel,
            id,
            resize: None,
            extent: extent.unwrap_or([0, 0]),
            wrapped_at: Instant::now(),
            can_render_inner: false,
        });
        owc.editing = true;

        Ok(())
    }

    pub fn unwrap_edit_mode(
        &mut self,
        owc: &mut OverlayWindowConfig,
        app: &mut AppState,
    ) -> anyhow::Result<()> {
        if !owc.editing {
            return Ok(());
        }

        log::debug!("EditMode unwrap on {}", owc.name);
        let wrapper = mem::replace(&mut owc.backend, Box::new(DummyBackend {}));
        let wrapper: Box<dyn Any> = wrapper;
        let wrapper = wrapper
            .downcast::<EditModeBackendWrapper>()
            .ok()
            .expect("Wrong type to unwrap");
        let EditModeBackendWrapper {
            mut panel,
            inner,
            resize,
            ..
        } = *wrapper;

        if resize.is_some() {
            owc.resizing = false;
        }
        panel.release();
        ui::drain(app);
        self.panel_pool.push(panel);

        owc.backend = inner;
        owc.editing = false;

        owc.backend.resume(app)
    }
}

/// A resize in progress: the corner was pressed and is being dragged.
struct Resize {
    pointer: usize,
    start_uv: Vec2,
    last_uv: Vec2,
    last_extent: [u32; 2],
}

/// Shows an overlay's own content with the edit controls on top of it.
pub struct EditModeBackendWrapper {
    panel: EditPanel,
    inner: Box<dyn OverlayBackend>,
    id: OverlayID,
    resize: Option<Resize>,

    /// Size of the last rendered frame.
    extent: [u32; 2],
    wrapped_at: Instant,
    can_render_inner: bool,
}

impl EditModeBackendWrapper {
    fn resize_end(&mut self, app: &mut AppState) {
        if self.resize.take().is_some() {
            app.tasks.enqueue(TaskType::Overlay(OverlayTask::Modify(
                OverlaySelector::Id(self.id),
                Box::new(|_app, owc| {
                    owc.resizing = false;
                }),
            )));
        }
    }
}

impl OverlayBackend for EditModeBackendWrapper {
    fn init(&mut self, app: &mut AppState) -> anyhow::Result<()> {
        self.inner.init(app)
    }

    fn pause(&mut self, app: &mut AppState) -> anyhow::Result<()> {
        self.inner.pause(app)
    }

    fn resume(&mut self, app: &mut AppState) -> anyhow::Result<()> {
        self.inner.resume(app)?;
        self.panel.surface.request_redraw();
        Ok(())
    }

    fn should_render(&mut self, app: &mut AppState) -> anyhow::Result<ShouldRender> {
        let inner = self.inner.should_render(app)?;

        if !matches!(inner, ShouldRender::Unable)
            && let Some(frame_meta) = self.inner.frame_meta()
        {
            // The panel is not shown while the overlay is being resized, so
            // it only follows the new size once that is over.
            if self.resize.is_none() {
                self.panel.fit(frame_meta.extent);
            }
            self.can_render_inner = true;
        } else {
            self.can_render_inner = false;
            // Give the overlay a moment to come up with its first frame
            // before showing the controls without it.
            if self.wrapped_at.elapsed() < Duration::from_millis(100) {
                return Ok(ShouldRender::Unable);
            }
        }

        let changed = self.panel.surface.tick(app)?;
        ui::drain(app);
        let panel = if !self.panel.surface.has_frame() {
            ShouldRender::Unable
        } else if changed {
            ShouldRender::Should
        } else {
            ShouldRender::Can
        };

        #[allow(clippy::match_same_arms)]
        Ok(match (inner, panel) {
            (ShouldRender::Should, ShouldRender::Should) => ShouldRender::Should,
            (ShouldRender::Should, ShouldRender::Can) => ShouldRender::Should,
            (ShouldRender::Can, ShouldRender::Should) => ShouldRender::Should,
            (ShouldRender::Can, ShouldRender::Can) => ShouldRender::Can,
            // the overlay has nothing to show, but the controls changed
            (ShouldRender::Unable, ShouldRender::Should) => ShouldRender::Should,
            _ => ShouldRender::Unable,
        })
    }

    fn render(&mut self, app: &mut AppState, rdr: &mut RenderResources) -> anyhow::Result<()> {
        if self.can_render_inner {
            self.inner.render(app, rdr)?;
        }

        // While resizing, only the overlay's own content is shown.
        if self.resize.is_none() {
            let rect = [0.0, 0.0, rdr.extent[0] as f32, rdr.extent[1] as f32];
            self.panel.surface.draw(app, rdr, rect, true)?;
        }

        self.extent = rdr.extent;

        Ok(())
    }

    fn frame_meta(&mut self) -> Option<FrameMeta> {
        self.inner.frame_meta()
    }

    fn on_hover(&mut self, app: &mut AppState, hit: &PointerHit) -> HoverResult {
        // pass through hover events to force pipewire to capture frames for us
        let _ = self.inner.on_hover(app, hit);

        if let Some(resize) = self.resize.as_mut() {
            if resize.pointer == hit.pointer {
                fn lerp_u32(a: [u32; 2], b: [u32; 2], t: f32) -> [u32; 2] {
                    [
                        (a[0] as f32 + (b[0] as f32 - a[0] as f32) * t).round() as u32,
                        (a[1] as f32 + (b[1] as f32 - a[1] as f32) * t).round() as u32,
                    ]
                }

                // freshest extent we can get is from last frame, so use uv from that frame
                let want_extent =
                    resize_centered_from_uv(resize.start_uv, resize.last_uv, self.extent);

                app.tasks
                    .enqueue(TaskType::Overlay(OverlayTask::ResizeOverlay(
                        OverlaySelector::Id(self.id),
                        lerp_u32(resize.last_extent, want_extent, 0.33),
                    )));

                resize.last_uv = hit.uv;
                resize.last_extent = self.extent;
            }
            // The controls are hidden, so they get no pointer either.
            return HoverResult::consume();
        }

        // The controls cover the whole overlay, so they take every pointer.
        self.panel.surface.hover(hit.pointer, hit.uv);
        ui::drain(app);

        HoverResult {
            consume: true,
            haptics: ui::take_haptic().then_some(Haptics {
                intensity: 0.1,
                duration: 0.01,
                frequency: 5.0,
            }),
        }
    }

    fn on_left(&mut self, app: &mut AppState, pointer: usize) {
        self.resize_end(app);

        self.inner.on_left(app, pointer);
        self.panel.surface.leave(pointer);
        ui::drain(app);
    }

    fn on_pointer(&mut self, app: &mut AppState, hit: &PointerHit, pressed: bool) {
        self.panel
            .surface
            .button(hit.pointer, hit.uv, hit.mode, pressed);
        ui::drain(app);

        if !pressed {
            // The press that started a resize may be released anywhere.
            self.panel.resize_pressed.set(false);
            if self
                .resize
                .as_ref()
                .is_some_and(|resize| resize.pointer == hit.pointer)
            {
                self.resize_end(app);
            }
        } else if self.panel.resize_pressed.take() && self.resize.is_none() {
            app.tasks.enqueue(TaskType::Overlay(OverlayTask::Modify(
                OverlaySelector::Id(self.id),
                Box::new(|_app, owc| {
                    owc.resizing = true;
                }),
            )));

            self.resize = Some(Resize {
                pointer: hit.pointer,
                start_uv: hit.uv,
                last_uv: hit.uv,
                last_extent: self.extent,
            });
        }
    }

    fn on_scroll(&mut self, app: &mut AppState, hit: &PointerHit, delta: WheelDelta) {
        self.panel.surface.scroll(hit.uv, delta);
        ui::drain(app);
    }

    fn notify(&mut self, app: &mut AppState, event_data: OverlayEventData) -> anyhow::Result<()> {
        self.inner.notify(app, event_data)
    }

    fn get_interaction_transform(&mut self) -> Option<glam::Affine2> {
        self.inner.get_interaction_transform()
    }

    fn get_attrib(&self, attrib: BackendAttrib) -> Option<BackendAttribValue> {
        self.inner.get_attrib(attrib)
    }

    fn set_attrib(&mut self, app: &mut AppState, value: BackendAttribValue) -> bool {
        self.inner.set_attrib(app, value)
    }
}

pub fn resize_centered_from_uv(grab_uv: Vec2, cur_uv: Vec2, cur_extent: [u32; 2]) -> [u32; 2] {
    const MIN_SIZE: Vec2 = Vec2::new(160.0, 160.0);
    const CENTER_DEADZONE: f32 = 0.1;

    let cur_extent_v = Vec2::new(cur_extent[0] as f32, cur_extent[1] as f32);
    let grab_from_center = grab_uv - Vec2::splat(0.5);
    let cur_from_center = (cur_uv - Vec2::splat(0.5)) * cur_extent_v;

    let mut out = cur_extent_v;
    if grab_from_center.x.abs() > CENTER_DEADZONE {
        out.x = (cur_from_center.x / grab_from_center.x).abs();
    }

    if grab_from_center.y.abs() > CENTER_DEADZONE {
        out.y = (cur_from_center.y / grab_from_center.y).abs();
    }

    out = out.max(MIN_SIZE);

    [out.x.round() as u32, out.y.round() as u32]
}
