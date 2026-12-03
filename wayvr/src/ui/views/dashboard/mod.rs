//! The dashboard: a fixed-size panel with a navigation rail, a top bar and
//! one page at a time.
//!
//! [`DashboardView`] is the shell. It owns the pages as entities and shows
//! the one that belongs to the selected tab; the audio settings are a side
//! sheet that the top bar's volume button opens. `overlays/dashboard.rs` is
//! the backend that connects it to the app.
//!
//! # How a page plugs in
//!
//! A page is a view in its own file here (`apps.rs` is the complete example),
//! created in [`DashboardView::new`] and drawn by [`DashboardView::page`].
//!
//! - **Data in.** A page holds copies of what it shows, in public fields or
//!   behind a setter. `overlays/dashboard.rs` has one `sync_<page>` function
//!   per page that fills them from the app state and calls `cx.notify()` only
//!   if something changed. All of them run when the dashboard is shown, when
//!   the app reports changed settings, and after [`resync`]. The ones listed
//!   in `sync_live` there also run once a second while the dashboard is
//!   visible, for data that changes on its own.
//! - **Changes out.** Event handlers call [`ui::post`](crate::ui::post) with a
//!   closure that gets the app state. `DashInterfaceLive` in
//!   `overlays/dashboard.rs` has the app-side operations (launching, config
//!   changes, closing, ...). A closure that changed something a page shows
//!   calls [`resync`].
//! - **Popups.** [`open_popup`] puts a view over the page area, under a bar
//!   with a back button and a title. Popups stack and the topmost is shown;
//!   [`close_popup`] closes it. [`confirm`] asks a yes/no question in a modal
//!   dialog and posts the given closure on yes.
//! - **Messages.** [`toast`] shows a short message at the bottom of the
//!   dashboard. Errors are reported the same way.
//! - **Texts and sounds.** [`tr`] for texts, `kit::sound` with [`SOUND_LAUNCH`] /
//!   [`SOUND_SAVE`] for sounds.
//!
//! [`open_popup`], [`close_popup`], [`confirm`], [`toast`] and [`resync`] only
//! queue a request, so they may be called from anywhere on the UI thread:
//! from a view, from a posted closure, from the backend. The shell applies
//! them before the next frame.

pub mod apps;
pub mod audio;
pub mod launcher;
pub mod settings;

use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    time::{Duration, Instant},
};

use gpui::{
    AnyView, AppContext, ClickEvent, Context, Entity, IntoElement, ParentElement, Render,
    SharedString, Styled, Window, div, prelude::FluentBuilder,
};
use gpui_kit_material::{
    icons::{Icon, Symbol},
    motion::{self, MotionToken},
    prelude::*,
};

use crate::{
    overlays::dashboard::DashInterfaceLive,
    state::AppState,
    ui::{
        self,
        kit::{TypeExt, control},
    },
};
use wlx_common::dash_interface::DashInterface;

pub use crate::ui::tr;

use apps::AppsPage;
use audio::AudioView;
use settings::SettingsPage;

/// The dashboard's size in logical pixels.
pub const PANEL_SIZE: [f32; 2] = [1280.0, 720.0];

/// Names of the audio samples the backend registers for the dashboard.
pub const SOUND_STARTUP: &str = "dash_startup";
pub const SOUND_LAUNCH: &str = "dash_launch";
pub const SOUND_SAVE: &str = "dash_save";

const TOAST_DURATION: Duration = Duration::from_millis(2500);

type AppAction = Box<dyn FnOnce(&mut AppState)>;

/// A yes/no question.
struct Confirm {
    title: SharedString,
    message: SharedString,
    on_yes: Option<AppAction>,
}

struct Popup {
    title: SharedString,
    view: AnyView,
}

enum Request {
    Toast(SharedString),
    OpenPopup(Popup),
    ClosePopup,
    Confirm(Confirm),
}

thread_local! {
    static REQUESTS: RefCell<Vec<Request>> = const { RefCell::new(Vec::new()) };
    static RESYNC: Cell<bool> = const { Cell::new(false) };
}

fn request(request: Request) {
    REQUESTS.with_borrow_mut(|q| q.push(request));
}

