//! The Settings tab: the categories on the left, the settings of the selected
//! one on the right.
//!
//! What the settings are is in `settings/model.rs`; this file draws them. A
//! control changes the page's own copy of a value right away and posts the
//! change to the app, whose answer comes back through [`SettingsPage::set_data`].

mod flags;
mod model;
mod pickers;

use std::{rc::Rc, str::FromStr};

use gpui::{
    AnyElement, App, AppContext, ClickEvent, Context, Div, ElementId, Entity, InteractiveElement,
    IntoElement, ParentElement, Render, Rgba, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, div, prelude::FluentBuilder,
};
use gpui_kit::base::slider::{SliderEvent, SliderState, SliderValue};
use gpui_kit_material::{
    color::themes,
    icons::{Icon, Symbol},
    motion,
    prelude::*,
    theme,
    tokens::state,
};
use wlx_common::{
    config::{SettingType, UI_ACCENT_SYSTEM, UiThemeMode},
    config_io::ConfigRoot,
    dash_interface::{ConfigChangeKind, DashBackendTask, DashInterface},
};

use super::{close_popup, confirm, open_popup, resync, toast, tr};
use crate::{
    overlays::dashboard::DashInterfaceLive,
    ui::{
        self,
        kit::{TypeExt, control},
    },
};
use flags::flag;
use model::{CATEGORIES, Category, Choice, Item, Value};
use pickers::{KeyboardLayoutsView, ListSelector};

pub use model::SettingsData;

/// Width of a slider in a row.
const SLIDER_WIDTH: f32 = 260.;
/// How many time zones the watch shows.
const TIMEZONES: usize = 2;

/// A handler of a click on a row.
type OnClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// One row of a group of settings, before it knows its place in the group.
struct Row {
    id: ElementId,
    label: SharedString,
    help: Option<SharedString>,
    /// Whether the row says that a change needs a restart.
    restart: bool,
    /// The control at the end of the row.
    trailing: Option<AnyElement>,
    /// Content below the label, as wide as the row.
    below: Option<AnyElement>,
    /// Makes the whole row a button.
    on_click: Option<OnClick>,
}

impl Row {
    fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            help: None,
            restart: false,
            trailing: None,
            below: None,
            on_click: None,
        }
    }

    /// A row for one of the settings in the config, with its name and
    /// explanation.
    fn setting(setting: SettingType) -> Self {
        let mut row = Self::new(("row", setting as usize), tr(model::title_key(setting)));
        row.help = model::help_key(setting).map(|key| flow(&tr(key)));
        row.restart = model::requires_restart(setting);
        row
    }

    fn trailing(mut self, trailing: impl IntoElement) -> Self {
        self.trailing = Some(trailing.into_any_element());
        self
    }

    fn below(mut self, below: impl IntoElement) -> Self {
        self.below = Some(below.into_any_element());
        self
    }

    fn on_click(mut self, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(on_click));
        self
    }

    /// The row as a tile with the given outer corners.
    fn into_tile(self, outer: OuterCorners) -> AnyElement {
        let scale = TileScale::Regular;
        let background = color(ColorRole::SURFACE_CONTAINER);
        let text = scale
            .text(self.id.clone(), self.label, self.help)
            .when(self.restart, |text| {
                text.child(
                    div()
                        .text_size(scale.support_size())
                        .line_height(scale.support_line_height())
                        .text_color(color(ColorRole::ERROR))
                        .child(tr("APP_SETTINGS.REQUIRES_RESTART")),
                )
            });
        let tile = tile(outer)
            .id(self.id)
            .bg(background)
            .min_h(rem(64.))
            .px(ITEM_INSET)
            .py(rem(12.))
            .flex()
            .flex_col()
            .justify_center()
            .gap(rem(12.))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(scale.gap())
                    .child(text)
                    .children(self.trailing.map(|t| div().flex_none().child(t))),
            )
            .children(self.below);
        match self.on_click {
            Some(on_click) => tile
                .cursor_pointer()
                .hover(move |style| {
                    style.bg(state::hovered(background, color(ColorRole::ON_SURFACE)))
                })
                .on_hover(|hovered, _, _| {
                    if *hovered {
                        ui::haptic();
                    }
                })
                .on_click(on_click)
                .into_any_element(),
            None => tile.into_any_element(),
        }
    }
}

