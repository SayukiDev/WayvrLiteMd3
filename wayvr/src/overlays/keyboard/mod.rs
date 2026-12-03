use std::{
    cell::{Cell, RefCell},
    process::{Child, Command},
    rc::Rc,
    sync::{Arc, LazyLock, atomic::Ordering},
    time::{Duration, Instant},
};

use anyhow::Context;
use chrono::Local;
use glam::{Affine2, Affine3A, Quat, Vec3, vec3};
use gpui::{MouseButton, SharedString};
use regex::Regex;
use wgui::i18n::Translation;
use wlx_common::{
    config::{AltModifier, GeneralConfig},
    keyboard::KeyboardModel,
    overlays::{BackendAttrib, BackendAttribValue, ToastTopic},
    windowing::{OverlayWindowState, Positioning},
};

use crate::{
    KEYMAP_CHANGE,
    backend::input::{Haptics, HoverResult, PointerHit, PointerMode},
    config::none_if_0,
    overlays::toast::Toast,
    state::AppState,
    subsystem::hid::{
        ALT, ALTGR, CTRL, KeyModifier, SHIFT, SUPER, VirtualKey, WheelDelta, XkbKeymap,
        get_keymap_wl, get_keymap_x11,
    },
    ui::{
        self,
        panel::{Sizing, UiPanel},
        views::keyboard::{BarClock, BarOverlay, KeyGrid, KeyboardView, POINTERS, Zone},
    },
    windowing::{
        backend::{
            FrameMeta, OverlayBackend, OverlayEventData, OverlayLifetimeUpdate, RenderResources,
            ShouldRender,
        },
        window::{OverlayCategory, OverlayWindowConfig},
    },
};

mod builder;
mod layout;

use builder::{KeyHandlers, build_rows};

pub const KEYBOARD_NAME: &str = "kbd";
const AUTO_RELEASE_MODS: [KeyModifier; 5] = [SHIFT, CTRL, ALT, SUPER, ALTGR];
const SYSTEM_LAYOUT_ALIASES: [&str; 5] = ["mozc", "pinyin", "hangul", "sayura", "unikey"];
const CLOCK_INTERVAL: Duration = Duration::from_millis(100);

/// The pulse a hand gets when it moves onto or off a key.
const HOVER_HAPTICS: Haptics = Haptics {
    intensity: 0.1,
    duration: 0.01,
    frequency: 5.0,
};

/// The name that fcitx5 gives a plain keyboard layout, such as `keyboard-us`
/// or `keyboard-de-neo`.
static FCITX_LAYOUT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^keyboard-([^-]+)(?:-([^-]+))?$").unwrap());

fn keymap_layouts(config: &GeneralConfig, layout: &layout::Layout) -> Vec<Arc<str>> {
    if config.keyboard_layouts.is_empty() {
        vec![layout.native_layout.as_str().into()]
    } else {
        config.keyboard_layouts.clone()
    }
}

const fn alt_modifier_to_key(m: AltModifier) -> KeyModifier {
    match m {
        AltModifier::Shift => SHIFT,
        AltModifier::Ctrl => CTRL,
        AltModifier::Alt => ALT,
        AltModifier::Super => SUPER,
        AltModifier::AltGr => ALTGR,
        _ => 0,
    }
}

/// The keymap that the desktop uses right now: the one fcitx5 reports if it
/// is a plain layout, otherwise the compositor's or the X server's.
fn system_keymap(app: &AppState, model: &str) -> anyhow::Result<XkbKeymap> {
    let from_desktop = || {
        if app.feats.desktop_backend.is_wayland() {
            get_keymap_wl()
        } else {
            get_keymap_x11()
        }
    };

    let Ok(fcitx_layout) = app
        .dbus
        .fcitx_keymap()
        .context("Could not keymap via fcitx5, falling back to wayland")
        .inspect_err(|e| log::info!("{e:?}"))
    else {
        return from_desktop();
    };

    if let Some(captures) = FCITX_LAYOUT.captures(&fcitx_layout) {
        XkbKeymap::from_model_layout_variant(
            model,
            captures.get(1).map_or("", |g| g.as_str()),
            captures.get(2).map_or("", |g| g.as_str()),
        )
        .context("layout/variant is invalid")
    } else if SYSTEM_LAYOUT_ALIASES.contains(&fcitx_layout.as_str()) {
        log::debug!("{fcitx_layout} is an IME, switching to system layout.");
        from_desktop()
    } else {
        log::warn!("Unknown layout or IME '{fcitx_layout}', using system layout");
        from_desktop()
    }
}

fn clock(app: &AppState) -> BarClock {
    let locale = {
        let i18n = app.wgui_globals.i18n();
        let locale = i18n.get_locale();
        pure_rust_locales::Locale::try_from(locale.to_string().as_str())
            .unwrap_or(pure_rust_locales::Locale::en_US)
    };
    let time_format = if app.session.config.clock_12h {
        "%I:%M %p"
    } else {
        "%H:%M"
    };
    let now = Local::now();
    let text = |format: &str| SharedString::from(now.format_localized(format, locale).to_string());
    BarClock {
        time: text(time_format),
        weekday: text("%A"),
        date: text("%x"),
    }
}

