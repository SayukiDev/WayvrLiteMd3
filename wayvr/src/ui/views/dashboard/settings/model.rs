//! What the Settings tab is made of: the categories, the settings in each of
//! them, how a setting is described and how a changed value reaches the app.

use std::{rc::Rc, str::FromStr, sync::Arc};

use gpui::SharedString;
use gpui_kit_material::icons::Symbol;
use strum::{EnumProperty, VariantArray};
use wlx_common::{
    DesktopBackend,
    config::{
        AltModifier, CaptureMethod, DefaultPositioning, GeneralConfig, HandsfreeAltTab,
        HandsfreePointer, InputCaptureMethod, InputEmulationMethod, SettingType, SettingVarRef,
        UiThemeMode,
    },
    dash_interface::{ConfigChangeKind, DashInterface},
    keyboard::KeyboardModel,
    locale::Language,
};

use super::super::{resync, tr};
use crate::{overlays::dashboard::DashInterfaceLive, state::AppState};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Category {
    General,
    Appearance,
    Controls,
    Overlays,
    Hid,
    Misc,
    AutostartApps,
    Troubleshooting,
}

pub const CATEGORIES: [Category; 8] = [
    Category::General,
    Category::Appearance,
    Category::Controls,
    Category::Overlays,
    Category::Hid,
    Category::Misc,
    Category::AutostartApps,
    Category::Troubleshooting,
];

impl Category {
    pub fn title(self) -> SharedString {
        match self {
            Self::General => tr("GENERAL_SETTINGS"),
            Self::Appearance => tr("APP_SETTINGS.APPEARANCE"),
            Self::Controls => tr("APP_SETTINGS.CONTROLS"),
            Self::Overlays => tr("APP_SETTINGS.OVERLAYS"),
            Self::Hid => Text::Raw("HID").get(),
            Self::Misc => tr("APP_SETTINGS.MISC"),
            Self::AutostartApps => tr("APP_SETTINGS.AUTOSTART_APPS"),
            Self::Troubleshooting => tr("APP_SETTINGS.TROUBLESHOOTING"),
        }
    }

    pub const fn symbol(self) -> Symbol {
        match self {
            Self::General => Symbol::TUNE,
            Self::Appearance => Symbol::PALETTE,
            Self::Controls => Symbol::SPORTS_ESPORTS,
            Self::Overlays => Symbol::SELECT_WINDOW,
            Self::Hid => Symbol::MOUSE,
            Self::Misc => Symbol::WIDGETS,
            Self::AutostartApps => Symbol::APPS,
            Self::Troubleshooting => Symbol::BUILD,
        }
    }

