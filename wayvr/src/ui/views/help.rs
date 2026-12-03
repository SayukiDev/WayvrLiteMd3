//! The anchor marker and the help popups for grabbing and for alt-tab.

use gpui::{Context, IntoElement, ParentElement, Render, SharedString, Styled, Window, div};
use gpui_kit_material::{
    icons::{Icon, Symbol},
    prelude::*,
};

use crate::ui::{
    self,
    kit::{TypeExt, asset_icon, surface},
};

/// Edge length of the anchor marker in logical pixels.
pub const ANCHOR_SIZE: f32 = 160.0;

/// Marks the point that anchored overlays are placed around.
pub struct AnchorView;

impl Render for AnchorView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let ink = color(ColorRole::PRIMARY);
        div().size_full().p(rem(8.)).child(
            div()
                .size_full()
                .rounded(RADIUS_FULL)
                .border_4()
                .border_color(ink)
                // A light scrim keeps the label readable in front of anything.
                .bg(color(ColorRole::SURFACE).opacity(0.5))
                .text_color(ink)
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(rem(2.))
                .child(Icon::from(Symbol::ANCHOR).size(rem(36.)).color(ink))
                .child(
                    div()
                        .type_scale(TypeRole::TitleLarge.emphasized())
                        .child(ui::tr("ANCHOR.CENTER")),
                ),
        )
    }
}

/// What the grab help says about the overlay that is being grabbed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GrabHint {
    Watch,
    Static,
    Anchored,
    AnchoredEdit,
    Floating,
    Follow,
}

impl GrabHint {
    const fn key(self) -> &'static str {
        match self {
            Self::Watch => "GRAB.GRABBING_WATCH",
            Self::Static => "GRAB.GRABBING_STATIC",
            Self::Anchored => "GRAB.GRABBING_ANCHORED",
            Self::AnchoredEdit => "GRAB.GRABBING_ANCHORED_EDIT",
            Self::Floating => "GRAB.GRABBING_FLOATING",
            Self::Follow => "GRAB.GRABBING_FOLLOW",
        }
    }
}

/// Shows what the controller does while an overlay is grabbed.
#[derive(Default)]
pub struct GrabHelpView {
    /// Nothing is said about the overlay until one has been grabbed.
    pub hint: Option<GrabHint>,
}

fn grab_action(icon: &'static str, label: SharedString) -> impl IntoElement {
    div()
        .w(rem(144.))
        .flex()
        .flex_col()
        .items_center()
        .gap(rem(8.))
        .child(
            asset_icon(icon)
                .size(rem(104.))
                .color(color(ColorRole::PRIMARY)),
        )
        .child(
            div()
                .w_full()
                .text_center()
                .type_role(TypeRole::TitleMedium)
                .child(label),
        )
}

impl Render for GrabHelpView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        surface(ColorRole::SURFACE_CONTAINER)
            .w(rem(496.))
            .p(rem(16.))
            .flex()
            .flex_col()
            .gap(rem(12.))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .pt(rem(4.))
                    .child(grab_action(
                        "grab-help/controller-grip-joy.svg",
                        ui::tr("GRAB.ADJUST_DISTANCE"),
                    ))
                    .child(grab_action(
                        "grab-help/controller-grip-trigger-joy.svg",
                        ui::tr("GRAB.ADJUST_SIZE"),
                    ))
                    .child(grab_action(
                        "grab-help/controller-grip-b.svg",
                        ui::tr("GRAB.UNRESTRICTED_MOVEMENT"),
                    )),
            )
            .child(MaterialDivider::new("grab-divider"))
            .child(
                div()
                    .px(rem(8.))
                    .pb(rem(4.))
                    // Room for two lines, so that most hints leave the
                    // popup at the same height.
                    .min_h(rem(48.))
                    .flex()
                    .flex_col()
                    .justify_center()
                    .type_role(TypeRole::BodyLarge)
                    .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                    .children(self.hint.map(|hint| ui::tr(hint.key()))),
            )
    }
}