pub fn create_keyboard(app: &mut AppState) -> anyhow::Result<OverlayWindowConfig> {
    let layout = match layout::Layout::load(app.session.config.keyboard_model) {
        Ok(layout) => layout,
        Err(e) => {
            log::error!("{e:?}");
            Toast::new(
                ToastTopic::Error,
                Some(Translation::from_translation_key("SETTINGS")),
                Translation::from_raw_text(e.to_string()),
            )
            .with_timeout(10.)
            .submit(app);

            layout::Layout::load(KeyboardModel::Iso)?
        }
    };

    let auto_labels = layout.auto_labels.unwrap_or(true);

    let width = layout.row_size * 0.05 * app.session.config.keyboard_scale;

    let keymap_switch_layouts = keymap_layouts(&app.session.config, &layout);

    let mut maybe_keymap = app
        .session
        .config
        .keyboard_layouts
        .first()
        .and_then(|name| XkbKeymap::from_name(name, &layout.model).ok())
        .or_else(|| system_keymap(app, &layout.model).ok())
        .or_else(|| {
            keymap_switch_layouts
                .first()
                .and_then(|name| XkbKeymap::from_name(name, &layout.model).ok())
        });

    if let Some(keymap) = maybe_keymap.as_ref() {
        app.hid_provider
            .keymap_changed(app.wvr_server.as_mut(), keymap);
    }

    if !auto_labels {
        maybe_keymap = None;
    }
    if maybe_keymap
        .as_ref()
        .is_some_and(|k| k.get_name().is_none())
    {
        log::error!("XKB keymap without a layout!");
    }

    let state = Rc::new(RefCell::new(KeyboardState {
        modifiers: 0,
        alt_modifier: alt_modifier_to_key(app.session.config.keyboard_middle_click_mode),
        processes: vec![],
        keymap_switch_layouts,
        keymap_switch_index: 0,
        keymap_switch_pending: false,
    }));

    let rows = build_rows(
        &layout,
        maybe_keymap.as_ref(),
        &state.borrow().keymap_switch_layouts,
        &|key| key_handlers(&state, key),
    );
    let grid = KeyGrid::new(&rows);

    let mut panel = UiPanel::new(Sizing::Fixed(grid.panel_size()), |_, _| {
        let mut view = KeyboardView::new(rows);
        view.clock = clock(app);
        view.handsfree = app.session.config.handsfree_pointer;
        view.can_mirror = cfg!(feature = "wayland") && app.feats.desktop_backend.is_wayland();
        view
    })?;
    let menu_open = panel.update(|view, _| view.menu_open.clone());

    let mut next_clock = Instant::now();
    panel.on_tick = Some(Box::new({
        let state = state.clone();
        move |view, cx, app| {
            let mut changed = false;

            let modifiers = state.borrow().modifiers;
            if view.modifiers != modifiers {
                view.modifiers = modifiers;
                changed = true;
            }

            let handsfree = app.session.config.handsfree_pointer;
            if std::mem::discriminant(&view.handsfree) != std::mem::discriminant(&handsfree) {
                view.handsfree = handsfree;
                changed = true;
            }

            let now = Instant::now();
            if now >= next_clock {
                next_clock = now + CLOCK_INTERVAL;
                let clock = clock(app);
                if view.clock != clock {
                    view.clock = clock;
                    changed = true;
                }
            }

            if changed {
                cx.notify();
            }
        }
    }));

    panel.on_notify = Some(Box::new({
        let state = state.clone();
        move |view, cx, app, event| {
            match event {
                OverlayEventData::OverlaysChanged(metas) => {
                    view.overlays = metas
                        .iter()
                        .map(|m| BarOverlay {
                            id: m.id,
                            name: m.name.clone(),
                            title: SharedString::from(
                                m.title.as_deref().unwrap_or(&m.name).to_string(),
                            ),
                            category: m.category,
                            icon: m.icon.clone(),
                            visible: m.visible,
                        })
                        .collect();
                }
                OverlayEventData::VisibleOverlaysChanged(visible) => {
                    for o in &mut view.overlays {
                        o.visible = visible.contains(&o.id);
                    }
                }
                OverlayEventData::ActiveSetChanged(set) => view.current_set = *set,
                OverlayEventData::NumSetsChanged(num) => view.num_sets = *num,
                OverlayEventData::SettingsChanged => {
                    state.borrow_mut().alt_modifier =
                        alt_modifier_to_key(app.session.config.keyboard_middle_click_mode);
                    view.clock = clock(app);
                }
                _ => return Ok(()),
            }
            cx.notify();
            Ok(())
        }
    }));

    let mut backend = KeyboardBackend {
        panel,
        state,
        active_layout: maybe_keymap
            .as_ref()
            .and_then(|k| k.get_name().map(String::from)),
        keymap: maybe_keymap,
        layout,
        grid,
        menu_open,
        hovered: [None; POINTERS],
        key_held: [false; POINTERS],
        forwarded: [false; POINTERS],
        gpui_pointer: None,
    };
    backend.panel.tick(app)?;

    Ok(OverlayWindowConfig {
        name: KEYBOARD_NAME.into(),
        category: OverlayCategory::Keyboard,
        default_state: OverlayWindowState {
            grabbable: true,
            positioning: Positioning::Anchored,
            interactable: true,
            curvature: none_if_0(app.session.config.default_curvature),
            alpha: app.session.config.default_opacity,
            transform: Affine3A::from_scale_rotation_translation(
                Vec3::ONE * width,
                Quat::from_rotation_x(-10f32.to_radians()),
                vec3(0.0, -0.65, -0.5),
            ),
            ..OverlayWindowState::default()
        },
        ..OverlayWindowConfig::from_backend(Box::new(backend))
    })
}

