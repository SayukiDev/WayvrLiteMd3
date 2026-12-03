//! The controls shown on top of an overlay in edit mode.

use std::{cell::Cell, rc::Rc};

use gpui::{
    AnyElement, AppContext, ClickEvent, Context, ElementId, Entity, InteractiveElement,
    IntoElement, ParentElement, Render, Rgba, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, div, prelude::FluentBuilder, px,
};
use gpui_kit::base::slider::{SliderEvent, SliderState};
use gpui_kit_material::{
    icons::{Icon, Symbol},
    motion,
    prelude::*,
    tokens::state,
};
use wlx_common::{common::LeftRight, overlays::MouseTransform, windowing::Positioning};

use crate::{
    backend::task::{OverlayTask, TaskType},
    state::AppState,
    ui::{
        self,
        kit::{TypeExt, asset_icon, control, surface},
    },
    windowing::{OverlayID, OverlaySelector, window, window::OverlayWindowConfig},
};

/// The smallest size, in logical pixels, at which the controls fit. The
/// panel is laid out at this size or larger and stretched over the overlay.
pub const MIN_SIZE: [f32; 2] = [760.0, 320.0];

/// Room kept between the controls and the edges of the panel.
const CARD_MARGIN: f32 = 8.0;

/// The colour drawn over the overlay's content.
const SCRIM: Rgba = Rgba {
    r: 0.0,
    g: 0.0,
    b: 0.0,
    a: 0.75,
};
/// How far the scrim moves towards the error colour while interaction is locked.
const LOCK_TINT: f32 = 0.2;

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum EditTab {
    /// No tab is open; a hint is shown.
    #[default]
    None,
    Pos,
    Alpha,
    Curve,
    Mouse,
}

/// What the panel shows of the overlay being edited.
#[derive(Clone, Copy)]
pub struct EditValues {
    pub interactable: bool,
    pub grabbable: bool,
    pub positioning: Positioning,
    pub alpha: f32,
    /// 0 for a flat overlay.
    pub curvature: f32,
    pub additive: bool,
    pub align_to_hmd: bool,
    pub global: bool,
    pub angle_fade: bool,
    pub block_input: bool,
    /// None if the overlay has no mouse transform to choose.
    pub mouse: Option<MouseTransform>,
    pub resizable: bool,
}