/// Shows a short message at the bottom of the dashboard. Messages that
/// arrive while one is shown wait for their turn.
pub fn toast(text: impl Into<SharedString>) {
    request(Request::Toast(text.into()));
}

/// Shows `view` over the page area, on top of the popups that are open.
pub fn open_popup(title: impl Into<SharedString>, view: impl Into<AnyView>) {
    request(Request::OpenPopup(Popup {
        title: title.into(),
        view: view.into(),
    }));
}

/// Closes the topmost popup.
pub fn close_popup() {
    request(Request::ClosePopup);
}

/// Asks a yes/no question in a modal dialog. `on_yes` runs with the app state
/// if the answer is yes.
pub fn confirm(
    title: impl Into<SharedString>,
    message: impl Into<SharedString>,
    on_yes: impl FnOnce(&mut AppState) + 'static,
) {
    request(Request::Confirm(Confirm {
        title: title.into(),
        message: message.into(),
        on_yes: Some(Box::new(on_yes)),
    }));
}

/// Asks the backend to copy the app state into the pages again.
pub fn resync() {
    RESYNC.set(true);
}

/// Whether [`resync`] was called since the last time this was.
pub fn take_resync() -> bool {
    RESYNC.replace(false)
}

/// Opens `url` with the desktop's handler.
#[allow(dead_code)] // no page has a link yet
pub fn open_url(url: &str) {
    match std::process::Command::new("xdg-open").arg(url).spawn() {
        Ok(_) => toast(format!("Opened URL: {url}")),
        Err(e) => toast(format!("Failed to launch command: {e}")),
    }
}

/// Starts a program and reports a failure as a toast.
pub fn run_command(program: &str, args: &[&str]) {
    if let Err(e) = std::process::Command::new(program).args(args).spawn() {
        toast(format!("Failed to launch command: {e}"));
    }
}

fn is_exec_installed(exec: &str) -> bool {
    std::process::Command::new("sh")
        .arg("-c")
        .arg(format!("command -v {exec}"))
        .output()
        .is_ok_and(|out| out.status.success())
}

#[derive(Clone, Copy)]
enum PowerAction {
    Suspend,
    Poweroff,
}

/// Suspends or powers off through systemd or elogind.
fn power(action: PowerAction) {
    let verb = match action {
        PowerAction::Suspend => "suspend",
        PowerAction::Poweroff => "poweroff",
    };
    for cmd in ["systemctl", "loginctl"] {
        if is_exec_installed(cmd) {
            run_command(cmd, &[verb]);
            return;
        }
    }
    toast(tr("POWER_OPTIONS.NOT_SUPPORTED"));
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Apps,
    Settings,
}

impl Tab {
    const fn value(self) -> &'static str {
        match self {
            Self::Apps => "apps",
            Self::Settings => "settings",
        }
    }

    const fn title_key(self) -> &'static str {
        match self {
            Self::Apps => "APPLICATIONS",
            Self::Settings => "SETTINGS",
        }
    }

    const fn symbol(self) -> Symbol {
        match self {
            Self::Apps => Symbol::APPS,
            Self::Settings => Symbol::SETTINGS,
        }
    }
}

const TABS: [Tab; 2] = [Tab::Apps, Tab::Settings];

pub struct DashboardView {
    pub apps: Entity<AppsPage>,
    pub settings: Entity<SettingsPage>,
    pub audio: Entity<AudioView>,
    /// The time shown in the top bar.
    pub clock: SharedString,
    /// Whether the dashboard hides what is behind it completely.
    pub opaque: bool,

    tab: Tab,
    destinations: Vec<NavItem>,
    popups: Vec<Popup>,
    /// Counts opened popups, so that each one animates in once.
    popup_serial: usize,
    dialog: Option<Confirm>,
    dialog_open: bool,
    audio_open: bool,
    power_open: bool,
    toast: SharedString,
    toast_until: Option<Instant>,
    toast_queue: VecDeque<SharedString>,
}

/// The role the rail paints its container with. Nothing else in the rail
/// uses it.
const RAIL_CONTAINER: ColorRole = ColorRole::SURFACE_DIM;