/// The keyboard overlay. The bar on top is driven by GPUI through the panel;
/// the keys are driven from here, one hand at a time, so that both hands can
/// point at keys and hold them down at once.
struct KeyboardBackend {
    panel: UiPanel<KeyboardView>,
    state: Rc<RefCell<KeyboardState>>,
    layout: layout::Layout,
    /// The keymap that the key caps are labelled after.
    keymap: Option<XkbKeymap>,
    /// The XKB layout name of `keymap`.
    active_layout: Option<String>,
    grid: KeyGrid,
    menu_open: Rc<Cell<bool>>,
    /// The key each hand points at, as the view was last told.
    hovered: [Option<(usize, usize)>; POINTERS],
    /// Hands that hold a key down.
    key_held: [bool; POINTERS],
    /// Hands whose press was passed on to GPUI and whose release has to be too.
    forwarded: [bool; POINTERS],
    /// The hand that GPUI's pointer follows. GPUI knows one pointer; letting
    /// it follow both hands would make it jump between them on every frame.
    gpui_pointer: Option<usize>,
}

impl KeyboardBackend {
    /// Makes the key caps anew, labelled after `keymap`.
    fn show_keymap(&mut self, keymap: Option<XkbKeymap>) {
        let rows = build_rows(
            &self.layout,
            keymap.as_ref(),
            &self.state.borrow().keymap_switch_layouts,
            &|key| key_handlers(&self.state, key),
        );
        self.grid = KeyGrid::new(&rows);
        self.active_layout = keymap.as_ref().and_then(|k| k.get_name().map(String::from));
        self.keymap = keymap;
        self.panel.update(|view, cx| {
            view.rows = rows;
            cx.notify();
        });
    }

    /// Labels the keys after `keymap`. Returns false if they already are.
    fn switch_keymap(&mut self, keymap: &XkbKeymap) -> bool {
        if !self.layout.auto_labels.unwrap_or(true) {
            return false;
        }

        let Some(layout_name) = keymap.get_name() else {
            log::error!("XKB keymap without a layout!");
            return false;
        };

        if self.active_layout.as_deref() == Some(layout_name) {
            return false;
        }
        self.show_keymap(Some(keymap.clone()));
        true
    }

    fn switch_keymap_by_name(
        &mut self,
        keymap_name: &str,
        app: &mut AppState,
    ) -> anyhow::Result<bool> {
        let keymap = XkbKeymap::from_name(keymap_name, &self.layout.model)?;
        app.hid_provider
            .keymap_changed(app.wvr_server.as_mut(), &keymap);
        Ok(self.switch_keymap(&keymap))
    }

    /// Follows the keymap that the desktop has switched to.
    fn auto_switch_keymap(&mut self, app: &mut AppState) -> anyhow::Result<bool> {
        let keymap = system_keymap(app, &self.layout.model)?;
        app.hid_provider
            .keymap_changed(app.wvr_server.as_mut(), &keymap);
        Ok(self.switch_keymap(&keymap))
    }

    /// Takes over the list of layouts that the layout key cycles through and
    /// starts again from the first one.
    fn reload_keymap_switch_layouts(&mut self, app: &mut AppState) {
        let layouts = keymap_layouts(&app.session.config, &self.layout);
        let first = layouts.first().cloned();

        {
            let mut state = self.state.borrow_mut();
            state.keymap_switch_layouts = layouts;
            state.keymap_switch_index = 0;
            state.keymap_switch_pending = false;
        }

        // The layout key holds the list too, so the keys are made anew even
        // if the keymap stays the same.
        self.active_layout = None;
        let mut switched = false;
        if self.layout.auto_labels.unwrap_or(true)
            && let Some(first) = first
        {
            switched = self
                .switch_keymap_by_name(&first, app)
                .inspect_err(|e| log::warn!("Could not switch to layout '{first}': {e:?}"))
                .unwrap_or(false);
        }
        if !switched {
            self.show_keymap(self.keymap.clone());
        }
    }

    fn zone(&self, hit: &PointerHit) -> Zone {
        let [w, h] = self.grid.panel_size();
        self.grid.zone_at([hit.uv.x * w, hit.uv.y * h])
    }

