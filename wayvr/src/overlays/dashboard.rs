use std::{
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

use chrono::Timelike;
use glam::{Affine2, Affine3A, vec3};
use gpui::{Context, SharedString};
use wayvr_ipc::{
    packet_client::WvrProcessLaunchParams,
    packet_server::{WvrProcess, WvrProcessHandle, WvrWindow, WvrWindowHandle},
};
use wlx_common::{
    audio::AudioSample,
    config::{AppCompositorMode, AppPosMode, DefaultPositioning},
    dash_interface::{self, ConfigChangeKind, DashBackendTask, DashInterface},
    overlays::{BackendAttrib, BackendAttribValue},
    windowing::{OverlayWindowState, Positioning},
};

use crate::{
    RESTART, RUNNING,
    backend::{
        input::{HoverResult, PointerHit},
        task::{GlobalChange, OverlayTask, TaskType, ToggleMode},
        wayvr::{
            process::{KillSignal, ProcessHandle},
            window::WindowHandle,
        },
    },
    config::{none_if_0, save_settings},
    state::AppState,
    subsystem::hid::WheelDelta,
    ui::{
        panel::{Sizing, UiPanel},
        views::dashboard::{
            self as view, DashboardView,
            apps::{AppEntry, AppsPage, LaunchDefaults},
            audio::AudioView,
            settings::{SettingsData, SettingsPage},
        },
    },
    windowing::{
        OverlaySelector, Z_ORDER_DASHBOARD,
        backend::{
            FrameMeta, OverlayBackend, OverlayEventData, OverlayLifetimeUpdate, RenderResources,
            ShouldRender,
        },
        window::{OverlayCategory, OverlayWindowConfig},
    },
};

pub const DASH_NAME: &str = "Dashboard";

/// How often the things that change on their own are looked at again.
const LIVE_INTERVAL: Duration = Duration::from_secs(1);

/// The dashboard's overlay backend: the panel that draws [`DashboardView`],
/// and saving of changed settings when the dashboard is hidden.
struct DashPanel {
    panel: UiPanel<DashboardView>,
}

impl OverlayBackend for DashPanel {
    fn init(&mut self, app: &mut AppState) -> anyhow::Result<()> {
        self.panel.init(app)
    }

    fn pause(&mut self, app: &mut AppState) -> anyhow::Result<()> {
        if app.session.config_dirty {
            save_settings(&app.session.config)?;
            app.session.config_dirty = false;
        }
        self.panel.pause(app)
    }

    fn resume(&mut self, app: &mut AppState) -> anyhow::Result<()> {
        // What the pages show may be out of date after being hidden.
        view::resync();
        self.panel.resume(app)
    }

    fn on_lifetime_update(&mut self, update: OverlayLifetimeUpdate) {
        self.panel.on_lifetime_update(update);
    }

    fn should_render(&mut self, app: &mut AppState) -> anyhow::Result<ShouldRender> {
        self.panel.should_render(app)
    }

    fn render(&mut self, app: &mut AppState, rdr: &mut RenderResources) -> anyhow::Result<()> {
        self.panel.render(app, rdr)
    }

    fn frame_meta(&mut self) -> Option<FrameMeta> {
        self.panel.frame_meta()
    }

    fn notify(&mut self, app: &mut AppState, data: OverlayEventData) -> anyhow::Result<()> {
        self.panel.notify(app, data)
    }

    fn on_hover(&mut self, app: &mut AppState, hit: &PointerHit) -> HoverResult {
        self.panel.on_hover(app, hit)
    }

    fn on_left(&mut self, app: &mut AppState, pointer: usize) {
        self.panel.on_left(app, pointer);
    }

    fn on_pointer(&mut self, app: &mut AppState, hit: &PointerHit, pressed: bool) {
        self.panel.on_pointer(app, hit, pressed);
    }

    fn on_scroll(&mut self, app: &mut AppState, hit: &PointerHit, delta: WheelDelta) {
        self.panel.on_scroll(app, hit, delta);
    }

    fn get_interaction_transform(&mut self) -> Option<Affine2> {
        self.panel.get_interaction_transform()
    }

    fn get_attrib(&self, attrib: BackendAttrib) -> Option<BackendAttribValue> {
        self.panel.get_attrib(attrib)
    }

    fn set_attrib(&mut self, app: &mut AppState, value: BackendAttribValue) -> bool {
        self.panel.set_attrib(app, value)
    }
}

fn clock(app: &AppState) -> SharedString {
    let now = chrono::Local::now();
    let (hours, minutes) = (now.hour(), now.minute());
    if app.session.config.clock_12h {
        let hours_ampm = (hours + 11) % 12 + 1;
        let suffix = if hours >= 12 { "PM" } else { "AM" };
        format!("{hours_ampm:02}:{minutes:02} {suffix}").into()
    } else {
        format!("{hours:02}:{minutes:02}").into()
    }
}

/// Copies what the shell itself shows.
fn sync_shell(view: &mut DashboardView, cx: &mut Context<DashboardView>, app: &mut AppState) {
    let clock = clock(app);
    let opaque = app.session.config.opaque_background;
    if view.clock != clock || view.opaque != opaque {
        view.clock = clock;
        view.opaque = opaque;
        cx.notify();
    }
}

/// Copies the installed and the pinned applications into the Apps tab.
fn sync_apps(page: &mut AppsPage, cx: &mut Context<AppsPage>, app: &mut AppState) {
    let entries: Vec<AppEntry> = app
        .desktop_finder
        .find_entries()
        .into_values()
        .map(AppEntry::new)
        .collect();

    let config = &mut app.session.config;
    // A pin whose application was uninstalled is dropped. Not when nothing
    // was found at all, which is a failed scan rather than an empty system.
    if !entries.is_empty() {
        config
            .pinned_apps
            .retain(|pin| entries.iter().any(|e| *e.app_id() == *pin.app_id));
    }

    let defaults = LaunchDefaults {
        compositor: if config.xwayland_by_default {
            AppCompositorMode::Cage
        } else {
            AppCompositorMode::Native
        },
        pos: match config.default_positioning {
            DefaultPositioning::Floating => AppPosMode::Floating,
            DefaultPositioning::Anchored => AppPosMode::Anchored,
            DefaultPositioning::Static => AppPosMode::Static,
        },
    };
    page.set_apps(entries, config.pinned_apps.clone(), defaults, cx);
}

/// Copies what the Settings tab shows.
fn sync_settings(page: &mut SettingsPage, cx: &mut Context<SettingsPage>, app: &mut AppState) {
    let version = DashInterfaceLive::new().get_version_string(app);
    let desktop = app.feats.desktop_backend;
    let data = SettingsData::read(&mut app.session.config, desktop, version);
    page.set_data(data, cx);
}

/// Brings what the audio settings show up to date. They show nothing from
/// the app state: the view reads the devices itself, off this thread, and
/// this only asks it to.
fn sync_audio(page: &mut AudioView, cx: &mut Context<AudioView>, _app: &mut AppState) {
    page.refresh(cx);
}

/// Copies everything the dashboard shows. Runs when the dashboard is shown,
/// when settings changed and when a view asked for it with `resync`.
fn sync(view: &mut DashboardView, cx: &mut Context<DashboardView>, app: &mut AppState) {
    sync_shell(view, cx, app);
    view.apps
        .clone()
        .update(cx, |page, cx| sync_apps(page, cx, app));
    view.settings
        .clone()
        .update(cx, |page, cx| sync_settings(page, cx, app));
    // The audio settings are only read while they are on screen. Opening
    // them asks for a resync.
    if view.audio_open() {
        view.audio
            .clone()
            .update(cx, |page, cx| sync_audio(page, cx, app));
    }
}

/// Copies what changes without anyone asking for it. Runs once per
/// [`LIVE_INTERVAL`] while the dashboard is visible.
fn sync_live(view: &mut DashboardView, cx: &mut Context<DashboardView>, app: &mut AppState) {
    sync_shell(view, cx, app);
    if view.audio_open() {
        view.audio
            .clone()
            .update(cx, |page, cx| sync_audio(page, cx, app));
    }
}

/// Makes the dashboard's sounds playable by name. A file in the config
/// folder replaces the built-in one.
fn register_sounds(app: &mut AppState) -> anyhow::Result<()> {
    let sounds: [(&str, &str, &[u8]); 3] = [
        (
            view::SOUND_STARTUP,
            "sound/startup.mp3",
            include_bytes!("../assets/sound/startup.mp3"),
        ),
        (
            view::SOUND_LAUNCH,
            "sound/app_start.mp3",
            include_bytes!("../assets/sound/app_start.mp3"),
        ),
        (
            view::SOUND_SAVE,
            "sound/save.mp3",
            include_bytes!("../assets/sound/save.mp3"),
        ),
    ];
    for (name, path, default) in sounds {
        let bytes = AudioSample::bytes_from_config_or_default(path, default);
        app.audio
            .register_sample(name, AudioSample::from_mp3(&bytes)?)?;
    }
    Ok(())
}

pub fn create_dash_frontend(app: &mut AppState) -> anyhow::Result<OverlayWindowConfig> {
    register_sounds(app)?;

    let mut panel = UiPanel::new(Sizing::Fixed(view::PANEL_SIZE), |_, cx| {
        DashboardView::new(cx)
    })?;

    let mut next_live = Instant::now();
    panel.on_tick = Some(Box::new(move |view, cx, app| {
        if view::take_resync() {
            sync(view, cx, app);
        }
        let now = Instant::now();
        if now >= next_live {
            next_live = now + LIVE_INTERVAL;
            sync_live(view, cx, app);
        }
        view.pump(cx);
    }));

    panel.on_notify = Some(Box::new(|_, _, _, event| {
        if matches!(event, OverlayEventData::SettingsChanged) {
            view::resync();
        }
        Ok(())
    }));

    view::resync();
    app.audio.play_sample(view::SOUND_STARTUP);

    Ok(OverlayWindowConfig {
        name: DASH_NAME.into(),
        default_state: OverlayWindowState {
            transform: Affine3A::from_translation(vec3(0., 0., -0.1)),
            grabbable: true,
            interactable: true,
            positioning: Positioning::Floating,
            curvature: none_if_0(app.session.config.default_curvature),
            ..OverlayWindowState::default()
        },
        z_order: Z_ORDER_DASHBOARD,
        category: OverlayCategory::Dashboard,
        global: true,
        ..OverlayWindowConfig::from_backend(Box::new(DashPanel { panel }))
    })
}

pub struct DashInterfaceLive {}

impl DashInterfaceLive {
    pub const fn new() -> Self {
        Self {}
    }
}

impl DashInterface<AppState> for DashInterfaceLive {
    fn get_version_string(&self, _: &mut AppState) -> String {
        crate::get_version_string()
    }

    fn window_list(&mut self, app: &mut AppState) -> anyhow::Result<Vec<WvrWindow>> {
        let wvr_server = app.wvr_server.as_mut().unwrap();
        Ok(wvr_server
            .wm
            .windows
            .iter()
            .map(|(handle, win)| WvrWindow {
                handle: WindowHandle::as_packet(handle),
                process_handle: ProcessHandle::as_packet(win.process),
                size_x: win.size_x,
                size_y: win.size_y,
                visible: win.visible,
            })
            .collect())
    }

    fn window_request_close(
        &mut self,
        app: &mut AppState,
        handle: WvrWindowHandle,
    ) -> anyhow::Result<()> {
        let wvr_server = app.wvr_server.as_mut().unwrap();
        wvr_server
            .wm
            .remove_window(WindowHandle::from_packet(handle));
        Ok(())
    }

    fn process_get(&mut self, app: &mut AppState, handle: WvrProcessHandle) -> Option<WvrProcess> {
        let wvr_server = app.wvr_server.as_mut().unwrap();
        let handle = ProcessHandle::from_packet(handle);
        wvr_server
            .processes
            .get(handle)
            .map(|x| x.to_packet(handle))
    }

    fn process_launch(
        &mut self,
        app: &mut AppState,
        auto_start: bool,
        params: WvrProcessLaunchParams,
    ) -> anyhow::Result<WvrProcessHandle> {
        if auto_start {
            app.session.config.autostart_apps.push(params.clone());
            save_settings(&app.session.config)?;
        }

        let wvr_server = app.wvr_server.as_mut().unwrap();
        wvr_server
            .launch_process(params)
            .map(ProcessHandle::as_packet)
    }

    fn process_list(&mut self, app: &mut AppState) -> anyhow::Result<Vec<WvrProcess>> {
        let wvr_server = app.wvr_server.as_mut().unwrap();
        Ok(wvr_server
            .processes
            .iter()
            .map(|(hnd, p)| p.to_packet(hnd))
            .collect())
    }

    fn process_terminate(
        &mut self,
        app: &mut AppState,
        handle: WvrProcessHandle,
    ) -> anyhow::Result<()> {
        let wvr_server = app.wvr_server.as_mut().unwrap();
        wvr_server.terminate_process(ProcessHandle::from_packet(handle), KillSignal::Term);
        Ok(())
    }

    fn window_set_visible(
        &mut self,
        app: &mut AppState,
        handle: WvrWindowHandle,
        visible: bool,
    ) -> anyhow::Result<()> {
        let wvr_server = app.wvr_server.as_mut().unwrap();
        let Some(oid) = wvr_server.get_overlay_id(WindowHandle::from_packet(handle)) else {
            return Ok(());
        };

        app.tasks
            .enqueue(TaskType::Overlay(OverlayTask::ToggleOverlay(
                OverlaySelector::Id(oid),
                if visible {
                    ToggleMode::EnsureOn
                } else {
                    ToggleMode::EnsureOff
                },
            )));
        Ok(())
    }

    fn backend_task(&mut self, app: &mut AppState, mode: DashBackendTask) -> anyhow::Result<()> {
        use crate::backend::task::OpenVrTask;
        let task = match mode {
            DashBackendTask::ShowBindingsUI => OpenVrTask::ShowBindingsUI,
        };
        app.tasks.enqueue(TaskType::OpenVR(task));
        Ok(())
    }

    fn desktop_finder<'a>(
        &'a mut self,
        data: &'a mut AppState,
    ) -> &'a mut wlx_common::desktop_finder::DesktopFinder {
        &mut data.desktop_finder
    }

    fn general_config<'a>(
        &'a mut self,
        data: &'a mut AppState,
    ) -> &'a mut wlx_common::config::GeneralConfig {
        &mut data.session.config
    }

    fn config_changed(&mut self, data: &mut AppState, kind: ConfigChangeKind) {
        data.session.config_dirty = true;

        match kind {
            ConfigChangeKind::OverlayConfig => {
                data.tasks
                    .enqueue(TaskType::Overlay(OverlayTask::GlobalChange(
                        GlobalChange::Settings,
                    )));
            }
            ConfigChangeKind::KeyboardModel => {
                data.tasks
                    .enqueue(TaskType::Overlay(OverlayTask::GlobalChange(
                        GlobalChange::RecreateKeyboard,
                    )));
            }
            ConfigChangeKind::WatchContents => {
                data.tasks
                    .enqueue(TaskType::Overlay(OverlayTask::GlobalChange(
                        GlobalChange::RecreateWatch,
                    )));
            }
            ConfigChangeKind::KeyboardLayouts => {
                data.tasks
                    .enqueue(TaskType::Overlay(OverlayTask::GlobalChange(
                        GlobalChange::KeyboardLayoutsChanged,
                    )));
            }
            ConfigChangeKind::WvrServerConfig => {
                if let Some(wvr_server) = data.wvr_server.as_mut() {
                    wvr_server.config_changed(&data.session.config);
                }
            }
            _ => {}
        }
    }

    fn close(&mut self, _data: &mut AppState) {
        RUNNING.store(false, Ordering::Relaxed);
    }

    fn restart(&mut self, _data: &mut AppState) {
        RUNNING.store(false, Ordering::Relaxed);
        RESTART.store(true, Ordering::Relaxed);
    }

    fn toggle_dashboard(&mut self, data: &mut AppState) {
        data.tasks
            .enqueue(TaskType::Overlay(OverlayTask::ToggleDashboard));
    }

    fn get_feats(&mut self, data: &mut AppState) -> dash_interface::InterfaceFeats {
        data.feats
    }
}
