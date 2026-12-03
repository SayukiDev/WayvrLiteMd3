use crate::backend::RunParams;
use glam::Affine3A;
use idmap::IdMap;
use serde::{Deserialize, Serialize};
use smallvec::{SmallVec, smallvec};
#[cfg(feature = "pipewire")]
use std::path::PathBuf;
use std::sync::Arc;
use wgui::log::LogErr;
use wgui::{gfx::WGfx, globals::WguiGlobals};
#[cfg(feature = "pipewire")]
use wlx_capture::pipewire::ScreenCastManager;
#[cfg(feature = "pipewire")]
use wlx_common::config::PwTokenMap;
use wlx_common::{
    audio,
    config::GeneralConfig,
    config_io::{self},
    desktop_finder::DesktopFinder,
    overlays::{ToastDisplayMethod, ToastTopic},
};

use crate::backend::wayvr::WvrServerState;
use wlx_common::dash_interface::InterfaceFeats;

use crate::subsystem::notifications::{NotificationEvent, NotificationManager};
use crate::{
    backend::{input::InputState, task::TaskContainer},
    graphics::WGfxExtras,
    overlays::toast::{ToastQueue, toast_close, toast_tick},
    subsystem::{dbus::DbusConnector, input::HidWrapper},
};

pub struct AppState {
    pub session: AppSession,
    pub tasks: TaskContainer,
    pub toast_queue: ToastQueue,

    pub gfx: Arc<WGfx>,
    pub gfx_extras: WGfxExtras,
    pub hid_provider: HidWrapper,

    pub audio: Box<dyn audio::AudioProvider>,

    pub notifications: NotificationManager,

    pub executor: wlx_common::async_executor::AsyncExecutor,

    pub input_state: InputState,
    pub screens: SmallVec<[ScreenMeta; 8]>,
    pub anchor: Affine3A,
    pub anchor_grabbed: bool,

    pub wgui_globals: WguiGlobals,

    pub dbus: DbusConnector,

    pub feats: InterfaceFeats,

    pub desktop_finder: DesktopFinder,

    pub wvr_server: Option<WvrServerState>,

    #[cfg(feature = "pipewire")]
    pub screencast_manager: Option<ScreenCastManager>,

    pub delta_time: f32,
}

#[allow(unused_mut)]
impl AppState {
    pub fn from_graphics(
        gfx: Arc<WGfx>,
        gfx_extras: WGfxExtras,
        mut feats: InterfaceFeats,
        mut params: RunParams,
    ) -> anyhow::Result<Self> {
        // insert shared resources
        let mut tasks = TaskContainer::new();

        let session = AppSession::load(params.config);
        let mut wvr_server = {
            let mut maybe_wvr =
                WvrServerState::new(&gfx_extras, &session.config, params.capture_input)
                    .log_err("Could not initialize WayVR Server")
                    .ok();
            if let Some(wvr) = maybe_wvr.as_mut() {
                wvr.config_changed(&session.config);
            }
            maybe_wvr
        };

        let dbus = DbusConnector::default();

        let (hid_provider, mut hid_error) = HidWrapper::new(session.config.input_emulation_method);

        let mut audio: Box<dyn audio::AudioProvider> = if params.no_audio {
            Box::new(audio::DummyAudioProvider::new())
        } else {
            Box::new(audio::RealAudioProvider::new())
        };

        audio.register_sample(
            "key_click",
            audio::AudioSample::from_mp3(&audio::AudioSample::bytes_from_config_or_default(
                "sound/key_click.mp3",
                include_bytes!("res/key_click.mp3"),
            ))?,
        )?;

        // The names are the ones custom sound files in the config folder go by.
        for (name, bytes) in [
            (
                crate::ui::SOUND_HOVER,
                &include_bytes!("assets/sound/wgui_mouse_enter.mp3")[..],
            ),
            (
                crate::ui::SOUND_PRESS,
                &include_bytes!("assets/sound/wgui_button_press.mp3")[..],
            ),
            (
                crate::ui::SOUND_RELEASE,
                &include_bytes!("assets/sound/wgui_button_release.mp3")[..],
            ),
        ] {
            audio.register_sample(
                name,
                audio::AudioSample::from_mp3(&audio::AudioSample::bytes_from_config_or_default(
                    &format!("sound/{name}.mp3"),
                    bytes,
                ))?,
            )?;
        }

        audio.register_sample(
            "toast",
            audio::AudioSample::from_mp3(&audio::AudioSample::bytes_from_config_or_default(
                "sound/toast.mp3",
                include_bytes!("res/toast.mp3"),
            ))?,
        )?;

        audio.register_sample(
            "input_grab",
            audio::AudioSample::from_mp3(&audio::AudioSample::bytes_from_config_or_default(
                "sound/wvr_input_capture_grabbed.mp3",
                include_bytes!("assets/sound/wvr_input_capture_grabbed.mp3"),
            ))?,
        )?;

        audio.register_sample(
            "input_ungrab",
            audio::AudioSample::from_mp3(&audio::AudioSample::bytes_from_config_or_default(
                "sound/wvr_input_capture_ungrabbed.mp3",
                include_bytes!("assets/sound/wvr_input_capture_ungrabbed.mp3"),
            ))?,
        )?;

        let mut desktop_finder = DesktopFinder::new(params.wgui_globals.i18n().get_locale());
        desktop_finder.refresh();

        #[cfg(feature = "pipewire")]
        let screencast_manager = ScreenCastManager::with_app_id(Some("wayvr"))
            .log_err(
                // would only fail if session D-bus is unreachable
                "Could not initialize ScreenCastManager. PipeWire screen capture will not work. Check your D-bus setup.",
            )
            .ok();

        let executor = wlx_common::async_executor::create_local();

        let mut app_state = Self {
            tasks,
            toast_queue: ToastQueue::default(),
            gfx,
            gfx_extras,
            hid_provider,
            audio,
            input_state: InputState::new(),
            screens: smallvec![],
            anchor: Affine3A::IDENTITY,
            anchor_grabbed: false,
            wgui_globals: params.wgui_globals,
            executor,
            dbus,
            feats,
            desktop_finder,
            notifications: NotificationManager::new(),

            wvr_server,

            #[cfg(feature = "pipewire")]
            screencast_manager,

            delta_time: 1.0 / 120.0,
            session,
        };

        if let Some(error_toast) = hid_error {
            error_toast.submit(&mut app_state);
        }
        Ok(app_state)
    }