    /// Whether GPUI handles the pointer at `zone`. It handles the bar, and
    /// everything while a menu is open, because a menu covers part of the keys.
    fn uses_gpui(&self, zone: Zone) -> bool {
        self.menu_open.get() || zone == Zone::Bar
    }

    /// Tells the view which key a hand points at. Returns true if that changed.
    fn set_key_hover(&mut self, pointer: usize, key: Option<(usize, usize)>) -> bool {
        let Some(hovered) = self.hovered.get_mut(pointer) else {
            return false;
        };
        if *hovered == key {
            return false;
        }
        *hovered = key;
        self.panel
            .update(|view, cx| view.set_hover(pointer, key, cx));
        true
    }

    /// Releases the key that a hand holds down, if any.
    fn release_key(&mut self, app: &mut AppState, pointer: usize) {
        if self
            .key_held
            .get_mut(pointer)
            .is_some_and(|held| std::mem::take(held))
        {
            self.panel.update(|view, cx| view.release(pointer, cx));
            ui::drain(app);
        }
    }
}

const fn mouse_button(mode: PointerMode) -> Option<MouseButton> {
    match mode {
        PointerMode::Left => Some(MouseButton::Left),
        PointerMode::Right => Some(MouseButton::Right),
        PointerMode::Middle => Some(MouseButton::Middle),
        PointerMode::Special => None,
    }
}

impl OverlayBackend for KeyboardBackend {
    fn init(&mut self, app: &mut AppState) -> anyhow::Result<()> {
        self.panel.init(app)
    }

    fn pause(&mut self, app: &mut AppState) -> anyhow::Result<()> {
        // nothing may stay down or lit while the keyboard is hidden
        for pointer in 0..POINTERS {
            self.release_key(app, pointer);
            self.set_key_hover(pointer, None);
        }
        self.state.borrow_mut().modifiers = 0;
        app.hid_provider
            .set_modifiers_routed(app.wvr_server.as_mut(), 0);
        self.panel.pause(app)
    }

    fn resume(&mut self, app: &mut AppState) -> anyhow::Result<()> {
        self.panel.resume(app)
    }

    fn on_lifetime_update(&mut self, update: OverlayLifetimeUpdate) {
        self.panel.on_lifetime_update(update);
    }

    fn should_render(&mut self, app: &mut AppState) -> anyhow::Result<ShouldRender> {
        while KEYMAP_CHANGE.swap(false, Ordering::Relaxed) {
            if let Err(e) = self.auto_switch_keymap(app) {
                log::warn!("{e:?}");
            }
        }

        // the layout key was pressed
        let pending = {
            let mut state = self.state.borrow_mut();
            if std::mem::take(&mut state.keymap_switch_pending) {
                state
                    .keymap_switch_layouts
                    .get(state.keymap_switch_index)
                    .cloned()
            } else {
                None
            }
        };
        if let Some(name) = pending
            && let Err(e) = self.switch_keymap_by_name(&name, app)
        {
            log::warn!("{e:?}");
        }

        self.panel.should_render(app)
    }

    fn render(&mut self, app: &mut AppState, rdr: &mut RenderResources) -> anyhow::Result<()> {
        self.panel.render(app, rdr)
    }

    fn frame_meta(&mut self) -> Option<FrameMeta> {
        self.panel.frame_meta()
    }

    fn notify(&mut self, app: &mut AppState, event_data: OverlayEventData) -> anyhow::Result<()> {
        if matches!(event_data, OverlayEventData::KeyboardLayoutsChanged) {
            self.reload_keymap_switch_layouts(app);
            return Ok(());
        }
        self.panel.notify(app, event_data)
    }

    fn on_hover(&mut self, app: &mut AppState, hit: &PointerHit) -> HoverResult {
        let pointer = hit.pointer;
        let zone = self.zone(hit);

        if self.uses_gpui(zone) {
            let left_key = self.set_key_hover(pointer, None);
            if self.gpui_pointer.is_none_or(|p| p == pointer) {
                self.gpui_pointer = Some(pointer);
                let mut result = self.panel.on_hover(app, hit);
                if left_key && result.haptics.is_none() {
                    result.haptics = Some(HOVER_HAPTICS);
                }
                return result;
            }
            // GPUI's pointer is with the other hand until this one clicks
            return HoverResult {
                consume: self.menu_open.get() || zone != Zone::Outside,
                haptics: left_key.then_some(HOVER_HAPTICS),
            };
        }

        if self.gpui_pointer == Some(pointer) {
            // moved from the bar to the keys
            self.panel.on_left(app, pointer);
            self.gpui_pointer = None;
        }
        let key = match zone {
            Zone::Key(row, col) => Some((row, col)),
            _ => None,
        };
        let changed = self.set_key_hover(pointer, key);
        HoverResult {
            consume: zone != Zone::Outside,
            haptics: changed.then_some(HOVER_HAPTICS),
        }
    }

    fn on_left(&mut self, app: &mut AppState, pointer: usize) {
        self.set_key_hover(pointer, None);
        if self.gpui_pointer == Some(pointer) {
            self.panel.on_left(app, pointer);
            self.gpui_pointer = None;
        }
    }