    /// The groups of settings in this category. The categories that are not
    /// lists of settings have none.
    pub const fn sections(self) -> &'static [Section] {
        use SettingType as S;
        match self {
            Self::General => &[
                Section {
                    title: Text::Key("GENERAL_SETTINGS"),
                    items: &[
                        Item::Choice(S::Language),
                        Item::Switch(S::Clock12h),
                        Item::Switch(S::NotificationsEnabled),
                    ],
                },
                Section {
                    title: Text::Key("APP_SETTINGS.SOUND"),
                    items: &[
                        Item::Switch(S::NotificationsSoundEnabled),
                        Item::Switch(S::KeyboardSoundEnabled),
                    ],
                },
            ],
            Self::Appearance => &[
                Section {
                    title: Text::Key("APP_SETTINGS.APPEARANCE"),
                    items: &[Item::ThemeMode, Item::Accent],
                },
                Section {
                    title: Text::Key("DEFINITIONS.DASHBOARD"),
                    items: &[Item::Switch(S::OpaqueBackground)],
                },
            ],
            Self::Controls => &[
                Section {
                    title: Text::Key("APP_SETTINGS.CONTROLS"),
                    items: &[
                        Item::InputBindings,
                        Item::Slider(S::PointerLerpFactor, 0.1, 1.0, 0.1),
                    ],
                },
                Section {
                    title: Text::Key("APP_SETTINGS.VARIOUS"),
                    items: &[
                        Item::Switch(S::FocusFollowsMouseMode),
                        Item::Switch(S::MiddleGrabsSingle),
                        Item::Switch(S::AllowSliding),
                        Item::Slider(S::SnapAngleDeg, 0., 45., 5.),
                        Item::Switch(S::BlockGameInput),
                        Item::Switch(S::BlockGameInputIgnoreWatch),
                    ],
                },
            ],
            Self::Overlays => &[
                Section {
                    title: Text::Key("DEFINITIONS.KEYBOARD"),
                    items: &[
                        Item::Choice(S::KeyboardMiddleClick),
                        Item::Choice(S::KeyboardModel),
                        Item::KeyboardLayouts,
                    ],
                },
                Section {
                    title: Text::Key("APP_SETTINGS.WATCH"),
                    items: &[
                        Item::Switch(S::EnableWatch),
                        Item::Switch(S::SetsOnWatch),
                        Item::Range(S::WatchViewAngleMin, S::WatchViewAngleMax, 0.1, 1.0, 0.1),
                        Item::Timezones,
                    ],
                },
                Section {
                    title: Text::Key("APP_SETTINGS.MISC"),
                    items: &[
                        Item::Slider(S::DefaultCurvature, 0.0, 0.5, 0.05),
                        Item::Slider(S::DefaultOpacity, 0.05, 1.0, 0.05),
                        Item::Slider(S::DefaultOverlayScale, 0.7, 1.5, 0.05),
                        Item::Choice(S::DefaultPositioning),
                        Item::Switch(S::InvertScrollDirectionX),
                        Item::Switch(S::InvertScrollDirectionY),
                        Item::Slider(S::ScrollSpeed, 0.1, 5.0, 0.1),
                        Item::Slider(S::LongPressDuration, 0.1, 2.0, 0.1),
                        Item::Slider(S::ClickFreezeTimeMs, 0., 500., 50.),
                    ],
                },
            ],
            Self::Hid => &[
                Section {
                    title: Text::Raw("HID"),
                    items: &[
                        Item::Choice(S::InputCaptureMethod),
                        Item::Slider(S::MouseSpeed, -1., 1., 0.05),
                        Item::Switch(S::MouseAcceleration),
                    ],
                },
                Section {
                    title: Text::Key("APP_SETTINGS.HANDSFREE_POINTER"),
                    items: &[
                        Item::Choice(S::HandsfreePointer),
                        Item::Choice(S::HandsfreeAltTab),
                    ],
                },
            ],
            Self::Misc => &[Section {
                title: Text::Key("APP_SETTINGS.MISC"),
                items: &[
                    Item::Choice(S::InputEmulationMethod),
                    Item::Choice(S::CaptureMethod),
                    Item::Switch(S::LeftHandedMouse),
                    Item::Switch(S::XwaylandByDefault),
                    Item::Switch(S::UprightScreenFix),
                    Item::Switch(S::DoubleCursorFix),
                    Item::Switch(S::ScreenRenderDown),
                    Item::Switch(S::ShowGrabHelp),
                ],
            }],
            Self::AutostartApps | Self::Troubleshooting => &[],
        }
    }
}

