//! The virtual keyboard: a bar with the overlays, the sets and a clock, and
//! the keys below it.
//!
//! The bar is made of ordinary controls that GPUI's pointer drives. The keys
//! are only painted: the keyboard backend finds the key under each hand with
//! [`KeyGrid::zone_at`] and calls [`KeyboardView::press`],
//! [`KeyboardView::release`] and [`KeyboardView::set_hover`] itself. GPUI
//! knows one pointer, and a keyboard is typed on with both hands at once.

use std::{cell::Cell, rc::Rc, sync::Arc};

use gpui::{
    AnyElement, Context, Hsla, InteractiveElement, IntoElement, MouseButton, ParentElement, Render,
    Rgba, SharedString, Styled, Window, div, img, prelude::FluentBuilder, px, svg,
};
use gpui_kit_material::{
    icons::{Icon, Symbol},
    prelude::*,
    tokens::state,
};
use wlx_common::config::HandsfreePointer;

use crate::{
    backend::{
        task::{OverlayTask, TaskType, ToggleMode},
        wayvr::process::KillSignal,
    },
    overlays::wayvr::WvrCommand,
    subsystem::hid::KeyModifier,
    ui::{
        self,
        kit::{TypeExt, control, surface},
    },
    windowing::{OverlayID, OverlaySelector, backend::OverlayEventData, window::OverlayCategory},
};

/// Width of a key that is one unit wide, and the height of every key, in
/// logical pixels. The key area is laid out in pixels rather than `rem`,
/// because the pointer is tested against the same numbers.
pub const KEY_UNIT: f32 = 48.0;
/// Room between a surface's edge and its content.
pub const PAD: f32 = 8.0;
pub const BAR_HEIGHT: f32 = 64.0;
/// The see-through strip between the bar and the keys.
pub const BAR_GAP: f32 = 10.0;
/// Room around a key cap inside its cell.
const KEY_MARGIN: f32 = 2.0;
/// Hands that can point at the keyboard.
pub const POINTERS: usize = 2;

/// What a key cap shows.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum KeyLabel {
    /// An icon from `assets/keyboard`, by file stem.
    Icon(SharedString),
    /// One character in the middle.
    Letter(SharedString),
    /// A letter with what AltGr gives below it.
    LetterAltGr {
        main: SharedString,
        altgr: SharedString,
    },
    /// A symbol with what Shift gives above it.
    Symbol {
        main: SharedString,
        shift: SharedString,
    },
    /// A symbol with Shift above it and AltGr to the right.
    SymbolAltGr {
        main: SharedString,
        shift: SharedString,
        altgr: SharedString,
    },
    /// A word, such as Home.
    Other(SharedString),
}

#[derive(Clone)]
pub struct KeyCap {
    pub label: KeyLabel,
    /// The modifiers this key sets, 0 for other keys. The cap is drawn
    /// latched while one of them is set.
    pub modifier: KeyModifier,
    pub on_press: Rc<dyn Fn(MouseButton)>,
    pub on_release: Rc<dyn Fn()>,
}

/// A place in a row: a key, or room without one.
#[derive(Clone)]
pub struct KeySlot {
    /// In key units.
    pub width: f32,
    pub cap: Option<KeyCap>,
}

pub type KeyRow = Vec<KeySlot>;

/// What is at a position on the panel.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Zone {
    /// Nothing is drawn here.
    Outside,
    Bar,
    /// On the keys' surface, but not on a key.
    Keys,
    /// Row and column of a key.
    Key(usize, usize),
}

/// Where the keys are, for finding the one under a pointer.
#[derive(Clone, Default)]
pub struct KeyGrid {
    /// Width in key units and whether there is a key, for each slot.
    rows: Vec<Vec<(f32, bool)>>,
    /// Width of the widest row in key units.
    units: f32,
}

