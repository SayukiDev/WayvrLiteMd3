//! Chooses the Material 3 scheme the panels are drawn in.
//!
//! Two settings decide it: `ui_theme_mode` (dark, light, or what the desktop
//! uses) and `ui_accent` (the desktop's accent color, or one of Material's
//! reference themes). What the desktop uses is read from the settings portal
//! and followed while the app runs.

use std::{
    cell::RefCell,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use dbus::{
    arg::{RefArg, Variant},
    blocking::Connection,
    message::MatchRule,
};
use gpui::App;
use gpui_kit_material::{
    color::{
        Scheme,
        dynamic::{SeedScheme, Variant as SeedVariant},
        themes::{self, Contrast, ThemeId, ThemeMode},
    },
    theme,
};
use wlx_common::config::{GeneralConfig, UI_ACCENT_SYSTEM, UiThemeMode};

/// The two settings that pick the scheme.
#[derive(Clone, PartialEq, Eq)]
struct Prefs {
    mode: UiThemeMode,
    accent: String,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            mode: UiThemeMode::System,
            accent: UI_ACCENT_SYSTEM.to_owned(),
        }
    }
}

/// What the desktop is set to. `None` where it does not say.
#[derive(Clone, Copy, Default, PartialEq)]
struct Desktop {
    dark: Option<bool>,
    accent: Option<[f32; 3]>,
}

static DESKTOP: Mutex<Desktop> = Mutex::new(Desktop {
    dark: None,
    accent: None,
});
static DESKTOP_CHANGED: AtomicBool = AtomicBool::new(false);

thread_local! {
    static PREFS: RefCell<Prefs> = RefCell::new(Prefs::default());
}

const PORTAL_DEST: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const SETTINGS_IFACE: &str = "org.freedesktop.portal.Settings";
const APPEARANCE: &str = "org.freedesktop.appearance";

/// Unwraps the variants the portal nests its values in.
fn innermost(mut value: &dyn RefArg) -> &dyn RefArg {
    while value.arg_type() == dbus::arg::ArgType::Variant {
        match value.as_iter().and_then(|mut i| i.next()) {
            Some(inner) => value = inner,
            None => break,
        }
    }
    value
}

fn store_setting(key: &str, value: &dyn RefArg) {
    let value = innermost(value);
    let mut desktop = DESKTOP.lock().unwrap();
    let before = *desktop;
    match key {
        // 0: no preference, 1: dark, 2: light
        "color-scheme" => {
            desktop.dark = match value.as_u64() {
                Some(1) => Some(true),
                Some(2) => Some(false),
                _ => None,
            };
        }
        "accent-color" => {
            let rgb: Vec<f64> = value
                .as_iter()
                .map(|i| i.filter_map(|c| c.as_f64()).collect())
                .unwrap_or_default();
            // The portal reports "no accent color" as values outside 0..=1.
            desktop.accent = match rgb[..] {
                [r, g, b] if rgb.iter().all(|c| (0.0..=1.0).contains(c)) => {
                    Some([r as f32, g as f32, b as f32])
                }
                _ => None,
            };
        }
        _ => {}
    }
    if *desktop != before {
        DESKTOP_CHANGED.store(true, Ordering::Relaxed);
    }
}

fn read_setting(conn: &Connection, key: &str) {
    let proxy = conn.with_proxy(PORTAL_DEST, PORTAL_PATH, Duration::from_secs(2));
    // `ReadOne` is missing from old portals; `Read` is the same with one more variant around it.
    let value: Result<(Variant<Box<dyn RefArg>>,), dbus::Error> = proxy
        .method_call(SETTINGS_IFACE, "ReadOne", (APPEARANCE, key))
        .or_else(|_| proxy.method_call(SETTINGS_IFACE, "Read", (APPEARANCE, key)));
    match value {
        Ok((value,)) => store_setting(key, &value.0),
        Err(e) => log::debug!("The desktop does not report {key}: {e}"),
    }
}

/// Reads the desktop's appearance and keeps following it on a thread of its own.
fn watch_desktop() {
    let conn = match Connection::new_session() {
        Ok(conn) => conn,
        Err(e) => {
            log::warn!("Cannot follow the desktop's appearance: {e}");
            return;
        }
    };
    read_setting(&conn, "color-scheme");
    read_setting(&conn, "accent-color");

    let spawned = std::thread::Builder::new()
        .name("ui-appearance".into())
        .spawn(move || {
            let rule = MatchRule::new_signal(SETTINGS_IFACE, "SettingChanged");
            let matched = conn.add_match(
                rule,
                |(namespace, key, value): (String, String, Variant<Box<dyn RefArg>>), _, _| {
                    if namespace == APPEARANCE {
                        store_setting(&key, &value.0);
                    }
                    true
                },
            );
            if let Err(e) = matched {
                log::warn!("Cannot follow the desktop's appearance: {e}");
                return;
            }
            while conn.process(Duration::from_secs(3600)).is_ok() {}
        });
    if let Err(e) = spawned {
        log::warn!("Cannot follow the desktop's appearance: {e}");
    }
}

