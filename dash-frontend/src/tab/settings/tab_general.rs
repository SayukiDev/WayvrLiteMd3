use crate::tab::settings::{
	SettingType, SettingsMountParams, SettingsTab,
	macros::{options_category, options_checkbox, options_dropdown},
};

pub struct State {}

impl SettingsTab for State {}

impl State {
	pub fn mount(par: SettingsMountParams) -> anyhow::Result<State> {
		let c = options_category(par.mp, par.id_parent, "GENERAL_SETTINGS", "@/dashboard/settings.svg")?;

		options_dropdown::<wlx_common::locale::Language>(par.mp, c, &SettingType::Language)?;
		options_checkbox(par.mp, c, SettingType::Clock12h)?;
		options_checkbox(par.mp, c, SettingType::NotificationsEnabled)?;

		// "Sound" category
		{
			let c = options_category(par.mp, c, "APP_SETTINGS.SOUND", "@/dashboard/volume.svg")?;
			options_checkbox(par.mp, c, SettingType::NotificationsSoundEnabled)?;
			options_checkbox(par.mp, c, SettingType::KeyboardSoundEnabled)?;
		}

		Ok(State {})
	}
}