    pub fn late_init(&mut self) {
        self.notifications.run_dbus(&mut self.dbus);
        self.notifications.run_udp();
    }

    pub fn tick(&mut self) {
        crate::ui::theme::sync(&self.session.config);
        crate::ui::pump();
        while self.executor.try_tick() {}
        self.dbus.tick();

        for event in self.notifications.drain_pending(&self.session) {
            match event {
                NotificationEvent::Show(toast) => {
                    toast.submit(self);
                }
                NotificationEvent::Close(id) => toast_close(self, id),
            }
        }

        if let Some(id) = toast_tick(self, self.delta_time) {
            self.notifications.notification_closed(id, 1);
        }
    }
}

pub struct AppSession {
    pub config: GeneralConfig,
    pub config_dirty: bool,

    #[cfg(feature = "pipewire")]
    pub pw_tokens: PwTokenMap,

    pub no_autostart: bool,

    pub toast_topics: IdMap<ToastTopic, ToastDisplayMethod>,
}

impl AppSession {
    pub fn load(config: GeneralConfig) -> Self {
        let mut toast_topics = IdMap::new();
        toast_topics.insert(ToastTopic::System, ToastDisplayMethod::Center);
        toast_topics.insert(ToastTopic::Error, ToastDisplayMethod::Center);
        toast_topics.insert(ToastTopic::DesktopNotification, ToastDisplayMethod::Center);
        toast_topics.insert(ToastTopic::XSNotification, ToastDisplayMethod::Center);
        toast_topics.insert(ToastTopic::Priority, ToastDisplayMethod::Center);

        config.notification_topics.iter().for_each(|(k, v)| {
            toast_topics.insert(*k, *v);
        });

        #[cfg(feature = "pipewire")]
        let pw_tokens = load_pw_token_config()
            .log_err("Could not load PipeWire tokens")
            .unwrap_or_default();

        Self {
            config,
            toast_topics,
            no_autostart: false,
            config_dirty: false,
            #[cfg(feature = "pipewire")]
            pw_tokens,
        }
    }
}

pub struct ScreenMeta {
    pub name: Arc<str>,
    #[allow(dead_code)]
    pub native_handle: u32,
}

#[cfg(feature = "pipewire")]
#[derive(Deserialize, Serialize, Default)]
struct TokenConf {
    pub pw_tokens: PwTokenMap,
}

#[cfg(feature = "pipewire")]
fn get_pw_token_path() -> PathBuf {
    let mut path = config_io::ConfigRoot::Generic.get_conf_d_path();
    path.push("pw_tokens.yaml");
    path
}

#[cfg(feature = "pipewire")]
pub fn save_pw_token_config(tokens: PwTokenMap) -> anyhow::Result<()> {
    let conf = TokenConf { pw_tokens: tokens };
    let yaml = serde_yaml::to_string(&conf)?;
    std::fs::write(get_pw_token_path(), yaml)?;
    Ok(())
}

#[cfg(feature = "pipewire")]
pub fn load_pw_token_config() -> anyhow::Result<PwTokenMap> {
    let yaml = std::fs::read_to_string(get_pw_token_path())?;
    let conf: TokenConf = serde_yaml::from_str(yaml.as_str())?;
    Ok(conf.pw_tokens)
}