/// A text of the page.
#[derive(Clone, Copy)]
pub enum Text {
    /// A translation key.
    Key(&'static str),
    /// A name that is the same in every language.
    Raw(&'static str),
}

impl Text {
    pub fn get(self) -> SharedString {
        match self {
            Self::Key(key) => tr(key),
            Self::Raw(text) => text.into(),
        }
    }
}

/// A titled group of settings.
pub struct Section {
    pub title: Text,
    pub items: &'static [Item],
}

/// One row of a section.
#[derive(Clone, Copy)]
pub enum Item {
    Switch(SettingType),
    /// A number with its minimum, maximum and step.
    Slider(SettingType, f32, f32, f32),
    /// Two numbers on one slider: the lower one, the upper one, minimum,
    /// maximum and step.
    Range(SettingType, SettingType, f32, f32, f32),
    /// One of an enum's variants.
    Choice(SettingType),
    /// Dark, light or what the desktop uses.
    ThemeMode,
    /// Where the colors come from.
    Accent,
    /// Opens SteamVR's binding editor.
    InputBindings,
    /// Opens the keyboard layout editor.
    KeyboardLayouts,
    /// The time zones of the watch's extra clocks.
    Timezones,
}

/// The settings that have a value in [`SettingsData::values`].
fn settings() -> impl Iterator<Item = SettingType> {
    CATEGORIES
        .into_iter()
        .flat_map(Category::sections)
        .flat_map(|section| section.items)
        .flat_map(|item| match *item {
            Item::Switch(s) | Item::Slider(s, ..) | Item::Choice(s) => [Some(s), None],
            Item::Range(a, b, ..) => [Some(a), Some(b)],
            _ => [None, None],
        })
        .flatten()
}

pub const fn title_key(setting: SettingType) -> &'static str {
    use SettingType as S;
    match setting {
        S::AllowSliding => "APP_SETTINGS.ALLOW_SLIDING",
        S::BlockGameInput => "APP_SETTINGS.BLOCK_GAME_INPUT",
        S::BlockGameInputIgnoreWatch => "APP_SETTINGS.BLOCK_GAME_INPUT_IGNORE_WATCH",
        S::CaptureMethod => "APP_SETTINGS.CAPTURE_METHOD",
        S::ClickFreezeTimeMs => "APP_SETTINGS.CLICK_FREEZE_TIME_MS",
        S::Clock12h => "APP_SETTINGS.CLOCK_12H",
        S::DefaultCurvature => "APP_SETTINGS.DEFAULT_CURVATURE",
        S::DefaultOpacity => "APP_SETTINGS.DEFAULT_OPACITY",
        S::DefaultOverlayScale => "APP_SETTINGS.DEFAULT_OVERLAY_SCALE",
        S::DefaultPositioning => "APP_SETTINGS.DEFAULT_POSITIONING",
        S::DoubleCursorFix => "APP_SETTINGS.DOUBLE_CURSOR_FIX",
        S::EnableWatch => "APP_SETTINGS.ENABLE_WATCH",
        S::FocusFollowsMouseMode => "APP_SETTINGS.FOCUS_FOLLOWS_MOUSE_MODE",
        S::HandsfreeAltTab => "APP_SETTINGS.HANDSFREE_ALT_TAB",
        S::HandsfreePointer => "APP_SETTINGS.HANDSFREE_POINTER",
        S::ShowGrabHelp => "APP_SETTINGS.SHOW_GRAB_HELP",
        S::InputCaptureMethod => "APP_SETTINGS.INPUT_CAPTURE_METHOD",
        S::InputEmulationMethod => "APP_SETTINGS.INPUT_EMULATION_METHOD",
        S::InvertScrollDirectionX => "APP_SETTINGS.INVERT_SCROLL_DIRECTION_X",
        S::InvertScrollDirectionY => "APP_SETTINGS.INVERT_SCROLL_DIRECTION_Y",
        S::KeyboardMiddleClick => "APP_SETTINGS.KEYBOARD_MIDDLE_CLICK",
        S::KeyboardModel => "APP_SETTINGS.KEYBOARD_MODEL",
        S::KeyboardSoundEnabled => "APP_SETTINGS.KEYBOARD_SOUND_ENABLED",
        S::Language => "APP_SETTINGS.LANGUAGE",
        S::LeftHandedMouse => "APP_SETTINGS.LEFT_HANDED_MOUSE",
        S::LongPressDuration => "APP_SETTINGS.LONG_PRESS_DURATION",
        S::MiddleGrabsSingle => "APP_SETTINGS.MIDDLE_GRABS_SINGLE",
        S::MouseAcceleration => "APP_SETTINGS.POINTER_ACCELERATION",
        S::MouseSpeed => "APP_SETTINGS.POINTER_SPEED",
        S::NotificationsEnabled => "APP_SETTINGS.NOTIFICATIONS_ENABLED",
        S::NotificationsSoundEnabled => "APP_SETTINGS.NOTIFICATIONS_SOUND_ENABLED",
        S::OpaqueBackground => "APP_SETTINGS.OPAQUE_BACKGROUND",
        S::PointerLerpFactor => "APP_SETTINGS.POINTER_LERP_FACTOR",
        S::ScreenRenderDown => "APP_SETTINGS.SCREEN_RENDER_DOWN",
        S::ScrollSpeed => "APP_SETTINGS.SCROLL_SPEED",
        S::SetsOnWatch => "APP_SETTINGS.SETS_ON_WATCH",
        S::SnapAngleDeg => "APP_SETTINGS.SNAP_ANGLE_DEG",
        S::UiAnimationSpeed => "APP_SETTINGS.ANIMATION_SPEED",
        S::UiGradientIntensity => "APP_SETTINGS.UI_GRADIENT_INTENSITY",
        S::UiRoundMultiplier => "APP_SETTINGS.ROUND_MULTIPLIER",
        S::UprightScreenFix => "APP_SETTINGS.UPRIGHT_SCREEN_FIX",
        S::WatchViewAngleMax | S::WatchViewAngleMin => "APP_SETTINGS.WATCH_VIEW_ANGLE",
        S::XwaylandByDefault => "APP_SETTINGS.XWAYLAND_BY_DEFAULT",
    }
}

/// The key of the text that explains a setting.
pub const fn help_key(setting: SettingType) -> Option<&'static str> {
    use SettingType as S;
    Some(match setting {
        S::BlockGameInput => "APP_SETTINGS.BLOCK_GAME_INPUT_HELP",
        S::BlockGameInputIgnoreWatch => "APP_SETTINGS.BLOCK_GAME_INPUT_IGNORE_WATCH_HELP",
        S::CaptureMethod => "APP_SETTINGS.CAPTURE_METHOD_HELP",
        S::DefaultCurvature | S::DefaultOpacity | S::DefaultPositioning => {
            "APP_SETTINGS.OVERLAY_DEFAULTS_HELP"
        }
        S::DefaultOverlayScale => "APP_SETTINGS.DEFAULT_OVERLAY_SCALE_HELP",
        S::DoubleCursorFix => "APP_SETTINGS.DOUBLE_CURSOR_FIX_HELP",
        S::HandsfreeAltTab => "APP_SETTINGS.HANDSFREE_ALT_TAB_HELP",
        S::HandsfreePointer => "APP_SETTINGS.HANDSFREE_POINTER_HELP",
        S::InputCaptureMethod => "APP_SETTINGS.INPUT_CAPTURE_METHOD_HELP",
        S::InputEmulationMethod => "APP_SETTINGS.INPUT_EMULATION_METHOD_HELP",
        S::KeyboardMiddleClick => "APP_SETTINGS.KEYBOARD_MIDDLE_CLICK_HELP",
        S::LeftHandedMouse => "APP_SETTINGS.LEFT_HANDED_MOUSE_HELP",
        S::MiddleGrabsSingle => "APP_SETTINGS.MIDDLE_GRABS_SINGLE_HELP",
        S::MouseAcceleration => "APP_SETTINGS.POINTER_ACCELERATION_HELP",
        S::ScreenRenderDown => "APP_SETTINGS.SCREEN_RENDER_DOWN_HELP",
        S::SnapAngleDeg => "APP_SETTINGS.SNAP_ANGLE_DEG_HELP",
        S::UprightScreenFix => "APP_SETTINGS.UPRIGHT_SCREEN_FIX_HELP",
        S::WatchViewAngleMax | S::WatchViewAngleMin => "APP_SETTINGS.WATCH_VIEW_ANGLE_HELP",
        S::ClickFreezeTimeMs => "APP_SETTINGS.CLICK_FREEZE_TIME_MS_HELP",
        _ => return None,
    })
}