    fn on_pointer(&mut self, app: &mut AppState, hit: &PointerHit, pressed: bool) {
        let pointer = hit.pointer;
        if pointer >= POINTERS {
            return;
        }

        if !pressed {
            // A release ends what the press began, wherever the hand points
            // by now.
            if std::mem::take(&mut self.forwarded[pointer]) {
                self.panel.on_pointer(app, hit, false);
            }
            self.release_key(app, pointer);
            return;
        }

        let zone = self.zone(hit);
        if self.uses_gpui(zone) {
            // the hand that clicks becomes GPUI's pointer
            if self.gpui_pointer != Some(pointer) {
                if let Some(other) = self.gpui_pointer {
                    self.panel.on_left(app, other);
                }
                self.gpui_pointer = Some(pointer);
                self.panel.on_hover(app, hit);
            }
            self.forwarded[pointer] = true;
            self.panel.on_pointer(app, hit, true);
        } else if let Zone::Key(row, col) = zone
            && let Some(button) = mouse_button(hit.mode)
        {
            self.key_held[pointer] = true;
            self.panel
                .update(|view, cx| view.press(pointer, row, col, button, cx));
            ui::drain(app);
        }
    }

    fn on_scroll(&mut self, app: &mut AppState, hit: &PointerHit, delta: WheelDelta) {
        if self.uses_gpui(self.zone(hit)) {
            self.panel.on_scroll(app, hit, delta);
        }
    }

    fn get_interaction_transform(&mut self) -> Option<Affine2> {
        self.panel.get_interaction_transform()
    }

    fn get_attrib(&self, _attrib: BackendAttrib) -> Option<BackendAttribValue> {
        None
    }

    fn set_attrib(&mut self, _app: &mut AppState, _value: BackendAttribValue) -> bool {
        false
    }
}

/// What the keys act on.
struct KeyboardState {
    /// The modifiers that are set, whether held or latched.
    modifiers: KeyModifier,
    /// The modifier that a middle click adds to a key.
    alt_modifier: KeyModifier,
    processes: Vec<Child>,
    /// The layouts that the layout key cycles through.
    keymap_switch_layouts: Vec<Arc<str>>,
    keymap_switch_index: usize,
    /// Set by the layout key. The backend switches before the next frame.
    keymap_switch_pending: bool,
}

#[derive(Debug)]
enum KeyButtonData {
    Key {
        vk: VirtualKey,
        pressed: Cell<bool>,
    },
    Modifier {
        modifier: KeyModifier,
        /// Set by a press that latches the modifier: its release then leaves
        /// the modifier set, for the next key or the next press to clear.
        sticky: Cell<bool>,
    },
    Macro {
        verbs: Vec<(VirtualKey, bool)>,
    },
    Exec {
        program: String,
        args: Vec<String>,
        release_program: Option<String>,
        release_args: Vec<String>,
    },
    KeymapSwitch {
        layouts: Vec<Arc<str>>,
    },
}

/// Something a key press or release does outside of the keyboard's own state.
#[derive(Debug, PartialEq, Eq)]
enum Effect {
    /// Send the set of modifiers.
    Modifiers(KeyModifier),
    /// Send a key going down (true) or up.
    Key(VirtualKey, bool),
    Spawn {
        program: String,
        args: Vec<String>,
    },
    /// Play the key click.
    Click,
    /// Tell the user that there is no layout to switch to.
    NoKeymaps,
}

impl KeyboardState {
    /// A key goes down. `button` is the pointer mode it was pressed in: the
    /// right button adds Shift to an ordinary key, the middle one the
    /// configured modifier.
    fn press(&mut self, key: &KeyButtonData, button: MouseButton) -> Vec<Effect> {
        match key {
            KeyButtonData::Key { vk, pressed } => {
                self.modifiers |= match button {
                    MouseButton::Right => SHIFT,
                    MouseButton::Middle => self.alt_modifier,
                    _ => 0,
                };
                pressed.set(true);
                vec![
                    Effect::Modifiers(self.modifiers),
                    Effect::Key(*vk, true),
                    Effect::Click,
                ]
            }
            KeyButtonData::Modifier { modifier, sticky } => {
                sticky.set(self.modifiers & *modifier == 0);
                self.modifiers |= *modifier;
                vec![Effect::Modifiers(self.modifiers), Effect::Click]
            }
            KeyButtonData::Macro { verbs } => verbs
                .iter()
                .map(|(vk, down)| Effect::Key(*vk, *down))
                .chain([Effect::Click])
                .collect(),
            KeyButtonData::Exec { program, args, .. } => vec![
                Effect::Spawn {
                    program: program.clone(),
                    args: args.clone(),
                },
                Effect::Click,
            ],
            KeyButtonData::KeymapSwitch { layouts } => {
                if layouts.is_empty() {
                    return vec![Effect::NoKeymaps];
                }
                self.keymap_switch_index = (self.keymap_switch_index + 1) % layouts.len();
                self.keymap_switch_pending = true;
                vec![Effect::Click]
            }
        }
    }

