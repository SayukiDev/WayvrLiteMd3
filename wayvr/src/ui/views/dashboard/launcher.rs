//! The launcher: the popup that asks how an application should be started.

use std::{collections::HashMap, str::FromStr};

use gpui::{
    ClickEvent, Context, IntoElement, ParentElement, Render, SharedString, Styled, Window, div,
};
use gpui_kit_material::{icons::Symbol, prelude::*};
use wayvr_ipc::packet_client::{PositionMode, WvrProcessLaunchParams};
use wlx_common::{
    config::{AppCompositorMode, AppOrientationMode, AppPosMode, AppResMode, PinnedApp},
    dash_interface::{ConfigChangeKind, DashInterface},
};

use super::{
    SOUND_LAUNCH, SOUND_SAVE,
    apps::{AppEntry, LaunchDefaults, app_icon},
    close_popup, resync, toast, tr,
};
use crate::{
    overlays::dashboard::DashInterfaceLive,
    state::AppState,
    ui::{
        self,
        kit::{TypeExt, control},
    },
};

const RESOLUTIONS: [(AppResMode, &str); 4] = [
    (AppResMode::Res1440, "1440p"),
    (AppResMode::Res1080, "1080p"),
    (AppResMode::Res720, "720p"),
    (AppResMode::Res480, "480p"),
];

/// The aspect ratios, their translation keys and what they are in numbers.
const ORIENTATIONS: [(AppOrientationMode, &str, &str); 5] = [
    (AppOrientationMode::Wide, "APP_LAUNCHER.ASPECT.WIDE", "16:9"),
    (
        AppOrientationMode::SemiWide,
        "APP_LAUNCHER.ASPECT.SEMI_WIDE",
        "3:2",
    ),
    (
        AppOrientationMode::Square,
        "APP_LAUNCHER.ASPECT.SQUARE",
        "1:1",
    ),
    (
        AppOrientationMode::SemiTall,
        "APP_LAUNCHER.ASPECT.SEMI_TALL",
        "2:3",
    ),
    (AppOrientationMode::Tall, "APP_LAUNCHER.ASPECT.TALL", "9:16"),
];

pub struct LauncherView {
    app: AppEntry,
    /// Set if the launcher was opened from a pinned application.
    pinned: Option<PinnedApp>,
    compositor: AppCompositorMode,
    pos: AppPosMode,
    res: AppResMode,
    orientation: AppOrientationMode,
    autostart: bool,
}

/// The size of a window with the pixel count of `res` in the shape of
/// `orientation`.
fn resolution(res: AppResMode, orientation: AppOrientationMode) -> [u32; 2] {
    let total_pixels = match res {
        AppResMode::Res1440 => 2560 * 1440,
        AppResMode::Res1080 => 1920 * 1080,
        AppResMode::Res720 => 1280 * 720,
        AppResMode::Res480 => 854 * 480,
    };
    let (ratio_w, ratio_h) = match orientation {
        AppOrientationMode::Wide => (16, 9),
        AppOrientationMode::SemiWide => (3, 2),
        AppOrientationMode::Square => (1, 1),
        AppOrientationMode::SemiTall => (2, 3),
        AppOrientationMode::Tall => (9, 16),
    };
    let k = (f64::from(total_pixels) / f64::from(ratio_w * ratio_h)).sqrt();
    [
        (f64::from(ratio_w) * k).round() as u32,
        (f64::from(ratio_h) * k).round() as u32,
    ]
}