/// A titled group of rows.
fn group(id: impl Into<SharedString>, title: SharedString, rows: Vec<Row>) -> TileGroup {
    rows.into_iter()
        .fold(TileGroup::new(id, title), |group, row| {
            group.tile(move |outer| row.into_tile(outer))
        })
}

/// Joins the lines of a text that was broken by hand to fit a narrow
/// tooltip: a line break stays only where the next line does not go on with
/// the sentence.
fn flow(text: &str) -> SharedString {
    let mut out = String::with_capacity(text.len());
    for line in text.split('\n') {
        if !out.is_empty() {
            out.push(if line.starts_with(char::is_lowercase) {
                ' '
            } else {
                '\n'
            });
        }
        out.push_str(line);
    }
    out.into()
}

fn format_number(value: f32, step: f32) -> String {
    if step >= 1. {
        format!("{value:.0}")
    } else if step >= 0.1 {
        format!("{value:.1}")
    } else {
        format!("{value:.2}")
    }
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-4
}

/// The slider of one number setting, or of the two settings of a range.
struct SliderEntry {
    setting: SettingType,
    upper: Option<SettingType>,
    state: Entity<SliderState>,
    /// The values the slider stands for.
    shown: (f32, f32),
    _subscription: Subscription,
}

/// The things under Troubleshooting.
#[derive(Clone, Copy)]
enum Remedy {
    ClearPipewireTokens,
    ClearSavedState,
    DeleteAllConfigs,
}

impl Remedy {
    const ALL: [Self; 3] = [
        Self::ClearPipewireTokens,
        Self::ClearSavedState,
        Self::DeleteAllConfigs,
    ];

    const fn title_key(self) -> &'static str {
        match self {
            Self::ClearPipewireTokens => "APP_SETTINGS.CLEAR_PIPEWIRE_TOKENS",
            Self::ClearSavedState => "APP_SETTINGS.CLEAR_SAVED_STATE",
            Self::DeleteAllConfigs => "APP_SETTINGS.DELETE_ALL_CONFIGS",
        }
    }

    const fn help_key(self) -> &'static str {
        match self {
            Self::ClearPipewireTokens => "APP_SETTINGS.CLEAR_PIPEWIRE_TOKENS_HELP",
            Self::ClearSavedState => "APP_SETTINGS.CLEAR_SAVED_STATE_HELP",
            Self::DeleteAllConfigs => "APP_SETTINGS.DELETE_ALL_CONFIGS_HELP",
        }
    }

    const fn symbol(self) -> Symbol {
        match self {
            Self::ClearPipewireTokens => Symbol::CAST,
            Self::ClearSavedState => Symbol::RESTART_ALT,
            Self::DeleteAllConfigs => Symbol::DELETE_FOREVER,
        }
    }

    fn run(self) -> std::io::Result<()> {
        let conf_d = ConfigRoot::Generic.get_conf_d_path();
        match self {
            Self::ClearPipewireTokens => std::fs::remove_file(conf_d.join("pw_tokens.yaml")),
            Self::ClearSavedState => std::fs::remove_file(conf_d.join("zz-saved-state.json5")),
            Self::DeleteAllConfigs => {
                std::fs::remove_dir_all(&conf_d)?;
                std::fs::create_dir(&conf_d)
            }
        }
    }
}

pub struct SettingsPage {
    data: SettingsData,
    category: Category,
    /// The options of the enum settings, for the desktop in `data`.
    choices: Vec<(SettingType, Rc<[Choice]>)>,
    /// The enum setting whose menu is open.
    open_menu: Option<SettingType>,
    sliders: Vec<SliderEntry>,
    layouts: Entity<KeyboardLayoutsView>,
}

