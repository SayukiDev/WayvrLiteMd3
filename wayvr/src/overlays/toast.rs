use std::{
    collections::VecDeque,
    num::NonZeroU32,
    sync::{
        Arc, LazyLock,
        atomic::{AtomicU32, Ordering},
    },
    time::Instant,
};

use glam::{Affine3A, Quat, Vec3, vec3};
use gpui::SharedString;
use wgui::i18n::{I18n, Translation};
use wlx_common::{
    common::LeftRight,
    overlays::{ToastDisplayMethod, ToastTopic},
    windowing::{OverlayWindowState, Positioning},
};

use crate::{
    backend::task::{OverlayTask, SpawnPos, TaskType},
    state::AppState,
    ui::{
        kit::DP_TO_METERS,
        panel::{Sizing, UiPanel},
        views::toast::ToastView,
    },
    windowing::{
        OverlaySelector, Z_ORDER_TOAST,
        window::{OverlayLifetime, OverlayWindowConfig},
    },
};

pub static TOAST_NAME: LazyLock<Arc<str>> = LazyLock::new(|| "toast".into());

/// How much of its lifetime a toast has to lose before the bar that shows
/// the remaining time is drawn again.
const REMAINING_STEP: f32 = 1.0 / 400.0;

/// How long the change to and from the paused look takes.
const PAUSED_FADE_SECONDS: f32 = 0.25;

// FIXME: workaround until a notifications history panel is implemented
const MAX_QUEUED_TOASTS: usize = 5;

