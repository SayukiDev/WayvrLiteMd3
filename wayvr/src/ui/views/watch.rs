use std::sync::Arc;

use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Window, div, img, prelude::FluentBuilder, px,
};
use gpui_kit_material::{
    icons::{Icon, Symbol},
    prelude::*,
    tokens::state,
};

use crate::{
    backend::{
        input::TrackedDeviceRole,
        task::{OverlayTask, TaskType, ToggleMode},
    },
    ui::{
        self,
        kit::{TOOLTIP_MARGIN, TypeExt, asset_icon, control, surface},
    },
    windowing::{OverlayID, OverlaySelector, window::OverlayCategory},
};

#[derive(Clone, PartialEq)]
pub struct WatchDevice {
    pub role: TrackedDeviceRole,
    /// 0-99, None if the device does not report one.
    pub battery: Option<u32>,
    pub charging: bool,
}

#[derive(Clone, PartialEq, Eq)]
pub struct WatchOverlay {
    pub id: OverlayID,
    pub name: Arc<str>,
    pub title: SharedString,
    pub category: OverlayCategory,
    pub icon: Option<Arc<str>>,
    pub visible: bool,
}

#[derive(Clone, PartialEq, Eq, Default)]
pub struct WatchClock {
    pub time: SharedString,
    pub weekday: SharedString,
    pub date: SharedString,
    /// Name and time of the extra timezones.
    pub zones: Vec<(SharedString, SharedString)>,
}

#[derive(Default)]
pub struct WatchView {
    pub devices: Vec<WatchDevice>,
    pub overlays: Vec<WatchOverlay>,
    pub clock: WatchClock,
    pub num_sets: usize,
    pub current_set: Option<usize>,
    pub sets_on_watch: bool,
    pub edit_mode: bool,
}

const BATTERY_LOW: u32 = 30;

fn task(task: OverlayTask) {
    ui::post(move |app| app.tasks.enqueue(TaskType::Overlay(task)));
}

impl WatchView {
    fn overlay_visible(&self, category: OverlayCategory) -> bool {
        self.overlays
            .iter()
            .any(|o| o.category == category && o.visible)
    }

    fn render_devices(&self) -> impl IntoElement {
        let compact = self.devices.len() > 3;
        div()
            .flex()
            .flex_wrap()
            .gap(rem(6.))
            .max_w(rem(300.))
            .children(
                self.devices
                    .iter()
                    .filter(|d| d.role != TrackedDeviceRole::None)
                    .enumerate()
                    .map(|(i, d)| {
                        let icon = match d.role {
                            TrackedDeviceRole::Hmd => asset_icon("watch/hmd.svg"),
                            TrackedDeviceRole::LeftHand => asset_icon("watch/controller_l.svg"),
                            TrackedDeviceRole::RightHand => asset_icon("watch/controller_r.svg"),
                            _ => asset_icon("watch/track.svg"),
                        };
                        let role = match d.battery {
                            _ if d.charging => ColorRole::TERTIARY,
                            Some(b) if b < BATTERY_LOW => ColorRole::ERROR,
                            _ => ColorRole::PRIMARY,
                        };
                        surface(ColorRole::SURFACE_CONTAINER)
                            .id(("device", i))
                            .flex()
                            .items_center()
                            .gap(rem(6.))
                            .px(rem(10.))
                            .py(rem(4.))
                            .rounded(RADIUS_FULL)
                            .child(
                                icon.size(rem(20.))
                                    .color(color(ColorRole::ON_SURFACE_VARIANT)),
                            )
                            .when_some(d.battery, |this, b| {
                                this.child(
                                    div()
                                        .type_role(TypeRole::LabelLarge)
                                        .text_color(color(role))
                                        .child(if compact {
                                            format!("{b}")
                                        } else {
                                            format!("{b}%")
                                        }),
                                )
                            })
                    }),
            )
    }

