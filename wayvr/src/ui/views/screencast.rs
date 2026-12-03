//! What a screen shows while its screen cast is being set up.

use gpui::{Context, IntoElement, ParentElement, Render, SharedString, Styled, Window, div};
use gpui_kit_material::{
    icons::{Icon, Symbol},
    prelude::*,
};

use crate::ui::{self, kit::TypeExt};

/// Size of the placeholder in logical pixels and the scale it is drawn at,
/// which make a 1280x720 frame.
pub const SCREENCAST_SIZE: [f32; 2] = [640.0, 360.0];
pub const SCREENCAST_SCALE: f32 = 2.0;

/// How far the request for a screen cast has come.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ScreencastStatus {
    /// The request has been sent and not been answered yet.
    Pending,
    /// Another overlay's request has to be answered first.
    Queued,
    /// The desktop is showing its screen cast dialog.
    WaitingForUser,
    Failed,
}

pub struct ScreencastView {
    /// Name of the screen, such as `DP-1`.
    pub name: SharedString,
    /// What tells the screen apart in the desktop's dialog. May be empty.
    pub description: SharedString,
    /// Nothing is shown until the first answer has arrived.
    pub status: Option<ScreencastStatus>,
}

impl ScreencastView {
    fn status_text(&self) -> SharedString {
        let key = match self.status {
            None => return SharedString::default(),
            Some(ScreencastStatus::Pending) => "SCREENCAST.PENDING",
            Some(ScreencastStatus::Queued) => "SCREENCAST.QUEUED",
            Some(ScreencastStatus::WaitingForUser) if self.description.is_empty() => {
                "SCREENCAST.WAITING_FOR_USER"
            }
            Some(ScreencastStatus::WaitingForUser) => "SCREENCAST.WAITING_FOR_USER_DESC",
            Some(ScreencastStatus::Failed) => "SCREENCAST.FAIL",
        };
        ui::tr(key)
    }
}

impl Render for ScreencastView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let failed = self.status == Some(ScreencastStatus::Failed);
        let (symbol, accent) = match self.status {
            Some(ScreencastStatus::Failed) => (Symbol::ERROR, ColorRole::ERROR),
            Some(ScreencastStatus::Queued) => (Symbol::HOURGLASS_TOP, ColorRole::PRIMARY),
            _ => (Symbol::SCREEN_SHARE, ColorRole::PRIMARY),
        };

        div()
            .size_full()
            .bg(color(ColorRole::SURFACE))
            .text_color(color(ColorRole::ON_SURFACE))
            .p(rem(32.))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(rem(20.))
            .text_center()
            .child(
                div()
                    .size(rem(72.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(RADIUS_FULL)
                    .bg(color(if failed {
                        ColorRole::ERROR_CONTAINER
                    } else {
                        ColorRole::PRIMARY_CONTAINER
                    }))
                    .child(Icon::from(symbol).size(rem(36.)).color(color(if failed {
                        ColorRole::ON_ERROR_CONTAINER
                    } else {
                        ColorRole::ON_PRIMARY_CONTAINER
                    }))),
            )
            .child(
                div()
                    .w_full()
                    // Two lines, whether there is a status yet or not.
                    .min_h(rem(56.))
                    .flex()
                    .flex_col()
                    .justify_center()
                    .type_role(TypeRole::TitleLarge)
                    .text_color(color(accent))
                    .child(self.status_text()),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(rem(4.))
                    .child(
                        div()
                            .type_role(TypeRole::HeadlineLarge)
                            .child(self.name.clone()),
                    )
                    .child(
                        div()
                            .type_role(TypeRole::BodyLarge)
                            .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                            .child(self.description.clone()),
                    ),
            )
    }
}

/// Draws the view with sample content.
pub fn snapshot(dir: &std::path::Path) -> anyhow::Result<()> {
    use crate::ui::{
        panel::{Sizing, UiSurface},
        snapshot::Shot,
    };
    use gpui::AppContext as _;

    let shot = |status, description: &'static str, name: &str| -> anyhow::Result<()> {
        // Opened like the backend does, at the placeholder's own scale.
        let (surface, view) =
            UiSurface::open(Sizing::Fixed(SCREENCAST_SIZE), SCREENCAST_SCALE, |_, cx| {
                cx.new(|_| ScreencastView {
                    name: "DP-1".into(),
                    description: description.into(),
                    status,
                })
            })?;
        Shot { surface, view }.save(dir, name)
    };

    shot(
        None,
        "LG Electronics 27GL850 @ 1920,0",
        "screencast-initial",
    )?;
    shot(
        Some(ScreencastStatus::WaitingForUser),
        "LG Electronics 27GL850 @ 1920,0",
        "screencast-waiting",
    )?;
    shot(Some(ScreencastStatus::Queued), "", "screencast-queued")?;
    shot(
        Some(ScreencastStatus::Failed),
        "LG Electronics 27GL850 @ 1920,0",
        "screencast-failed",
    )?;
    Ok(())
}