impl SettingsPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            data: SettingsData::default(),
            category: Category::General,
            choices: Vec::new(),
            open_menu: None,
            sliders: Vec::new(),
            layouts: cx.new(|_| KeyboardLayoutsView::new()),
        }
    }

    /// Replaces what the page shows.
    pub fn set_data(&mut self, data: SettingsData, cx: &mut Context<Self>) {
        if self.data == data && !self.choices.is_empty() {
            return;
        }
        if self.choices.is_empty() || self.data.desktop != data.desktop {
            self.choices = items()
                .filter_map(|item| match item {
                    Item::Choice(setting) => Some((setting, model::choices(setting, data.desktop))),
                    _ => None,
                })
                .collect();
        }
        let layouts = data.keyboard_layouts.clone();
        self.layouts
            .update(cx, |view, cx| view.set_active(layouts, cx));
        self.data = data;
        self.sync_sliders(cx);
        cx.notify();
    }

    fn set_category(&mut self, category: Category, cx: &mut Context<Self>) {
        if self.category != category {
            self.category = category;
            self.open_menu = None;
            cx.notify();
        }
    }

    /// Makes the sliders whose values are not the ones in `data`.
    fn sync_sliders(&mut self, cx: &mut Context<Self>) {
        for item in items() {
            let (setting, upper, range) = match item {
                Item::Slider(setting, min, max, step) => (setting, None, (min, max, step)),
                Item::Range(lower, upper, min, max, step) => (lower, Some(upper), (min, max, step)),
                _ => continue,
            };
            let Some(first) = self.data.number(setting) else {
                continue;
            };
            let second = upper
                .and_then(|upper| self.data.number(upper))
                .unwrap_or(first);
            let wanted = (first, second);
            let found = self.sliders.iter().position(|e| e.setting == setting);
            if let Some(ix) = found {
                let shown = self.sliders[ix].shown;
                if close(shown.0, wanted.0) && close(shown.1, wanted.1) {
                    continue;
                }
            }
            // A slider's value can only be set with its window at hand, so
            // the slider is made again with the new value.
            let entry = Self::slider(setting, upper, range, wanted, cx);
            match found {
                Some(ix) => self.sliders[ix] = entry,
                None => self.sliders.push(entry),
            }
        }
    }

    fn slider(
        setting: SettingType,
        upper: Option<SettingType>,
        (min, max, step): (f32, f32, f32),
        shown: (f32, f32),
        cx: &mut Context<Self>,
    ) -> SliderEntry {
        let value: SliderValue = if upper.is_some() {
            (shown.0.clamp(min, max), shown.1.clamp(min, max)).into()
        } else {
            shown.0.clamp(min, max).into()
        };
        let state = cx.new(|_| {
            SliderState::new()
                .min(min)
                .max(max)
                .step(step)
                .default_value(value)
        });
        let subscription = cx.subscribe(&state, move |this, _, event: &SliderEvent, cx| {
            if let SliderEvent::Change(value) = event {
                this.slider_changed(setting, *value, cx);
            }
        });
        SliderEntry {
            setting,
            upper,
            state,
            shown,
            _subscription: subscription,
        }
    }

    fn slider_changed(&mut self, setting: SettingType, value: SliderValue, cx: &mut Context<Self>) {
        let Some(entry) = self.sliders.iter_mut().find(|e| e.setting == setting) else {
            return;
        };
        let upper = entry.upper;
        let old = entry.shown;
        let new = match upper {
            Some(_) => (value.start(), value.end()),
            None => (value.start(), value.start()),
        };
        entry.shown = new;
        if !close(old.0, new.0) {
            self.change(setting, Value::Number(new.0));
        }
        if let Some(upper) = upper
            && !close(old.1, new.1)
        {
            self.change(upper, Value::Number(new.1));
        }
        cx.notify();
    }

    /// Changes a setting here and in the app.
    fn change(&mut self, setting: SettingType, value: Value) {
        self.data.set(setting, value.clone());
        ui::post(move |app| model::apply(app, setting, &value));
    }

    fn toggle(&mut self, setting: SettingType, cx: &mut Context<Self>) {
        let on = !self.data.bool(setting);
        self.change(setting, Value::Bool(on));
        cx.notify();
    }

    fn choose(&mut self, setting: SettingType, value: SharedString, cx: &mut Context<Self>) {
        self.open_menu = None;
        if self.data.choice(setting) != value {
            self.change(setting, Value::Choice(value));
        }
        cx.notify();
    }

    fn set_theme_mode(&mut self, mode: UiThemeMode, cx: &mut Context<Self>) {
        if self.data.theme_mode != mode {
            self.data.theme_mode = mode;
            ui::post(move |app| model::apply_quiet(app, |config| config.ui_theme_mode = mode));
            cx.notify();
        }
    }

    fn set_accent(&mut self, accent: &'static str, cx: &mut Context<Self>) {
        if *self.data.accent != *accent {
            self.data.accent = accent.into();
            ui::post(move |app| model::apply_quiet(app, |config| config.ui_accent = accent.into()));
            cx.notify();
        }
    }

    /// Stops starting the application at `index` with the app.
    fn remove_autostart(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.data.autostart_apps.len() {
            return;
        }
        let name = self.data.autostart_apps.remove(index);
        ui::post(move |app| {
            let apps = &mut app.session.config.autostart_apps;
            // The list may have changed since the page copied it.
            if apps.get(index).is_some_and(|a| *a.name == *name) {
                apps.remove(index);
                DashInterfaceLive::new().config_changed(app, ConfigChangeKind::OverlayConfig);
            }
            resync();
        });
        cx.notify();
    }

    fn choices(&self, setting: SettingType) -> &[Choice] {
        self.choices
            .iter()
            .find(|(s, _)| *s == setting)
            .map_or(&[], |(_, choices)| choices)
    }

    fn switch_row(&self, setting: SettingType, cx: &mut Context<Self>) -> Row {
        let row = Row::setting(setting);
        // The whole row is the button; the switch only shows the state.
        let switch = MaterialSwitch::new(("switch", setting as usize), row.label.clone())
            .checked(self.data.bool(setting));
        row.trailing(switch)
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.toggle(setting, cx)))
    }

    fn slider_row(&self, setting: SettingType, step: f32, cx: &App) -> Row {
        let row = Row::setting(setting);
        let Some(entry) = self.sliders.iter().find(|e| e.setting == setting) else {
            return row;
        };
        let value = match entry.upper {
            Some(_) => format!(
                "{} – {}",
                format_number(entry.shown.0, step),
                format_number(entry.shown.1, step)
            ),
            None => format_number(entry.shown.0, step),
        };
        // A setting that goes both ways from zero grows from the middle.
        let centered = entry.upper.is_none() && entry.state.read(cx).min_value() < 0.;
        let slider = MaterialSlider::new(&entry.state, row.label.clone())
            .size(SliderSize::XSmall)
            .centered(centered)
            .format(move |value| format_number(value, step).into());
        row.trailing(
            div()
                .flex()
                .items_center()
                .gap(rem(12.))
                .child(
                    div()
                        .type_role(TypeRole::LabelLarge)
                        .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                        .child(value),
                )
                .child(div().w(rem(SLIDER_WIDTH)).child(slider)),
        )
    }

    fn choice_row(&self, setting: SettingType, cx: &mut Context<Self>) -> Row {
        let row = Row::setting(setting);
        let n = setting as usize;
        let current = self.data.choice(setting);
        let choices = self.choices(setting);
        let selected = choices.iter().find(|c| c.value == current);
        // A language that is not set is detected.
        let title = selected.map_or_else(|| tr("APP_SETTINGS.OPTION.AUTO"), |c| c.title.clone());

        // Options that come with an explanation are listed in the row, where
        // there is room for it. A menu shows a single line per item.
        if choices.iter().any(|c| c.help.is_some()) {
            let options = choices
                .iter()
                .enumerate()
                .filter(|(_, c)| c.listed || c.value == current)
                .map(|(ix, choice)| Self::render_option(setting, ix, choice, &current, cx));
            return row.below(div().flex().flex_col().gap(rem(2.)).children(options));
        }

        let items = choices.iter().filter(|c| c.listed).map(|choice| {
            let value = choice.value.clone();
            let mut item = MaterialMenuItem::new(choice.title.clone())
                .selected(choice.value == current)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.choose(setting, value.clone(), cx);
                }));
            if let Some(name) = choice.flag {
                item = item.leading(flag(name, 20.));
            }
            item
        });
        let menu = MaterialMenu::new(("choice-menu", n))
            .items(items)
            .width(240.)
            .max_height(336.);

        let trigger = material_button(("choice", n), ButtonVariant::Outlined)
            .button_size(ButtonSize::Small)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(rem(8.))
                    .children(selected.and_then(|c| c.flag).map(|name| flag(name, 20.)))
                    .child(title)
                    .child(Icon::from(Symbol::ARROW_DROP_DOWN).size(rem(20.))),
            );
        let popup = MenuPopup::new(("choice-popup", n), trigger, menu)
            .open(self.open_menu == Some(setting))
            .on_open_change(cx.listener(move |this, open: &bool, _, cx| {
                if *open {
                    this.open_menu = Some(setting);
                } else if this.open_menu == Some(setting) {
                    this.open_menu = None;
                }
                cx.notify();
            }));
        row.trailing(control(("c-choice", n), "", popup))
    }

    /// One option of an enum setting as a radio button with its explanation.
    fn render_option(
        setting: SettingType,
        ix: usize,
        choice: &Choice,
        current: &SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let scale = TileScale::Regular;
        let selected = choice.value == *current;
        let (symbol, ink) = if selected {
            (Symbol::RADIO_BUTTON_CHECKED, ColorRole::PRIMARY)
        } else {
            (
                Symbol::RADIO_BUTTON_UNCHECKED,
                ColorRole::ON_SURFACE_VARIANT,
            )
        };
        let id = ElementId::NamedInteger("option".into(), (setting as u64) * 100 + ix as u64);
        let ground = color(ColorRole::SURFACE_CONTAINER);
        let hover = state::hovered(ground, color(ColorRole::ON_SURFACE));
        let value = choice.value.clone();
        div()
            .id(id.clone())
            .flex()
            .items_center()
            .gap(rem(16.))
            .px(rem(12.))
            .py(rem(8.))
            .rounded(RADIUS_MEDIUM)
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .on_hover(|hovered, _, _| {
                if *hovered {
                    ui::haptic();
                }
            })
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.choose(setting, value.clone(), cx);
            }))
            .child(Icon::from(symbol).size(rem(24.)).color(color(ink)))
            .child(scale.text(
                id,
                choice.title.clone(),
                choice.help.as_ref().map(|help| flow(help)),
            ))
            .into_any_element()
    }

    fn theme_mode_row(&self, cx: &mut Context<Self>) -> Row {
        let value = |mode: UiThemeMode| SharedString::from(mode.as_ref().to_string());
        let modes = ConnectedButtonGroup::new("theme-mode", tr("APP_SETTINGS.THEME"))
            .button_size(ButtonSize::Small)
            .options([
                (value(UiThemeMode::System), tr("APP_SETTINGS.THEME_SYSTEM")),
                (value(UiThemeMode::Dark), tr("APP_SETTINGS.THEME_DARK")),
                (value(UiThemeMode::Light), tr("APP_SETTINGS.THEME_LIGHT")),
            ])
            .icon(value(UiThemeMode::System), Symbol::DESKTOP_WINDOWS)
            .icon(value(UiThemeMode::Dark), Symbol::DARK_MODE)
            .icon(value(UiThemeMode::Light), Symbol::LIGHT_MODE)
            .selected(value(self.data.theme_mode))
            .on_change(cx.listener(|this, value: &SharedString, _, cx| {
                if let Ok(mode) = UiThemeMode::from_str(value) {
                    this.set_theme_mode(mode, cx);
                }
            }));
        Row::new("row-theme-mode", tr("APP_SETTINGS.THEME")).trailing(modes)
    }

    fn accent_row(&self, cx: &mut Context<Self>) -> Row {
        let mode = if theme::is_dark() {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        };
        let is = |name: &str| self.data.accent.eq_ignore_ascii_case(name);
        let system = Self::render_accent(
            0,
            UI_ACCENT_SYSTEM,
            tr("APP_SETTINGS.ACCENT_SYSTEM"),
            None,
            is(UI_ACCENT_SYSTEM),
            cx,
        );
        let themes: Vec<_> = ui::theme::accent_themes()
            .zip(themes::ALL)
            .enumerate()
            .map(|(ix, (name, theme))| {
                let scheme = theme.scheme(mode, Contrast::Standard);
                let rgba = |role| {
                    let c = scheme.get(role);
                    Rgba {
                        r: c.r,
                        g: c.g,
                        b: c.b,
                        a: c.a,
                    }
                };
                // The themes' names are lowercase identifiers.
                let mut label = name.to_string();
                if let Some(first) = label.get_mut(..1) {
                    first.make_ascii_uppercase();
                }
                Self::render_accent(
                    ix + 1,
                    name,
                    label.into(),
                    Some((rgba(ColorRole::PRIMARY), rgba(ColorRole::ON_PRIMARY))),
                    is(name),
                    cx,
                )
            })
            .collect();
        let mut row = Row::new("row-accent", tr("APP_SETTINGS.ACCENT")).below(
            div()
                .flex()
                .flex_wrap()
                .gap(rem(4.))
                .child(system)
                .children(themes),
        );
        row.help = Some(tr("APP_SETTINGS.ACCENT_HELP"));
        row
    }

    /// One source of colors to pick: a disc in its primary color, or with the
    /// desktop's icon for the desktop's accent color, and its name.
    fn render_accent(
        ix: usize,
        accent: &'static str,
        label: SharedString,
        colors: Option<(Rgba, Rgba)>,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (fill, ink) = colors.unwrap_or_else(|| {
            (
                color(ColorRole::SURFACE_CONTAINER_HIGHEST),
                color(ColorRole::ON_SURFACE_VARIANT),
            )
        });
        let symbol = if selected {
            Some(Symbol::CHECK)
        } else if colors.is_none() {
            Some(Symbol::DESKTOP_WINDOWS)
        } else {
            None
        };
        let ground = color(ColorRole::SURFACE_CONTAINER);
        let hover = state::hovered(ground, color(ColorRole::ON_SURFACE));
        let disc = div()
            .size(rem(48.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(RADIUS_FULL)
            .border_2()
            .border_color(if selected {
                color(ColorRole::PRIMARY)
            } else {
                gpui::transparent_black().into()
            })
            .child(
                div()
                    .size(rem(36.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(RADIUS_FULL)
                    .bg(fill)
                    .children(symbol.map(|s| Icon::from(s).size(rem(20.)).color(ink))),
            );
        div()
            .id(("accent", ix))
            .w(rem(84.))
            .py(rem(8.))
            .flex()
            .flex_col()
            .items_center()
            .gap(rem(4.))
            .rounded(RADIUS_MEDIUM)
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .on_hover(|hovered, _, _| {
                if *hovered {
                    ui::haptic();
                }
            })
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.set_accent(accent, cx)))
            .child(disc)
            .child(
                div()
                    .w_full()
                    .px(rem(4.))
                    .text_center()
                    .truncate()
                    .type_role(TypeRole::LabelMedium)
                    .text_color(color(if selected {
                        ColorRole::ON_SURFACE
                    } else {
                        ColorRole::ON_SURFACE_VARIANT
                    }))
                    .child(label),
            )
            .into_any_element()
    }

    fn input_bindings_row() -> Row {
        let mut row = Row::new("row-bindings", tr("APP_SETTINGS.INPUT_PROFILES"))
            .trailing(
                Icon::from(Symbol::OPEN_IN_NEW)
                    .size(rem(20.))
                    .color(color(ColorRole::ON_SURFACE_VARIANT)),
            )
            .on_click(|_, _, _| {
                ui::post(|app| {
                    let mut interface = DashInterfaceLive::new();
                    if let Err(e) = interface.backend_task(app, DashBackendTask::ShowBindingsUI) {
                        toast(format!("{e}"));
                        return;
                    }
                    // SteamVR does not sort overlays, so the dashboard would
                    // be drawn over the bindings while they have the input.
                    interface.toggle_dashboard(app);
                });
            });
        row.restart = true;
        row
    }

    fn keyboard_layouts_row(&self) -> Row {
        let names: Vec<&str> = self
            .data
            .keyboard_layouts
            .iter()
            .map(|code| pickers::layout_name(code))
            .collect();
        let layouts = self.layouts.clone();
        let mut row = Row::new("row-layouts", tr("APP_SETTINGS.KEYBOARD_LAYOUT"))
            .trailing(tile_chevron())
            .on_click(move |_, _, _| {
                open_popup(tr("APP_SETTINGS.KEYBOARD_LAYOUT"), layouts.clone());
            });
        if !names.is_empty() {
            row.help = Some(names.join(", ").into());
        }
        row
    }

    fn timezones_row(&self) -> Row {
        let buttons = (0..TIMEZONES).map(|ix| {
            let current = self
                .data
                .timezones
                .get(ix)
                .cloned()
                .unwrap_or_else(|| "---".into());
            control(
                ("c-timezone", ix),
                "",
                material_button(("timezone", ix), ButtonVariant::Tonal)
                    .button_size(ButtonSize::Small)
                    .icon(Symbol::PUBLIC)
                    .on_click(move |_, _, cx| pick_timezone(ix, cx))
                    .child(current),
            )
        });
        Row::new("row-timezones", tr("APP_SETTINGS.SELECT_TIMEZONE"))
            .trailing(div().flex().gap(rem(8.)).children(buttons))
    }

    fn item_row(&self, item: Item, cx: &mut Context<Self>) -> Row {
        match item {
            Item::Switch(setting) => self.switch_row(setting, cx),
            Item::Slider(setting, _, _, step) | Item::Range(setting, _, _, _, step) => {
                self.slider_row(setting, step, cx)
            }
            Item::Choice(setting) => self.choice_row(setting, cx),
            Item::ThemeMode => self.theme_mode_row(cx),
            Item::Accent => self.accent_row(cx),
            Item::InputBindings => Self::input_bindings_row(),
            Item::KeyboardLayouts => self.keyboard_layouts_row(),
            Item::Timezones => self.timezones_row(),
        }
    }

    fn render_autostart(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.data.autostart_apps.is_empty() {
            return div()
                .px(ITEM_INSET)
                .type_role(TypeRole::BodyLarge)
                .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                .child(tr("EMPTY"))
                .into_any_element();
        }
        let rows = self
            .data
            .autostart_apps
            .iter()
            .enumerate()
            .map(|(ix, name)| {
                Row::new(("row-autostart", ix), name.clone()).trailing(control(
                    ("c-autostart", ix),
                    tr("REMOVE"),
                    IconButton::new(("autostart", ix), Symbol::DELETE, tr("REMOVE"))
                        .button_size(ButtonSize::Small)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.remove_autostart(ix, cx);
                        })),
                ))
            })
            .collect();
        group("autostart", tr("APP_SETTINGS.AUTOSTART_APPS"), rows).into_any_element()
    }

    fn render_troubleshooting() -> AnyElement {
        let rows = Remedy::ALL
            .into_iter()
            .enumerate()
            .map(|(ix, remedy)| {
                let mut row = Row::new(("row-remedy", ix), tr(remedy.title_key()))
                    .trailing(
                        Icon::from(remedy.symbol())
                            .size(rem(24.))
                            .color(color(ColorRole::ERROR)),
                    )
                    .on_click(move |_, _, _| {
                        // These cannot be undone, so they are asked about.
                        confirm(tr(remedy.title_key()), tr(remedy.help_key()), move |_| {
                            if let Err(e) = remedy.run() {
                                toast(format!("{}: {e}", tr(remedy.title_key())));
                            }
                        });
                    });
                row.help = Some(tr(remedy.help_key()));
                row
            })
            .collect();
        group("remedies", tr("APP_SETTINGS.TROUBLESHOOTING"), rows).into_any_element()
    }

    fn render_category(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        match self.category {
            Category::AutostartApps => vec![self.render_autostart(cx)],
            Category::Troubleshooting => vec![Self::render_troubleshooting()],
            category => category
                .sections()
                .iter()
                .enumerate()
                .map(|(ix, section)| {
                    let rows = section
                        .items
                        .iter()
                        .map(|item| self.item_row(*item, cx))
                        .collect();
                    group(
                        SharedString::from(format!("section-{ix}")),
                        section.title.get(),
                        rows,
                    )
                    .into_any_element()
                })
                .collect(),
        }
    }

    fn render_nav(&self, cx: &mut Context<Self>) -> Div {
        let entries = CATEGORIES.into_iter().enumerate().map(|(ix, category)| {
            let selected = self.category == category;
            let ink = color(if selected {
                ColorRole::ON_SECONDARY_CONTAINER
            } else {
                ColorRole::ON_SURFACE_VARIANT
            });
            let mut hover = color(ColorRole::ON_SURFACE);
            hover.a = state::HOVER;
            div()
                .id(("category", ix))
                .flex_none()
                .h(rem(52.))
                .pl(rem(16.))
                .pr(rem(20.))
                .flex()
                .items_center()
                .gap(rem(12.))
                .rounded(RADIUS_FULL)
                .cursor_pointer()
                .text_color(ink)
                .map(|this| {
                    if selected {
                        this.bg(color(ColorRole::SECONDARY_CONTAINER))
                    } else {
                        this.hover(move |style| style.bg(hover))
                    }
                })
                .on_hover(|hovered, _, _| {
                    if *hovered {
                        ui::haptic();
                    }
                })
                .on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| this.set_category(category, cx)),
                )
                .child(Icon::from(category.symbol()).size(rem(24.)).color(ink))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .type_role(TypeRole::LabelLarge)
                        .child(category.title()),
                )
        });
        div()
            .flex_none()
            .w(rem(280.))
            .h_full()
            .flex()
            .flex_col()
            .gap(rem(2.))
            .p(rem(12.))
            .children(entries)
            .child(div().flex_1())
            .child(
                div()
                    .px(rem(16.))
                    .type_role(TypeRole::LabelSmall)
                    .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                    .child(self.data.version.clone()),
            )
    }
}

