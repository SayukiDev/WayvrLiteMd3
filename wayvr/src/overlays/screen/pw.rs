use std::{
    any::Any,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use glam::Vec2;
use gpui::SharedString;
use wgui::{i18n::Translation, log::LogErr};
use wlx_capture::{
    WlxCapture,
    pipewire::{ScreenCastParams, ScreenCastRequestId, ScreenCastResult, capture::PipewireCapture},
    wayland::WlxOutput,
};
use wlx_common::{astr_containers::AStrMapExt, overlays::ToastTopic};

#[cfg(feature = "x11")]
use wlx_capture::xshm::XshmScreen;

use crate::{
    backend::task::{OverlayTask, TaskType},
    overlays::{
        screen::{
            backend::CaptureType,
            capture::{WlxCaptureIn, WlxCaptureOut},
        },
        toast::Toast,
    },
    state::{AppState, save_pw_token_config},
    ui::{
        panel::{Sizing, UiPanel},
        views::screencast::{SCREENCAST_SCALE, SCREENCAST_SIZE, ScreencastStatus, ScreencastView},
    },
    windowing::{OverlaySelector, backend::OverlayBackend},
};

use super::{backend::ScreenBackend, capture::new_wlx_capture};

pub(super) type ScreenCastFinalizeFn = fn(
    Arc<str>,
    Vec2,
    Vec2,
    Box<dyn WlxCapture<WlxCaptureIn, WlxCaptureOut>>,
    &mut AppState,
) -> Box<dyn OverlayBackend>;

/// Stands in for a screen until its screen cast has been granted, and
/// shows how far the request has come.
pub struct ScreenCastBackend {
    panel: UiPanel<ScreencastView>,
    name: Arc<str>,
    description: Arc<str>,
    logical_pos: Vec2,
    logical_size: Vec2,
    /// The request to make. Taken when the overlay is initialized.
    params: Option<ScreenCastParams>,
    finalize_fn: ScreenCastFinalizeFn,
}

impl ScreenCastBackend {
    #[cfg(feature = "wayland")]
    pub fn new_wl(
        output: &WlxOutput,
        token: Option<Rc<str>>,
        app: &mut AppState,
    ) -> anyhow::Result<Self> {
        use glam::vec2;

        fn finalize_fn(
            name: Arc<str>,
            logical_pos: Vec2,
            logical_size: Vec2,
            capture: Box<dyn WlxCapture<WlxCaptureIn, WlxCaptureOut>>,
            _app: &mut AppState,
        ) -> Box<dyn OverlayBackend> {
            use wlx_capture::frame::Transform;

            let mut backend = ScreenBackend::new_raw(name, CaptureType::PipeWire, capture);

            backend.logical_pos = logical_pos;
            backend.logical_size = logical_size;
            backend.apply_mouse_transform_with_override(Transform::Undefined);

            Box::new(backend)
        }

        let params = ScreenCastParams {
            token,
            embed_mouse: true,
            screens_only: true,
            persist: true,
            allow_multiple: false,
        };

        Self::new_raw(
            output.name.clone(),
            format!(
                "{} {} @ {},{}",
                output.make, output.model, output.logical_pos.0, output.logical_pos.1
            )
            .into(),
            vec2(output.logical_pos.0 as f32, output.logical_pos.1 as f32),
            vec2(output.logical_size.0 as f32, output.logical_size.1 as f32),
            params,
            app,
            finalize_fn,
        )
    }
    #[cfg(feature = "x11")]
    pub fn new_x11pw(
        m: &XshmScreen,
        token: Option<Rc<str>>,
        app: &mut AppState,
    ) -> anyhow::Result<Self> {
        use glam::vec2;

        fn finalize_fn(
            name: Arc<str>,
            logical_pos: Vec2,
            logical_size: Vec2,
            capture: Box<dyn WlxCapture<WlxCaptureIn, WlxCaptureOut>>,
            _app: &mut AppState,
        ) -> Box<dyn OverlayBackend> {
            use wlx_capture::frame::Transform;

            let mut backend = ScreenBackend::new_raw(name, CaptureType::PipeWire, capture);

            backend.logical_pos = logical_pos;
            backend.logical_size = logical_size;
            backend.apply_mouse_transform_with_override(Transform::Undefined);

            Box::new(backend)
        }

        let params = ScreenCastParams {
            token,
            embed_mouse: true,
            screens_only: true,
            persist: true,
            allow_multiple: false,
        };

        Self::new_raw(
            m.name.clone(),
            format!("{} {}", m.monitor.x(), m.monitor.y()).into(),
            vec2(m.monitor.x() as f32, m.monitor.y() as f32),
            vec2(m.monitor.width() as f32, m.monitor.height() as f32),
            params,
            app,
            finalize_fn,
        )
    }

    pub(super) fn new_raw(
        name: Arc<str>,
        description: Arc<str>,
        logical_pos: Vec2,
        logical_size: Vec2,
        params: ScreenCastParams,
        app: &mut AppState,
        finalize_fn: ScreenCastFinalizeFn,
    ) -> anyhow::Result<Self> {
        if app.screencast_manager.is_none() {
            anyhow::bail!("xdg-desktop-portal screencasts not supported");
        }

        let mut panel =
            UiPanel::with_scale(Sizing::Fixed(SCREENCAST_SIZE), SCREENCAST_SCALE, |_, _| {
                ScreencastView {
                    name: SharedString::from(name.to_string()),
                    description: SharedString::from(description.to_string()),
                    status: None,
                }
            })?;
        panel.tick(app)?;

        Ok(Self {
            panel,
            name,
            description,
            logical_pos,
            logical_size,
            params: Some(params),
            finalize_fn,
        })
    }

    /// Shows how far the request has come.
    fn set_status(&self, status: ScreencastStatus) {
        self.panel.update(|view, cx| {
            if view.status != Some(status) {
                view.status = Some(status);
                cx.notify();
            }
        });
    }
}

impl OverlayBackend for ScreenCastBackend {
    fn init(&mut self, app: &mut AppState) -> anyhow::Result<()> {
        if let Some(params) = self.params.take()
            && let Some(screencast_manager) = app.screencast_manager.as_mut()
        {
            let request_id = screencast_manager.request(params)?;
            check(
                CheckParams {
                    name: self.name.clone(),
                    description: self.description.clone(),
                    logical_pos: self.logical_pos,
                    logical_size: self.logical_size,
                    user_wait: 0,
                    notify_id: None,
                    request_id,
                    last_result: None,
                    app,
                },
                self.finalize_fn,
            );
        }

        self.panel.init(app)
    }
    fn pause(&mut self, app: &mut AppState) -> anyhow::Result<()> {
        self.panel.pause(app)
    }
    fn resume(&mut self, app: &mut AppState) -> anyhow::Result<()> {
        self.panel.resume(app)
    }
    fn should_render(
        &mut self,
        app: &mut AppState,
    ) -> anyhow::Result<crate::windowing::backend::ShouldRender> {
        self.panel.should_render(app)
    }
    fn render(
        &mut self,
        app: &mut AppState,
        rdr: &mut crate::windowing::backend::RenderResources,
    ) -> anyhow::Result<()> {
        self.panel.render(app, rdr)
    }
    fn frame_meta(&mut self) -> Option<crate::windowing::backend::FrameMeta> {
        self.panel.frame_meta()
    }
    fn notify(
        &mut self,
        app: &mut AppState,
        event_data: crate::windowing::backend::OverlayEventData,
    ) -> anyhow::Result<()> {
        self.panel.notify(app, event_data)
    }
    fn on_hover(
        &mut self,
        app: &mut AppState,
        hit: &crate::backend::input::PointerHit,
    ) -> crate::backend::input::HoverResult {
        self.panel.on_hover(app, hit)
    }
    fn on_left(&mut self, app: &mut AppState, pointer: usize) {
        self.panel.on_left(app, pointer);
    }
    fn on_pointer(
        &mut self,
        app: &mut AppState,
        hit: &crate::backend::input::PointerHit,
        pressed: bool,
    ) {
        self.panel.on_pointer(app, hit, pressed);
    }
    fn on_scroll(
        &mut self,
        app: &mut AppState,
        hit: &crate::backend::input::PointerHit,
        delta: crate::subsystem::hid::WheelDelta,
    ) {
        self.panel.on_scroll(app, hit, delta);
    }
    fn get_interaction_transform(&mut self) -> Option<glam::Affine2> {
        self.panel.get_interaction_transform()
    }
    fn get_attrib(
        &self,
        _attrib: wlx_common::overlays::BackendAttrib,
    ) -> Option<wlx_common::overlays::BackendAttribValue> {
        None
    }
    fn set_attrib(
        &mut self,
        _app: &mut AppState,
        _value: wlx_common::overlays::BackendAttribValue,
    ) -> bool {
        false
    }
}

/// The key a display's restore token is saved under. The portal only accepts
/// a token from the application it gave it to, and which application that is
/// can depend on how this process was started.
fn token_key(app: &AppState, display: &str) -> Arc<str> {
    let context = app
        .screencast_manager
        .as_ref()
        .map_or("", |manager| manager.app_context());
    format!("{display}@{context}").into()
}

/// The saved restore token for a display, if there is one that the portal
/// will accept from this process.
pub fn find_token(app: &AppState, display: &str) -> Option<Rc<str>> {
    let tokens = &app.session.pw_tokens;
    let token = tokens
        .arc_get(&token_key(app, display))
        // saved by a version that did not tell applications apart
        .or_else(|| tokens.arc_get(display))?;
    log::info!("Found existing Pipewire token for display {display}");
    Some(token.as_str().into())
}

struct CheckParams<'a> {
    name: Arc<str>,
    description: Arc<str>,
    logical_pos: Vec2,
    logical_size: Vec2,
    user_wait: u32,
    notify_id: Option<u32>,
    request_id: ScreenCastRequestId,
    last_result: Option<ScreenCastResult>,
    app: &'a mut AppState,
}

