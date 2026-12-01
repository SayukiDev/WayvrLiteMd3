use wayvr_ipc::{
	packet_client::WvrProcessLaunchParams,
	packet_server::{WvrProcess, WvrProcessHandle, WvrWindow, WvrWindowHandle},
};

use crate::{DesktopBackend, config::GeneralConfig, desktop_finder::DesktopFinder};

#[derive(Clone, Copy)]
pub enum DashBackendTask {
	ShowBindingsUI,
}

#[derive(Clone, Copy)]
pub struct InterfaceFeats {
	pub desktop_backend: DesktopBackend,
}

impl Default for InterfaceFeats {
	fn default() -> Self {
		Self {
			desktop_backend: DesktopBackend::Headless,
		}
	}
}

pub trait DashInterface<T> {
	fn window_list(&mut self, data: &mut T) -> anyhow::Result<Vec<WvrWindow>>;
	fn window_set_visible(&mut self, data: &mut T, handle: WvrWindowHandle, visible: bool) -> anyhow::Result<()>;
	fn window_request_close(&mut self, data: &mut T, handle: WvrWindowHandle) -> anyhow::Result<()>;
	fn process_get(&mut self, data: &mut T, handle: WvrProcessHandle) -> Option<WvrProcess>;
	fn process_launch(
		&mut self,
		data: &mut T,
		auto_start: bool,
		params: WvrProcessLaunchParams,
	) -> anyhow::Result<WvrProcessHandle>;
	fn process_list(&mut self, data: &mut T) -> anyhow::Result<Vec<WvrProcess>>;
	fn process_terminate(&mut self, data: &mut T, handle: WvrProcessHandle) -> anyhow::Result<()>;
	fn backend_task(&mut self, data: &mut T, task: DashBackendTask) -> anyhow::Result<()>;
	fn desktop_finder<'a>(&'a mut self, data: &'a mut T) -> &'a mut DesktopFinder;
	fn general_config<'a>(&'a mut self, data: &'a mut T) -> &'a mut GeneralConfig;
	fn config_changed(&mut self, data: &mut T, kind: ConfigChangeKind);
	fn restart(&mut self, data: &mut T);
	fn close(&mut self, data: &mut T);
	fn toggle_dashboard(&mut self, data: &mut T);
	fn get_feats(&mut self, data: &mut T) -> InterfaceFeats;
	fn get_version_string(&self, data: &mut T) -> String;
}

#[derive(Default, Clone)]
pub enum ConfigChangeKind {
	OverlayConfig,
	WguiColorPaletteChange,
	WvrServerConfig,
	KeyboardModel,
	KeyboardLayouts,
	WatchContents,
	/// Marks the config for saving but doesn't notify any components
	#[default]
	Other,
}

pub type BoxDashInterface<T> = Box<dyn DashInterface<T>>;