impl KeyGrid {
    pub fn new(rows: &[KeyRow]) -> Self {
        let rows: Vec<Vec<(f32, bool)>> = rows
            .iter()
            .map(|row| row.iter().map(|s| (s.width, s.cap.is_some())).collect())
            .collect();
        let units = rows
            .iter()
            .map(|row| row.iter().map(|s| s.0).sum::<f32>())
            .fold(0.0, f32::max);
        Self { rows, units }
    }

    /// Size of the panel in logical pixels.
    pub fn panel_size(&self) -> [f32; 2] {
        [
            self.units.mul_add(KEY_UNIT, 2.0 * PAD),
            (self.rows.len() as f32).mul_add(KEY_UNIT, BAR_HEIGHT + BAR_GAP + 2.0 * PAD),
        ]
    }

    /// What is at `pos`, in logical pixels from the panel's top left corner.
    pub fn zone_at(&self, pos: [f32; 2]) -> Zone {
        let [w, h] = self.panel_size();
        let [x, y] = pos;
        if x < 0.0 || y < 0.0 || x >= w || y >= h {
            return Zone::Outside;
        }
        if y < BAR_HEIGHT {
            return Zone::Bar;
        }
        let top = BAR_HEIGHT + BAR_GAP;
        if y < top {
            return Zone::Outside;
        }
        let (x, y) = (x - PAD, y - top - PAD);
        if x < 0.0 || y < 0.0 {
            return Zone::Keys;
        }
        let row = (y / KEY_UNIT) as usize;
        let Some(slots) = self.rows.get(row) else {
            return Zone::Keys;
        };
        let mut left = 0.0;
        for (col, (width, has_key)) in slots.iter().enumerate() {
            let right = left + width * KEY_UNIT;
            if x < right {
                return if *has_key {
                    Zone::Key(row, col)
                } else {
                    Zone::Keys
                };
            }
            left = right;
        }
        Zone::Keys
    }
}

/// An overlay that has a button on the bar.
#[derive(Clone, PartialEq, Eq)]
pub struct BarOverlay {
    pub id: OverlayID,
    pub name: Arc<str>,
    pub title: SharedString,
    pub category: OverlayCategory,
    pub icon: Option<Arc<str>>,
    pub visible: bool,
}

#[derive(Clone, PartialEq, Eq, Default)]
pub struct BarClock {
    pub time: SharedString,
    pub weekday: SharedString,
    pub date: SharedString,
}

/// The menu that is open on the bar.
#[derive(Clone, Copy, PartialEq, Eq)]
enum BarMenu {
    Burger,
    Overlay(OverlayID),
}

/// A key that a hand is holding down.
struct Held {
    row: usize,
    col: usize,
    /// The key's own release. The keys can be replaced while one is held.
    release: Rc<dyn Fn()>,
}

pub struct KeyboardView {
    pub rows: Vec<KeyRow>,
    /// The modifiers that are set, for drawing their keys latched.
    pub modifiers: KeyModifier,
    pub overlays: Vec<BarOverlay>,
    pub num_sets: usize,
    pub current_set: Option<usize>,
    pub clock: BarClock,
    pub handsfree: HandsfreePointer,
    /// Whether mirrors can be added (Wayland only).
    pub can_mirror: bool,
    /// True while a menu is open. The backend then leaves every pointer
    /// event to GPUI, since a menu covers part of the keys.
    pub menu_open: Rc<Cell<bool>>,
    menu: Option<BarMenu>,
    /// Whether the handsfree modes are shown beside the main menu.
    handsfree_open: bool,
    hovered: [Option<(usize, usize)>; POINTERS],
    held: [Option<Held>; POINTERS],
}

fn task(task: OverlayTask) {
    ui::post(move |app| app.tasks.enqueue(TaskType::Overlay(task)));
}

fn toggle_overlay(name: Arc<str>) {
    task(OverlayTask::ToggleOverlay(
        OverlaySelector::Name(name),
        ToggleMode::Toggle,
    ));
}

