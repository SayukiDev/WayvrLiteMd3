//! The Apps tab: the pinned applications and every installed application,
//! grouped by category. A click on one opens the launcher.

use std::{path::Path, rc::Rc, sync::Arc};

use gpui::{
    AnyElement, App, AppContext, Context, IntoElement, ListAlignment, ListState, ParentElement,
    Render, SharedString, Styled, WeakEntity, Window, div, img, list, px,
};
use gpui_kit_material::{
    icons::{Icon, Symbol},
    prelude::*,
};
use wlx_common::{
    config::{AppCompositorMode, AppPosMode, PinnedApp},
    desktop_finder::DesktopEntry,
};

use super::{launcher::LauncherView, open_popup, tr};
use crate::ui::kit::{TypeExt, control};

/// Applications per row.
const COLUMNS: usize = 8;
/// Width of the name under an application's icon. A row holds [`COLUMNS`]
/// tiles of this width plus their padding in a dashboard of `PANEL_SIZE`.
const TILE_LABEL_WIDTH: f32 = 116.;

/// An installed application.
#[derive(Clone)]
pub struct AppEntry {
    pub entry: Rc<DesktopEntry>,
    pub name: SharedString,
    pub icon: Option<Arc<Path>>,
    pub category: SharedString,
}

impl AppEntry {
    pub fn new(entry: Rc<DesktopEntry>) -> Self {
        Self {
            name: SharedString::from(entry.app_name.to_string()),
            icon: entry.icon_path.as_deref().map(|p| Arc::from(Path::new(p))),
            category: SharedString::from(category_name(&entry).to_string()),
            entry,
        }
    }

    pub fn app_id(&self) -> &str {
        &self.entry.app_id
    }
}

impl PartialEq for AppEntry {
    fn eq(&self, other: &Self) -> bool {
        self.entry.app_id == other.entry.app_id
            && self.name == other.name
            && self.icon == other.icon
            && self.category == other.category
            && self.entry.exec_argv == other.entry.exec_argv
    }
}

/// How well a desktop entry category works as a heading. An application is
/// listed under its category with the highest score.
fn category_score(name: &str) -> u8 {
    if name.starts_with("X-") {
        return 2;
    }
    match name {
        "" => 0,
        "XFCE" => 3,
        "GNOME" => 4,
        "KDE" => 5,
        "GTK" => 6,
        "Qt" => 7,
        "Settings" => 8,
        "Application" => 9,
        "System" => 10,
        "Utility" => 11,
        "FileTools" => 12,
        "Filesystem" => 13,
        "FileManager" => 14,
        "Graphics" => 15,
        "Office" => 16,
        "Game" => 17,
        "VR" => 18,
        _ => 1,
    }
}

fn category_name(entry: &DesktopEntry) -> &str {
    let mut best: Option<&str> = None;
    let mut best_score = 0;
    for category in entry.categories.iter() {
        let score = category_score(category);
        if score > best_score {
            best = Some(category);
            best_score = score;
        }
    }
    best.unwrap_or("Other")
}

/// What the launcher starts with for an application that is not pinned.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct LaunchDefaults {
    pub compositor: AppCompositorMode,
    pub pos: AppPosMode,
}

impl Default for LaunchDefaults {
    fn default() -> Self {
        Self {
            compositor: AppCompositorMode::Native,
            pos: AppPosMode::Anchored,
        }
    }
}

#[derive(Clone)]
struct Tile {
    app: AppEntry,
    pinned: Option<PinnedApp>,
}

/// One row of the virtualized list.
enum Row {
    Filters,
    Header {
        icon: Option<Symbol>,
        title: SharedString,
    },
    /// The text shown in place of the pinned applications when there are none.
    Empty,
    Tiles(Vec<Tile>),
}

pub struct AppsPage {
    entries: Vec<AppEntry>,
    pinned: Vec<PinnedApp>,
    defaults: LaunchDefaults,
    /// The category that is shown, or all of them.
    filter: Option<SharedString>,
    categories: Vec<SharedString>,
    rows: Rc<[Row]>,
    list: ListState,
}

impl AppsPage {
    pub fn new() -> Self {
        let mut page = Self {
            entries: Vec::new(),
            pinned: Vec::new(),
            defaults: LaunchDefaults::default(),
            filter: None,
            categories: Vec::new(),
            rows: Rc::new([]),
            list: ListState::new(0, ListAlignment::Top, px(512.)),
        };
        page.rebuild();
        page
    }