// D-bus notification IDs are non-null u32
static TOAST_ID_COUNTER: AtomicU32 = AtomicU32::new(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ToastId(NonZeroU32);

impl ToastId {
    fn next() -> Self {
        loop {
            if let Some(id) = NonZeroU32::new(TOAST_ID_COUNTER.fetch_add(1, Ordering::Relaxed)) {
                return Self(id);
            }
        }
    }

    pub const fn from_u32(id: u32) -> Option<Self> {
        match NonZeroU32::new(id) {
            Some(id) => Some(Self(id)),
            None => None,
        }
    }

    pub const fn as_u32(self) -> u32 {
        self.0.get()
    }
}

#[derive(Clone)]
pub struct ToastParams {
    pub opacity: f32,
    pub timeout: f32,
    pub lerp_amount: f32,
    pub animate: bool,
    pub sound: bool,
    pub topic: ToastTopic,
}

pub struct Toast {
    pub title: Option<Translation>,
    pub body: Translation,
    pub params: ToastParams,
}

#[derive(Clone)]
pub struct BakedToast {
    id: ToastId,
    title_raw: Arc<str>, // ready-to-display text
    body_raw: Arc<str>,  // ready-to-display text
    params: ToastParams,
}

#[derive(Default)]
pub struct ToastQueue {
    queue: VecDeque<BakedToast>,
    current: Option<BakedToast>,
    current_remaining: f32,
    pub gaze_paused: bool,
}

impl ToastQueue {
    pub fn current_id(&self) -> Option<ToastId> {
        self.current.as_ref().map(|t| t.id)
    }

    fn push(&mut self, toast: BakedToast, front: bool) {
        if self.queue.len() >= MAX_QUEUED_TOASTS {
            self.queue.pop_front();
        }

        if front {
            self.queue.push_front(toast);
        } else {
            self.queue.push_back(toast);
        }
    }
}

pub fn toast_enqueue(app: &mut AppState, toast: BakedToast) {
    let queue = &mut app.toast_queue;
    let params = toast.params.clone();

    if let Some(existing) = queue.queue.iter_mut().find(|entry| entry.id == toast.id) {
        *existing = toast;
        return;
    }

    if queue.current_id() == Some(toast.id) {
        queue.current_remaining = params.timeout;
        queue.current = Some(toast);
        queue
            .current
            .as_ref()
            .unwrap()
            .clone()
            .submit_at(app, Instant::now());
        return;
    }

    // nothing currently showing, display immediately
    if queue.current.is_none() {
        queue.current = Some(toast);
        queue.current_remaining = params.timeout;
        queue
            .current
            .as_ref()
            .unwrap()
            .clone()
            .submit_at(app, Instant::now());
        return;
    }

    // if a Priority toast arrives, interrupt current one
    if params.topic == ToastTopic::Priority {
        // place current toast back to front of queue
        if let Some(current_toast) = queue.current.take() {
            let mut restored = current_toast;
            restored.params.timeout = queue.current_remaining.max(3.0);
            queue.push(restored, true);
        }

        // display the priority toast
        queue.current = Some(toast);
        queue.current_remaining = params.timeout;
        queue
            .current
            .as_ref()
            .unwrap()
            .clone()
            .submit_at(app, Instant::now());
    } else {
        // queue non-priority toast
        queue.push(toast, false);
    }
}

pub fn toast_close(app: &mut AppState, id: ToastId) {
    let queue = &mut app.toast_queue;
    if let Some(index) = queue.queue.iter().position(|entry| entry.id == id) {
        queue.queue.remove(index);
    } else if queue.current_id() == Some(id) {
        queue.current = None;
        queue.current_remaining = 0.0;
        app.tasks
            .enqueue(TaskType::Overlay(OverlayTask::Drop(OverlaySelector::Name(
                TOAST_NAME.clone(),
            ))));
    }
}

pub fn toast_tick(app: &mut AppState, delta: f32) -> Option<ToastId> {
    let queue = &mut app.toast_queue;
    let gaze_paused = queue.gaze_paused;
    queue.gaze_paused = false;

    if queue.current.is_none() {
        // no current toast, try to pop from queue
        if let Some(next_toast) = queue.queue.pop_front() {
            let params = next_toast.params.clone();
            queue.current = Some(next_toast);
            queue.current_remaining = params.timeout;
            queue
                .current
                .as_ref()
                .unwrap()
                .clone()
                .submit_at(app, Instant::now());
        }
        return None;
    }

    if !gaze_paused {
        queue.current_remaining -= delta;
    }

    if queue.current_remaining <= 0.0 {
        return queue.current.take().map(|toast| toast.id);
    }

    None
}

#[allow(dead_code)]
impl Toast {
    pub const fn new(topic: ToastTopic, title: Option<Translation>, body: Translation) -> Self {
        Self {
            title,
            body,
            params: ToastParams {
                opacity: 1.0,
                lerp_amount: 0.1,
                timeout: 3.0,
                animate: true,
                sound: false,
                topic,
            },
        }
    }

    pub const fn with_timeout(mut self, timeout: f32) -> Self {
        self.params.timeout = timeout;
        self
    }

    pub const fn with_lerp_amount(mut self, lerp: f32) -> Self {
        self.params.lerp_amount = lerp;
        self
    }

    pub const fn with_opacity(mut self, opacity: f32) -> Self {
        self.params.opacity = opacity;
        self
    }

    pub const fn with_sound(mut self, sound: bool) -> Self {
        self.params.sound = sound;
        self
    }

    pub const fn with_animate(mut self, animate: bool) -> Self {
        self.params.animate = animate;
        self
    }

    pub fn submit(self, app: &mut AppState) -> ToastId {
        let globals = app.wgui_globals.clone();
        let baked = self.build(&mut globals.i18n());
        let id = baked.id;
        toast_enqueue(app, baked);
        id
    }

    pub fn expire_now(app: &mut AppState, id: ToastId) {
        Self::set_expiry(app, id, Instant::now());
    }

    /// set expiry of current toast if matches given ID
    pub fn set_expiry(app: &mut AppState, id: ToastId, until: Instant) {
        if app.toast_queue.current_id() == Some(id) {
            let now = Instant::now();
            app.toast_queue.current_remaining = until.duration_since(now).as_secs_f32().max(0.0);
            app.tasks.enqueue(TaskType::Overlay(OverlayTask::Modify(
                OverlaySelector::Name(TOAST_NAME.clone()),
                Box::new(move |_app, overlay| overlay.set_lifetime_expiry(until)),
            )));
        }
    }

    pub fn submit_at(self, app: &mut AppState, instant: Instant) {
        let globals = app.wgui_globals.clone();
        let baked_toast = self.build(&mut globals.i18n());
        baked_toast.submit_at(app, instant);
    }

    // bake it
    pub fn build(&self, lang: &mut I18n) -> BakedToast {
        let title = if let Some(title) = &self.title {
            title.clone()
        } else {
            Translation::from_translation_key("TOAST.DEFAULT_TITLE")
        };

        BakedToast {
            id: ToastId::next(),
            title_raw: Arc::from(title.generate(lang).as_ref()),
            body_raw: Arc::from(self.body.generate(lang).as_ref()),
            params: self.params.clone(),
        }
    }

    pub fn build_raw(&self) -> BakedToast {
        BakedToast {
            id: ToastId::next(),
            title_raw: Arc::from(if let Some(title) = &self.title {
                title.text.as_ref()
            } else {
                ""
            }),
            body_raw: Arc::from(self.body.text.as_ref()),
            params: self.params.clone(),
        }
    }
}

impl BakedToast {
    pub const fn id(&self) -> ToastId {
        self.id
    }

    pub const fn with_id(mut self, id: ToastId) -> Self {
        self.id = id;
        self
    }

    pub fn submit(self, app: &mut AppState) -> ToastId {
        let id = self.id;
        toast_enqueue(app, self);
        id
    }
    pub fn submit_at(self, app: &mut AppState, instant: Instant) {
        let selector = OverlaySelector::Name(TOAST_NAME.clone());

        if self.params.sound && app.session.config.notifications_sound_enabled {
            app.audio.play_sample("toast");
        }

        // drop any toast that was created before us.
        // (DropOverlay only drops overlays that were
        // created before current frame)
        app.tasks.enqueue_at(
            TaskType::Overlay(OverlayTask::Drop(selector.clone())),
            instant,
        );

        // CreateOverlay only creates the overlay if
        // the selector doesn't exist yet, so in case
        // multiple toasts are submitted for the same
        // frame, only the first one gets created
        app.tasks.enqueue_at(
            TaskType::Overlay(OverlayTask::Spawn(
                selector,
                SpawnPos::Fixed,
                Box::new(move |app| new_toast(self, app)),
            )),
            instant,
        );
    }
}

fn new_toast(toast: BakedToast, app: &mut AppState) -> Option<OverlayWindowConfig> {
    let current_method = app
        .session
        .toast_topics
        .get(toast.params.topic)
        .copied()
        .unwrap_or(ToastDisplayMethod::Hide);

    let (spawn_point, spawn_rotation, positioning) = match current_method {
        ToastDisplayMethod::Hide => {
            log::debug!("Not showing toast: filtered out");
            if app.toast_queue.current_id() == Some(toast.id) {
                app.toast_queue.current = None;
            }
            return None;
        }
        ToastDisplayMethod::Center => (
            vec3(0., -0.2, -0.5),
            Quat::IDENTITY,
            Positioning::FollowHead {
                lerp: toast.params.lerp_amount,
            },
        ),
        ToastDisplayMethod::Watch => {
            let relative_to = Positioning::FollowHand {
                hand: LeftRight::Left,
                lerp: 0.1,
            };
            (vec3(0., 0., 0.), Quat::IDENTITY, relative_to)
        }
    };

    let fade_duration =
        if toast.params.animate && toast.params.timeout > 0.5 && toast.params.timeout < 150.0 {
            0.5
        } else {
            0.0
        };

    let mut panel = UiPanel::new(Sizing::default(), |_, _| ToastView {
        animate: toast.params.animate,
        ..ToastView::new(
            SharedString::from(toast.title_raw.to_string()),
            SharedString::from(toast.body_raw.to_string()),
        )
    })
    .inspect_err(|e| log::error!("Could not create toast: {e:?}"))
    .ok()?;

    panel.on_lifetime_update = Some(Box::new(|view, cx, update| {
        let mut changed = false;

        // The bar is redrawn once it would move by a visible amount.
        let remaining = update.progress();
        if (remaining - view.remaining).abs() > REMAINING_STEP
            || (remaining <= 0.0 && view.remaining > 0.0)
        {
            view.remaining = remaining;
            changed = true;
        }

        // Fade towards the paused look while the toast is looked at, and
        // back when it is not.
        let target = if update.paused { 1.0 } else { 0.0 };
        let step = update.elapsed / PAUSED_FADE_SECONDS;
        let paused = if target > view.paused {
            (view.paused + step).min(target)
        } else {
            (view.paused - step).max(target)
        };
        if (paused - view.paused).abs() > f32::EPSILON {
            view.paused = paused;
            changed = true;
        }

        if changed {
            cx.notify();
        }
    }));

    // Draws the toast once, which also gives the panel its size.
    panel
        .tick(app)
        .inspect_err(|e| log::error!("Could not draw toast: {e:?}"))
        .ok()?;
    let width = panel.surface.logical_size().x;

    Some(OverlayWindowConfig {
        name: TOAST_NAME.clone(),
        default_state: OverlayWindowState {
            positioning,
            alpha: toast.params.opacity,
            transform: Affine3A::from_scale_rotation_translation(
                Vec3::ONE * width * DP_TO_METERS,
                spawn_rotation,
                spawn_point,
            ),
            ..OverlayWindowState::default()
        },
        lifetime: toast.params.timeout.is_finite().then(|| {
            OverlayLifetime::new(
                toast.params.timeout,
                fade_duration,
                toast.params.opacity,
                true,
            )
        }),
        global: true,
        z_order: Z_ORDER_TOAST,
        show_on_spawn: true,
        ..OverlayWindowConfig::from_backend(Box::new(panel))
    })
}