/// A command line as a person would type it.
fn command_line<S: AsRef<str>>(argv: &[S]) -> String {
    argv.iter()
        .map(|arg| {
            let arg = arg.as_ref();
            if arg.is_empty() || arg.contains([' ', '"', '\'', '\\', '$']) {
                format!("'{}'", arg.replace('\'', "'\\''"))
            } else {
                arg.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The name of an option, as a button group's value.
fn value(mode: impl AsRef<str>) -> SharedString {
    SharedString::from(mode.as_ref().to_string())
}

fn section(title: SharedString, content: impl IntoElement) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .items_start()
        .gap(rem(8.))
        .child(
            div()
                .type_role(TypeRole::TitleSmall)
                .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                .child(title),
        )
        .child(content)
}

impl LauncherView {
    pub fn new(app: AppEntry, pinned: Option<PinnedApp>, defaults: LaunchDefaults) -> Self {
        Self {
            compositor: pinned
                .as_ref()
                .map_or(defaults.compositor, |p| p.compositor_mode),
            pos: defaults.pos,
            res: pinned.as_ref().map_or(AppResMode::Res1080, |p| p.res_mode),
            orientation: pinned
                .as_ref()
                .map_or(AppOrientationMode::Wide, |p| p.orientation_mode),
            autostart: false,
            app,
            pinned,
        }
    }

    fn launch_params(&self) -> anyhow::Result<WvrProcessLaunchParams> {
        let entry = &self.app.entry;
        let mut env = Vec::<String>::new();
        if self.compositor == AppCompositorMode::Native {
            // Toolkits that would otherwise pick X11.
            env.extend(
                [
                    "QT_QPA_PLATFORM=wayland",
                    "GDK_BACKEND=wayland",
                    "SDL_VIDEODRIVER=wayland",
                    "XDG_SESSION_TYPE=wayland",
                    "ELECTRON_OZONE_PLATFORM_HINT=wayland",
                ]
                .map(String::from),
            );
        }

        let wrapper: &[&str] = match self.compositor {
            AppCompositorMode::Cage => &["cage", "--"],
            AppCompositorMode::Native => &[],
        };
        let argv = wrapper
            .iter()
            .copied()
            .chain(entry.exec_argv.iter().map(AsRef::as_ref))
            .map(String::from)
            .collect();

        let mut userdata = HashMap::new();
        userdata.insert("desktop-entry".into(), serde_json::to_string(&**entry)?);

        Ok(WvrProcessLaunchParams {
            env,
            argv,
            name: entry.app_name.to_string(),
            resolution: resolution(self.res, self.orientation),
            pos_mode: match self.pos {
                AppPosMode::Floating => PositionMode::Float,
                AppPosMode::Anchored => PositionMode::Anchor,
                AppPosMode::Static => PositionMode::Static,
            },
            icon: entry.icon_path.as_deref().map(String::from),
            userdata,
        })
    }

    fn launch(&self) {
        let params = self.launch_params();
        let autostart = self.autostart;
        ui::post(move |app| {
            let launched = params.and_then(|params| {
                anyhow::ensure!(app.wvr_server.is_some(), "the app server is not running");
                DashInterfaceLive::new().process_launch(app, autostart, params)
            });
            match launched {
                Ok(_) => {
                    toast(tr("APPLICATION_STARTED"));
                    app.audio.play_sample(SOUND_LAUNCH);
                    close_popup();
                    resync();
                }
                Err(e) => toast(format!("{} {e:?}", tr("FAILED_TO_LAUNCH_APPLICATION"))),
            }
        });
    }

    fn pin(&self) {
        let pin = PinnedApp {
            app_id: self.app.entry.app_id.clone(),
            compositor_mode: self.compositor,
            pos_mode: self.pos,
            orientation_mode: self.orientation,
            res_mode: self.res,
        };
        Self::change_pins(move |pins| pins.push(pin));
        toast(tr("SAVED_TO_FAVOURITES"));
    }

    fn unpin(&self) {
        if let Some(pinned) = self.pinned.clone() {
            Self::change_pins(move |pins| pins.retain(|p| *p != pinned));
        }
    }

    /// Changes the pinned applications, has the change saved and closes the
    /// launcher.
    fn change_pins(change: impl FnOnce(&mut Vec<PinnedApp>) + 'static) {
        ui::post(move |app: &mut AppState| {
            change(&mut app.session.config.pinned_apps);
            DashInterfaceLive::new().config_changed(app, ConfigChangeKind::Other);
            app.audio.play_sample(SOUND_SAVE);
            resync();
        });
        close_popup();
    }

    fn render_options(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let compositor = ConnectedButtonGroup::new("compositor", tr("APP_LAUNCHER.MODE.NATIVE"))
            .options([
                (
                    value(AppCompositorMode::Native),
                    tr("APP_LAUNCHER.MODE.NATIVE"),
                ),
                (value(AppCompositorMode::Cage), tr("APP_LAUNCHER.MODE.CAGE")),
            ])
            .selected(value(self.compositor))
            .on_change(cx.listener(|this, value: &SharedString, _, cx| {
                if let Ok(mode) = AppCompositorMode::from_str(value) {
                    this.compositor = mode;
                    cx.notify();
                }
            }));

        let res = ConnectedButtonGroup::new("res", tr("APP_LAUNCHER.RES_TITLE"))
            .options(RESOLUTIONS.map(|(mode, label)| (value(mode), label)))
            .selected(value(self.res))
            .on_change(cx.listener(|this, value: &SharedString, _, cx| {
                if let Ok(mode) = AppResMode::from_str(value) {
                    this.res = mode;
                    cx.notify();
                }
            }));

        let orientation = ConnectedButtonGroup::new("orientation", tr("APP_LAUNCHER.ASPECT_TITLE"))
            .options(ORIENTATIONS.map(|(mode, key, ratio)| {
                (
                    value(mode),
                    SharedString::from(format!("{} {ratio}", tr(key))),
                )
            }))
            .selected(value(self.orientation))
            .on_change(cx.listener(|this, value: &SharedString, _, cx| {
                if let Ok(mode) = AppOrientationMode::from_str(value) {
                    this.orientation = mode;
                    cx.notify();
                }
            }));

        div()
            .flex()
            .flex_col()
            .gap(rem(20.))
            .child(compositor)
            .child(section(tr("APP_LAUNCHER.RES_TITLE"), res))
            .child(section(tr("APP_LAUNCHER.ASPECT_TITLE"), orientation))
            .child(
                MaterialSwitch::new("autostart", tr("APP_LAUNCHER.AUTOSTART"))
                    .show_label(true)
                    .checked(self.autostart)
                    .on_change(cx.listener(|this, on: &bool, _, cx| {
                        this.autostart = *on;
                        cx.notify();
                    })),
            )
    }

    fn render_actions(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let pin = if self.pinned.is_some() {
            control(
                "c-unpin",
                "",
                material_button("unpin", ButtonVariant::Tonal)
                    .tone(ButtonTone::Danger)
                    .button_size(ButtonSize::Medium)
                    .icon(Symbol::HEART_MINUS)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, _| this.unpin()))
                    .child(tr("REMOVE_FROM_FAVOURITES")),
            )
        } else {
            control(
                "c-pin",
                tr("ADD_TO_FAVOURITES_HINT"),
                material_button("pin", ButtonVariant::Tonal)
                    .button_size(ButtonSize::Medium)
                    .icon(Symbol::HEART_PLUS)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, _| this.pin()))
                    .child(tr("ADD_TO_FAVOURITES")),
            )
        };
        div()
            .flex()
            .justify_end()
            .items_center()
            .gap(rem(8.))
            .child(pin)
            .child(control(
                "c-launch",
                "",
                material_button("launch", ButtonVariant::Filled)
                    .button_size(ButtonSize::Medium)
                    .icon(Symbol::PLAY_ARROW)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, _| this.launch()))
                    .child(tr("APP_LAUNCHER.LAUNCH")),
            ))
    }
}

impl Render for LauncherView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .gap(rem(24.))
            .px(rem(24.))
            .pb(rem(24.))
            .child(
                div()
                    .flex_none()
                    .size(rem(160.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(RADIUS_EXTRA_LARGE)
                    .bg(color(ColorRole::SURFACE_CONTAINER_HIGH))
                    .child(app_icon(self.app.icon.as_ref(), 96.)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .gap(rem(20.))
                    .child(
                        div()
                            .truncate()
                            .type_role(TypeRole::BodyLarge)
                            .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                            .child(command_line(&self.app.entry.exec_argv)),
                    )
                    .child(self.render_options(cx))
                    .child(div().flex_1())
                    .child(self.render_actions(cx)),
            )
    }
}