impl Default for EditValues {
    fn default() -> Self {
        Self {
            interactable: true,
            grabbable: true,
            positioning: Positioning::default(),
            alpha: 1.0,
            curvature: 0.0,
            additive: false,
            align_to_hmd: false,
            global: false,
            angle_fade: false,
            block_input: false,
            mouse: None,
            resizable: false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PosKind {
    Static,
    Anchored,
    Floating,
    Hmd,
    HandL,
    HandR,
}

impl PosKind {
    const ALL: [Self; 6] = [
        Self::Static,
        Self::Anchored,
        Self::Floating,
        Self::Hmd,
        Self::HandL,
        Self::HandR,
    ];

    const fn of(positioning: Positioning) -> Self {
        match positioning {
            Positioning::Static => Self::Static,
            Positioning::Anchored => Self::Anchored,
            Positioning::Floating => Self::Floating,
            Positioning::FollowHead { .. } => Self::Hmd,
            Positioning::FollowHand {
                hand: LeftRight::Left,
                ..
            } => Self::HandL,
            Positioning::FollowHand {
                hand: LeftRight::Right,
                ..
            } => Self::HandR,
        }
    }

    /// The positioning that choosing this kind sets.
    const fn positioning(self) -> Positioning {
        match self {
            Self::Static => Positioning::Static,
            Self::Anchored => Positioning::Anchored,
            Self::Floating => Positioning::Floating,
            Self::Hmd => Positioning::FollowHead { lerp: 1.0 },
            Self::HandL => Positioning::FollowHand {
                hand: LeftRight::Left,
                lerp: 1.0,
            },
            Self::HandR => Positioning::FollowHand {
                hand: LeftRight::Right,
                lerp: 1.0,
            },
        }
    }

    fn icon(self) -> Icon {
        match self {
            Self::Static => Symbol::PUSH_PIN.into(),
            Self::Anchored => Symbol::ANCHOR.into(),
            Self::Floating => asset_icon("edit/float.svg"),
            Self::Hmd => asset_icon("watch/hmd.svg"),
            Self::HandL => asset_icon("watch/controller_l.svg"),
            Self::HandR => asset_icon("watch/controller_r.svg"),
        }
    }

    const fn name(self) -> &'static str {
        match self {
            Self::Static => "static",
            Self::Anchored => "anchored",
            Self::Floating => "floating",
            Self::Hmd => "hmd",
            Self::HandL => "hand_l",
            Self::HandR => "hand_r",
        }
    }

    const fn tip(self) -> &'static str {
        match self {
            Self::Static => "EDIT_MODE.POS_STATIC",
            Self::Anchored => "EDIT_MODE.POS_ANCHORED",
            Self::Floating => "EDIT_MODE.POS_FLOATING",
            Self::Hmd => "EDIT_MODE.POS_HMD",
            Self::HandL => "EDIT_MODE.POS_HAND_L",
            Self::HandR => "EDIT_MODE.POS_HAND_R",
        }
    }
}

const MOUSE_TRANSFORMS: [MouseTransform; 9] = [
    MouseTransform::Default,
    MouseTransform::Normal,
    MouseTransform::Rotated90,
    MouseTransform::Rotated180,
    MouseTransform::Rotated270,
    MouseTransform::Flipped,
    MouseTransform::Flipped90,
    MouseTransform::Flipped180,
    MouseTransform::Flipped270,
];

fn mouse_icon(transform: MouseTransform) -> Icon {
    match transform {
        MouseTransform::Default => Symbol::CLOSE.into(),
        MouseTransform::Normal => asset_icon("edit/normal.svg"),
        MouseTransform::Rotated90 => asset_icon("edit/rotate90.svg"),
        MouseTransform::Rotated180 => asset_icon("edit/rotate180.svg"),
        MouseTransform::Rotated270 => asset_icon("edit/rotate270.svg"),
        MouseTransform::Flipped => asset_icon("edit/flipped.svg"),
        MouseTransform::Flipped90 => asset_icon("edit/flip90.svg"),
        MouseTransform::Flipped180 => asset_icon("edit/flip180.svg"),
        MouseTransform::Flipped270 => asset_icon("edit/flip270.svg"),
    }
}

const fn mouse_name(transform: MouseTransform) -> &'static str {
    match transform {
        MouseTransform::Default => "default",
        MouseTransform::Normal => "normal",
        MouseTransform::Rotated90 => "rotate90",
        MouseTransform::Rotated180 => "rotate180",
        MouseTransform::Rotated270 => "rotate270",
        MouseTransform::Flipped => "flipped",
        MouseTransform::Flipped90 => "flip90",
        MouseTransform::Flipped180 => "flip180",
        MouseTransform::Flipped270 => "flip270",
    }
}

const fn mouse_tip(transform: MouseTransform) -> &'static str {
    match transform {
        MouseTransform::Default => "DEFAULT",
        MouseTransform::Normal => "EDIT_MODE.MOUSE.NORMAL",
        MouseTransform::Rotated90 => "EDIT_MODE.MOUSE.ROTATE90",
        MouseTransform::Rotated180 => "EDIT_MODE.MOUSE.ROTATE180",
        MouseTransform::Rotated270 => "EDIT_MODE.MOUSE.ROTATE270",
        MouseTransform::Flipped => "EDIT_MODE.MOUSE.FLIPPED",
        MouseTransform::Flipped90 => "EDIT_MODE.MOUSE.FLIP90",
        MouseTransform::Flipped180 => "EDIT_MODE.MOUSE.FLIP180",
        MouseTransform::Flipped270 => "EDIT_MODE.MOUSE.FLIP270",
    }
}

