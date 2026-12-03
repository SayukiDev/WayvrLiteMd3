use std::time::{Duration, Instant};

use chrono::Local;
use chrono_tz::Tz;
use glam::{Affine3A, Quat, Vec3, vec3};
use gpui::SharedString;
use wlx_common::{
    common::LeftRight,
    windowing::{OverlayWindowState, Positioning},
};

use crate::{
    state::AppState,
    ui::{
        panel::{Sizing, UiPanel},
        views::watch::{WatchClock, WatchDevice, WatchOverlay, WatchView},
    },
    windowing::{Z_ORDER_WATCH, backend::OverlayEventData, window::OverlayWindowConfig},
};

pub const WATCH_NAME: &str = "watch";
pub const WATCH_POS: Vec3 = vec3(-0.03, -0.01, 0.125);
pub const WATCH_ROT: Quat = Quat::from_xyzw(-0.707_106_6, 0.000_796_361_8, 0.707_106_6, 0.0);

const CLOCK_INTERVAL: Duration = Duration::from_millis(100);

fn devices(app: &AppState) -> Vec<WatchDevice> {
    app.input_state
        .devices
        .iter()
        .map(|d| WatchDevice {
            role: d.role,
            battery: d.soc.map(|soc| (soc * 100.).min(99.) as u32),
            charging: d.charging,
        })
        .collect()
}

fn clock(app: &AppState) -> WatchClock {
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

    let zones = app
        .session
        .config
        .timezones
        .iter()
        .take(2)
        .filter_map(|name| {
            let tz: Tz = name
                .parse()
                .inspect_err(|e| log::warn!("Invalid timezone: {e:?}"))
                .ok()?;
            let pretty = name
                .split('/')
                .next_back()
                .map_or_else(|| name.clone(), |x| x.replace('_', " "));
            let time = now
                .with_timezone(&tz)
                .format_localized(time_format, locale)
                .to_string();
            Some((SharedString::from(pretty), SharedString::from(time)))
        })
        .collect();

    WatchClock {
        time: text(time_format),
        weekday: text("%a"),
        date: text("%x"),
        zones,
    }
}

pub fn create_watch(app: &mut AppState) -> anyhow::Result<OverlayWindowConfig> {
    let mut panel = UiPanel::new(Sizing::default(), |_, _| WatchView {
        sets_on_watch: app.session.config.sets_on_watch,
        clock: clock(app),
        devices: devices(app),
        ..Default::default()
    })?;

    let mut next_clock = Instant::now();
    panel.on_tick = Some(Box::new(move |view, cx, app| {
        let now = Instant::now();
        if now < next_clock {
            return;
        }
        next_clock = now + CLOCK_INTERVAL;

        let clock = clock(app);
        let devices = devices(app);
        if view.clock != clock || view.devices != devices {
            view.clock = clock;
            view.devices = devices;
            cx.notify();
        }
    }));

    panel.on_notify = Some(Box::new(|view, cx, app, event| {
        match event {
            OverlayEventData::OverlaysChanged(metas) => {
                view.overlays = metas
                    .iter()
                    .map(|m| WatchOverlay {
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
            OverlayEventData::EditModeChanged(edit_mode) => view.edit_mode = *edit_mode,
            OverlayEventData::DevicesChanged => view.devices = devices(app),
            OverlayEventData::SettingsChanged => {
                view.sets_on_watch = app.session.config.sets_on_watch;
                view.clock = clock(app);
            }
            _ => return Ok(()),
        }
        cx.notify();
        Ok(())
    }));

    panel.tick(app)?;

    let positioning = Positioning::FollowHand {
        hand: LeftRight::Left,
        lerp: 1.0,
    };

    Ok(OverlayWindowConfig {
        name: WATCH_NAME.into(),
        z_order: Z_ORDER_WATCH,
        default_state: OverlayWindowState {
            grabbable: false,
            interactable: true,
            positioning,
            transform: Affine3A::from_scale_rotation_translation(
                Vec3::ONE * 0.115,
                WATCH_ROT,
                WATCH_POS,
            ),
            angle_fade: true,
            ..OverlayWindowState::default()
        },
        show_on_spawn: app.session.config.enable_watch,
        global: true,
        ..OverlayWindowConfig::from_backend(Box::new(panel))
    })
}
