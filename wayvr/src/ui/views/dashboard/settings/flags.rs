//! The flags shown next to languages and keyboard layouts.

use std::{cell::RefCell, collections::HashMap, sync::Arc};

use gpui::{AnyElement, Image, ImageFormat, IntoElement, Styled, div, img};
use gpui_kit_material::prelude::*;

use crate::gui::asset::GuiAsset;

thread_local! {
    /// The flags that were asked for, by name. `None` for a name without a file.
    static FLAGS: RefCell<HashMap<String, Option<Arc<Image>>>> = RefCell::new(HashMap::new());
}

fn load(name: &str) -> Option<Arc<Image>> {
    FLAGS.with_borrow_mut(|flags| {
        if let Some(flag) = flags.get(name) {
            return flag.clone();
        }
        let flag = GuiAsset::get(&format!("flags/{name}.svg"))
            .map(|file| Arc::new(Image::from_bytes(ImageFormat::Svg, file.data.into_owned())));
        flags.insert(name.to_string(), flag.clone());
        flag
    })
}

/// The flag with the given name, `size` high, or an empty space of the same
/// size if there is no such flag.
pub fn flag(name: &str, size: f32) -> AnyElement {
    match load(name) {
        Some(image) => img(image).size(rem(size)).flex_none().into_any_element(),
        None => div().size(rem(size)).flex_none().into_any_element(),
    }
}