/// The sliders and the subscriptions that carry their changes to the overlay.
struct Sliders {
    lerp: Entity<SliderState>,
    alpha: Entity<SliderState>,
    curve: Entity<SliderState>,
    _subscriptions: [Subscription; 3],
}

impl Sliders {
    fn new(values: &EditValues, cx: &mut Context<EditView>) -> Self {
        let (lerp, s0) = slider(
            cx,
            (0.05, 1.0, 0.05),
            values.positioning.get_lerp().unwrap_or(1.0),
            EditView::set_lerp,
        );
        let (alpha, s1) = slider(cx, (0.1, 1.0, 0.05), values.alpha, EditView::set_alpha);
        let (curve, s2) = slider(
            cx,
            (0.0, 0.5, 0.01),
            values.curvature,
            EditView::set_curvature,
        );
        Self {
            lerp,
            alpha,
            curve,
            _subscriptions: [s0, s1, s2],
        }
    }
}

/// Makes a slider that calls `apply` while it is being moved.
fn slider(
    cx: &mut Context<EditView>,
    (min, max, step): (f32, f32, f32),
    value: f32,
    apply: fn(&mut EditView, f32),
) -> (Entity<SliderState>, Subscription) {
    let state = cx.new(|_| {
        SliderState::new()
            .min(min)
            .max(max)
            .step(step)
            .default_value(value.clamp(min, max))
    });
    let subscription = cx.subscribe(&state, move |this, _, event: &SliderEvent, _| {
        if let SliderEvent::Change(value) = event {
            apply(this, value.start());
        }
    });
    (state, subscription)
}

pub struct EditView {
    /// The overlay the controls act on.
    pub id: OverlayID,
    pub values: EditValues,
    pub tab: EditTab,
    /// Set when the resize corner is pressed. The backend takes it and
    /// follows the pointer from there.
    pub resize_pressed: Rc<Cell<bool>>,
    sliders: Sliders,
}

impl EditView {
    pub fn new(id: OverlayID, values: EditValues, cx: &mut Context<Self>) -> Self {
        Self {
            id,
            values,
            tab: EditTab::None,
            resize_pressed: Rc::default(),
            sliders: Sliders::new(&values, cx),
        }
    }

    /// Points the controls at another overlay and closes the open tab.
    pub fn reset(&mut self, id: OverlayID, values: EditValues, cx: &mut Context<Self>) {
        self.id = id;
        self.values = values;
        self.tab = EditTab::None;
        self.resize_pressed.set(false);
        // A slider's value can only be set with its window at hand, so the
        // sliders are made again with the new values.
        self.sliders = Sliders::new(&values, cx);
        cx.notify();
    }

    /// Asks for `f` to run on the overlay being edited.
    fn modify(&self, f: impl FnOnce(&mut AppState, &mut OverlayWindowConfig) + Send + 'static) {
        let selector = OverlaySelector::Id(self.id);
        ui::post(move |app| {
            app.tasks.enqueue(TaskType::Overlay(OverlayTask::Modify(
                selector,
                Box::new(f),
            )));
        });
    }

    fn set_lerp(&mut self, lerp: f32) {
        self.values.positioning = self.values.positioning.with_lerp(lerp);
        self.modify(move |_, owc| {
            owc.dirty = true;
            if let Some(state) = owc.active_state.as_mut() {
                state.positioning = state.positioning.with_lerp(lerp);
            }
        });
    }

    fn set_alpha(&mut self, alpha: f32) {
        self.values.alpha = alpha;
        self.modify(move |_, owc| {
            owc.dirty = true;
            if let Some(state) = owc.active_state.as_mut() {
                state.alpha = alpha;
            }
        });
    }

    fn set_curvature(&mut self, curvature: f32) {
        self.values.curvature = curvature;
        self.modify(move |_, owc| {
            owc.dirty = true;
            if let Some(state) = owc.active_state.as_mut() {
                state.curvature = (curvature >= 0.005).then_some(curvature);
            }
        });
    }

