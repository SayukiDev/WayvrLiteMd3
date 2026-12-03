//! The overlay UI, drawn with GPUI and Material 3 components.
//!
//! GPUI runs on the main thread next to the overlay loop. [`run`] starts it
//! and then calls the overlay loop, which calls [`pump`] once per frame.
//! Views never see [`AppState`]: a panel copies what a view shows into it
//! before each frame, and a view asks for changes with [`post`].
//!
//! How a panel is put together (the watch is the smallest complete example,
//! in `views/watch.rs` and `overlays/watch.rs`):
//!
//! - The view is a plain struct with public fields and a `Render` impl. It
//!   holds copies of what it shows and nothing from the app state.
//! - [`panel::UiPanel`] is the overlay backend. Its `on_tick` runs before
//!   every frame and its `on_notify` on overlay events; both get the view and
//!   the app state, change the view's fields and call `cx.notify()` if
//!   something visible changed. A view that is not notified is not redrawn,
//!   and a panel that is not redrawn costs nothing.
//! - Event handlers in a view call [`post`] with a closure that gets the app
//!   state. It runs right after the event has been handled.
//! - [`panel::UiSurface`] is the part of a panel without the backend, for
//!   backends that draw a view on top of something else.
//! - Sizes are Material's density-independent pixels (`rem(px)`), colours
//!   are roles (`color(ColorRole::..)`), text comes from [`tr`].
//! - Opening or dropping a panel, [`with_app`] and `UiPanel::update` borrow
//!   the GPUI app, so none of them may be used from inside a view or from
//!   `on_tick`/`on_notify`. [`post`] a closure instead.

pub mod kit;
pub mod panel;
pub mod platform;
pub mod snapshot;
pub mod theme;
pub mod views;

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use gpui::{App, AsyncApp, SharedString};
use wgui::globals::WguiGlobals;

use crate::state::AppState;
use platform::VrPlatform;

type Posted = Box<dyn FnOnce(&mut AppState)>;

/// Audio samples for pointing at, pressing and releasing a control.
pub const SOUND_HOVER: &str = "wgui_mouse_enter";
pub const SOUND_PRESS: &str = "wgui_button_press";
pub const SOUND_RELEASE: &str = "wgui_button_release";

thread_local! {
    static APP: RefCell<Option<AsyncApp>> = const { RefCell::new(None) };
    static PLATFORM: RefCell<Option<Rc<VrPlatform>>> = const { RefCell::new(None) };
    static POSTED: RefCell<Vec<Posted>> = const { RefCell::new(Vec::new()) };
    static HAPTIC: Cell<bool> = const { Cell::new(false) };
    static HOVER_SOUND: Cell<bool> = const { Cell::new(false) };
    static GLOBALS: RefCell<Option<WguiGlobals>> = const { RefCell::new(None) };
}

#[derive(rust_embed::Embed)]
#[folder = "src/assets/"]
struct EmbeddedAssets;

impl gpui::AssetSource for EmbeddedAssets {
    fn load(&self, path: &str) -> gpui::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        Ok(Self::get(path).map(|f| f.data))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(Self::iter()
            .filter(|p| p.starts_with(path))
            .map(|p| SharedString::from(p.to_string()))
            .collect())
    }
}

/// Starts GPUI on this thread and runs `main_loop` inside it. Returns when
/// `main_loop` does.
pub fn run(main_loop: impl FnOnce() + 'static) {
    let platform = VrPlatform::new(Box::new(main_loop));
    PLATFORM.with_borrow_mut(|p| *p = Some(platform.clone()));
    gpui::Application::with_platform(platform)
        .with_assets(gpui_kit_material::icons::Assets::with(EmbeddedAssets))
        .run(|cx| {
            gpui_kit::init(cx);
            gpui_kit_material::init(cx);
            theme::init(cx);
            APP.with_borrow_mut(|a| *a = Some(cx.to_async()));
        });
    APP.with_borrow_mut(|a| *a = None);
    PLATFORM.with_borrow_mut(|p| *p = None);
}

/// Runs `f` with the GPUI app. Must not be called from inside a view.
pub fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> R {
    let app = APP
        .with_borrow(Clone::clone)
        .expect("the UI is used outside of ui::run");
    app.update(f)
}

/// Like [`with_app`], but does nothing once the UI has shut down.
pub fn try_with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    let app = APP.with_borrow(Clone::clone)?;
    Some(app.update(f))
}

/// Runs the GPUI tasks that are waiting for the main thread.
pub fn pump() {
    let platform = PLATFORM.with_borrow(Clone::clone);
    if let Some(platform) = platform {
        platform.dispatcher.drain_main();
    }
}

/// Asks for `f` to run with the app state. Called by views, whose event
/// handlers run without access to it.
pub fn post(f: impl FnOnce(&mut AppState) + 'static) {
    POSTED.with_borrow_mut(|q| q.push(Box::new(f)));
}

/// Runs what views have posted, and plays the sound for a control that the
/// pointer has just reached.
pub fn drain(app: &mut AppState) {
    loop {
        let posted = POSTED.with_borrow_mut(std::mem::take);
        if posted.is_empty() {
            break;
        }
        for f in posted {
            f(app);
        }
    }
    if HOVER_SOUND.replace(false) {
        app.audio.play_sample(SOUND_HOVER);
    }
}

/// Says that the pointer has reached a control: a short pulse on the
/// controller that is pointing at the UI, and a sound.
pub fn haptic() {
    HAPTIC.set(true);
    HOVER_SOUND.set(true);
}

pub(crate) fn take_haptic() -> bool {
    HAPTIC.replace(false)
}

pub fn set_globals(globals: WguiGlobals) {
    GLOBALS.with_borrow_mut(|g| *g = Some(globals));
}

/// The text for a translation key in the current language.
pub fn tr(key: &str) -> SharedString {
    GLOBALS.with_borrow(|g| match g {
        Some(g) => SharedString::from(g.i18n().translate(key).to_string()),
        None => SharedString::from(key.to_string()),
    })
}