/// Every row of every category.
fn items() -> impl Iterator<Item = Item> {
    CATEGORIES
        .into_iter()
        .flat_map(Category::sections)
        .flat_map(|section| section.items.iter().copied())
}

/// Asks for the time zone of the watch's clock number `index`: first for the
/// region, then for the city.
fn pick_timezone(index: usize, cx: &mut App) {
    let title = tr("APP_SETTINGS.SELECT_TIMEZONE");
    let regions = ListSelector::new(pickers::timezone_regions(), move |region, cx| {
        let region = region.clone();
        let cities = ListSelector::new(pickers::timezone_cities(&region), {
            let region = region.clone();
            move |city, _| {
                let timezone = format!("{region}/{city}");
                ui::post(move |app| {
                    let timezones = &mut app.session.config.timezones;
                    if index >= timezones.len() {
                        timezones.resize(index + 1, String::new());
                    }
                    timezones[index] = timezone;
                    DashInterfaceLive::new().config_changed(app, ConfigChangeKind::WatchContents);
                    resync();
                });
                close_popup();
            }
        });
        close_popup();
        open_popup(
            SharedString::from(format!("{} – {region}", tr("APP_SETTINGS.SELECT_TIMEZONE"))),
            cx.new(|_| cities),
        );
    });
    open_popup(title, cx.new(|_| regions));
}

