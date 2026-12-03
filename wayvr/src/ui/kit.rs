//! Pieces shared by the overlay views.

use gpui::{
    AnyElement, Div, ElementId, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div,
};
use gpui_kit_material::{
    icons::Icon,
    prelude::*,
    tokens::typography::{TypeRole, TypeScale},
};

/// Room left around a panel's content so that tooltips have somewhere to go.
pub const TOOLTIP_MARGIN: f32 = 24.0;

pub trait TypeExt: Styled + Sized {
    /// Applies a Material type role.
    fn type_role(self, role: TypeRole) -> Self {
        self.type_scale(role.scale())
    }

    fn type_scale(self, scale: TypeScale) -> Self {
        self.text_size(scale.font_size)
            .line_height(scale.line_height)
            .font_weight(gpui::FontWeight(f32::from(scale.font_weight)))
    }
}

impl<T: Styled> TypeExt for T {}

/// A panel's surface: a rounded container in a surface tone.
pub fn surface(role: ColorRole) -> Div {
    div()
        .bg(color(role))
        .text_color(color(ColorRole::ON_SURFACE))
        .rounded(RADIUS_EXTRA_LARGE)
}

/// Wraps a control so that pointing at it gives a pulse on the controller,
/// and a tooltip if `tip` is not empty.
pub fn control(
    id: impl Into<ElementId>,
    tip: impl Into<SharedString>,
    child: impl IntoElement,
) -> AnyElement {
    let id: ElementId = id.into();
    let tip_id = ElementId::NamedChild(std::sync::Arc::new(id.clone()), "tip".into());
    let tip: SharedString = tip.into();
    let inner = div()
        .id(id.clone())
        .on_hover(|hovered, _, _| {
            if *hovered {
                crate::ui::haptic();
            }
        })
        .child(child);
    if tip.is_empty() {
        inner.into_any_element()
    } else {
        MaterialTooltip::plain(tip_id, tip)
            .trigger(inner)
            .into_any_element()
    }
}

/// An icon that was shipped with the app (a path below `src/assets`).
pub fn asset_icon(path: &'static str) -> Icon {
    Icon::new(path)
}

/// Plays one of the registered audio samples, such as `key_click`.
pub fn sound(name: &'static str) {
    crate::ui::post(move |app| app.audio.play_sample(name));
}

/// Metres per logical pixel for panels whose size in the world follows
/// their content. Material's body text is 16 units tall where a body text
/// of 20 pixels is what reads well at
/// [`PIXELS_TO_METERS`](crate::windowing::PIXELS_TO_METERS), so one unit
/// covers a little more than one of those pixels.
pub const DP_TO_METERS: f32 = 1.25 * crate::windowing::PIXELS_TO_METERS;