impl DashboardView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            apps: cx.new(|_| AppsPage::new()),
            settings: cx.new(SettingsPage::new),
            audio: cx.new(AudioView::new),
            clock: SharedString::default(),
            opaque: true,
            tab: Tab::Apps,
            destinations: TABS
                .iter()
                .map(|tab| {
                    NavItem::new(
                        tab.value(),
                        tr(tab.title_key()),
                        NavIcon::symbol(tab.symbol()),
                    )
                })
                .collect(),
            popups: Vec::new(),
            popup_serial: 0,
            dialog: None,
            dialog_open: false,
            audio_open: false,
            power_open: false,
            toast: SharedString::default(),
            toast_until: None,
            toast_queue: VecDeque::new(),
        }
    }

    /// Whether the audio settings are on screen.
    pub const fn audio_open(&self) -> bool {
        self.audio_open
    }

    pub fn set_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if self.tab != tab {
            self.tab = tab;
            self.popups.clear();
            cx.notify();
        }
    }

    pub fn set_audio_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.audio_open != open {
            self.audio_open = open;
            if open {
                resync();
            }
            cx.notify();
        }
    }

    /// Applies what was asked for with [`toast`], [`open_popup`],
    /// [`close_popup`] and [`confirm`], and lets toasts time out. The backend
    /// calls this before every frame.
    pub fn pump(&mut self, cx: &mut Context<Self>) {
        let requests = REQUESTS.with_borrow_mut(std::mem::take);
        let mut changed = !requests.is_empty();
        for request in requests {
            match request {
                Request::Toast(text) => self.toast_queue.push_back(text),
                Request::OpenPopup(popup) => {
                    self.popup_serial += 1;
                    self.popups.push(popup);
                }
                Request::ClosePopup => {
                    self.popups.pop();
                }
                Request::Confirm(confirm) => {
                    self.dialog = Some(confirm);
                    self.dialog_open = true;
                }
            }
        }

        let now = Instant::now();
        if self.toast_until.is_none_or(|until| now >= until) {
            if let Some(text) = self.toast_queue.pop_front() {
                self.toast = text;
                self.toast_until = Some(now + TOAST_DURATION);
                changed = true;
            } else if self.toast_until.take().is_some() {
                changed = true;
            }
        }

        if changed {
            cx.notify();
        }
    }

    fn answer(&mut self, yes: bool, cx: &mut Context<Self>) {
        self.dialog_open = false;
        if yes && let Some(on_yes) = self.dialog.as_mut().and_then(|d| d.on_yes.take()) {
            ui::post(on_yes);
        }
        cx.notify();
    }

    fn render_rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let rail = NavigationRail::new("rail", tr("DEFINITIONS.DASHBOARD"))
            .container(RAIL_CONTAINER)
            .alignment(RailAlignment::Middle)
            .items(self.destinations.iter().cloned())
            .selected(self.tab.value())
            .on_change(cx.listener(|this, value: &SharedString, _, cx| {
                if let Some(tab) = TABS.iter().find(|t| t.value() == value.as_ref()) {
                    this.set_tab(*tab, cx);
                }
            }));
        // The rail sits on the panel's own background. It can only be given
        // an opaque role, which would cover the panel's round corners and,
        // without the opaque background, stand out as a darker band, so the
        // role it is given is made transparent for it alone.
        let mut clear = gpui_kit_material::theme::scheme().get(RAIL_CONTAINER);
        clear.a = 0.;
        Scope::new("rail-scope")
            .scheme(gpui_kit_material::theme::scheme().with_role(RAIL_CONTAINER, clear))
            .child(rail)
    }

    fn render_power(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let icon = |symbol: Symbol| symbol.icon().component().size(rem(20.));
        let ask = |action: PowerAction, title: &'static str, message: &'static str| {
            move |_: &ClickEvent, _: &mut Window, _: &mut gpui::App| {
                confirm(tr(title), tr(message), move |_| power(action));
            }
        };
        let menu = MaterialMenu::new("power-menu")
            .group(
                MenuGroup::new().items([
                    MaterialMenuItem::new(tr("APP_SETTINGS.RESTART_WAYVR"))
                        .leading(icon(Symbol::REFRESH))
                        .on_click(|_, _, _| ui::post(|app| DashInterfaceLive::new().restart(app))),
                    MaterialMenuItem::new(tr("APP_SETTINGS.CLOSE_WAYVR"))
                        .leading(icon(Symbol::CLOSE))
                        .on_click(|_, _, _| ui::post(|app| DashInterfaceLive::new().close(app))),
                ]),
            )
            .group(
                MenuGroup::new().items([
                    MaterialMenuItem::new(tr("POWER_OPTIONS.SUSPEND"))
                        .leading(icon(Symbol::BEDTIME))
                        .on_click(ask(
                            PowerAction::Suspend,
                            "POWER_OPTIONS.SUSPEND",
                            "POWER_OPTIONS.SUSPEND_ARE_YOU_SURE",
                        )),
                    MaterialMenuItem::new(tr("POWER_OPTIONS.SHUTDOWN"))
                        .leading(icon(Symbol::POWER_SETTINGS_NEW))
                        .on_click(ask(
                            PowerAction::Poweroff,
                            "POWER_OPTIONS.SHUTDOWN",
                            "POWER_OPTIONS.SHUTDOWN_ARE_YOU_SURE",
                        )),
                ]),
            );
        let trigger = IconButton::new(
            "power",
            Symbol::POWER_SETTINGS_NEW,
            tr("POWER_OPTIONS.TITLE"),
        )
        .button_size(ButtonSize::Medium);
        MenuPopup::new("power-popup", trigger, menu)
            .open(self.power_open)
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                this.power_open = *open;
                cx.notify();
            }))
    }

    fn render_top_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(rem(4.))
            .h(rem(64.))
            .pl(rem(8.))
            .pr(rem(12.))
            .child(
                Icon::from(self.tab.symbol())
                    .size(rem(24.))
                    .color(color(ColorRole::ON_SURFACE_VARIANT)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .pl(rem(8.))
                    .type_role(TypeRole::TitleLarge)
                    .child(tr(self.tab.title_key())),
            )
            .child(
                div()
                    .px(rem(12.))
                    .type_role(TypeRole::TitleMedium)
                    .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                    .child(self.clock.clone()),
            )
            .child(control(
                "c-audio",
                tr("AUDIO.VOLUME"),
                IconButton::new("audio", Symbol::VOLUME_UP, tr("AUDIO.VOLUME"))
                    .button_size(ButtonSize::Medium)
                    .toggle(true)
                    .selected(self.audio_open)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.set_audio_open(!this.audio_open, cx);
                    })),
            ))
            .child(control(
                "c-power",
                tr("POWER_OPTIONS.TITLE"),
                self.render_power(cx),
            ))
            .child(control(
                "c-close",
                tr("CLOSE_WINDOW"),
                IconButton::new("close", Symbol::CLOSE, tr("CLOSE_WINDOW"))
                    .variant(IconButtonVariant::Tonal)
                    .button_size(ButtonSize::Medium)
                    .on_click(|_, _, _| {
                        ui::post(|app| DashInterfaceLive::new().toggle_dashboard(app));
                    }),
            ))
    }

    /// The view of the selected tab.
    fn page(&self) -> AnyView {
        match self.tab {
            Tab::Apps => self.apps.clone().into(),
            Tab::Settings => self.settings.clone().into(),
        }
    }

    /// A popup in place of the page: a bar with a back button and the
    /// popup's title, and the popup's view below it.
    fn render_popup(&self, popup: &Popup) -> impl IntoElement {
        let body = div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(rem(8.))
                    .h(rem(56.))
                    .px(rem(8.))
                    .child(control(
                        "c-popup-back",
                        "",
                        IconButton::new("popup-back", Symbol::ARROW_BACK, tr("CLOSE_WINDOW"))
                            .button_size(ButtonSize::Medium)
                            .on_click(|_, _, _| close_popup()),
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .type_role(TypeRole::TitleLarge)
                            .child(popup.title.clone()),
                    ),
            )
            .child(div().flex_1().min_h_0().child(popup.view.clone()));
        motion::page_enter(("popup-enter", self.popup_serial), body)
    }

    fn render_dialog(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let (title, message) = self
            .dialog
            .as_ref()
            .map_or_else(Default::default, |d| (d.title.clone(), d.message.clone()));
        MaterialDialog::new("confirm")
            .modal(self.dialog_open)
            .contained(true)
            .headline(title)
            .supporting_text(message)
            .action(
                material_button("confirm-no", ButtonVariant::Text)
                    .button_size(ButtonSize::Medium)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.answer(false, cx)))
                    .child(tr("NO")),
            )
            .action(
                material_button("confirm-yes", ButtonVariant::Tonal)
                    .button_size(ButtonSize::Medium)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.answer(true, cx)))
                    .child(tr("YES")),
            )
            .on_dismiss(move |_, cx| view.update(cx, |this, cx| this.answer(false, cx)))
    }

    fn render_audio(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        MaterialSideSheet::new("audio-sheet")
            .open(self.audio_open)
            .modal(true)
            .edge(SideSheetEdge::End)
            .width(rem(420.))
            .headline(tr("AUDIO.SETTINGS"))
            .close_button(tr("CLOSE_WINDOW"))
            .contained(true)
            .child(self.audio.clone())
            .on_dismiss(move |_, cx| view.update(cx, |this, cx| this.set_audio_open(false, cx)))
    }
}