    /// Replaces what the page shows. `entries` may be in any order.
    pub fn set_apps(
        &mut self,
        mut entries: Vec<AppEntry>,
        pinned: Vec<PinnedApp>,
        defaults: LaunchDefaults,
        cx: &mut Context<Self>,
    ) {
        entries.sort_by_cached_key(|e| {
            (
                e.category.to_lowercase(),
                e.name.to_lowercase(),
                e.app_id().to_string(),
            )
        });
        if self.entries == entries && self.pinned == pinned && self.defaults == defaults {
            return;
        }
        self.entries = entries;
        self.pinned = pinned;
        self.defaults = defaults;
        self.rebuild();
        cx.notify();
    }

    fn set_filter(&mut self, filter: Option<SharedString>, cx: &mut Context<Self>) {
        if self.filter != filter {
            self.filter = filter;
            self.rebuild();
            cx.notify();
        }
    }

    /// Lays the applications out in rows.
    fn rebuild(&mut self) {
        self.categories.clear();
        for entry in &self.entries {
            if self.categories.last() != Some(&entry.category) {
                self.categories.push(entry.category.clone());
            }
        }
        if self
            .filter
            .as_ref()
            .is_some_and(|f| !self.categories.contains(f))
        {
            self.filter = None;
        }

        let mut rows = vec![Row::Filters];
        let push_tiles = |rows: &mut Vec<Row>, tiles: Vec<Tile>| {
            for chunk in tiles.chunks(COLUMNS) {
                rows.push(Row::Tiles(chunk.to_vec()));
            }
        };

        if self.filter.is_none() {
            rows.push(Row::Header {
                icon: Some(Symbol::FAVORITE),
                title: tr("PINNED_APPS"),
            });
            let pinned: Vec<Tile> = self
                .pinned
                .iter()
                .filter_map(|pin| {
                    let app = self.entries.iter().find(|e| *e.app_id() == *pin.app_id)?;
                    Some(Tile {
                        app: app.clone(),
                        pinned: Some(pin.clone()),
                    })
                })
                .collect();
            if pinned.is_empty() {
                rows.push(Row::Empty);
            } else {
                push_tiles(&mut rows, pinned);
            }
        }

        let mut start = 0;
        while start < self.entries.len() {
            let category = self.entries[start].category.clone();
            let len = self.entries[start..]
                .iter()
                .take_while(|e| e.category == category)
                .count();
            if self.filter.as_ref().is_none_or(|f| *f == category) {
                rows.push(Row::Header {
                    icon: None,
                    title: category,
                });
                let tiles = self.entries[start..start + len]
                    .iter()
                    .map(|app| Tile {
                        app: app.clone(),
                        pinned: None,
                    })
                    .collect();
                push_tiles(&mut rows, tiles);
            }
            start += len;
        }

        self.list.reset(rows.len());
        self.rows = rows.into();
    }

    fn render_filters(&self, page: &WeakEntity<Self>) -> AnyElement {
        let chip = |ix: usize, label: SharedString, value: Option<SharedString>| {
            let page = page.clone();
            let selected = self.filter == value;
            FilterChip::new(("category", ix), label)
                .selected(selected)
                .on_toggle(move |_, _, cx| {
                    let value = value.clone();
                    let _ = page.update(cx, |page, cx| page.set_filter(value, cx));
                })
        };
        div()
            .w_full()
            .flex()
            .flex_wrap()
            .gap(rem(8.))
            .px(rem(16.))
            .pt(rem(16.))
            .child(chip(0, tr("APPLICATIONS"), None))
            .children(
                self.categories
                    .iter()
                    .enumerate()
                    .map(|(i, category)| chip(i + 1, category.clone(), Some(category.clone()))),
            )
            .into_any_element()
    }

    fn render_row(&self, ix: usize, page: &WeakEntity<Self>) -> AnyElement {
        match &self.rows[ix] {
            Row::Filters => self.render_filters(page),
            Row::Header { icon, title } => div()
                .flex()
                .items_center()
                .gap(rem(8.))
                .h(rem(48.))
                .px(rem(20.))
                .pt(rem(8.))
                .children(icon.map(|symbol| {
                    Icon::from(symbol)
                        .size(rem(20.))
                        .color(color(ColorRole::PRIMARY))
                }))
                .child(
                    div()
                        .type_role(TypeRole::TitleMedium)
                        .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                        .child(title.clone()),
                )
                .into_any_element(),
            Row::Empty => div()
                .px(rem(20.))
                .pb(rem(8.))
                .type_role(TypeRole::BodyMedium)
                .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                .child(tr("EMPTY"))
                .into_any_element(),
            Row::Tiles(tiles) => div()
                .w_full()
                .flex()
                .gap(rem(8.))
                .px(rem(16.))
                .pb(rem(8.))
                .children(
                    tiles
                        .iter()
                        .enumerate()
                        .map(|(i, tile)| render_tile((ix, i), tile, self.defaults)),
                )
                // Keeps the tiles of a row that is not full as wide as the others.
                .children((tiles.len()..COLUMNS).map(|_| div().flex_1().min_w_0()))
                .into_any_element(),
        }
    }
}

