//! The title bar of an application window.

use gpui::{Context, IntoElement, ParentElement, Render, SharedString, Styled, Window, div, px};
use gpui_kit_material::{icons::Symbol, prelude::*};

use crate::{
    backend::{
        task::{OverlayTask, TaskType},
        wayvr::window::WindowHandle,
    },
    ui::{self, kit::TypeExt},
    windowing::BAR_SIZE,
};

pub struct DecorView {
    pub title: SharedString,
    /// Whether the window has the keyboard focus.
    pub focused: bool,
    /// The window the close button closes.
    pub window: WindowHandle,
}

impl Render for DecorView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let (border, text) = if self.focused {
            (ColorRole::PRIMARY, ColorRole::PRIMARY)
        } else {
            (ColorRole::OUTLINE_VARIANT, ColorRole::ON_SURFACE)
        };
        let window = self.window;
        // The bar is drawn 1:1 into the window's frame, so its sizes are in
        // pixels of that frame and not in text-relative units.
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .pl(px(20.))
            .pr(px(4.))
            .rounded(RADIUS_FULL)
            .bg(color(ColorRole::SURFACE_CONTAINER))
            .border_2()
            .border_color(color(border))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .type_role(TypeRole::TitleMedium)
                    .text_color(color(text))
                    .child(self.title.clone()),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        IconButton::new("edit", Symbol::EDIT, ui::tr("WATCH.EDIT_MODE")).on_click(
                            |_, _, _| {
                                ui::post(|app| {
                                    app.tasks
                                        .enqueue(TaskType::Overlay(OverlayTask::ToggleEditMode));
                                });
                            },
                        ),
                    )
                    .child(
                        IconButton::new("close", Symbol::CLOSE, ui::tr("BAR.CLOSE_APP"))
                            .variant(IconButtonVariant::Tonal)
                            .tone(ButtonTone::Danger)
                            .on_click(move |_, _, _| {
                                ui::post(move |app| {
                                    if let Some(wvr_server) = app.wvr_server.as_mut() {
                                        wvr_server.close_window(window);
                                    }
                                });
                            }),
                    ),
            )
    }
}

/// Draws the view with sample content.
pub fn snapshot(dir: &std::path::Path) -> anyhow::Result<()> {
    use gpui::AppContext as _;

    use crate::ui::panel::{Sizing, UiSurface};

    for (name, focused, width, title) in [
        ("decor", false, 640.0, "Text Editor"),
        ("decor-focused", true, 640.0, "Text Editor"),
        (
            "decor-narrow",
            true,
            240.0,
            "A window with a title that does not fit in the bar",
        ),
    ] {
        // Opened like the window backend does, without scaling.
        let (surface, view) =
            UiSurface::open(Sizing::Fixed([width, BAR_SIZE as f32]), 1.0, |_, cx| {
                cx.new(|_| DecorView {
                    title: title.into(),
                    focused,
                    window: WindowHandle::default(),
                })
            })?;
        let mut shot = crate::ui::snapshot::Shot { surface, view };
        shot.save(dir, name)?;
    }
    Ok(())
}