impl Render for DashboardView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Without an opaque background the panel lets a little of what is
        // behind it through: more around the page, less through the page,
        // whose tone is laid over the panel's.
        let mut background = color(ColorRole::SURFACE_CONTAINER);
        let mut page_background = color(ColorRole::SURFACE);
        if !self.opaque {
            background.a = 0.87;
            page_background.a = 0.5;
        }
        // The panel's corners are round and what is drawn over it is not:
        // dialogs, sheets and their scrims stay inside the largest rectangle
        // that does not reach into the corners. The frame this leaves around
        // a scrim is dimmed with it by a border in the panel's own shape.
        let overlay_inset = (RADIUS_EXTRA_LARGE * (1. - std::f32::consts::FRAC_1_SQRT_2)).ceil();
        let modal = self.dialog_open || self.audio_open;
        let dim = motion::token_value(
            "modal-dim",
            if modal { 1. } else { 0. },
            MotionToken::DefaultEffects,
            window,
            cx,
        )
        .clamp(0., 1.);
        let mut scrim = color(ColorRole::SCRIM);
        scrim.a = SCRIM_OPACITY * dim;
        div()
            .size_full()
            .relative()
            .flex()
            .rounded(RADIUS_EXTRA_LARGE)
            .bg(background)
            .text_color(color(ColorRole::ON_SURFACE))
            .child(self.render_rail(cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(self.render_top_bar(cx))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .mr(rem(12.))
                            .mb(rem(12.))
                            .overflow_hidden()
                            .rounded(RADIUS_LARGE_INCREASED)
                            .bg(page_background)
                            .map(|this| match self.popups.last() {
                                Some(popup) => this.child(self.render_popup(popup)),
                                None => this.child(self.page()),
                            }),
                    ),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom(rem(24.))
                    .flex()
                    .justify_center()
                    .child(
                        Snackbar::new("toast", self.toast.clone()).open(self.toast_until.is_some()),
                    ),
            )
            .when(dim > 0., |this| {
                this.child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(RADIUS_EXTRA_LARGE)
                        .border(overlay_inset)
                        .border_color(scrim),
                )
            })
            .child(
                div()
                    .absolute()
                    .inset(overlay_inset)
                    .child(self.render_audio(cx))
                    .child(self.render_dialog(cx)),
            )
    }
}