/// The reference themes `ui_accent` can name.
pub fn accent_themes() -> impl Iterator<Item = &'static str> {
    themes::ALL.iter().map(|theme| theme.name())
}

fn scheme_for(prefs: &Prefs, desktop: Desktop) -> Scheme {
    let dark = match prefs.mode {
        UiThemeMode::Dark => true,
        UiThemeMode::Light => false,
        // A headset is a dark room, so dark is the fallback.
        UiThemeMode::System => desktop.dark.unwrap_or(true),
    };
    let mode = if dark {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };

    if prefs.accent.eq_ignore_ascii_case(UI_ACCENT_SYSTEM) {
        return match desktop.accent {
            Some([r, g, b]) => {
                let to8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
                SeedScheme::new((to8(r) << 16) | (to8(g) << 8) | to8(b))
                    .variant(SeedVariant::TonalSpot)
                    .dark(dark)
                    .scheme()
            }
            None => ThemeId::Baseline.scheme(mode, Contrast::Standard),
        };
    }

    themes::ALL
        .iter()
        .find(|theme| theme.name().eq_ignore_ascii_case(&prefs.accent))
        .copied()
        .unwrap_or_else(|| {
            log::warn!("Unknown ui_accent {:?}, using Baseline", prefs.accent);
            ThemeId::Baseline
        })
        .scheme(mode, Contrast::Standard)
}

fn current_scheme() -> Scheme {
    let desktop = *DESKTOP.lock().unwrap();
    PREFS.with_borrow(|prefs| scheme_for(prefs, desktop))
}

pub(super) fn init(cx: &mut App) {
    watch_desktop();
    DESKTOP_CHANGED.store(false, Ordering::Relaxed);
    theme::init_component_theme(current_scheme(), 1.0, cx);
}

fn reapply() {
    let scheme = current_scheme();
    super::try_with_app(|cx| {
        theme::init_component_theme(scheme, 1.0, cx);
        cx.refresh_windows();
    });
}

/// Follows the theme settings and the desktop's appearance. Cheap enough to
/// call every frame; panels are only redrawn when something changed.
pub fn sync(config: &GeneralConfig) {
    let prefs_changed = PREFS.with_borrow_mut(|prefs| {
        if prefs.mode == config.ui_theme_mode && *prefs.accent == *config.ui_accent {
            return false;
        }
        prefs.mode = config.ui_theme_mode;
        prefs.accent = config.ui_accent.to_string();
        true
    });
    if DESKTOP_CHANGED.swap(false, Ordering::Relaxed) || prefs_changed {
        reapply();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit_material::color::ColorRole;

    fn prefs(mode: UiThemeMode, accent: &str) -> Prefs {
        Prefs {
            mode,
            accent: accent.to_owned(),
        }
    }

    #[test]
    fn mode_and_accent_pick_the_scheme() {
        let none = Desktop::default();
        let light_pink = Desktop {
            dark: Some(false),
            accent: Some([0.93, 0.45, 0.72]),
        };
        let baseline_dark = ThemeId::Baseline.scheme(ThemeMode::Dark, Contrast::Standard);
        let baseline_light = ThemeId::Baseline.scheme(ThemeMode::Light, Contrast::Standard);
        let primary = |s: Scheme| s.get(ColorRole::PRIMARY);

        // nothing known about the desktop: dark baseline
        let s = scheme_for(&prefs(UiThemeMode::System, "System"), none);
        assert_eq!(primary(s), primary(baseline_dark));

        // the desktop's mode is followed, and overridden by an explicit one
        let s = scheme_for(&prefs(UiThemeMode::System, "Baseline"), light_pink);
        assert_eq!(primary(s), primary(baseline_light));
        let s = scheme_for(&prefs(UiThemeMode::Dark, "Baseline"), light_pink);
        assert_eq!(primary(s), primary(baseline_dark));

        // the desktop's accent gives a scheme of its own
        let s = scheme_for(&prefs(UiThemeMode::Dark, "System"), light_pink);
        assert_ne!(primary(s), primary(baseline_dark));

        // a named theme ignores the desktop's accent
        let ocean = ThemeId::Ocean.scheme(ThemeMode::Dark, Contrast::Standard);
        let s = scheme_for(&prefs(UiThemeMode::Dark, "ocean"), light_pink);
        assert_eq!(primary(s), primary(ocean));
    }
}