fn check(mut par: CheckParams, finalize_fn: ScreenCastFinalizeFn) {
    const POLL_INTERVAL: Duration = Duration::from_millis(100);

    if let Some(screencast_manager) = par.app.screencast_manager.as_mut() {
        let new_result = screencast_manager.check(&par.request_id);
        match new_result {
            ScreenCastResult::Ok(ref pw_result) => {
                log::debug!(
                    "{}: PipeWire result streams: {:?}",
                    par.name,
                    pw_result.streams
                );
                let node_id = pw_result.streams.first().unwrap().node_id; // streams guaranteed to have at least one element
                log::info!("{}: PipeWire node selected: {}", par.name, node_id);

                if let Some(id) = par.notify_id.take() {
                    let _ = par.app.dbus.notify_close(id);
                }

                let pw_tokens_copy = par.app.session.pw_tokens.clone();
                let key = token_key(par.app, &par.name);
                if let Some(restore_token) = pw_result.restore_token.as_ref()
                    && par
                        .app
                        .session
                        .pw_tokens
                        .arc_set(key, restore_token.clone())
                {
                    log::info!("Adding Pipewire token for {}", par.name);
                }
                if pw_tokens_copy != par.app.session.pw_tokens {
                    // Token list changed, re-create token config file
                    if let Err(err) = save_pw_token_config(par.app.session.pw_tokens.clone()) {
                        log::error!("Failed to save Pipewire token config: {err}");
                    }
                }
                par.app.tasks.enqueue(TaskType::Overlay(OverlayTask::Modify(
                    OverlaySelector::Name(par.name.clone()),
                    Box::new(move |app, owc| {
                        let capture =
                            new_wlx_capture!(app, PipewireCapture::new(par.name.clone(), node_id));

                        owc.backend =
                            finalize_fn(par.name, par.logical_pos, par.logical_size, capture, app);

                        let _ = owc
                            .backend
                            .init(app)
                            .log_err("Failed to init ScreenBackend");
                    }),
                )));
            }
            // TODO: display status to user
            ScreenCastResult::Queued
            | ScreenCastResult::Pending
            | ScreenCastResult::WaitingForUser => {
                let user_wait_add = if matches!(new_result, ScreenCastResult::WaitingForUser) {
                    if par.user_wait == 2 {
                        let text = par.app.wgui_globals.i18n().translate_and_replace(
                            "NOTIFICATION.SELECT_SCREEN_CAST_FOR",
                            (
                                "{DISPLAY}",
                                format!("{} {}", par.name, par.description).as_str(),
                            ),
                        );
                        par.notify_id = par
                            .app
                            .dbus
                            .notify_send("WayVR", &text, 1, 30000, 0, true)
                            .ok();
                    }
                    1
                } else {
                    0
                };

                if par
                    .last_result
                    .is_none_or(|last_result| last_result != new_result)
                {
                    update_status(&par.name, &new_result, par.app);
                }

                par.app.tasks.enqueue_at(
                    TaskType::Overlay(OverlayTask::Modify(
                        OverlaySelector::Name(par.name.clone()),
                        Box::new({
                            move |app, _owc| {
                                check(
                                    CheckParams {
                                        name: par.name.clone(),
                                        description: par.description.clone(),
                                        logical_pos: par.logical_pos,
                                        logical_size: par.logical_size,
                                        user_wait: par.user_wait + user_wait_add,
                                        notify_id: par.notify_id,
                                        request_id: par.request_id,
                                        last_result: Some(new_result),
                                        app,
                                    },
                                    finalize_fn,
                                );
                            }
                        }),
                    )),
                    Instant::now() + POLL_INTERVAL,
                );
            }
            ScreenCastResult::Failed(ref e) => {
                if let Some(id) = par.notify_id.take() {
                    let _ = par.app.dbus.notify_close(id);
                }

                update_status(&par.name, &new_result, par.app);

                log::warn!("Failed to create mirror due to PipeWire error: {e:?}");
                Toast::new(
                    ToastTopic::Error,
                    Some(Translation::from_translation_key(
                        "TOAST.TITLE_SCREENCAST_FAIL",
                    )),
                    Translation::from_raw_text(format!("{e}")),
                )
                .submit(par.app);
            }
        }
    }
}

/// Shows `result` on the placeholder of the screen called `name`.
fn update_status(name: &Arc<str>, result: &ScreenCastResult, app: &mut AppState) {
    let status = match result {
        ScreenCastResult::Queued => ScreencastStatus::Queued,
        ScreenCastResult::WaitingForUser => ScreencastStatus::WaitingForUser,
        ScreenCastResult::Failed(_) => ScreencastStatus::Failed,
        _ => ScreencastStatus::Pending, // Ok is technically never visible
    };

    // The view is changed from a task, which runs outside of the UI.
    app.tasks.enqueue(TaskType::Overlay(OverlayTask::Modify(
        OverlaySelector::Name(name.clone()),
        Box::new(move |_app, owc| {
            let backend: &mut dyn Any = owc.backend.as_mut();
            if let Some(backend) = backend.downcast_mut::<ScreenCastBackend>() {
                backend.set_status(status);
            }
        }),
    )));
}