/// The icon of an application, or a stand-in if it has none.
pub fn app_icon(icon: Option<&Arc<Path>>, size: f32) -> AnyElement {
    match icon {
        Some(path) => img(path.clone())
            .size(rem(size))
            .flex_none()
            .into_any_element(),
        None => div()
            .size(rem(size))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .child(
                Icon::from(Symbol::TERMINAL)
                    .size(rem(size * 0.75))
                    .color(color(ColorRole::ON_SURFACE_VARIANT)),
            )
            .into_any_element(),
    }
}

fn render_tile(id: (usize, usize), tile: &Tile, defaults: LaunchDefaults) -> AnyElement {
    let (row, column) = id;
    let id = row * COLUMNS + column;
    // A pinned application says which options it was pinned with.
    let tip = tile.pinned.as_ref().map_or_else(String::new, |pin| {
        format!(
            "{}\n{}\n{}",
            pin.compositor_mode.as_ref(),
            pin.orientation_mode.as_ref(),
            pin.res_mode.as_ref()
        )
    });
    let open = {
        let tile = tile.clone();
        move |cx: &mut App| {
            let name = tile.app.name.clone();
            let (app, pinned) = (tile.app.clone(), tile.pinned.clone());
            let view = cx.new(|_| LauncherView::new(app, pinned, defaults));
            open_popup(name, view);
        }
    };
    let card = MaterialCard::new(("app", id), CardVariant::Filled)
        .accessibility_label(tile.app.name.clone())
        .on_click(move |_, _, cx| open(cx))
        .w_full()
        .h(rem(124.))
        .child(
            div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(rem(6.))
                .px(rem(8.))
                .child(app_icon(tile.app.icon.as_ref(), 56.))
                .child(
                    div()
                        .w(rem(TILE_LABEL_WIDTH))
                        .text_center()
                        .text_ellipsis()
                        .line_clamp(2)
                        .type_role(TypeRole::LabelLarge)
                        .child(tile.app.name.clone()),
                ),
        );
    div()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .child(control(("c-app", id), tip, card))
        .into_any_element()
}

impl Render for AppsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = cx.weak_entity();
        list(self.list.clone(), move |ix, _, cx| {
            page.upgrade().map_or_else(
                || div().into_any_element(),
                |entity| entity.read(cx).render_row(ix, &page),
            )
        })
        .size_full()
    }
}

/// Fills the page with sample applications.
pub fn sample(page: &mut AppsPage, cx: &mut Context<AppsPage>) {
    let icon = |name: &str| {
        [
            format!("/usr/share/icons/hicolor/scalable/apps/{name}.svg"),
            format!("/usr/share/icons/hicolor/128x128/apps/{name}.png"),
            format!("/usr/share/icons/hicolor/48x48/apps/{name}.png"),
            format!("/usr/share/pixmaps/{name}.png"),
        ]
        .into_iter()
        .find(|path| Path::new(path).exists())
    };
    let app = |id: &str, name: &str, category: &str| {
        AppEntry::new(Rc::new(DesktopEntry {
            exec_argv: [Rc::from(id), Rc::from("--new-window")].into(),
            app_id: id.into(),
            app_name: name.into(),
            icon_path: icon(id).map(Rc::from),
            categories: [Rc::from(category)].into(),
        }))
    };
    let mut entries = vec![
        app("steam", "Steam", "Game"),
        app("net.lutris.Lutris", "Lutris", "Game"),
        app("google-chrome", "Google Chrome", "Network"),
        app("filelight", "Filelight", "FileManager"),
        app("ark", "Ark", "Utility"),
        app("kate", "Kate", "Utility"),
        app(
            "no-icon",
            "An application with a rather long name and no icon",
            "FileManager",
        ),
        app("mpv", "mpv Media Player", "AudioVideo"),
        app("haruna", "Haruna", "AudioVideo"),
        app("blender", "Blender", "Graphics"),
        app("gwenview", "Gwenview", "Graphics"),
        app("com.obsproject.Studio", "OBS Studio", "AudioVideo"),
        app("btop", "btop++", "System"),
    ];
    for i in 0..60 {
        entries.push(app(&format!("game-{i}"), &format!("Game {i}"), "Game"));
    }
    let pin = |id: &str| PinnedApp {
        app_id: id.into(),
        compositor_mode: AppCompositorMode::Native,
        pos_mode: AppPosMode::Anchored,
        orientation_mode: wlx_common::config::AppOrientationMode::Wide,
        res_mode: wlx_common::config::AppResMode::Res1080,
    };
    page.set_apps(
        entries,
        vec![pin("google-chrome"), pin("steam"), pin("blender")],
        LaunchDefaults::default(),
        cx,
    );
}
