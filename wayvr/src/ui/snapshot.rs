//! Draws every panel with sample content to PNG files, so that the UI can be
//! looked at without a headset: `WAYVR_UI_SNAPSHOT=<dir> wayvr`.
//!
//! Each view module has a `snapshot` function that draws its own samples.

use std::{path::Path, time::Duration};

use gpui::{App, Context, Entity, Render, Window};
use slotmap::KeyData;
use wlx_common::config::GeneralConfig;

use super::{
    panel::{DEFAULT_SCALE, Gfx, Sizing, UiSurface},
    views,
};
use crate::windowing::OverlayID;

/// A panel that is being drawn to a file.
pub struct Shot<V> {
    pub surface: UiSurface,
    pub view: Entity<V>,
}

impl<V: Render + 'static> Shot<V> {
    pub fn open(
        sizing: Sizing,
        build: impl FnOnce(&mut Window, &mut Context<V>) -> V,
    ) -> anyhow::Result<Self> {
        use gpui::AppContext as _;
        let (surface, view) = UiSurface::open(sizing, DEFAULT_SCALE, |window, cx: &mut App| {
            cx.new(|cx| build(window, cx))
        })?;
        Ok(Self { surface, view })
    }

    /// Runs the UI for a while, as the overlay loop would.
    pub fn settle(&mut self, frames: usize) {
        for _ in 0..frames {
            super::pump();
            self.surface.tick_window();
            std::thread::sleep(Duration::from_millis(11));
        }
    }

    /// Times full redraws of the panel as it is now, including getting the
    /// frame onto a graphics device like the overlay's, and logs the average.
    fn bench(&mut self, dir: &Path, name: &str) {
        const FRAMES: u32 = 30;
        GFX.with_borrow(|gfx| {
            let Some((gfx, extras)) = gfx.as_ref() else {
                return;
            };
            let g = Gfx { gfx, extras };
            // the first ticks set up the texture
            for _ in 0..3 {
                super::pump();
                let _ = self.surface.tick_gfx(g);
            }
            let start = std::time::Instant::now();
            for _ in 0..FRAMES {
                self.surface.request_redraw();
                super::pump();
                if let Err(e) = self.surface.tick_gfx(g) {
                    log::error!("bench {name}: {e:?}");
                    return;
                }
            }
            let per_frame = start.elapsed().as_secs_f64() * 1000.0 / f64::from(FRAMES);
            let [w, h] = self.surface.extent();
            let shared = self.surface.frame_is_shared();
            log::info!("bench {name}: {w}x{h} {per_frame:.2} ms per redraw, shared={shared}");
            if shared && std::env::var_os("WAYVR_UI_SHARE_CHECK").is_some() {
                let path = dir.join(format!("{name}.shared.png"));
                if let Err(e) = self.surface.save_texture_png(g, &path) {
                    log::error!("bench {name}: {e:?}");
                }
            }
            // later shots of this panel are saved from memory again
            self.surface.stop_sharing();
        });
    }

    pub fn save(&mut self, dir: &Path, name: &str) -> anyhow::Result<()> {
        self.settle(40);
        let path = dir.join(format!("{name}.png"));
        self.surface.save_png(&path)?;
        log::info!("wrote {}", path.display());
        if std::env::var_os("WAYVR_UI_BENCH").is_some() {
            self.bench(dir, name);
        }
        Ok(())
    }
}

thread_local! {
    /// A graphics device for [`Shot::bench`].
    static GFX: std::cell::RefCell<Option<(std::sync::Arc<wgui::gfx::WGfx>, crate::graphics::WGfxExtras)>> =
        const { std::cell::RefCell::new(None) };
}

/// An overlay id for sample content.
pub fn overlay_id(n: u64) -> OverlayID {
    OverlayID::from(KeyData::from_ffi(n))
}

pub fn write_all(dir: &Path, _config: &GeneralConfig) -> anyhow::Result<()> {
    std::fs::create_dir_all(dir)?;
    if std::env::var_os("WAYVR_UI_BENCH").is_some() {
        let gfx = crate::graphics::init_plain_graphics()?;
        GFX.with_borrow_mut(|g| *g = Some(gfx));
    }
    views::watch::snapshot(dir)?;
    views::toast::snapshot(dir)?;
    views::help::snapshot(dir)?;
    views::screencast::snapshot(dir)?;
    views::keyboard::snapshot(dir)?;
    views::edit::snapshot(dir)?;
    views::decor::snapshot(dir)?;
    views::dashboard::snapshot(dir)?;
    // the device has to go before the UI does
    GFX.with_borrow_mut(|g| *g = None);
    Ok(())
}