/// Asks the application shown by the overlay `name` to end.
fn kill_app(name: Arc<str>, signal: KillSignal) {
    task(OverlayTask::Modify(
        OverlaySelector::Name(name),
        Box::new(move |app, owc| {
            if let Err(e) = owc.backend.notify(
                app,
                OverlayEventData::WvrCommand(WvrCommand::KillProcess(signal)),
            ) {
                log::warn!("Could not kill process: {e:?}");
            }
        }),
    ));
}

#[cfg(feature = "wayland")]
fn add_mirror() {
    use crate::backend::task::SpawnPos;
    use crate::overlays::screen::mirror::{new_mirror, new_mirror_name};

    let name = new_mirror_name();
    task(OverlayTask::Spawn(
        OverlaySelector::Name(name.clone()),
        SpawnPos::Spread,
        Box::new(move |app| {
            new_mirror(name, app)
                .inspect_err(|e| log::error!("Could not create mirror: {e:?}"))
                .ok()
        }),
    ));
}

#[cfg(not(feature = "wayland"))]
fn add_mirror() {}

fn same_mode(a: HandsfreePointer, b: HandsfreePointer) -> bool {
    std::mem::discriminant(&a) == std::mem::discriminant(&b)
}

fn faded(color: Rgba, alpha: f32) -> Hsla {
    let mut color: Hsla = color.into();
    color.a *= alpha;
    color
}

fn separator() -> impl IntoElement {
    div()
        .flex_none()
        .w(px(1.))
        .h(rem(32.))
        .bg(color(ColorRole::OUTLINE_VARIANT))
}

impl KeyboardView {
    pub fn new(rows: Vec<KeyRow>) -> Self {
        Self {
            rows,
            modifiers: 0,
            overlays: Vec::new(),
            num_sets: 0,
            current_set: None,
            clock: BarClock::default(),
            handsfree: HandsfreePointer::default(),
            can_mirror: false,
            menu_open: Rc::default(),
            menu: None,
            handsfree_open: false,
            hovered: [None; POINTERS],
            held: [const { None }; POINTERS],
        }
    }

    /// Presses the key at `row`, `col` with the hand `pointer`. The key
    /// stays down until [`Self::release`] is called for the same hand.
    pub fn press(
        &mut self,
        pointer: usize,
        row: usize,
        col: usize,
        button: MouseButton,
        cx: &mut Context<Self>,
    ) {
        if pointer >= POINTERS {
            return;
        }
        // a press without the release of the one before it
        self.release(pointer, cx);

        let Some(cap) = self
            .rows
            .get(row)
            .and_then(|r| r.get(col))
            .and_then(|s| s.cap.as_ref())
        else {
            return;
        };
        (cap.on_press)(button);
        self.held[pointer] = Some(Held {
            row,
            col,
            release: cap.on_release.clone(),
        });
        cx.notify();
    }

    /// Releases the key that the hand `pointer` holds, wherever it points now.
    pub fn release(&mut self, pointer: usize, cx: &mut Context<Self>) {
        if let Some(held) = self.held.get_mut(pointer).and_then(Option::take) {
            (held.release)();
            cx.notify();
        }
    }

    /// Sets the key that the hand `pointer` points at.
    pub fn set_hover(
        &mut self,
        pointer: usize,
        key: Option<(usize, usize)>,
        cx: &mut Context<Self>,
    ) {
        if let Some(hovered) = self.hovered.get_mut(pointer)
            && *hovered != key
        {
            *hovered = key;
            cx.notify();
        }
    }

    fn set_menu(&mut self, menu: BarMenu, open: bool, cx: &mut Context<Self>) {
        if open {
            self.menu = Some(menu);
        } else if self.menu == Some(menu) {
            self.menu = None;
        } else {
            // a menu that was already replaced by another one has closed
            return;
        }
        self.handsfree_open = false;
        self.menu_open.set(self.menu.is_some());
        cx.notify();
    }

    fn overlay_visible(&self, category: OverlayCategory) -> bool {
        self.overlays
            .iter()
            .any(|o| o.category == category && o.visible)
    }