    fn toggle_lock(&mut self) {
        let interactable = !self.values.interactable;
        self.values.interactable = interactable;
        self.modify(move |_, owc| {
            if let Some(state) = owc.active_state.as_mut() {
                state.interactable = interactable;
            }
        });
    }

    fn toggle_grab(&mut self) {
        let grabbable = !self.values.grabbable;
        self.values.grabbable = grabbable;
        self.modify(move |_, owc| {
            if let Some(state) = owc.active_state.as_mut() {
                state.grabbable = grabbable;
            }
        });
    }

    /// Opens a tab, or closes it if it is the open one.
    fn toggle_tab(&mut self, tab: EditTab) {
        self.tab = if self.tab == tab { EditTab::None } else { tab };
    }

    fn set_positioning(&mut self, kind: PosKind, window: &mut Window, cx: &mut Context<Self>) {
        let positioning = kind.positioning();
        self.values.positioning = positioning;
        // Following starts without interpolation; show that on the slider.
        self.sliders.lerp.update(cx, |slider, cx| {
            slider.set_value(positioning.get_lerp().unwrap_or(1.0), window, cx);
        });
        self.modify(move |app, owc| {
            if let Some(state) = owc.active_state.as_mut() {
                state.positioning = positioning;
                window::save_transform(state, app);
            }
        });
    }

    fn set_mouse(&mut self, transform: MouseTransform) {
        self.values.mouse = Some(transform);
        self.modify(move |app, owc| {
            owc.backend.set_attrib(
                app,
                wlx_common::overlays::BackendAttribValue::MouseTransform(transform),
            );
        });
    }

    fn delete(&self) {
        self.modify(|_, owc| owc.active_state = None);
    }

    /// One of the round buttons in the top row.
    fn tool(
        id: &'static str,
        icon: impl Into<Icon>,
        tip: &str,
        selected: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
    ) -> AnyElement {
        let tip = ui::tr(tip);
        control(
            ElementId::Name(format!("c-{id}").into()),
            tip.clone(),
            IconButton::new(id, icon, tip)
                .variant(IconButtonVariant::Tonal)
                .button_size(ButtonSize::Medium)
                .toggle(true)
                .selected(selected)
                .on_click(on_click),
        )
    }

    /// One of the choices in the positioning and mouse tabs.
    fn choice(
        id: &'static str,
        icon: Icon,
        tip: &str,
        selected: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
    ) -> AnyElement {
        let tip = ui::tr(tip);
        control(
            ElementId::Name(format!("c-{id}").into()),
            tip.clone(),
            IconButton::new(id, icon, tip)
                .variant(IconButtonVariant::Tonal)
                .toggle(true)
                .selected(selected)
                .on_click(on_click),
        )
    }