    /// A key that was pressed comes up again.
    fn release(&mut self, key: &KeyButtonData) -> Vec<Effect> {
        match key {
            KeyButtonData::Key { vk, pressed } => {
                pressed.set(false);
                // an ordinary key uses up the latched modifiers
                for m in &AUTO_RELEASE_MODS {
                    self.modifiers &= !*m;
                }
                vec![Effect::Key(*vk, false), Effect::Modifiers(self.modifiers)]
            }
            KeyButtonData::Modifier { modifier, sticky } => {
                if sticky.get() {
                    vec![]
                } else {
                    self.modifiers &= !*modifier;
                    vec![Effect::Modifiers(self.modifiers)]
                }
            }
            KeyButtonData::Exec {
                release_program: Some(program),
                release_args,
                ..
            } => vec![Effect::Spawn {
                program: program.clone(),
                args: release_args.clone(),
            }],
            _ => vec![],
        }
    }

    fn run(&mut self, app: &mut AppState, effects: Vec<Effect>) {
        for effect in effects {
            match effect {
                Effect::Modifiers(modifiers) => {
                    app.hid_provider
                        .set_modifiers_routed(app.wvr_server.as_mut(), modifiers);
                }
                Effect::Key(vk, down) => {
                    app.hid_provider
                        .send_key_routed(app.wvr_server.as_mut(), vk, down);
                }
                Effect::Spawn { program, args } => {
                    // Reap previous processes
                    self.processes
                        .retain_mut(|child| !matches!(child.try_wait(), Ok(Some(_))));

                    if let Ok(child) = Command::new(program).args(args).spawn() {
                        self.processes.push(child);
                    }
                }
                Effect::Click => {
                    if app.session.config.keyboard_sound_enabled {
                        app.audio.play_sample("key_click");
                    }
                }
                Effect::NoKeymaps => {
                    Toast::new(
                        ToastTopic::System,
                        Some(Translation::from_translation_key(
                            "TOAST.NO_KEYMAPS_CONFIGURED",
                        )),
                        Translation::from_translation_key("TOAST.NO_KEYMAPS_CONFIGURED_HELP"),
                    )
                    .with_timeout(5.)
                    .submit(app);
                }
            }
        }
    }
}

/// What a key cap does when it is pressed and released: it changes the
/// keyboard's state and sends the keys, as soon as the app state can be had.
fn key_handlers(state: &Rc<RefCell<KeyboardState>>, key: Rc<KeyButtonData>) -> KeyHandlers {
    let on_press = {
        let (state, key) = (state.clone(), key.clone());
        move |button| {
            let (state, key) = (state.clone(), key.clone());
            ui::post(move |app| {
                let mut state = state.borrow_mut();
                let effects = state.press(&key, button);
                state.run(app, effects);
            });
        }
    };
    let on_release = {
        let state = state.clone();
        move || {
            let (state, key) = (state.clone(), key.clone());
            ui::post(move |app| {
                let mut state = state.borrow_mut();
                let effects = state.release(&key);
                state.run(app, effects);
            });
        }
    };
    (Rc::new(on_press), Rc::new(on_release))
}

