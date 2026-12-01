use std::rc::Rc;
use wgui::parser::TemplateParams;
use wgui::{components::button::ComponentButton, layout::WidgetID, parser::Fetchable, task::Tasks};
use wlx_common::dash_interface::DashBackendTask;

use crate::frontend::FrontendTask;
use crate::tab::settings::macros::options_slider;
use crate::tab::settings::{horiz_cell, mount_requires_restart};

use crate::{
	frontend::FrontendTasks,
	tab::settings::{
		SettingType, SettingsMountParams, SettingsTab,
		macros::{options_category, options_checkbox},
	},
	views::ViewUpdateParams,
};

#[derive(Clone)]
enum LocalTask {
	OpenBindingsUI,
}

pub struct State {
	frontend_tasks: FrontendTasks,
	tasks: Tasks<LocalTask>,
}

impl SettingsTab for State {
	fn update(&mut self, _par: &mut ViewUpdateParams) -> anyhow::Result<()> {
		for task in self.tasks.drain() {
			match task {
				LocalTask::OpenBindingsUI => {
					self
						.frontend_tasks
						.push(FrontendTask::BackendTask(DashBackendTask::ShowBindingsUI));

					// overlay sort order doesn't work on steamvr,
					// so the dashboard would be drawn over the bindings UI
					// while the bindings UI has input focus
					self.frontend_tasks.push(FrontendTask::HideDashboard);
				}
			}
		}

		Ok(())
	}
}

fn create_input_profiles_button(
	mp: &mut crate::tab::settings::macros::MacroParams,
	parent: WidgetID,
	tasks: Tasks<LocalTask>,
) -> anyhow::Result<()> {
	let id = mp.gen_id();

	let id_cell = horiz_cell(mp.layout, parent)?;

	let mut params = TemplateParams::new();
	params.insert("id", id.clone());
	params.insert("translation", "APP_SETTINGS.INPUT_PROFILES");
	params.insert("icon", "@/dashboard/controller.svg");

	mp.parser_state
		.instantiate_template(mp.doc_params, "ButtonText", mp.layout, id_cell, params)?;

	let btn = mp.parser_state.fetch_component_as::<ComponentButton>(&id)?;
	btn.on_click(Rc::new({
		let tasks = tasks.clone();
		move |_common, _e| {
			tasks.push(LocalTask::OpenBindingsUI);
			Ok(())
		}
	}));

	mount_requires_restart(mp.layout, id_cell)?;

	Ok(())
}

impl State {
	pub fn mount(par: SettingsMountParams) -> anyhow::Result<State> {
		let tasks = Tasks::<LocalTask>::new();

		let c = options_category(
			par.mp,
			par.id_parent,
			"APP_SETTINGS.CONTROLS",
			"@/dashboard/controller.svg",
		)?;

		create_input_profiles_button(par.mp, c, tasks.clone())?;

		options_slider(par.mp, c, SettingType::PointerLerpFactor, 0.1, 1.0, 0.1)?;

		// "Various" category
		{
			let c = options_category(par.mp, c, "APP_SETTINGS.VARIOUS", "@/dashboard/settings.svg")?;
			options_checkbox(par.mp, c, SettingType::FocusFollowsMouseMode)?;
			options_checkbox(par.mp, c, SettingType::MiddleGrabsSingle)?;
			options_checkbox(par.mp, c, SettingType::AllowSliding)?;
			options_slider(par.mp, c, SettingType::SnapAngleDeg, 0., 45., 5.)?;
			options_checkbox(par.mp, c, SettingType::BlockGameInput)?;
			options_checkbox(par.mp, c, SettingType::BlockGameInputIgnoreWatch)?;
		}

		Ok(State {
			frontend_tasks: par.frontend_tasks.clone(),
			tasks,
		})
	}
}