impl Render for SettingsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let category = self.category as usize;
        let content = div()
            .flex()
            .flex_col()
            .gap(rem(24.))
            .pt(rem(20.))
            .pb(rem(24.))
            .pr(rem(20.))
            .children(self.render_category(cx));
        div().size_full().flex().child(self.render_nav(cx)).child(
            div()
                .id(("settings-content", category))
                .flex_1()
                .min_w_0()
                .h_full()
                .overflow_y_scroll()
                .child(motion::page_enter(("settings-enter", category), content)),
        )
    }
}

/// Fills the page with sample settings.
pub fn sample(page: &mut SettingsPage, cx: &mut Context<SettingsPage>) {
    use wayvr_ipc::packet_client::{PositionMode, WvrProcessLaunchParams};
    use wlx_common::{DesktopBackend, config::GeneralConfig};

    let mut config: GeneralConfig =
        serde_json::from_str("{}").expect("every setting has a default");
    config.keyboard_layouts = vec!["us".into(), "de".into(), "jp".into()];
    config.timezones = vec!["Europe/Paris".into(), "Asia/Tokyo".into()];
    config.autostart_apps = ["Steam", "OBS Studio"]
        .map(|name| WvrProcessLaunchParams {
            env: Vec::new(),
            argv: vec![name.to_lowercase()],
            name: name.into(),
            resolution: [1920, 1080],
            pos_mode: PositionMode::Anchor,
            icon: None,
            userdata: Default::default(),
        })
        .into();
    let data = SettingsData::read(&mut config, DesktopBackend::Wayland, "wayvr 26.1.0".into());
    page.set_data(data, cx);
}
