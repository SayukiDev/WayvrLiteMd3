use glam::{Affine3A, Quat, Vec3, vec3};
use std::sync::{Arc, LazyLock};
use wlx_common::windowing::{OverlayWindowState, Positioning};

use crate::overlays::watch::WATCH_NAME;
use crate::state::AppState;
use crate::ui::kit::DP_TO_METERS;
use crate::ui::panel::{Sizing, UiPanel};
use crate::ui::views::help::{ANCHOR_SIZE, AltTabHelpView, AnchorView, GrabHelpView, GrabHint};
use crate::windowing::backend::OverlayEventData;
use crate::windowing::window::OverlayWindowConfig;
use crate::windowing::{Z_ORDER_ANCHOR, Z_ORDER_HELP};

pub static ANCHOR_NAME: LazyLock<Arc<str>> = LazyLock::new(|| Arc::from("anchor"));

pub fn create_anchor(app: &mut AppState) -> anyhow::Result<OverlayWindowConfig> {
    let mut panel = UiPanel::new(Sizing::Fixed([ANCHOR_SIZE, ANCHOR_SIZE]), |_, _| AnchorView)?;
    panel.tick(app)?;

    Ok(OverlayWindowConfig {
        name: ANCHOR_NAME.clone(),
        z_order: Z_ORDER_ANCHOR,
        default_state: OverlayWindowState {
            interactable: false,
            grabbable: false,
            positioning: Positioning::Anchored,
            transform: Affine3A::from_scale_rotation_translation(
                Vec3::ONE * 0.1,
                Quat::IDENTITY,
                Vec3::ZERO, // Vec3::NEG_Z * 0.5,
            ),
            ..OverlayWindowState::default()
        },
        global: true,
        ..OverlayWindowConfig::from_backend(Box::new(panel))
    })
}

pub static GRAB_HELP_NAME: LazyLock<Arc<str>> = LazyLock::new(|| Arc::from("grab-help"));

pub fn create_grab_help(app: &mut AppState) -> anyhow::Result<OverlayWindowConfig> {
    let mut panel = UiPanel::new(Sizing::default(), |_, _| GrabHelpView::default())?;

    panel.on_notify = Some(Box::new(|view, cx, _app, event_data| {
        let OverlayEventData::OverlayGrabbed { name, pos, editing } = event_data else {
            return Ok(());
        };

        let hint = match pos {
            Positioning::Static => GrabHint::Static,
            Positioning::Floating => GrabHint::Floating,
            Positioning::Anchored if *editing => GrabHint::AnchoredEdit,
            Positioning::Anchored => GrabHint::Anchored,
            Positioning::FollowHand { .. } if &**name == WATCH_NAME => GrabHint::Watch,
            Positioning::FollowHead { .. } | Positioning::FollowHand { .. } => GrabHint::Follow,
        };

        if view.hint != Some(hint) {
            view.hint = Some(hint);
            cx.notify();
        }
        Ok(())
    }));

    panel.tick(app)?;

    Ok(OverlayWindowConfig {
        name: GRAB_HELP_NAME.clone(),
        z_order: Z_ORDER_HELP,
        default_state: OverlayWindowState {
            interactable: false,
            grabbable: false,
            transform: Affine3A::from_scale_rotation_translation(
                Vec3::ONE * 0.15,
                Quat::IDENTITY,
                Vec3::ZERO,
            ),
            ..OverlayWindowState::default()
        },
        global: true,
        ..OverlayWindowConfig::from_backend(Box::new(panel))
    })
}

pub static ALTTAB_HELP_NAME: LazyLock<Arc<str>> = LazyLock::new(|| Arc::from("alttab-help"));

pub fn create_alltab_help(app: &mut AppState) -> anyhow::Result<OverlayWindowConfig> {
    let mut panel = UiPanel::new(Sizing::default(), |_, _| AltTabHelpView)?;
    // Draws the popup once, which also gives the panel its size.
    panel.tick(app)?;
    let width = panel.surface.logical_size().x;

    Ok(OverlayWindowConfig {
        name: ALTTAB_HELP_NAME.clone(),
        z_order: Z_ORDER_HELP,
        default_state: OverlayWindowState {
            interactable: false,
            grabbable: false,
            transform: Affine3A::from_scale_rotation_translation(
                Vec3::ONE * width * DP_TO_METERS,
                Quat::IDENTITY,
                vec3(0., -0.2, -0.51), // 1 cm behind toast
            ),
            positioning: Positioning::FollowHead { lerp: 0.1 },
            ..OverlayWindowState::default()
        },
        global: true,
        ..OverlayWindowConfig::from_backend(Box::new(panel))
    })
}
