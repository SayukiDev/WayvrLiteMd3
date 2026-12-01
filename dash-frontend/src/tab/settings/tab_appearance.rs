use std::rc::Rc;

use crate::{
	frontend::FrontendTasks,
	tab::settings::{
		SettingType, SettingsMountParams, SettingsTab, horiz_cell,
		macros::{options_category, options_checkbox},
		mount_requires_restart,
	},
	util::popup_manager::PopupHolder,
	views::{ViewUpdateParams, color_palettes},
};
use wgui::{
	components::button::ComponentButton,
	layout::WidgetID,
	parser::{Fetchable, TemplateParams},
	task::Tasks,
};

#[derive(Clone)]
enum LocalTask {
	OpenColorPalettes,
}

pub struct State {
	frontend_tasks: FrontendTasks,
	tasks: Tasks<LocalTask>,
	popup_color_palettes: PopupHolder<color_palettes::View>,
}

impl SettingsTab for State {
	fn update(&mut self, par: &mut ViewUpdateParams) -> anyhow::Result<()> {
		self.popup_color_palettes.update(par)?;

		for task in self.tasks.drain() {
			match task {
				LocalTask::OpenColorPalettes => {
					color_palettes::mount_popup(
						self.frontend_tasks.clone(),
						self.popup_color_palettes.clone(),
						par.general_config.color_palette.clone(),
					);
				}
			}
		}

		Ok(())
	}
}

impl State {
	pub fn mount(par: SettingsMountParams) -> anyhow::Result<State> {
		let popup_color_palettes = PopupHolder::<color_palettes::View>::default();
		let tasks = Tasks::<LocalTask>::new();

		let c = options_category(
			par.mp,
			par.id_parent,
			"APP_SETTINGS.APPEARANCE",
			"@/dashboard/palette.svg",
		)?;

		// Dashboard category
		{
			let c = options_category(par.mp, c, "DEFINITIONS.DASHBOARD", "@/dashboard/dashboard.svg")?;

			create_color_palettes_button(par.mp, c, tasks.clone(), &popup_color_palettes)?;
			options_checkbox(par.mp, c, SettingType::OpaqueBackground)?;
		}

		Ok(State {
			tasks,
			popup_color_palettes,
			frontend_tasks: par.frontend_tasks.clone(),
		})
	}
}

fn create_color_palettes_button(
	mp: &mut crate::tab::settings::macros::MacroParams,
	parent: WidgetID,
	tasks: Tasks<LocalTask>,
	_popup: &PopupHolder<color_palettes::View>,
) -> anyhow::Result<()> {
	let id = mp.gen_id();

	let id_cell = horiz_cell(mp.layout, parent)?;

	let mut params = TemplateParams::new();
	params.insert("id", id.clone());
	params.insert("translation", "APP_SETTINGS.COLOR_PALETTE");
	params.insert("icon", "@/dashboard/palette.svg");

	mp.parser_state
		.instantiate_template(mp.doc_params, "ButtonText", mp.layout, id_cell, params)?;

	let btn = mp.parser_state.fetch_component_as::<ComponentButton>(&id)?;
	btn.on_click(Rc::new({
		let tasks = tasks.clone();
		move |_common, _e| {
			tasks.push(LocalTask::OpenColorPalettes);
			Ok(())
		}
	}));

	mount_requires_restart(mp.layout, id_cell)?;

	Ok(())
}