    fn render_clock(&self) -> impl IntoElement {
        let zone_roles = [ColorRole::SECONDARY, ColorRole::TERTIARY];
        div()
            .flex()
            .flex_col()
            .gap(rem(8.))
            .px(rem(4.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(
                        div()
                            .type_role(TypeRole::DisplaySmall)
                            .child(self.clock.time.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(rem(10.))
                            .type_role(TypeRole::LabelLarge)
                            .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                            .child(self.clock.weekday.clone())
                            .child(self.clock.date.clone()),
                    ),
            )
            .when(!self.clock.zones.is_empty(), |this| {
                this.child(
                    div().flex().justify_around().gap(rem(12.)).children(
                        self.clock
                            .zones
                            .iter()
                            .enumerate()
                            .map(|(i, (name, time))| {
                                div()
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .text_color(color(zone_roles[i % zone_roles.len()]))
                                    .child(
                                        div().type_role(TypeRole::LabelSmall).child(name.clone()),
                                    )
                                    .child(
                                        div().type_role(TypeRole::TitleMedium).child(time.clone()),
                                    )
                            }),
                    ),
                )
            })
    }

    fn render_actions(&self) -> impl IntoElement {
        let keyboard = self.overlay_visible(OverlayCategory::Keyboard);
        div()
            .flex()
            .flex_col()
            .gap(rem(4.))
            .child(
                div()
                    .flex()
                    .gap(rem(4.))
                    .child(control(
                        "c-keyboard",
                        ui::tr("EDIT_MODE.KEYBOARD"),
                        IconButton::new("keyboard", Symbol::KEYBOARD, ui::tr("EDIT_MODE.KEYBOARD"))
                            .variant(IconButtonVariant::Tonal)
                            .button_size(ButtonSize::Medium)
                            .toggle(true)
                            .selected(keyboard)
                            .on_click(|_, _, _| {
                                task(OverlayTask::ToggleOverlay(
                                    OverlaySelector::Name("kbd".into()),
                                    ToggleMode::Toggle,
                                ));
                            }),
                    ))
                    .child(control(
                        "c-edit",
                        ui::tr("WATCH.EDIT_MODE"),
                        IconButton::new("edit", Symbol::EDIT, ui::tr("WATCH.EDIT_MODE"))
                            .variant(IconButtonVariant::Tonal)
                            .button_size(ButtonSize::Medium)
                            .toggle(true)
                            .selected(self.edit_mode)
                            .on_click(|_, _, _| task(OverlayTask::ToggleEditMode)),
                    )),
            )
            .child(
                div().flex().gap(rem(4.)).child(control(
                    "c-recenter",
                    ui::tr("WATCH.RESET_POSITION"),
                    IconButton::new(
                        "recenter",
                        Symbol::RESTART_ALT,
                        ui::tr("WATCH.RESET_POSITION"),
                    )
                    .variant(IconButtonVariant::Tonal)
                    .button_size(ButtonSize::Medium)
                    .on_click(|_, _, _| task(OverlayTask::Recenter)),
                )),
            )
    }

    fn render_sets(&self) -> impl IntoElement {
        let tip = ui::tr("WATCH.SWITCH_TO_SET");
        div()
            .flex()
            .flex_wrap()
            .gap(rem(4.))
            .children((0..self.num_sets).map(|i| {
                control(
                    ("c-set", i),
                    tip.clone(),
                    MaterialButton::new(("set", i))
                        .variant(ButtonVariant::Tonal)
                        .button_size(ButtonSize::Medium)
                        .toggle(true)
                        .selected(self.current_set == Some(i))
                        .on_click(move |_, _, _| task(OverlayTask::ToggleSet(i)))
                        .child((i + 1).to_string()),
                )
            }))
    }

    fn render_overlays(&self) -> impl IntoElement {
        div().flex().flex_wrap().gap(rem(4.)).children(
            self.overlays
                .iter()
                .filter(|o| {
                    matches!(
                        o.category,
                        OverlayCategory::Screen | OverlayCategory::Mirror | OverlayCategory::WayVR
                    )
                })
                .enumerate()
                .map(|(i, o)| {
                    let name = o.name.clone();
                    let toggle = move || {
                        task(OverlayTask::ToggleOverlay(
                            OverlaySelector::Name(name.clone()),
                            ToggleMode::Toggle,
                        ));
                    };
                    let button = match o.category {
                        OverlayCategory::WayVR => {
                            app_button(("overlay", i), o.icon.clone(), o.visible, toggle)
                                .into_any_element()
                        }
                        category => {
                            let (symbol, short): (Icon, String) =
                                if category == OverlayCategory::Screen {
                                    let mut chars = o.name.chars();
                                    let first = chars.next().unwrap_or_default();
                                    let last = chars.next_back().unwrap_or_default();
                                    (Symbol::DESKTOP_WINDOWS.into(), format!("{first}{last}"))
                                } else {
                                    let last = o.name.chars().next_back().unwrap_or_default();
                                    (Symbol::FLIP.into(), last.to_string())
                                };
                            MaterialButton::new(("overlay", i))
                                .variant(ButtonVariant::Tonal)
                                .button_size(ButtonSize::Medium)
                                .icon(symbol)
                                .toggle(true)
                                .selected(o.visible)
                                .on_click(move |_, _, _| toggle())
                                .child(short)
                                .into_any_element()
                        }
                    };
                    control(("c-overlay", i), o.title.clone(), button)
                }),
        )
    }
}

/// A round toggle that shows an application's own icon.
fn app_button(
    id: impl Into<gpui::ElementId>,
    icon: Option<Arc<str>>,
    selected: bool,
    on_click: impl Fn() + 'static,
) -> impl IntoElement {
    let container = if selected {
        color(ColorRole::SECONDARY_CONTAINER)
    } else {
        color(ColorRole::SURFACE_CONTAINER_HIGH)
    };
    let content = color(ColorRole::ON_SURFACE);
    div()
        .id(id)
        .size(rem(56.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(RADIUS_FULL)
        .bg(container)
        .hover(move |s| s.bg(state::hovered(container, content)))
        .active(move |s| s.bg(state::pressed(container, content)))
        .on_click(move |_, _, _| on_click())
        .map(|this| match icon {
            Some(path) => this.child(
                img(std::path::PathBuf::from(&*path))
                    .size(rem(36.))
                    .rounded(RADIUS_SMALL),
            ),
            None => this.child(
                Icon::from(Symbol::APPS)
                    .size(rem(28.))
                    .color(color(ColorRole::ON_SURFACE_VARIANT)),
            ),
        })
}

impl Render for WatchView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let dashboard = self.overlay_visible(OverlayCategory::Dashboard);
        div()
            .p(px(TOOLTIP_MARGIN))
            .flex()
            .flex_col()
            .gap(rem(6.))
            .child(self.render_devices())
            .child(
                surface(ColorRole::SURFACE_CONTAINER)
                    .min_w(rem(300.))
                    .p(rem(12.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(rem(12.))
                    .child(self.render_clock())
                    .child(self.render_actions()),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(rem(8.))
                    .child(control(
                        "c-dashboard",
                        ui::tr("WATCH.DASHBOARD"),
                        IconButton::new("dashboard", Symbol::DASHBOARD, ui::tr("WATCH.DASHBOARD"))
                            .variant(IconButtonVariant::Filled)
                            .button_size(ButtonSize::Medium)
                            .toggle(true)
                            .selected(dashboard)
                            .on_click(|_, _, _| task(OverlayTask::ToggleDashboard)),
                    ))
                    .child(
                        div()
                            .w(px(1.))
                            .h(rem(32.))
                            .bg(color(ColorRole::OUTLINE_VARIANT)),
                    )
                    .child(if self.sets_on_watch {
                        self.render_sets().into_any_element()
                    } else {
                        self.render_overlays().into_any_element()
                    }),
            )
    }
}

/// Draws the watch with sample content.
pub fn snapshot(dir: &std::path::Path) -> anyhow::Result<()> {
    use crate::ui::{
        panel::Sizing,
        snapshot::{Shot, overlay_id},
    };

    let overlays = vec![
        WatchOverlay {
            id: overlay_id(1),
            name: "DP-1".into(),
            title: "DP-1".into(),
            category: OverlayCategory::Screen,
            icon: None,
            visible: true,
        },
        WatchOverlay {
            id: overlay_id(2),
            name: "HDMI-A-1".into(),
            title: "HDMI-A-1".into(),
            category: OverlayCategory::Screen,
            icon: None,
            visible: false,
        },
        WatchOverlay {
            id: overlay_id(3),
            name: "kbd".into(),
            title: "Keyboard".into(),
            category: OverlayCategory::Keyboard,
            icon: None,
            visible: true,
        },
        WatchOverlay {
            id: overlay_id(4),
            name: "app".into(),
            title: "Some app".into(),
            category: OverlayCategory::WayVR,
            icon: None,
            visible: false,
        },
    ];
    let view = |sets_on_watch| WatchView {
        devices: vec![
            WatchDevice {
                role: TrackedDeviceRole::Hmd,
                battery: Some(82),
                charging: false,
            },
            WatchDevice {
                role: TrackedDeviceRole::LeftHand,
                battery: Some(21),
                charging: false,
            },
            WatchDevice {
                role: TrackedDeviceRole::RightHand,
                battery: Some(64),
                charging: true,
            },
        ],
        overlays: overlays.clone(),
        clock: WatchClock {
            time: "14:52".into(),
            weekday: "Thu".into(),
            date: "2026/12/03".into(),
            zones: vec![
                ("Paris".into(), "06:52".into()),
                ("New York".into(), "00:52".into()),
            ],
        },
        num_sets: 3,
        current_set: Some(1),
        sets_on_watch,
        edit_mode: false,
    };
    Shot::open(Sizing::default(), |_, _| view(false))?.save(dir, "watch")?;
    Shot::open(Sizing::default(), |_, _| view(true))?.save(dir, "watch-sets")?;
    Ok(())
}