    fn overlay_menu(o: &BarOverlay) -> MaterialMenu {
        let item = |key: &str, f: Box<dyn Fn(Arc<str>)>| {
            let name = o.name.clone();
            MaterialMenuItem::new(ui::tr(key)).on_click(move |_, _, _| f(name.clone()))
        };
        let menu = MaterialMenu::new("overlay-menu")
            .density(MenuDensity::Dense)
            .item(item("BAR.TOGGLE_VISIBILITY", Box::new(toggle_overlay)))
            .item(item(
                "BAR.RESET_POSITION",
                Box::new(|name| task(OverlayTask::ResetOverlay(OverlaySelector::Name(name)))),
            ));
        match o.category {
            OverlayCategory::Mirror => menu.item(item(
                "BAR.CLOSE_OVERLAY",
                Box::new(|name| task(OverlayTask::Drop(OverlaySelector::Name(name)))),
            )),
            OverlayCategory::WayVR => menu
                .item(item(
                    "BAR.CLOSE_APP",
                    Box::new(|name| kill_app(name, KillSignal::Term)),
                ))
                .item(item(
                    "BAR.FORCE_CLOSE_APP",
                    Box::new(|name| kill_app(name, KillSignal::Kill)),
                )),
            _ => menu,
        }
    }

    /// The button of a screen, mirror or application. Pressing it opens its
    /// menu, the right button shows or hides the overlay.
    fn render_overlay(&self, i: usize, o: &BarOverlay, cx: &mut Context<Self>) -> AnyElement {
        let which = BarMenu::Overlay(o.id);
        let open = self.menu == Some(which);

        let button = match o.category {
            OverlayCategory::WayVR => app_button(o.icon.clone(), o.visible).into_any_element(),
            category => {
                let (symbol, short): (Icon, String) = if category == OverlayCategory::Screen {
                    // "H1" for HDMI-A-1, "D2" for DP-2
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
                    .button_size(ButtonSize::Small)
                    .icon(symbol)
                    .toggle(true)
                    .selected(o.visible)
                    .child(short)
                    .into_any_element()
            }
        };

        let name = o.name.clone();
        // The button keeps the pointer from what is behind it, so what takes
        // the right button lies in front of it.
        let trigger =
            div()
                .relative()
                .child(button)
                .child(div().absolute().inset_0().on_mouse_down(
                    MouseButton::Right,
                    move |_, _, cx| {
                        cx.stop_propagation();
                        toggle_overlay(name.clone());
                    },
                ));
        // the tooltip would sit where the open menu is
        let tip = if open {
            SharedString::default()
        } else {
            o.title.clone()
        };

        MenuPopup::new(
            ("overlay-popup", i),
            control(("c-overlay", i), tip, trigger),
            Self::overlay_menu(o),
        )
        .open(open)
        .on_open_change(cx.listener(move |this, open: &bool, _, cx| {
            this.set_menu(which, *open, cx);
        }))
        .into_any_element()
    }

    fn render_burger(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.menu == Some(BarMenu::Burger);

        let item = |key: &str, t: fn() -> OverlayTask| {
            MaterialMenuItem::new(ui::tr(key)).on_click(move |_, _, _| task(t()))
        };
        let mut items = vec![item("BAR.EDIT_MODE_TOGGLE", || OverlayTask::ToggleEditMode)];
        // where the handsfree modes open from
        let handsfree_index = items.len();
        items.push(
            MaterialMenuItem::new(ui::tr("BAR.HANDSFREE.TITLE"))
                .submenu(true)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.handsfree_open = true;
                    cx.notify();
                })),
        );
        if self.can_mirror {
            items.push(
                MaterialMenuItem::new(ui::tr("BAR.ADD_MIRROR")).on_click(|_, _, _| add_mirror()),
            );
        }
        items.push(item("BAR.ADD_NEW_SET", || OverlayTask::AddSet));
        items.push(item("BAR.DELETE_CURRENT_SET", || {
            OverlayTask::DeleteActiveSet
        }));
        let menu = MaterialMenu::new("burger-menu")
            .density(MenuDensity::Dense)
            .items(items);

        let current = self.handsfree;
        let mode = |key: &str, mode: HandsfreePointer| {
            MaterialMenuItem::new(ui::tr(key))
                .selected(same_mode(current, mode))
                .on_click(move |_, _, _| {
                    ui::post(move |app| app.session.config.handsfree_pointer = mode);
                })
        };
        let handsfree = MaterialMenu::new("handsfree-menu")
            .density(MenuDensity::Dense)
            .item(mode("BAR.HANDSFREE.NONE", HandsfreePointer::None))
            .item(mode("BAR.HANDSFREE.HMD_ONLY", HandsfreePointer::HmdOnly))
            .item(mode(
                "BAR.HANDSFREE.EYE_ONLY",
                HandsfreePointer::EyeTrackingOnly,
            ));

        let button = IconButton::new("burger", Symbol::MENU, "Menu")
            .variant(IconButtonVariant::Standard)
            .button_size(ButtonSize::Small)
            .toggle(true)
            .selected(open);

        MenuPopup::new("burger-popup", control("c-burger", "", button), menu)
            .open(open)
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                this.set_menu(BarMenu::Burger, *open, cx);
            }))
            .submenu(handsfree_index, handsfree, self.handsfree_open)
            .on_submenu_change(cx.listener(|this, open: &bool, _, cx| {
                this.handsfree_open = *open;
                cx.notify();
            }))
    }

    fn render_sets(&self) -> impl IntoElement {
        let tip = ui::tr("WATCH.SWITCH_TO_SET");
        div()
            .flex()
            .gap(rem(4.))
            .children((0..self.num_sets).map(|i| {
                control(
                    ("c-set", i),
                    tip.clone(),
                    MaterialButton::new(("set", i))
                        .variant(ButtonVariant::Tonal)
                        .button_size(ButtonSize::Small)
                        .toggle(true)
                        .selected(self.current_set == Some(i))
                        .on_click(move |_, _, _| task(OverlayTask::SwitchSet(Some(i))))
                        .child((i + 1).to_string()),
                )
            }))
    }

    fn render_clock(&self) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .gap(rem(10.))
            .px(rem(8.))
            .child(
                div()
                    .type_role(TypeRole::TitleLarge)
                    .text_color(color(ColorRole::PRIMARY))
                    .child(self.clock.time.clone()),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .type_role(TypeRole::LabelMedium)
                    .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                    .child(self.clock.weekday.clone())
                    .child(self.clock.date.clone()),
            )
    }

    fn render_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let dashboard = self.overlay_visible(OverlayCategory::Dashboard);
        let in_category = |categories: &'static [OverlayCategory]| {
            self.overlays
                .iter()
                .enumerate()
                .filter(move |(_, o)| categories.contains(&o.category))
        };
        let panels: Vec<AnyElement> =
            in_category(&[OverlayCategory::Screen, OverlayCategory::Mirror])
                .map(|(i, o)| self.render_overlay(i, o, cx))
                .collect();
        let apps: Vec<AnyElement> = in_category(&[OverlayCategory::WayVR])
            .map(|(i, o)| self.render_overlay(i, o, cx))
            .collect();

        surface(ColorRole::SURFACE_CONTAINER)
            .flex_none()
            .h(px(BAR_HEIGHT))
            .px(rem(12.))
            .flex()
            .items_center()
            .justify_between()
            .gap(rem(12.))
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
                            .button_size(ButtonSize::Small)
                            .toggle(true)
                            .selected(dashboard)
                            .on_click(|_, _, _| task(OverlayTask::ToggleDashboard)),
                    ))
                    .when(!panels.is_empty(), |this| {
                        this.child(separator())
                            .child(div().flex().gap(rem(4.)).children(panels))
                    })
                    .when(!apps.is_empty(), |this| {
                        this.child(separator())
                            .child(div().flex().gap(rem(4.)).children(apps))
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(rem(8.))
                    .child(self.render_burger(cx))
                    .when(self.num_sets > 0, |this| {
                        this.child(separator()).child(self.render_sets())
                    })
                    .child(separator())
                    .child(self.render_clock()),
            )
    }

    fn render_cap(&self, row: usize, col: usize, cap: &KeyCap) -> impl IntoElement {
        let at = Some((row, col));
        let hovered = self.hovered.contains(&at);
        let held = self
            .held
            .iter()
            .flatten()
            .any(|h| (h.row, h.col) == (row, col));
        let latched = self.modifiers & cap.modifier != 0;
        // a word where a character is expected, as on a macro's key
        let word = |s: &SharedString| s.chars().nth(2).is_some();
        // keys that do something rather than type something are a tone apart
        let function = match &cap.label {
            KeyLabel::Icon(_) | KeyLabel::Other(_) => true,
            KeyLabel::Letter(s) => word(s),
            _ => false,
        };

        let (container, content) = if hovered || held {
            (ColorRole::PRIMARY, ColorRole::ON_PRIMARY)
        } else if latched {
            (
                ColorRole::PRIMARY_CONTAINER,
                ColorRole::ON_PRIMARY_CONTAINER,
            )
        } else if function {
            (
                ColorRole::SECONDARY_CONTAINER,
                ColorRole::ON_SECONDARY_CONTAINER,
            )
        } else {
            (ColorRole::SURFACE_CONTAINER_HIGHEST, ColorRole::ON_SURFACE)
        };
        let (container, content) = (color(container), color(content));
        let fill = if held {
            state::pressed(container, content)
        } else {
            container
        };
        // a key that is down is outlined, as a latched one is
        let outline = if held {
            color(ColorRole::PRIMARY_CONTAINER)
        } else if latched {
            color(ColorRole::PRIMARY)
        } else {
            fill
        };
        let dim = faded(content, 0.62);
        let text = |s: &SharedString| div().child(s.clone());
        let dim_text = |s: &SharedString| div().text_color(dim).child(s.clone());

        let cap_box = div()
            .size_full()
            .overflow_hidden()
            .whitespace_nowrap()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(1.))
            .bg(fill)
            .border_2()
            .border_color(outline)
            .text_color(content)
            // the corners tighten while the key is down
            .rounded(if held { RADIUS_SMALL } else { RADIUS_MEDIUM });

        match &cap.label {
            KeyLabel::Icon(name) => cap_box.child(
                svg()
                    .path(SharedString::from(format!("keyboard/{name}.svg")))
                    .size(px(20.))
                    .text_color(content),
            ),
            KeyLabel::Letter(main) if !word(main) => cap_box.child(text(main)),
            KeyLabel::Letter(main) | KeyLabel::Other(main) => cap_box.child(
                div()
                    .text_size(px(13.))
                    .line_height(px(16.))
                    .child(main.clone()),
            ),
            KeyLabel::LetterAltGr { main, altgr } => {
                cap_box.child(text(main)).child(dim_text(altgr))
            }
            KeyLabel::Symbol { main, shift } => cap_box.child(dim_text(shift)).child(text(main)),
            KeyLabel::SymbolAltGr { main, shift, altgr } => {
                let cell = |e: gpui::Div| e.flex_1().flex().justify_center();
                cap_box
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .child(cell(dim_text(shift)))
                            .child(cell(div())),
                    )
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .child(cell(text(main)))
                            .child(cell(dim_text(altgr))),
                    )
            }
        }
    }

    fn render_keys(&self) -> impl IntoElement {
        surface(ColorRole::SURFACE_CONTAINER)
            .flex_none()
            .p(px(PAD))
            .flex()
            .flex_col()
            .text_size(px(16.))
            .line_height(px(18.))
            .font_weight(gpui::FontWeight::MEDIUM)
            .children(self.rows.iter().enumerate().map(|(r, row)| {
                div()
                    .flex()
                    .flex_none()
                    .h(px(KEY_UNIT))
                    .children(row.iter().enumerate().map(|(c, slot)| {
                        div()
                            .flex_none()
                            .w(px(slot.width * KEY_UNIT))
                            .h(px(KEY_UNIT))
                            .p(px(KEY_MARGIN))
                            .when_some(slot.cap.as_ref(), |this, cap| {
                                this.child(self.render_cap(r, c, cap))
                            })
                    }))
            }))
    }
}