/// Whether a change only takes effect after the app was started again.
pub const fn requires_restart(setting: SettingType) -> bool {
    use SettingType as S;
    matches!(
        setting,
        S::UprightScreenFix
            | S::DoubleCursorFix
            | S::Language
            | S::CaptureMethod
            | S::InputEmulationMethod
    )
}

/// Who is told about a change of this setting.
const fn change_kind(setting: SettingType) -> ConfigChangeKind {
    use SettingType as S;
    match setting {
        S::MouseAcceleration | S::MouseSpeed => ConfigChangeKind::WvrServerConfig,
        S::KeyboardModel => ConfigChangeKind::KeyboardModel,
        _ => ConfigChangeKind::OverlayConfig,
    }
}

/// The value of a setting as the page shows it.
#[derive(Clone, PartialEq, Debug)]
pub enum Value {
    Bool(bool),
    /// A float or an integer setting.
    Number(f32),
    /// The name of an enum's variant; empty if none is set.
    Choice(SharedString),
}

fn name(variant: impl AsRef<str>) -> SharedString {
    SharedString::from(variant.as_ref().to_string())
}

/// The variant an enum setting is set to.
fn choice(setting: SettingType, config: &GeneralConfig) -> Option<SharedString> {
    use SettingType as S;
    Some(match setting {
        S::CaptureMethod => name(config.capture_method),
        S::DefaultPositioning => name(config.default_positioning),
        S::InputCaptureMethod => name(config.wvr_input_capture),
        S::InputEmulationMethod => name(config.input_emulation_method),
        S::KeyboardMiddleClick => name(config.keyboard_middle_click_mode),
        S::KeyboardModel => name(config.keyboard_model),
        S::HandsfreePointer => name(config.handsfree_pointer),
        S::HandsfreeAltTab => name(config.handsfree_alt_tab),
        // Not set means that the language is detected.
        S::Language => config.language.map_or_default(name),
        _ => return None,
    })
}

