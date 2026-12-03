pub mod dmabuf;

use std::{collections::HashMap, sync::Arc};

use wgui::gfx::{
    CommandPool, Format, GpuSubmission, QueueType, ShaderModule, WGfx, WGfxCreateInfo,
};
use wlx_capture::DrmFormat;

use crate::shaders::{
    frag_color, frag_ui, frag_screen, frag_simple, frag_srgb, frag_wayland, vert_quad,
};

use dmabuf::get_drm_formats;

pub struct WGfxExtras {
    pub gfx_pool: CommandPool,
    pub shaders: HashMap<&'static str, Arc<ShaderModule>>,
    pub drm_formats: Arc<[DrmFormat]>,
    pub drm_device: Option<(i64, i64)>,
}

impl WGfxExtras {
    pub fn new(gfx: &Arc<WGfx>) -> anyhow::Result<Self> {
        let gfx_pool = gfx.create_command_pool(QueueType::Graphics)?;
        let mut shaders = HashMap::new();
        shaders.insert("vert_quad", vert_quad::load(gfx)?);
        shaders.insert("frag_color", frag_color::load(gfx)?);
        shaders.insert("frag_srgb", frag_srgb::load(gfx)?);
        shaders.insert("frag_screen", frag_screen::load(gfx)?);
        shaders.insert("frag_simple", frag_simple::load(gfx)?);
        shaders.insert("frag_wayland", frag_wayland::load(gfx)?);
        shaders.insert("frag_ui", frag_ui::load(gfx)?);

        let drm_formats = get_drm_formats(gfx).into();
        let drm_device = gfx.device_info().drm_render_node.map(|(major, minor)| {
            log::info!("DRM render device: {major} {minor}");
            (i64::from(major), i64::from(minor))
        });
        if drm_device.is_none() {
            log::warn!("No DRM device.");
        }

        Ok(Self {
            gfx_pool,
            shaders,
            drm_formats,
            drm_device,
        })
    }
}

fn base_create_info() -> WGfxCreateInfo {
    WGfxCreateInfo {
        application_name: "wayvr".to_owned(),
        engine_name: "wayvr".to_owned(),
        surface_format: Format::R8G8B8A8_SRGB,
        ..WGfxCreateInfo::default()
    }
}

fn log_device(gfx: &WGfx) {
    log::info!("Using vkPhysicalDevice: {}", gfx.device_info().name);
    log::debug!(
        "  DMA-buf supported: {}",
        gfx.capabilities().external_memory_dma_buf
    );
    log::debug!(
        "  DRM format modifiers supported: {}",
        gfx.capabilities().image_drm_format_modifier
    );
    log::debug!("  Separate capture queue: {}", gfx.has_capture_queue());
}

pub fn init_openvr_graphics(
    mut instance_extensions: Vec<String>,
    required_device_extensions: impl FnMut(u64) -> Vec<String>,
) -> anyhow::Result<(Arc<WGfx>, WGfxExtras)> {
    const PHYSICAL_DEVICE_PROPERTIES_2: &str = "VK_KHR_get_physical_device_properties2";
    if !instance_extensions
        .iter()
        .any(|extension| extension == PHYSICAL_DEVICE_PROPERTIES_2)
    {
        instance_extensions.push(PHYSICAL_DEVICE_PROPERTIES_2.to_owned());
    }

    log::debug!("Instance exts for runtime: {instance_extensions:?}");

    let mut create_info = base_create_info();
    create_info.required_instance_extensions = instance_extensions;
    let gfx = WGfx::new_with_device_extensions(&create_info, required_device_extensions)?;
    log_device(&gfx);
    let extras = WGfxExtras::new(&gfx)?;
    Ok((gfx, extras))
}

/// A graphics device that is not tied to a VR runtime, for drawing the UI
/// to files.
pub fn init_plain_graphics() -> anyhow::Result<(Arc<WGfx>, WGfxExtras)> {
    let gfx = WGfx::new(&base_create_info())?;
    log_device(&gfx);
    let extras = WGfxExtras::new(&gfx)?;
    Ok((gfx, extras))
}

#[derive(Default)]
pub struct GpuFutures {
    submissions: Vec<GpuSubmission>,
}

impl GpuFutures {
    pub fn add(&mut self, submission: GpuSubmission) {
        self.submissions.push(submission);
    }

    pub fn wait(mut self) -> anyhow::Result<()> {
        GpuSubmission::wait_all(&mut self.submissions)
    }
}