/// A key or key combination, drawn like a key cap.
fn key_cap(keys: &'static str) -> impl IntoElement {
    div().w(rem(84.)).flex_none().flex().child(
        div()
            .px(rem(8.))
            .py(rem(2.))
            .rounded(RADIUS_SMALL)
            .bg(color(ColorRole::SURFACE_CONTAINER_HIGHEST))
            .text_color(color(ColorRole::SECONDARY))
            .type_role(TypeRole::LabelLarge)
            .child(keys),
    )
}

/// Marks the bindings that the footnote is about.
fn footnote_mark() -> impl IntoElement {
    div().text_color(color(ColorRole::TERTIARY)).child("*")
}

fn binding(keys: &'static str, action: &str, marked: bool) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(rem(8.))
        .child(key_cap(keys))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .gap(rem(4.))
                .type_role(TypeRole::BodyLarge)
                .child(div().min_w_0().child(ui::tr(action)))
                .children(marked.then(footnote_mark)),
        )
}

fn binding_group(title: &str) -> gpui::Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(rem(8.))
        .child(
            div()
                .type_role(TypeRole::TitleMedium)
                .text_color(color(ColorRole::PRIMARY))
                .pb(rem(4.))
                .child(ui::tr(title)),
        )
}

/// Lists the keyboard bindings that work while Super is held.
pub struct AltTabHelpView;

impl Render for AltTabHelpView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let aiming = binding_group("ALTTAB.WHILE_AIMING")
            .child(binding("W", "ALTTAB.CLICK", true))
            .child(binding("A", "ALTTAB.GRABALL", false))
            .child(binding("Q", "ALTTAB.GRAB", false))
            .child(binding("D", "ALTTAB.DASH", false))
            .child(binding("E", "ALTTAB.EDIT", false))
            .child(binding("T", "ALTTAB.KEYBOARD", false))
            .child(binding("R", "ALTTAB.RECENTER", false))
            .child(binding("1~4", "ALTTAB.SET", false));

        let general = binding_group("ALTTAB.GENERAL_BINDS")
            .child(binding("Super+Z", "ALTTAB.TOGGLE_CAPTURE", false))
            .child(binding("Super+X", "ALTTAB.FOCUS_MODE", false))
            .child(binding("Alt+F4", "ALTTAB.CLOSE", false))
            .child(div().py(rem(4.)).child(MaterialDivider::new("alttab-note")))
            .child(
                div()
                    .flex()
                    .gap(rem(4.))
                    .type_role(TypeRole::BodyMedium)
                    .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                    .child(footnote_mark())
                    .child(div().flex_1().min_w_0().child(ui::tr("ALTTAB.MOUSE"))),
            );

        surface(ColorRole::SURFACE_CONTAINER)
            .bg(color(ColorRole::SURFACE_CONTAINER).opacity(0.9))
            .w(rem(720.))
            .p(rem(24.))
            .flex()
            .flex_col()
            .gap(rem(16.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(rem(12.))
                    .text_color(color(ColorRole::PRIMARY))
                    .child(
                        Icon::from(Symbol::ADS_CLICK)
                            .size(rem(24.))
                            .color(color(ColorRole::PRIMARY)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .type_role(TypeRole::TitleMedium)
                            .child(ui::tr("ALTTAB.RELEASE_TO_FOCUS")),
                    ),
            )
            .child(MaterialDivider::new("alttab-divider"))
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(rem(24.))
                    .child(aiming)
                    .child(general),
            )
    }
}

/// Draws the views with sample content.
pub fn snapshot(dir: &std::path::Path) -> anyhow::Result<()> {
    use crate::ui::{panel::Sizing, snapshot::Shot};

    Shot::open(Sizing::Fixed([ANCHOR_SIZE, ANCHOR_SIZE]), |_, _| AnchorView)?
        .save(dir, "help-anchor")?;

    Shot::open(Sizing::default(), |_, _| GrabHelpView::default())?.save(dir, "help-grab-empty")?;
    Shot::open(Sizing::default(), |_, _| GrabHelpView {
        hint: Some(GrabHint::Floating),
    })?
    .save(dir, "help-grab-floating")?;
    Shot::open(Sizing::default(), |_, _| GrabHelpView {
        hint: Some(GrabHint::Anchored),
    })?
    .save(dir, "help-grab-anchored")?;

    Shot::open(Sizing::default(), |_, _| AltTabHelpView)?.save(dir, "help-alttab")?;
    Ok(())
}