/// A round toggle that shows an application's own icon.
fn app_button(icon: Option<Arc<str>>, selected: bool) -> impl IntoElement {
    let container = if selected {
        color(ColorRole::SECONDARY_CONTAINER)
    } else {
        color(ColorRole::SURFACE_CONTAINER_HIGHEST)
    };
    let content = color(ColorRole::ON_SURFACE);
    div()
        .size(rem(40.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(RADIUS_FULL)
        .bg(container)
        .hover(move |s| s.bg(state::hovered(container, content)))
        .map(|this| match icon {
            Some(path) => this.child(
                img(std::path::PathBuf::from(&*path))
                    .size(rem(28.))
                    .rounded(RADIUS_SMALL),
            ),
            None => this.child(
                Icon::from(Symbol::APPS)
                    .size(rem(24.))
                    .color(color(ColorRole::ON_SURFACE_VARIANT)),
            ),
        })
}

impl Render for KeyboardView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(BAR_GAP))
            .child(self.render_bar(cx))
            .child(self.render_keys())
    }
}

/// Draws the keyboard with sample content.
pub fn snapshot(dir: &std::path::Path) -> anyhow::Result<()> {
    crate::overlays::keyboard::snapshot(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid() -> KeyGrid {
        let slot = |width: f32, key: bool| KeySlot {
            width,
            cap: key.then(|| KeyCap {
                label: KeyLabel::Letter("a".into()),
                modifier: 0,
                on_press: Rc::new(|_| {}),
                on_release: Rc::new(|| {}),
            }),
        };
        KeyGrid::new(&[
            vec![slot(1.0, true), slot(0.5, false), slot(1.5, true)],
            vec![slot(2.0, true), slot(1.0, true)],
        ])
    }

    #[test]
    fn panel_size_follows_the_keys() {
        assert_eq!(
            grid().panel_size(),
            [
                3.0 * KEY_UNIT + 2.0 * PAD,
                BAR_HEIGHT + BAR_GAP + 2.0 * KEY_UNIT + 2.0 * PAD
            ]
        );
    }

    #[test]
    fn zones() {
        let g = grid();
        let top = BAR_HEIGHT + BAR_GAP + PAD;
        assert_eq!(g.zone_at([5.0, 5.0]), Zone::Bar);
        assert_eq!(g.zone_at([5.0, BAR_HEIGHT + 1.0]), Zone::Outside);
        assert_eq!(g.zone_at([-1.0, 5.0]), Zone::Outside);
        assert_eq!(g.zone_at([1.0, top + 1.0]), Zone::Keys);
        assert_eq!(g.zone_at([PAD + 1.0, top + 1.0]), Zone::Key(0, 0));
        // the room between two keys of the first row
        assert_eq!(g.zone_at([PAD + KEY_UNIT * 1.25, top + 1.0]), Zone::Keys);
        assert_eq!(
            g.zone_at([PAD + KEY_UNIT * 1.6, top + 1.0]),
            Zone::Key(0, 2)
        );
        assert_eq!(
            g.zone_at([PAD + KEY_UNIT * 2.5, top + KEY_UNIT + 1.0]),
            Zone::Key(1, 1)
        );
        // below the last row, inside the surface's padding
        assert_eq!(
            g.zone_at([PAD + 1.0, top + 2.0 * KEY_UNIT + 1.0]),
            Zone::Keys
        );
    }
}