fn set_choice(setting: SettingType, config: &mut GeneralConfig, value: &str) -> anyhow::Result<()> {
    use SettingType as S;
    fn parse<E: FromStr>(value: &str) -> anyhow::Result<E> {
        E::from_str(value).map_err(|_| anyhow::anyhow!("unknown option {value:?}"))
    }
    match setting {
        S::CaptureMethod => config.capture_method = parse(value)?,
        S::DefaultPositioning => config.default_positioning = parse(value)?,
        S::InputCaptureMethod => config.wvr_input_capture = parse(value)?,
        S::InputEmulationMethod => config.input_emulation_method = parse(value)?,
        S::KeyboardMiddleClick => config.keyboard_middle_click_mode = parse(value)?,
        S::KeyboardModel => config.keyboard_model = parse(value)?,
        S::HandsfreePointer => config.handsfree_pointer = parse(value)?,
        S::HandsfreeAltTab => config.handsfree_alt_tab = parse(value)?,
        S::Language => config.language = Some(parse(value)?),
        _ => anyhow::bail!("not an enum setting"),
    }
    Ok(())
}

fn read(setting: SettingType, config: &mut GeneralConfig) -> Value {
    if let Some(choice) = choice(setting, config) {
        return Value::Choice(choice);
    }
    match setting.mut_var(config) {
        SettingVarRef::Bool(v) => Value::Bool(*v),
        SettingVarRef::I32(v) => Value::Number(*v as f32),
        SettingVarRef::F32(v) => Value::Number(*v),
    }
}

fn write(setting: SettingType, config: &mut GeneralConfig, value: &Value) -> anyhow::Result<()> {
    if let Value::Choice(choice) = value {
        return set_choice(setting, config, choice);
    }
    match (setting.mut_var(config), value) {
        (SettingVarRef::Bool(var), Value::Bool(v)) => *var = *v,
        (SettingVarRef::I32(var), Value::Number(v)) => *var = v.round() as i32,
        (SettingVarRef::F32(var), Value::Number(v)) => *var = *v,
        _ => anyhow::bail!("wrong type of value"),
    }
    Ok(())
}

/// Sets a setting, marks the config as changed and tells whoever uses the
/// setting.
pub fn apply(app: &mut AppState, setting: SettingType, value: &Value) {
    if let Err(e) = write(setting, &mut app.session.config, value) {
        log::error!("Could not change {}: {e}", setting.as_ref());
        return;
    }
    DashInterfaceLive::new().config_changed(app, change_kind(setting));
    resync();
}

/// Changes the config in a way only the page itself shows, and has it saved.
pub fn apply_quiet(app: &mut AppState, change: impl FnOnce(&mut GeneralConfig)) {
    change(&mut app.session.config);
    DashInterfaceLive::new().config_changed(app, ConfigChangeKind::Other);
    resync();
}

/// One of the options of an enum setting.
#[derive(Clone)]
pub struct Choice {
    /// The variant's name.
    pub value: SharedString,
    pub title: SharedString,
    pub help: Option<SharedString>,
    /// The name of the flag that goes with the option.
    pub flag: Option<&'static str>,
    /// Whether the option is offered. One that is not can still be what the
    /// setting is set to.
    pub listed: bool,
}

