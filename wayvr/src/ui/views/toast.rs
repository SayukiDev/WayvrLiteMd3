//! Notification toasts.

use gpui::{Context, IntoElement, ParentElement, Render, SharedString, Styled, Window, div, px};
use gpui_kit_material::{
    icons::{Icon, Symbol},
    motion,
    prelude::*,
    theme,
};

use crate::ui::kit::{TypeExt, surface};

/// Transparent room around the toast. It makes the overlay a larger target
/// for the eye gaze that pauses the toast's timeout.
pub const GAZE_MARGIN: f32 = 48.0;

/// Thickness of the bar that shows the remaining time.
const BAR_HEIGHT: f32 = 4.0;

pub struct ToastView {
    pub title: SharedString,
    pub body: SharedString,
    /// The part of the toast's lifetime that is left, from 1 down to 0.
    pub remaining: f32,
    /// How far the toast has taken on its paused look, from 0 to 1.
    pub paused: f32,
    /// Whether the content arrives with a short animation.
    pub animate: bool,
}

impl ToastView {
    pub fn new(title: impl Into<SharedString>, body: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            body: body.into(),
            remaining: 1.0,
            paused: 0.0,
            animate: false,
        }
    }

    fn render_title(&self) -> impl IntoElement + Styled + use<> {
        div()
            .flex()
            .items_center()
            .gap(rem(12.))
            .text_color(color(ColorRole::PRIMARY))
            .child(
                Icon::from(Symbol::NOTIFICATIONS)
                    .size(rem(24.))
                    .color(color(ColorRole::PRIMARY)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .type_role(TypeRole::TitleLarge)
                    .child(self.title.clone()),
            )
    }

    /// The remaining time: a bar that gets shorter until the toast expires.
    fn render_remaining(&self) -> impl IntoElement {
        let ink = theme::blend(
            color(ColorRole::PRIMARY),
            color(ColorRole::OUTLINE),
            self.paused,
        );
        div()
            .w_full()
            .h(px(BAR_HEIGHT))
            .rounded(RADIUS_FULL)
            .bg(color(ColorRole::SECONDARY_CONTAINER))
            .child(
                div()
                    .h_full()
                    .w(gpui::relative(self.remaining.clamp(0.0, 1.0)))
                    .rounded(RADIUS_FULL)
                    .bg(ink),
            )
    }

    fn render_body(&self) -> impl IntoElement + Styled + use<> {
        div()
            .type_role(TypeRole::BodyLarge)
            .text_color(color(ColorRole::ON_SURFACE_VARIANT))
            .child(self.body.clone())
    }
}

impl Render for ToastView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let container = color(ColorRole::SURFACE_CONTAINER_HIGH);
        // The outline has the container's colour until the toast is paused,
        // so that the content does not move when it appears.
        let outline = theme::blend(container, color(ColorRole::PRIMARY), self.paused);

        let (title, body) = if self.animate {
            (
                motion::state_enter("toast-title", self.render_title()),
                motion::state_enter("toast-body", self.render_body()),
            )
        } else {
            (
                self.render_title().into_any_element(),
                self.render_body().into_any_element(),
            )
        };

        div().p(px(GAZE_MARGIN)).child(
            surface(ColorRole::SURFACE_CONTAINER_HIGH)
                .min_w(rem(240.))
                .max_w(rem(400.))
                .p(rem(20.))
                .border_2()
                .border_color(outline)
                .flex()
                .flex_col()
                .gap(rem(12.))
                .child(title)
                .child(self.render_remaining())
                .child(body),
        )
    }
}

/// Draws the view with sample content.
pub fn snapshot(dir: &std::path::Path) -> anyhow::Result<()> {
    use crate::ui::{panel::Sizing, snapshot::Shot};

    Shot::open(Sizing::default(), |_, _| {
        ToastView::new("Notification", "Empty set!")
    })?
    .save(dir, "toast-short")?;

    Shot::open(Sizing::default(), |_, _| ToastView {
        remaining: 0.6,
        animate: true,
        ..ToastView::new(
            "WayVR is running!",
            "Check your wrist for the watch, or use show-hide binding to get started!",
        )
    })?
    .save(dir, "toast-long")?;

    Shot::open(Sizing::default(), |_, _| ToastView {
        remaining: 0.35,
        paused: 1.0,
        ..ToastView::new(
            "Could not start screen cast source!",
            "The portal did not answer in time. This text is long enough to wrap over more than two lines of the toast.",
        )
    })?
    .save(dir, "toast-paused")?;
    Ok(())
}
