use std::{rc::Rc, sync::Arc};

use gpui::{MouseButton, SharedString};

use super::{
    KeyButtonData,
    layout::{self, KeyCapType},
};
use crate::{
    subsystem::hid::XkbKeymap,
    ui::views::keyboard::{KeyCap, KeyLabel, KeyRow, KeySlot},
};

/// What a key cap calls when it is pressed and when it is released.
pub(super) type KeyHandlers = (Rc<dyn Fn(MouseButton)>, Rc<dyn Fn()>);

fn key_label(cap_type: &KeyCapType, labels: Vec<String>) -> KeyLabel {
    let mut labels = labels.into_iter().map(SharedString::from);
    let mut next = || labels.next().unwrap_or_default();
    match cap_type {
        KeyCapType::Special => KeyLabel::Icon(next()),
        KeyCapType::Letter => KeyLabel::Letter(next()),
        KeyCapType::LetterAltGr => KeyLabel::LetterAltGr {
            main: next(),
            altgr: next(),
        },
        KeyCapType::Symbol => KeyLabel::Symbol {
            main: next(),
            shift: next(),
        },
        KeyCapType::SymbolAltGr => KeyLabel::SymbolAltGr {
            main: next(),
            shift: next(),
            altgr: next(),
        },
        KeyCapType::Other => KeyLabel::Other(next()),
    }
}

/// Makes the key caps of `layout`, labelled after `keymap`. `handlers` gives
/// each key what it does.
pub(super) fn build_rows(
    layout: &layout::Layout,
    keymap: Option<&XkbKeymap>,
    keymap_switch_layouts: &[Arc<str>],
    handlers: &dyn Fn(Rc<KeyButtonData>) -> KeyHandlers,
) -> Vec<KeyRow> {
    let has_altgr = keymap.is_some_and(XkbKeymap::has_altgr);

    layout
        .key_sizes
        .iter()
        .enumerate()
        .map(|(row, sizes)| {
            sizes
                .iter()
                .enumerate()
                .map(|(col, width)| {
                    let cap = layout
                        .get_key_data(keymap, has_altgr, col, row, keymap_switch_layouts)
                        .map(|key| {
                            let modifier = match key.button_state {
                                KeyButtonData::Modifier { modifier, .. } => modifier,
                                _ => 0,
                            };
                            let (on_press, on_release) = handlers(Rc::new(key.button_state));
                            KeyCap {
                                label: key_label(&key.cap_type, key.label),
                                modifier,
                                on_press,
                                on_release,
                            }
                        });
                    KeySlot { width: *width, cap }
                })
                .collect()
        })
        .collect()
}