/// Draws the dashboard with sample content.
pub fn snapshot(dir: &std::path::Path) -> anyhow::Result<()> {
    use crate::ui::{panel::Sizing, snapshot::Shot};
    use glam::vec2;

    use crate::{backend::input::PointerMode, subsystem::hid::WheelDelta};

    fn pump(shot: &Shot<DashboardView>) {
        let view = shot.view.clone();
        ui::with_app(|cx| view.update(cx, DashboardView::pump));
    }

    fn open() -> anyhow::Result<Shot<DashboardView>> {
        let shot = Shot::open(Sizing::Fixed(PANEL_SIZE), |_, cx| {
            let mut view = DashboardView::new(cx);
            view.clock = "14:52".into();
            // `WAYVR_UI_SNAPSHOT_TRANSLUCENT` draws every shot the way a
            // dashboard without the opaque background setting looks.
            view.opaque = std::env::var_os("WAYVR_UI_SNAPSHOT_TRANSLUCENT").is_none();
            view
        })?;
        let view = shot.view.clone();
        ui::with_app(|cx| {
            let apps = view.read(cx).apps.clone();
            apps.update(cx, apps::sample);
            let audio = view.read(cx).audio.clone();
            audio.update(cx, audio::sample);
            let settings = view.read(cx).settings.clone();
            settings.update(cx, settings::sample);
        });
        Ok(shot)
    }

    fn click(shot: &mut Shot<DashboardView>, x: f32, y: f32) {
        let uv = vec2(x / PANEL_SIZE[0], y / PANEL_SIZE[1]);
        shot.surface.hover(0, uv);
        shot.settle(2);
        shot.surface.button(0, uv, PointerMode::Left, true);
        shot.settle(2);
        shot.surface.button(0, uv, PointerMode::Left, false);
        shot.settle(2);
        pump(shot);
    }

    // The Apps tab, then scrolled down, then with one category selected.
    let mut shot = open()?;
    shot.save(dir, "dash-apps")?;
    let middle = vec2(0.5, 0.5);
    for _ in 0..12 {
        shot.surface.scroll(middle, WheelDelta { x: 0.0, y: -20.0 });
        shot.settle(1);
    }
    shot.surface.hover(0, vec2(0.25, 0.5));
    shot.save(dir, "dash-apps-scrolled")?;
    shot.surface.leave(0);
    for _ in 0..12 {
        shot.surface.scroll(middle, WheelDelta { x: 0.0, y: 20.0 });
        shot.settle(1);
    }
    click(&mut shot, 300.0, 96.0);
    shot.surface.leave(0);
    shot.save(dir, "dash-apps-filter")?;
    click(&mut shot, 160.0, 96.0);

    // A click on the first pinned app opens the launcher.
    click(&mut shot, 180.0, 230.0);
    shot.surface.leave(0);
    shot.save(dir, "dash-launcher")?;
    close_popup();
    toast("Application started");
    pump(&shot);
    shot.save(dir, "dash-toast")?;

    // The power menu.
    click(&mut shot, 1184.0, 32.0);
    shot.save(dir, "dash-power")?;
    drop(shot);

    // The question behind "Shut down", on a dashboard that is not opaque.
    let mut shot = open()?;
    let view = shot.view.clone();
    ui::with_app(|cx| view.update(cx, |view, _| view.opaque = false));
    confirm(
        tr("POWER_OPTIONS.SHUTDOWN"),
        tr("POWER_OPTIONS.SHUTDOWN_ARE_YOU_SURE"),
        |_| {},
    );
    pump(&shot);
    shot.save(dir, "dash-dialog")?;
    drop(shot);

    // The placeholders: the Settings tab through its rail item, and the
    // audio settings through the volume button.
    let mut shot = open()?;
    click(&mut shot, 48.0, 400.0);
    shot.surface.leave(0);
    shot.save(dir, "dash-settings")?;
    click(&mut shot, 1136.0, 32.0);
    shot.save(dir, "dash-audio-speakers")?;
    // The first speakers muted and turned down, then the list scrolled.
    click(&mut shot, 900.0, 239.0);
    let on_slider = |x: f32| vec2(x / PANEL_SIZE[0], 239.0 / PANEL_SIZE[1]);
    shot.surface.hover(0, on_slider(1080.0));
    shot.settle(2);
    shot.surface
        .button(0, on_slider(1080.0), PointerMode::Left, true);
    shot.settle(2);
    shot.surface.hover(0, on_slider(1000.0));
    shot.settle(2);
    shot.surface
        .button(0, on_slider(1000.0), PointerMode::Left, false);
    shot.settle(2);
    shot.surface.leave(0);
    shot.save(dir, "dash-audio-speakers-adjusted")?;
    for _ in 0..6 {
        shot.surface
            .scroll(vec2(0.83, 0.6), WheelDelta { x: 0.0, y: -20.0 });
        shot.settle(1);
    }
    shot.surface.leave(0);
    shot.save(dir, "dash-audio-speakers-scrolled")?;
    // The audio settings' other tabs, and the profiles of the first card.
    click(&mut shot, 1061.0, 108.0);
    shot.surface.leave(0);
    shot.save(dir, "dash-audio-microphones")?;
    click(&mut shot, 1201.0, 108.0);
    shot.surface.leave(0);
    shot.save(dir, "dash-audio-cards")?;
    click(&mut shot, 1061.0, 190.0);
    shot.surface.leave(0);
    shot.save(dir, "dash-audio-profiles")?;
    drop(shot);

    // The Settings tab: each category through its entry on the left, and
    // some of what the rows do.
    let mut shot = open()?;
    click(&mut shot, 48.0, 400.0);
    let category = |shot: &mut Shot<DashboardView>, ix: usize| {
        click(shot, 240.0, 102.0 + 54.0 * ix as f32);
        shot.surface.leave(0);
    };
    let drag = |shot: &mut Shot<DashboardView>, from: f32, to: f32, y: f32| {
        let at = |x: f32| vec2(x / PANEL_SIZE[0], y / PANEL_SIZE[1]);
        shot.surface.hover(0, at(from));
        shot.settle(2);
        shot.surface.button(0, at(from), PointerMode::Left, true);
        shot.settle(2);
        shot.surface.hover(0, at(to));
        shot.settle(2);
        shot.surface.button(0, at(to), PointerMode::Left, false);
        shot.settle(2);
        shot.surface.leave(0);
    };
    // General: a switch turned on by its knob, one turned off by its label,
    // then the menu of the language.
    category(&mut shot, 0);
    click(&mut shot, 1201.0, 218.0);
    click(&mut shot, 450.0, 285.0);
    shot.surface.leave(0);
    shot.save(dir, "dash-settings-general")?;
    click(&mut shot, 1160.0, 149.0);
    shot.surface.leave(0);
    shot.save(dir, "dash-settings-general-menu")?;
    click(&mut shot, 1160.0, 149.0);
    // Appearance: another accent picked.
    category(&mut shot, 1);
    click(&mut shot, 790.0, 370.0);
    shot.surface.leave(0);
    shot.save(dir, "dash-settings-appearance")?;
    // Controls: the pointer smoothing dragged up.
    category(&mut shot, 2);
    drag(&mut shot, 1027.0, 1133.0, 220.0);
    shot.save(dir, "dash-settings-controls")?;
    // Overlays: the top, the keyboard layout editor, the time zones, and
    // the rest of the list.
    category(&mut shot, 3);
    shot.save(dir, "dash-settings-overlays")?;
    click(&mut shot, 420.0, 300.0);
    shot.surface.leave(0);
    shot.save(dir, "dash-settings-keyboard-layouts")?;
    close_popup();
    pump(&shot);
    click(&mut shot, 1013.0, 612.0);
    shot.surface.leave(0);
    shot.save(dir, "dash-settings-timezone-regions")?;
    click(&mut shot, 400.0, 150.0);
    shot.surface.leave(0);
    shot.save(dir, "dash-settings-timezone-cities")?;
    close_popup();
    pump(&shot);
    for _ in 0..40 {
        shot.surface
            .scroll(vec2(0.6, 0.6), WheelDelta { x: 0.0, y: -20.0 });
        shot.settle(1);
    }
    shot.surface.leave(0);
    shot.save(dir, "dash-settings-overlays-scrolled")?;
    for (ix, name) in ["hid", "misc", "autostart", "troubleshooting"]
        .into_iter()
        .enumerate()
    {
        category(&mut shot, ix + 4);
        if name == "misc" {
            // Another way to capture screens picked from the listed ones.
            click(&mut shot, 667.0, 677.0);
            shot.surface.leave(0);
        }
        shot.save(dir, &format!("dash-settings-{name}"))?;
    }
    // A click on a remedy asks before it does anything.
    click(&mut shot, 800.0, 290.0);
    shot.surface.leave(0);
    shot.save(dir, "dash-settings-confirm")?;
    Ok(())
}