/// Draws the keyboard with sample content. There is no app state here, so the
/// keys change a keyboard state of their own and send nothing.
pub fn snapshot(dir: &std::path::Path) -> anyhow::Result<()> {
    use crate::ui::snapshot::{Shot, overlay_id};

    let layout = layout::Layout::load(KeyboardModel::Iso)?;
    let layouts: Vec<Arc<str>> = vec!["us".into(), "de".into()];

    let open = |keymap_name: &str| -> anyhow::Result<_> {
        let keymap = XkbKeymap::from_name(keymap_name, &layout.model)
            .inspect_err(|e| log::warn!("no keymap '{keymap_name}': {e:?}"))
            .ok();
        let state = Rc::new(RefCell::new(KeyboardState {
            modifiers: 0,
            alt_modifier: CTRL,
            processes: vec![],
            keymap_switch_layouts: layouts.clone(),
            keymap_switch_index: 0,
            keymap_switch_pending: false,
        }));
        let rows = build_rows(&layout, keymap.as_ref(), &layouts, &|key| {
            let (press_state, press_key) = (state.clone(), key.clone());
            let release_state = state.clone();
            (
                Rc::new(move |button| {
                    press_state.borrow_mut().press(&press_key, button);
                }),
                Rc::new(move || {
                    release_state.borrow_mut().release(&key);
                }),
            )
        });
        let grid = KeyGrid::new(&rows);
        let shot = Shot::open(Sizing::Fixed(grid.panel_size()), |_, _| {
            let mut view = KeyboardView::new(rows);
            view.clock = BarClock {
                time: "14:52".into(),
                weekday: "Thursday".into(),
                date: "2026/12/03".into(),
            };
            view.num_sets = 3;
            view.current_set = Some(0);
            view
        })?;
        Ok((shot, state, grid))
    };
    // the middle of a key, as a position on the panel from 0 to 1
    let uv_of = |grid: &KeyGrid, label: &str, shot: &Shot<KeyboardView>| {
        let [w, h] = grid.panel_size();
        ui::with_app(|cx| {
            use crate::ui::views::keyboard::{BAR_GAP, BAR_HEIGHT, KEY_UNIT, KeyLabel, PAD};
            let view = shot.view.read(cx);
            for (r, row) in view.rows.iter().enumerate() {
                let mut x = PAD;
                for slot in row {
                    let width = slot.width * KEY_UNIT;
                    let found = slot.cap.as_ref().is_some_and(|cap| match &cap.label {
                        KeyLabel::Icon(s) | KeyLabel::Letter(s) | KeyLabel::Other(s) => s == label,
                        KeyLabel::LetterAltGr { main, .. }
                        | KeyLabel::Symbol { main, .. }
                        | KeyLabel::SymbolAltGr { main, .. } => main == label,
                    });
                    if found {
                        let y = (r as f32 + 0.5).mul_add(KEY_UNIT, BAR_HEIGHT + BAR_GAP + PAD);
                        return Some([(x + width / 2.0) / w, y / h]);
                    }
                    x += width;
                }
            }
            None
        })
    };
    let key_of = |grid: &KeyGrid, uv: Option<[f32; 2]>| {
        let [w, h] = grid.panel_size();
        match uv.map(|uv| grid.zone_at([uv[0] * w, uv[1] * h])) {
            Some(Zone::Key(row, col)) => Some((row, col)),
            _ => None,
        }
    };

    // as it comes up
    let (mut shot, _, _) = open("us")?;
    shot.save(dir, "keyboard")?;

    // Shift latched by a click, one hand on a key and the other holding one down
    let (mut shot, state, grid) = open("us")?;
    let shift = key_of(&grid, uv_of(&grid, "shift", &shot));
    let hover = key_of(&grid, uv_of(&grid, "G", &shot));
    let hold = key_of(&grid, uv_of(&grid, "K", &shot));
    ui::with_app(|cx| {
        shot.view.update(cx, |view, cx| {
            if let Some((row, col)) = shift {
                view.press(0, row, col, MouseButton::Left, cx);
                view.release(0, cx);
            }
            view.set_hover(0, hover, cx);
            if let Some((row, col)) = hold {
                view.set_hover(1, hold, cx);
                view.press(1, row, col, MouseButton::Left, cx);
            }
            view.modifiers = state.borrow().modifiers;
        });
    });
    shot.save(dir, "keyboard-latched")?;

    // a layout with AltGr, and the bar with overlays on it
    let (mut shot, _, grid) = open("de")?;
    let overlay = |n, name: &str, category, visible| BarOverlay {
        id: overlay_id(n),
        name: name.into(),
        title: name.into(),
        category,
        icon: None,
        visible,
    };
    ui::with_app(|cx| {
        shot.view.update(cx, |view, cx| {
            view.overlays = vec![
                overlay(1, "DP-1", OverlayCategory::Screen, true),
                overlay(2, "HDMI-A-1", OverlayCategory::Screen, false),
                overlay(3, "M-3", OverlayCategory::Mirror, true),
                overlay(4, "dash", OverlayCategory::Dashboard, true),
                overlay(5, "Some app", OverlayCategory::WayVR, true),
                overlay(6, "Other app", OverlayCategory::WayVR, false),
            ];
            view.can_mirror = true;
            cx.notify();
        });
    });
    shot.save(dir, "keyboard-bar")?;

    // The bar is driven through GPUI's pointer, as a hand would drive it.
    // The positions are those of the sample content above.
    let [w, h] = grid.panel_size();
    let at = |x: f32, y: f32| glam::vec2(x / w, y / h);
    let click = |shot: &mut Shot<KeyboardView>, uv, mode| {
        shot.surface.hover(0, uv);
        shot.surface.button(0, uv, mode, true);
        shot.surface.button(0, uv, mode, false);
    };

    // pointing at a set shows its tooltip
    shot.surface.hover(0, at(850.0, 32.0));
    shot.settle(120);
    shot.save(dir, "keyboard-tooltip")?;

    // a click on a screen opens its menu
    click(&mut shot, at(107.0, 32.0), PointerMode::Left);
    shot.save(dir, "keyboard-menu-screen")?;

    // a click on the menu button closes that one and opens the main menu
    click(&mut shot, at(725.0, 32.0), PointerMode::Left);
    click(&mut shot, at(725.0, 32.0), PointerMode::Left);
    shot.save(dir, "keyboard-menu")?;

    // its second item opens the handsfree modes beside it
    click(&mut shot, at(800.0, 126.0), PointerMode::Left);
    shot.save(dir, "keyboard-menu-handsfree")?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> KeyboardState {
        KeyboardState {
            modifiers: 0,
            alt_modifier: CTRL,
            processes: vec![],
            keymap_switch_layouts: vec!["us".into(), "de".into(), "fr".into()],
            keymap_switch_index: 0,
            keymap_switch_pending: false,
        }
    }

    fn key(vk: VirtualKey) -> KeyButtonData {
        KeyButtonData::Key {
            vk,
            pressed: false.into(),
        }
    }

    fn modifier(modifier: KeyModifier) -> KeyButtonData {
        KeyButtonData::Modifier {
            modifier,
            sticky: false.into(),
        }
    }

    #[test]
    fn key_goes_down_and_up() {
        let mut s = state();
        let a = key(VirtualKey::A);
        assert_eq!(
            s.press(&a, MouseButton::Left),
            [
                Effect::Modifiers(0),
                Effect::Key(VirtualKey::A, true),
                Effect::Click
            ]
        );
        assert_eq!(
            s.release(&a),
            [Effect::Key(VirtualKey::A, false), Effect::Modifiers(0)]
        );
    }

    #[test]
    fn modifier_latches_until_the_next_key() {
        let mut s = state();
        let shift = modifier(SHIFT);
        let a = key(VirtualKey::A);

        assert_eq!(
            s.press(&shift, MouseButton::Left),
            [Effect::Modifiers(SHIFT), Effect::Click]
        );
        // the release leaves it set
        assert_eq!(s.release(&shift), []);
        assert_eq!(s.modifiers, SHIFT);

        assert_eq!(
            s.press(&a, MouseButton::Left)[..2],
            [Effect::Modifiers(SHIFT), Effect::Key(VirtualKey::A, true)]
        );
        assert_eq!(
            s.release(&a),
            [Effect::Key(VirtualKey::A, false), Effect::Modifiers(0)]
        );
        assert_eq!(s.modifiers, 0);
    }

    #[test]
    fn second_press_unlatches_a_modifier() {
        let mut s = state();
        let ctrl = modifier(CTRL);
        s.press(&ctrl, MouseButton::Left);
        s.release(&ctrl);
        assert_eq!(s.modifiers, CTRL);

        s.press(&ctrl, MouseButton::Left);
        assert_eq!(s.modifiers, CTRL);
        assert_eq!(s.release(&ctrl), [Effect::Modifiers(0)]);
        assert_eq!(s.modifiers, 0);
    }

    #[test]
    fn pointer_mode_adds_a_modifier_to_one_key() {
        let mut s = state();
        let a = key(VirtualKey::A);

        assert_eq!(s.press(&a, MouseButton::Right)[0], Effect::Modifiers(SHIFT));
        assert_eq!(s.release(&a)[1], Effect::Modifiers(0));

        // the middle button gives the configured modifier
        assert_eq!(s.press(&a, MouseButton::Middle)[0], Effect::Modifiers(CTRL));
        assert_eq!(s.release(&a)[1], Effect::Modifiers(0));
    }

    #[test]
    fn locks_outlive_a_key() {
        let mut s = state();
        let caps = modifier(crate::subsystem::hid::CAPS_LOCK);
        let a = key(VirtualKey::A);
        s.press(&caps, MouseButton::Left);
        s.release(&caps);
        s.press(&a, MouseButton::Left);
        s.release(&a);
        assert_eq!(s.modifiers, crate::subsystem::hid::CAPS_LOCK);
    }

    #[test]
    fn macro_sends_its_keys_on_press() {
        let mut s = state();
        let m = KeyButtonData::Macro {
            verbs: vec![(VirtualKey::LCtrl, true), (VirtualKey::LCtrl, false)],
        };
        assert_eq!(
            s.press(&m, MouseButton::Left),
            [
                Effect::Key(VirtualKey::LCtrl, true),
                Effect::Key(VirtualKey::LCtrl, false),
                Effect::Click
            ]
        );
        assert_eq!(s.release(&m), []);
    }

    #[test]
    fn exec_runs_on_press_and_on_release() {
        let mut s = state();
        let exec = KeyButtonData::Exec {
            program: "down".into(),
            args: vec!["1".into()],
            release_program: Some("up".into()),
            release_args: vec![],
        };
        assert_eq!(
            s.press(&exec, MouseButton::Left)[0],
            Effect::Spawn {
                program: "down".into(),
                args: vec!["1".into()]
            }
        );
        assert_eq!(
            s.release(&exec),
            [Effect::Spawn {
                program: "up".into(),
                args: vec![]
            }]
        );
    }

    #[test]
    fn layout_key_cycles() {
        let mut s = state();
        let switch = KeyButtonData::KeymapSwitch {
            layouts: s.keymap_switch_layouts.clone(),
        };
        for expected in [1, 2, 0] {
            s.keymap_switch_pending = false;
            assert_eq!(s.press(&switch, MouseButton::Left), [Effect::Click]);
            assert!(s.keymap_switch_pending);
            assert_eq!(s.keymap_switch_index, expected);
        }

        let none = KeyButtonData::KeymapSwitch { layouts: vec![] };
        s.keymap_switch_pending = false;
        assert_eq!(s.press(&none, MouseButton::Left), [Effect::NoKeymaps]);
        assert!(!s.keymap_switch_pending);
    }
}