fn choices_of<E>(desktop: DesktopBackend) -> Rc<[Choice]>
where
    E: VariantArray + EnumProperty + AsRef<str> + Copy + 'static,
{
    E::VARIANTS
        .iter()
        .map(|variant| {
            let title = variant
                .get_str("Translation")
                .map(tr)
                .or_else(|| variant.get_str("Text").map(SharedString::from))
                .unwrap_or_else(|| name(variant));
            let hidden = variant.get_bool("Hidden").unwrap_or(false);
            let other_desktop = variant
                .get_str("Desktop")
                .is_some_and(|d| DesktopBackend::from_str(d).ok() != Some(desktop));
            Choice {
                value: name(variant),
                title,
                help: variant.get_str("Tooltip").map(tr),
                flag: variant.get_str("CountryCode"),
                listed: !hidden && !other_desktop,
            }
        })
        .collect()
}

/// The options of an enum setting on a desktop of the given kind.
pub fn choices(setting: SettingType, desktop: DesktopBackend) -> Rc<[Choice]> {
    use SettingType as S;
    match setting {
        S::CaptureMethod => choices_of::<CaptureMethod>(desktop),
        S::DefaultPositioning => choices_of::<DefaultPositioning>(desktop),
        S::InputCaptureMethod => choices_of::<InputCaptureMethod>(desktop),
        S::InputEmulationMethod => choices_of::<InputEmulationMethod>(desktop),
        S::KeyboardMiddleClick => choices_of::<AltModifier>(desktop),
        S::KeyboardModel => choices_of::<KeyboardModel>(desktop),
        S::HandsfreePointer => choices_of::<HandsfreePointer>(desktop),
        S::HandsfreeAltTab => choices_of::<HandsfreeAltTab>(desktop),
        S::Language => choices_of::<Language>(desktop),
        _ => Rc::new([]),
    }
}

/// Everything the Settings tab shows, copied from the app.
#[derive(Clone, PartialEq)]
pub struct SettingsData {
    pub values: Vec<(SettingType, Value)>,
    /// The kind of desktop, which decides the options some settings offer.
    pub desktop: DesktopBackend,
    pub theme_mode: UiThemeMode,
    pub accent: SharedString,
    pub keyboard_layouts: Vec<Arc<str>>,
    pub timezones: Vec<SharedString>,
    /// The names of the applications that are started with the app.
    pub autostart_apps: Vec<SharedString>,
    pub version: SharedString,
}

impl Default for SettingsData {
    fn default() -> Self {
        Self {
            values: Vec::new(),
            desktop: DesktopBackend::Headless,
            theme_mode: UiThemeMode::default(),
            accent: wlx_common::config::UI_ACCENT_SYSTEM.into(),
            keyboard_layouts: Vec::new(),
            timezones: Vec::new(),
            autostart_apps: Vec::new(),
            version: SharedString::default(),
        }
    }
}

impl SettingsData {
    pub fn read(config: &mut GeneralConfig, desktop: DesktopBackend, version: String) -> Self {
        Self {
            values: settings().map(|s| (s, read(s, config))).collect(),
            desktop,
            theme_mode: config.ui_theme_mode,
            accent: SharedString::from(config.ui_accent.to_string()),
            keyboard_layouts: config.keyboard_layouts.clone(),
            timezones: config
                .timezones
                .iter()
                .map(|tz| SharedString::from(tz.clone()))
                .collect(),
            autostart_apps: config
                .autostart_apps
                .iter()
                .map(|app| SharedString::from(app.name.clone()))
                .collect(),
            version: version.into(),
        }
    }

    pub fn get(&self, setting: SettingType) -> Option<&Value> {
        self.values
            .iter()
            .find(|(s, _)| *s == setting)
            .map(|(_, value)| value)
    }

    pub fn set(&mut self, setting: SettingType, value: Value) {
        match self.values.iter_mut().find(|(s, _)| *s == setting) {
            Some(entry) => entry.1 = value,
            None => self.values.push((setting, value)),
        }
    }

    pub fn bool(&self, setting: SettingType) -> bool {
        matches!(self.get(setting), Some(Value::Bool(true)))
    }

    pub fn number(&self, setting: SettingType) -> Option<f32> {
        match self.get(setting) {
            Some(Value::Number(v)) => Some(*v),
            _ => None,
        }
    }

    pub fn choice(&self, setting: SettingType) -> SharedString {
        match self.get(setting) {
            Some(Value::Choice(v)) => v.clone(),
            _ => SharedString::default(),
        }
    }
}
