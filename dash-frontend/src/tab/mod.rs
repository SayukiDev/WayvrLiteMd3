use strum::EnumCount;

use crate::frontend::Frontend;

pub mod apps;
pub mod settings;

#[derive(Clone, Copy, Debug, PartialEq, Eq, EnumCount)]
pub enum TabType {
	Apps,
	Settings,
}

pub trait Tab<T> {
	fn update(&mut self, _frontend: &mut Frontend<T>, _time_ms: u32, _user_data: &mut T) -> anyhow::Result<()> {
		Ok(())
	}
}
