//! The popups of the Settings tab: the keyboard layout editor and the list a
//! time zone is picked from.

use std::{collections::BTreeSet, rc::Rc, sync::Arc};

use gpui::{
    App, ClickEvent, Context, InteractiveElement, IntoElement, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Window, div,
};
use gpui_kit_material::prelude::*;
use wlx_common::{
    dash_interface::{ConfigChangeKind, DashInterface},
    keyboard::KEYBOARD_LAYOUTS,
};

use super::{
    super::{resync, tr},
    flags::flag,
};
use crate::{
    overlays::dashboard::DashInterfaceLive,
    ui::{
        self,
        kit::{TypeExt, control},
    },
};

/// Width of one entry of a picker.
const ENTRY_WIDTH: f32 = 208.;

/// The name a keyboard layout is shown with.
pub fn layout_name(code: &str) -> &str {
    KEYBOARD_LAYOUTS
        .iter()
        .find(|(_, layout, _)| *layout == code)
        .map_or(code, |(name, _, _)| name)
}

/// The name of the flag that goes with a keyboard layout.
fn layout_flag(code: &str) -> &str {
    KEYBOARD_LAYOUTS
        .iter()
        .find(|(_, layout, _)| *layout == code)
        .map_or(code, |(_, _, flag)| flag)
}

/// The keyboard layout editor: the layouts the keyboard switches between on
/// one side, the ones that can be added on the other. A click moves a layout
/// to the other side.
pub struct KeyboardLayoutsView {
    active: Vec<Arc<str>>,
}

impl KeyboardLayoutsView {
    pub const fn new() -> Self {
        Self { active: Vec::new() }
    }

    pub fn set_active(&mut self, active: Vec<Arc<str>>, cx: &mut Context<Self>) {
        if self.active != active {
            self.active = active;
            cx.notify();
        }
    }

    fn toggle(&mut self, code: &Arc<str>, cx: &mut Context<Self>) {
        fn toggle(layouts: &mut Vec<Arc<str>>, code: &Arc<str>) {
            match layouts.iter().position(|existing| existing == code) {
                Some(ix) => {
                    layouts.remove(ix);
                }
                None => layouts.push(code.clone()),
            }
        }
        toggle(&mut self.active, code);
        cx.notify();
        let code = code.clone();
        ui::post(move |app| {
            toggle(&mut app.session.config.keyboard_layouts, &code);
            DashInterfaceLive::new().config_changed(app, ConfigChangeKind::KeyboardLayouts);
            resync();
        });
    }

    fn render_entry(code: &Arc<str>, active: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let id = SharedString::from(format!("layout-{code}"));
        let variant = if active {
            ButtonVariant::Tonal
        } else {
            ButtonVariant::Outlined
        };
        let button = material_button(id.clone(), variant)
            .button_size(ButtonSize::Small)
            .w(rem(ENTRY_WIDTH))
            .on_click(cx.listener({
                let code = code.clone();
                move |this, _: &ClickEvent, _, cx| this.toggle(&code, cx)
            }))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(rem(8.))
                    .child(flag(layout_flag(code), 20.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(SharedString::from(layout_name(code).to_string())),
                    ),
            );
        control(
            SharedString::from(format!("c-{id}")),
            SharedString::from(code.to_string()),
            button,
        )
    }
}

fn column(
    id: &'static str,
    title: SharedString,
    entries: impl IntoIterator<Item = impl IntoElement>,
) -> gpui::Div {
    div()
        .h_full()
        .flex()
        .flex_col()
        .gap(rem(12.))
        .child(
            div()
                .type_role(TypeRole::TitleSmall)
                .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                .child(title),
        )
        .child(
            div()
                .id(id)
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .child(div().flex().flex_wrap().gap(rem(8.)).children(entries)),
        )
}

impl Render for KeyboardLayoutsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let active: Vec<_> = self
            .active
            .iter()
            .map(|code| Self::render_entry(code, true, cx).into_any_element())
            .collect();
        let available: Vec<_> = KEYBOARD_LAYOUTS
            .iter()
            .filter(|(_, code, _)| !self.active.iter().any(|a| **a == **code))
            .map(|(_, code, _)| Self::render_entry(&Arc::from(*code), false, cx).into_any_element())
            .collect();
        div()
            .size_full()
            .flex()
            .gap(rem(24.))
            .px(rem(24.))
            .pb(rem(16.))
            .child(
                column("layouts-active", tr("APP_SETTINGS.ACTIVE_LIST"), active)
                    .flex_none()
                    .w(rem(ENTRY_WIDTH)),
            )
            .child(
                div()
                    .flex_none()
                    .w(gpui::px(1.))
                    .h_full()
                    .bg(color(ColorRole::OUTLINE_VARIANT)),
            )
            .child(
                column(
                    "layouts-available",
                    tr("APP_SETTINGS.AVAILABLE_LIST"),
                    available,
                )
                .flex_1()
                .min_w_0(),
            )
    }
}

/// What a [`ListSelector`] calls with the picked text.
type OnSelect = dyn Fn(&SharedString, &mut App);

/// A list of texts to pick one from.
pub struct ListSelector {
    items: Vec<SharedString>,
    on_select: Rc<OnSelect>,
}

impl ListSelector {
    pub fn new(
        items: Vec<SharedString>,
        on_select: impl Fn(&SharedString, &mut App) + 'static,
    ) -> Self {
        Self {
            items,
            on_select: Rc::new(on_select),
        }
    }
}

impl Render for ListSelector {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let entries = self.items.iter().enumerate().map(|(ix, item)| {
            let on_select = self.on_select.clone();
            let value = item.clone();
            control(
                ("c-pick", ix),
                "",
                material_button(("pick", ix), ButtonVariant::Tonal)
                    .button_size(ButtonSize::Small)
                    .w(rem(ENTRY_WIDTH))
                    .on_click(move |_, _, cx| on_select(&value, cx))
                    .child(div().w_full().truncate().child(item.clone())),
            )
        });
        div().size_full().px(rem(24.)).pb(rem(16.)).child(
            div()
                .id("picker")
                .size_full()
                .overflow_y_scroll()
                .child(div().flex().flex_wrap().gap(rem(8.)).children(entries)),
        )
    }
}

/// The first parts of the time zone names: continents and oceans.
pub fn timezone_regions() -> Vec<SharedString> {
    chrono_tz::TZ_VARIANTS
        .iter()
        .filter_map(|tz| tz.name().split_once('/'))
        .map(|(region, _)| region)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(SharedString::from)
        .collect()
}

/// What follows `region` in the names of its time zones.
pub fn timezone_cities(region: &str) -> Vec<SharedString> {
    chrono_tz::TZ_VARIANTS
        .iter()
        .filter_map(|tz| tz.name().split_once('/'))
        .filter(|(r, _)| *r == region)
        .map(|(_, city)| SharedString::from(city))
        .collect()
}