    fn checkbox(
        id: &'static str,
        label: &str,
        tip: Option<&str>,
        checked: bool,
        cx: &mut Context<Self>,
        apply: impl Fn(&mut Self, bool) + 'static,
    ) -> AnyElement {
        control(
            ElementId::Name(format!("c-{id}").into()),
            tip.map(ui::tr).unwrap_or_default(),
            MaterialCheckbox::new(id, ui::tr(label))
                .show_label(true)
                .checked(checked)
                .on_change(cx.listener(move |this, state: &CheckboxState, _, cx| {
                    apply(this, *state == CheckboxState::Checked);
                    cx.notify();
                })),
        )
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let v = &self.values;
        macro_rules! tab {
            ($tab:expr, $cx:expr) => {
                $cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.toggle_tab($tab);
                    cx.notify();
                })
            };
        }
        div()
            .flex()
            .items_center()
            .gap(rem(4.))
            .child(Self::tool(
                "lock",
                if v.interactable {
                    Symbol::LOCK_OPEN
                } else {
                    Symbol::LOCK
                },
                "EDIT_MODE.LOCK_INTERACTION",
                !v.interactable,
                cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.toggle_lock();
                    cx.notify();
                }),
            ))
            .child(Self::tool(
                "grab",
                asset_icon("edit/disable-grab.svg"),
                "EDIT_MODE.DISABLE_GRAB",
                !v.grabbable,
                cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.toggle_grab();
                    cx.notify();
                }),
            ))
            .child(Self::tool(
                "pos",
                PosKind::of(v.positioning).icon(),
                "EDIT_MODE.POSITIONING",
                self.tab == EditTab::Pos,
                tab!(EditTab::Pos, cx),
            ))
            .child(Self::tool(
                "alpha",
                Symbol::OPACITY,
                "EDIT_MODE.OPACITY",
                self.tab == EditTab::Alpha,
                tab!(EditTab::Alpha, cx),
            ))
            .child(Self::tool(
                "curve",
                asset_icon("edit/curve.svg"),
                "EDIT_MODE.ADJUST_CURVATURE",
                self.tab == EditTab::Curve,
                tab!(EditTab::Curve, cx),
            ))
            .when_some(v.mouse, |this, mouse| {
                this.child(Self::tool(
                    "mouse",
                    // Without a choice the overlay is used as it is.
                    mouse_icon(if mouse == MouseTransform::Default {
                        MouseTransform::Normal
                    } else {
                        mouse
                    }),
                    "EDIT_MODE.MOUSE.TITLE",
                    self.tab == EditTab::Mouse,
                    tab!(EditTab::Mouse, cx),
                ))
            })
            .child(control(
                "c-delete",
                ui::tr("EDIT_MODE.DELETE"),
                IconButton::new("delete", Symbol::DELETE, ui::tr("EDIT_MODE.DELETE"))
                    .variant(IconButtonVariant::Filled)
                    .tone(ButtonTone::Danger)
                    .button_size(ButtonSize::Medium)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, _| this.delete())),
            ))
            .child(div().w(rem(8.)))
            .child(control(
                "c-leave",
                ui::tr("EDIT_MODE.LEAVE"),
                IconButton::new("leave", Symbol::CHECK, ui::tr("EDIT_MODE.LEAVE"))
                    .variant(IconButtonVariant::Filled)
                    .button_size(ButtonSize::Medium)
                    .on_click(|_, _, _| {
                        ui::post(|app| {
                            app.tasks
                                .enqueue(TaskType::Overlay(OverlayTask::ToggleEditMode));
                        });
                    }),
            ))
    }

    fn render_hint(key: &str) -> impl IntoElement {
        let text = ui::tr(key);
        div()
            .flex()
            .flex_col()
            .items_center()
            .type_role(TypeRole::BodyMedium)
            .text_color(color(ColorRole::ON_SURFACE_VARIANT))
            .children(
                text.split('\n')
                    .map(|line| div().child(SharedString::from(line.to_string())))
                    .collect::<Vec<_>>(),
            )
    }

    fn render_slider(
        state: &Entity<SliderState>,
        label: &str,
        percent: bool,
    ) -> impl IntoElement + use<> {
        let label = ui::tr(label);
        div()
            .flex()
            .items_center()
            .gap(rem(12.))
            .child(div().type_role(TypeRole::LabelLarge).child(label.clone()))
            .child(
                div().w(rem(220.)).child(
                    MaterialSlider::new(state, label)
                        .size(SliderSize::XSmall)
                        .format(move |value| {
                            if percent {
                                format!("{:.0}%", value * 100.).into()
                            } else {
                                format!("{value:.2}").into()
                            }
                        }),
                ),
            )
    }

    fn render_pos_tab(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let v = &self.values;
        let current = PosKind::of(v.positioning);
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(rem(8.))
            .child(div().flex().gap(rem(8.)).children(PosKind::ALL.map(|kind| {
                Self::choice(
                    kind.name(),
                    kind.icon(),
                    kind.tip(),
                    kind == current,
                    cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.set_positioning(kind, window, cx);
                        cx.notify();
                    }),
                )
            })))
            // Only the positionings that follow something interpolate.
            .when(v.positioning.get_lerp().is_some(), |this| {
                this.child(Self::render_slider(
                    &self.sliders.lerp,
                    "EDIT_MODE.INTERPOLATION",
                    false,
                ))
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_center()
                    .gap_x(rem(16.))
                    .child(Self::checkbox(
                        "global",
                        "EDIT_MODE.GLOBAL",
                        None,
                        v.global,
                        cx,
                        |this, global| {
                            this.values.global = global;
                            this.modify(move |_, owc| owc.global = global);
                        },
                    ))
                    .child(Self::checkbox(
                        "align",
                        "EDIT_MODE.ALIGN_TO_HMD",
                        None,
                        v.align_to_hmd,
                        cx,
                        |this, align| {
                            this.values.align_to_hmd = align;
                            this.modify(move |_, owc| {
                                owc.dirty = true;
                                if let Some(state) = owc.active_state.as_mut() {
                                    state.align_to_hmd = align;
                                }
                            });
                        },
                    ))
                    .child(Self::checkbox(
                        "block-input",
                        "EDIT_MODE.BLOCK_INPUT",
                        None,
                        v.block_input,
                        cx,
                        |this, block_input| {
                            this.values.block_input = block_input;
                            this.modify(move |_, owc| {
                                if let Some(state) = owc.active_state.as_mut() {
                                    state.block_input = block_input;
                                }
                            });
                        },
                    )),
            )
    }

    fn render_alpha_tab(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let v = &self.values;
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(rem(8.))
            .child(Self::render_slider(
                &self.sliders.alpha,
                "EDIT_MODE.OPACITY",
                true,
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(rem(16.))
                    .child(Self::checkbox(
                        "additive",
                        "EDIT_MODE.BLENDING_ADDITIVE",
                        Some("EDIT_MODE.ALPHA_BLEND_MODE"),
                        v.additive,
                        cx,
                        |this, additive| {
                            this.values.additive = additive;
                            this.modify(move |_, owc| {
                                owc.dirty = true;
                                if let Some(state) = owc.active_state.as_mut() {
                                    state.additive = additive;
                                }
                            });
                        },
                    ))
                    .child(Self::checkbox(
                        "angle-fade",
                        "EDIT_MODE.ANGLE_FADE",
                        Some("EDIT_MODE.ANGLE_FADE_HELP"),
                        v.angle_fade,
                        cx,
                        |this, angle_fade| {
                            this.values.angle_fade = angle_fade;
                            this.modify(move |_, owc| {
                                if let Some(state) = owc.active_state.as_mut() {
                                    state.angle_fade = angle_fade;
                                }
                            });
                        },
                    )),
            )
    }

    fn render_mouse_tab(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let current = self.values.mouse.unwrap_or_default();
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(rem(8.))
            .child(
                div()
                    .flex()
                    .gap(rem(8.))
                    .children(MOUSE_TRANSFORMS.map(|transform| {
                        Self::choice(
                            mouse_name(transform),
                            mouse_icon(transform),
                            mouse_tip(transform),
                            transform == current,
                            cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.set_mouse(transform);
                                cx.notify();
                            }),
                        )
                    })),
            )
            .child(Self::render_hint(
                "EDIT_MODE.MOUSE.WRONG_SCREEN_SELECTION_HELP",
            ))
    }

    /// The handle in the corner that resizes the overlay while it is held.
    fn render_corner(&self) -> AnyElement {
        let pressed = self.resize_pressed.clone();
        let container = color(ColorRole::SURFACE_CONTAINER_HIGH);
        let content = color(ColorRole::ON_SURFACE);
        control(
            "c-resize",
            ui::tr("EDIT_MODE.RESIZE_CORNER"),
            div()
                .id("resize")
                .size(rem(56.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(RADIUS_FULL)
                .bg(container)
                .hover(move |s| s.bg(state::hovered(container, content)))
                .active(move |s| s.bg(state::pressed(container, content)))
                .on_any_mouse_down(move |_, _, _| pressed.set(true))
                .child(
                    asset_icon("edit/resize-corner.svg")
                        .size(rem(28.))
                        .color(color(ColorRole::ON_SURFACE_VARIANT)),
                ),
        )
    }
}

impl Render for EditView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The scrim turns towards the error colour while interaction is locked.
        let locked = motion::value(
            "lock-tint",
            if self.values.interactable { 0.0 } else { 1.0 },
            window,
            cx,
        );
        let t = (locked * LOCK_TINT).clamp(0.0, 1.0);
        let tint = color(ColorRole::ERROR);
        let mix = |from: f32, to: f32| from + (to - from) * t;
        let scrim = Rgba {
            r: mix(SCRIM.r, tint.r),
            g: mix(SCRIM.g, tint.g),
            b: mix(SCRIM.b, tint.b),
            a: mix(SCRIM.a, tint.a),
        };

        let tab = match self.tab {
            EditTab::None => Self::render_hint("EDIT_MODE.HINT_POINT_WINDOW").into_any_element(),
            EditTab::Pos => self.render_pos_tab(cx).into_any_element(),
            EditTab::Alpha => self.render_alpha_tab(cx).into_any_element(),
            EditTab::Curve => {
                Self::render_slider(&self.sliders.curve, "EDIT_MODE.CURVATURE", false)
                    .into_any_element()
            }
            EditTab::Mouse => self.render_mouse_tab(cx).into_any_element(),
        };

        div()
            .size_full()
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .bg(scrim)
            .child(
                surface(ColorRole::SURFACE_CONTAINER)
                    // Rows that are too long for the panel wrap inside it.
                    .max_w(px(MIN_SIZE[0] - 2. * CARD_MARGIN))
                    .p(rem(16.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(rem(8.))
                    .child(self.render_toolbar(cx))
                    .child(
                        div()
                            .min_h(rem(100.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(tab),
                    ),
            )
            .when(self.values.resizable, |this| {
                this.child(
                    div()
                        .absolute()
                        .right(rem(4.))
                        .bottom(rem(4.))
                        .child(self.render_corner()),
                )
            })
    }
}

/// Draws the view with sample content.
pub fn snapshot(dir: &std::path::Path) -> anyhow::Result<()> {
    use crate::ui::{
        panel::Sizing,
        snapshot::{Shot, overlay_id},
    };

    let base = EditValues {
        mouse: Some(MouseTransform::Default),
        resizable: true,
        ..Default::default()
    };
    let shots = [
        ("edit-none", EditTab::None, base),
        (
            "edit-pos",
            EditTab::Pos,
            EditValues {
                positioning: Positioning::FollowHand {
                    hand: LeftRight::Left,
                    lerp: 0.6,
                },
                global: true,
                ..base
            },
        ),
        (
            "edit-alpha",
            EditTab::Alpha,
            EditValues {
                alpha: 0.7,
                angle_fade: true,
                grabbable: false,
                ..base
            },
        ),
        (
            "edit-curve",
            EditTab::Curve,
            EditValues {
                curvature: 0.15,
                mouse: None,
                resizable: false,
                ..base
            },
        ),
        (
            "edit-mouse",
            EditTab::Mouse,
            EditValues {
                mouse: Some(MouseTransform::Rotated90),
                ..base
            },
        ),
        (
            "edit-locked",
            EditTab::None,
            EditValues {
                interactable: false,
                ..base
            },
        ),
    ];
    for (name, tab, values) in shots {
        // A wide overlay for the first shot, the smallest layout for the rest.
        let size = if tab == EditTab::None && values.interactable {
            [MIN_SIZE[0] * 1.5, MIN_SIZE[1] * 1.5]
        } else {
            MIN_SIZE
        };
        Shot::open(Sizing::Fixed(size), |_, cx| {
            let mut view = EditView::new(overlay_id(1), values, cx);
            view.tab = tab;
            view
        })?
        .save(dir, name)?;
    }
    Ok(())
}
