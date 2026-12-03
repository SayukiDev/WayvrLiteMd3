//! The audio settings, shown in the side sheet that the top bar's volume
//! button opens: the speakers and the microphones with their volume, mute
//! state and which one is the default, the sound cards with their profiles,
//! and a button that switches the default devices to the headset's.
//!
//! # Where the data comes from
//!
//! Everything goes through `pactl` (`wlx_common::pactl_wrapper`), which
//! needs nothing from the app state. So this view does not get copies from
//! the backend like the pages do: it asks `pactl` itself, and the backend's
//! `sync_audio` only calls [`AudioView::refresh`].
//!
//! `pactl` is a process per call, so none of it runs on the UI thread. The
//! view has one job in flight at a time on GPUI's background executor: the
//! commands that were asked for since the last job, in order, and then a new
//! reading of the devices. Its result is applied on the UI thread. A result
//! that is older than a command still waiting is dropped, because the
//! reading after that command follows.
//!
//! What a click changes is shown at once and corrected by the next reading.
//!
//! # Volume sliders
//!
//! A slider's state entity lives as long as its device is listed. While a
//! slider is moved, only its latest value waits for the next job, and a job
//! that sets a volume takes at least [`VOLUME_INTERVAL`], so `pactl` is
//! started a limited number of times per second however fast the pointer
//! moves. A reading does not move a slider that was touched during the last
//! [`SLIDER_HOLD`].

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use gpui::{
    AnyElement, AppContext, ClickEvent, Context, Entity, InteractiveElement, IntoElement,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Window,
    div, prelude::FluentBuilder,
};
use gpui_kit::base::slider::{SliderEvent, SliderState};
use gpui_kit_material::{
    icons::{Icon, Symbol},
    prelude::*,
};
use wlx_common::pactl_wrapper as pactl;

use super::{toast, tr};
use crate::ui::kit::{TypeExt, control};

/// The highest volume a slider goes to, in percent. `pactl_wrapper` clamps
/// to the same value.
const MAX_VOLUME: f32 = 150.;
/// The shortest time a job that sets a volume takes.
const VOLUME_INTERVAL: Duration = Duration::from_millis(40);
/// How long a slider keeps its own value after it was moved.
const SLIDER_HOLD: Duration = Duration::from_millis(1000);
/// Readings that are asked for sooner than this after the last one are
/// skipped.
const MIN_REFRESH_INTERVAL: Duration = Duration::from_millis(400);

// ------------------------------------------------------------------ model

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Kind {
    Sink,
    Source,
}

/// A speaker or a microphone, by PulseAudio's index.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct DeviceId {
    kind: Kind,
    index: u32,
}

/// What a device or a card profile is, for its icon.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Glyph {
    Analog,
    Digital,
    Display,
    Off,
    Microphone,
    Speaker,
    Vr,
}

impl Glyph {
    const fn symbol(self) -> Symbol {
        match self {
            Self::Analog => Symbol::HEADPHONES,
            Self::Digital => Symbol::SETTINGS_INPUT_COMPONENT,
            Self::Display => Symbol::MONITOR,
            Self::Off => Symbol::BEDTIME,
            Self::Microphone => Symbol::MIC,
            Self::Speaker => Symbol::SPEAKER,
            Self::Vr => Symbol::HEAD_MOUNTED_DEVICE,
        }
    }
}

/// A speaker or a microphone.
#[derive(Clone, PartialEq, Debug)]
pub struct Device {
    pub index: u32,
    pub name: SharedString,
    /// PulseAudio's description, if `name` is something else.
    pub detail: SharedString,
    pub glyph: Glyph,
    /// In percent.
    pub volume: f32,
    pub muted: bool,
    pub default: bool,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Profile {
    /// PulseAudio's name of the profile, such as `output:hdmi-stereo`.
    pub key: String,
    pub name: SharedString,
    /// PulseAudio's description, if `name` is something else.
    pub detail: SharedString,
    pub glyph: Glyph,
}

/// A sound card.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Card {
    pub index: u32,
    pub name: SharedString,
    /// The key of the profile in use.
    pub active: String,
    pub active_name: SharedString,
    pub active_glyph: Glyph,
    /// The profiles that can be chosen.
    pub profiles: Vec<Profile>,
}

/// Everything the view shows.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct AudioState {
    pub sinks: Vec<Device>,
    pub sources: Vec<Device>,
    pub cards: Vec<Card>,
}

impl AudioState {
    fn devices(&self, kind: Kind) -> &[Device] {
        match kind {
            Kind::Sink => &self.sinks,
            Kind::Source => &self.sources,
        }
    }

    const fn devices_mut(&mut self, kind: Kind) -> &mut Vec<Device> {
        match kind {
            Kind::Sink => &mut self.sinks,
            Kind::Source => &mut self.sources,
        }
    }

    fn device_mut(&mut self, id: DeviceId) -> Option<&mut Device> {
        self.devices_mut(id.kind)
            .iter_mut()
            .find(|d| d.index == id.index)
    }
}

// ------------------------------------------------- the part that runs pactl

/// A change to the system's audio setup.
#[derive(Clone, Debug)]
enum Command {
    /// The volume as a fraction, 1.0 being 100%.
    SetVolume(DeviceId, f32),
    SetMute(DeviceId, bool),
    SetDefault(DeviceId),
    SetCardProfile {
        card: u32,
        profile: String,
    },
    /// Makes the headset's speakers and microphone the default ones.
    SwitchToVr,
}

/// Something to tell the user about a finished command. The text is made on
/// the UI thread, where the translations are.
#[derive(Debug)]
enum Notice {
    SpeakersSet(String),
    MicrophoneSet(String),
    /// A card's profile was set, but no speakers belong to the card.
    NoSpeakersForCard(String),
    MicrophoneFailed(String),
    NoVrSpeakers,
    NoVrMicrophone,
    Failed(String),
}

impl Notice {
    fn text(&self) -> SharedString {
        match self {
            Self::SpeakersSet(name) => {
                format!("{}: {name}", tr("AUDIO.SPEAKERS_SET_SUCCESSFULLY")).into()
            }
            Self::MicrophoneSet(name) => {
                format!("{}: {name}", tr("AUDIO.MICROPHONE_SET_SUCCESSFULLY")).into()
            }
            Self::NoSpeakersForCard(name) => {
                format!("Card found ({name}), but no matching speakers found").into()
            }
            Self::MicrophoneFailed(error) => {
                format!("{}: {error}", tr("AUDIO.FAILED_TO_SWITCH_MICROPHONE")).into()
            }
            Self::NoVrSpeakers => tr("AUDIO.NO_VR_SPEAKERS_FOUND_SWITCH_MANUALLY"),
            Self::NoVrMicrophone => tr("AUDIO.NO_VR_MICROPHONE_SWITCH_MANUALLY"),
            Self::Failed(error) => format!("{}: {error}", tr("ERROR")).into(),
        }
    }
}

/// What a job brings back to the UI thread.
struct Outcome {
    /// The new reading, if the job made one.
    state: Option<Result<AudioState, String>>,
    notices: Vec<Notice>,
}

fn mentions_hmd_sink(text: &str) -> bool {
    let text = text.to_lowercase();
    // A generic name, Valve, Oculus (twice), Bigscreen Beyond, Pimax.
    ["hmd", "index", "oculus", "rift", "beyond", "pimax"]
        .iter()
        .any(|word| text.contains(word))
}

fn mentions_hmd_source(text: &str) -> bool {
    let text = text.to_lowercase();
    ["hmd", "valve", "oculus", "beyond", "pimax"]
        .iter()
        .any(|word| text.contains(word))
}

fn is_hmd_card(card: &pactl::Card) -> bool {
    mentions_hmd_sink(&card.properties.device_name)
}

struct ProfileDisplay {
    name: String,
    glyph: Glyph,
    is_vr: bool,
}

/// The name and the icon to show for a profile of a card: the product that
/// is plugged into the profile's port if PulseAudio knows it (a monitor, a
/// headset), and the profile's description otherwise.
fn profile_display(profile_name: &str, card: &pactl::Card) -> ProfileDisplay {
    let Some(profile) = card.profiles.get(profile_name) else {
        return ProfileDisplay {
            name: profile_name.into(),
            glyph: Glyph::Digital,
            is_vr: false,
        };
    };

    let lower = profile_name.to_lowercase();
    // Only stereo profiles are matched to a port, not the surround ones.
    let product = if profile_name.contains("stereo") {
        card.ports
            .values()
            .filter(|port| port.profiles.iter().any(|p| p == profile_name))
            .find_map(|port| port.properties.get("device.product.name"))
    } else {
        None
    };
    let is_vr = product.is_some_and(|product| mentions_hmd_sink(product));

    let glyph = if is_vr {
        Glyph::Vr
    } else if product.is_some() {
        Glyph::Display
    } else if is_hmd_card(card) {
        // Every port of a headset's card belongs to the headset.
        if lower.contains("mic") {
            Glyph::Microphone
        } else {
            Glyph::Vr
        }
    } else if lower.contains("analog") {
        Glyph::Analog
    } else if lower.contains("iec") {
        Glyph::Digital
    } else if lower.contains("hdmi") {
        Glyph::Display
    } else if lower.contains("off") {
        Glyph::Off
    } else if lower.contains("input") {
        Glyph::Microphone
    } else {
        Glyph::Speaker
    };

    ProfileDisplay {
        name: product.map_or_else(|| profile.description.clone(), Clone::clone),
        glyph,
        is_vr,
    }
}

/// `detail` if it says something `name` does not.
fn detail_for(name: &str, detail: &str) -> SharedString {
    if name == detail {
        SharedString::default()
    } else {
        SharedString::from(detail.to_string())
    }
}

/// A device as it is shown: under the name of its card's active profile if
/// it belongs to a card, and under its own description otherwise.
fn device(
    index: u32,
    description: &str,
    volume: f32,
    muted: bool,
    default: bool,
    card: Option<&pactl::Card>,
    fallback: Glyph,
) -> Device {
    let (name, mut glyph) = card.map_or_else(
        || (description.to_string(), fallback),
        |card| {
            let display = profile_display(&card.active_profile, card);
            (display.name, display.glyph)
        },
    );
    // A profile's icon tells how the card is connected, which for a
    // microphone says less than that it is one.
    if fallback == Glyph::Microphone && glyph != Glyph::Vr {
        glyph = Glyph::Microphone;
    }
    Device {
        index,
        detail: detail_for(&name, description),
        name: name.into(),
        glyph,
        volume: (volume * 100.).round().clamp(0., MAX_VOLUME),
        muted,
        default,
    }
}

/// Reads the devices and the cards.
fn read_state() -> anyhow::Result<AudioState> {
    let sinks = pactl::list_sinks()?;
    let sources = pactl::list_sources()?;
    let cards = pactl::list_cards()?;
    let default_sink = pactl::get_default_sink(&sinks)?.map(|s| s.index);
    let default_source = pactl::get_default_source(&sources)?.map(|s| s.index);

    let card_named = |name: Option<&String>| {
        let name = name?;
        cards.iter().find(|card| card.name == *name)
    };

    let mut state = AudioState::default();
    for sink in &sinks {
        state.sinks.push(device(
            sink.index,
            &sink.description,
            pactl::get_sink_volume(sink)?,
            sink.mute,
            default_sink == Some(sink.index),
            card_named(sink.properties.get("device.name")),
            Glyph::Speaker,
        ));
    }
    for source in &sources {
        state.sources.push(device(
            source.index,
            &source.description,
            pactl::get_source_volume(source)?,
            source.mute,
            default_source == Some(source.index),
            card_named(source.properties.device_name.as_ref()),
            Glyph::Microphone,
        ));
    }
    for card in &cards {
        let active = profile_display(&card.active_profile, card);
        let profiles = card
            .profiles
            .iter()
            // Surround profiles are of no use in a headset.
            .filter(|(key, _)| !key.contains("surround"))
            .map(|(key, profile)| {
                let display = profile_display(key, card);
                Profile {
                    key: key.clone(),
                    detail: detail_for(&display.name, &profile.description),
                    name: display.name.into(),
                    glyph: display.glyph,
                }
            })
            .collect();
        state.cards.push(Card {
            index: card.index,
            name: card.properties.device_description.clone().into(),
            active: card.active_profile.clone(),
            active_name: active.name.into(),
            active_glyph: active.glyph,
            profiles,
        });
    }
    Ok(state)
}

/// Sets a card's profile and makes the card's speakers the default ones.
fn switch_sink_card(
    card: &pactl::Card,
    profile: &str,
    name: String,
    notices: &mut Vec<Notice>,
) -> anyhow::Result<()> {
    pactl::set_card_profile(card.index, profile)?;
    let sinks = pactl::list_sinks()?;
    let sink = sinks
        .iter()
        .find(|sink| sink.properties.get("device.name") == Some(&card.name));
    if let Some(sink) = sink {
        pactl::set_default_sink(sink.index)?;
        notices.push(Notice::SpeakersSet(name));
    } else {
        notices.push(Notice::NoSpeakersForCard(name));
    }
    Ok(())
}

/// The profile of `card` with the highest priority that has speakers.
fn best_sink_profile(card: &pactl::Card) -> Option<(u32, &str)> {
    let mut best: Option<(u32, &str)> = None;
    for (name, profile) in &card.profiles {
        if profile.sinks > 0 && profile.priority > best.map_or(0, |(priority, _)| priority) {
            best = Some((profile.priority, name));
        }
    }
    best
}

fn switch_to_vr_speakers(notices: &mut Vec<Notice>) -> anyhow::Result<()> {
    let cards = pactl::list_cards()?;

    // A card that is a headset's, with its best profile.
    let mut best: Option<(u32, &str, &pactl::Card)> = None;
    for card in cards.iter().filter(|card| is_hmd_card(card)) {
        if let Some((priority, profile)) = best_sink_profile(card)
            && priority > best.map_or(0, |(priority, _, _)| priority)
        {
            best = Some((priority, profile, card));
        }
    }
    if let Some((_, profile, card)) = best {
        let name = profile_display(profile, card).name;
        return switch_sink_card(card, profile, name, notices);
    }

    // No card is a headset's. A headset may still be plugged into a port of
    // another card, such as a graphics card's.
    for card in &cards {
        for profile in card.profiles.keys() {
            let display = profile_display(profile, card);
            if display.is_vr {
                return switch_sink_card(card, profile, display.name, notices);
            }
        }
    }

    notices.push(Notice::NoVrSpeakers);
    Ok(())
}

fn switch_to_vr_microphone(notices: &mut Vec<Notice>) -> anyhow::Result<()> {
    let sources = pactl::list_sources()?;
    let source = sources.iter().find(|source| {
        source
            .properties
            .card_name
            .as_deref()
            .is_some_and(mentions_hmd_source)
    });
    let Some(source) = source else {
        notices.push(Notice::NoVrMicrophone);
        return Ok(());
    };
    match pactl::set_default_source(source.index) {
        Ok(()) => {
            let name = source
                .properties
                .card_name
                .clone()
                .unwrap_or_else(|| source.description.clone());
            notices.push(Notice::MicrophoneSet(name));
        }
        Err(e) => notices.push(Notice::MicrophoneFailed(format!("{e:?}"))),
    }
    Ok(())
}

fn run_command(command: &Command, notices: &mut Vec<Notice>) -> anyhow::Result<()> {
    match command {
        Command::SetVolume(id, volume) => match id.kind {
            Kind::Sink => pactl::set_sink_volume(id.index, *volume),
            Kind::Source => pactl::set_source_volume(id.index, *volume),
        },
        Command::SetMute(id, mute) => match id.kind {
            Kind::Sink => pactl::set_sink_mute(id.index, *mute),
            Kind::Source => pactl::set_source_mute(id.index, *mute),
        },
        Command::SetDefault(id) => match id.kind {
            Kind::Sink => pactl::set_default_sink(id.index),
            Kind::Source => pactl::set_default_source(id.index),
        },
        Command::SetCardProfile { card, profile } => pactl::set_card_profile(*card, profile),
        Command::SwitchToVr => {
            switch_to_vr_speakers(notices)?;
            switch_to_vr_microphone(notices)
        }
    }
}

/// One job: runs `commands` in order and reads the devices again if `read`
/// is set. Runs on a background thread.
fn run_job(commands: &[Command], read: bool) -> Outcome {
    let started = Instant::now();
    let mut notices = Vec::new();
    let mut sets_volume = false;
    for command in commands {
        sets_volume |= matches!(command, Command::SetVolume(..));
        if let Err(e) = run_command(command, &mut notices) {
            log::error!("audio settings: {command:?} failed: {e:?}");
            notices.push(Notice::Failed(e.to_string()));
        }
    }
    let state = read.then(|| read_state().map_err(|e| e.to_string()));
    if sets_volume && let Some(rest) = VOLUME_INTERVAL.checked_sub(started.elapsed()) {
        std::thread::sleep(rest);
    }
    Outcome { state, notices }
}

// ------------------------------------------------------------------- view

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Sinks,
    Sources,
    Cards,
    /// Choosing a profile for the card with this index.
    Profiles(u32),
}

impl Mode {
    /// The value of the tab that is selected in this mode.
    const fn tab(self) -> &'static str {
        match self {
            Self::Sinks => "sinks",
            Self::Sources => "sources",
            Self::Cards | Self::Profiles(_) => "cards",
        }
    }

    fn from_tab(value: &str) -> Option<Self> {
        match value {
            "sinks" => Some(Self::Sinks),
            "sources" => Some(Self::Sources),
            "cards" => Some(Self::Cards),
            _ => None,
        }
    }

    /// The id of the list's scroll position, so that each mode has its own.
    const fn scroll_id(self) -> usize {
        match self {
            Self::Sinks => 0,
            Self::Sources => 1,
            Self::Cards => 2,
            Self::Profiles(_) => 3,
        }
    }
}

/// The volume slider of one device.
struct VolumeSlider {
    state: Entity<SliderState>,
    /// The value the slider has or is about to get, in percent.
    value: f32,
    /// Whether `value` still has to be given to `state`, which takes a
    /// window and so waits for the next `render`.
    dirty: bool,
    /// Until when readings leave the slider alone.
    hold_until: Option<Instant>,
    _subscription: Subscription,
}

pub struct AudioView {
    state: AudioState,
    /// Whether `state` was ever read.
    loaded: bool,
    /// Why the last reading failed.
    error: Option<SharedString>,
    mode: Mode,
    sliders: HashMap<DeviceId, VolumeSlider>,

    /// The commands waiting for the next job.
    queue: Vec<Command>,
    /// Whether the next job reads the devices even without a command.
    want_read: bool,
    /// Whether a job is running.
    busy: bool,
    last_read: Option<Instant>,
    /// Set for sample content: `pactl` is never started and commands only
    /// change what is shown.
    offline: bool,
}

impl AudioView {
    pub fn new(_cx: &mut Context<Self>) -> Self {
        Self {
            state: AudioState::default(),
            loaded: false,
            error: None,
            mode: Mode::Sinks,
            sliders: HashMap::new(),
            queue: Vec::new(),
            want_read: false,
            busy: false,
            last_read: None,
            offline: false,
        }
    }

    /// Asks for the devices to be read again. Cheap to call often: it does
    /// nothing if they were read a moment ago, and never blocks.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.offline
            || self
                .last_read
                .is_some_and(|at| at.elapsed() < MIN_REFRESH_INTERVAL)
        {
            return;
        }
        self.want_read = true;
        self.start_job(cx);
    }

    /// Shows `state` instead of the system's devices and stops talking to
    /// `pactl`.
    pub fn set_sample(&mut self, state: AudioState, cx: &mut Context<Self>) {
        self.offline = true;
        self.loaded = true;
        self.error = None;
        self.apply(state, cx);
        cx.notify();
    }

    /// Starts a job with what is waiting, unless one is running. The running
    /// one starts the next when it is done.
    fn start_job(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.offline || (self.queue.is_empty() && !self.want_read) {
            return;
        }
        let commands = std::mem::take(&mut self.queue);
        // Moving a slider needs no reading: the slider shows the value.
        let read = self.want_read
            || commands
                .iter()
                .any(|c| !matches!(c, Command::SetVolume(..)));
        if read {
            self.want_read = false;
            self.last_read = Some(Instant::now());
        }
        self.busy = true;
        let job = cx.background_spawn(async move { run_job(&commands, read) });
        cx.spawn(async move |this, cx| {
            let outcome = job.await;
            // The view may be gone by now, which is fine.
            let _ = this.update(cx, |this, cx| this.finish_job(outcome, cx));
        })
        .detach();
    }

    fn finish_job(&mut self, outcome: Outcome, cx: &mut Context<Self>) {
        self.busy = false;
        for notice in &outcome.notices {
            toast(notice.text());
        }
        // A reading from before a command that is still waiting would undo
        // what that command already changed on screen.
        if self.queue.is_empty() {
            match outcome.state {
                Some(Ok(state)) => {
                    if !self.loaded || self.error.is_some() {
                        self.loaded = true;
                        self.error = None;
                        cx.notify();
                    }
                    self.apply(state, cx);
                }
                Some(Err(error)) => {
                    let error = SharedString::from(error);
                    if self.error.as_ref() != Some(&error) {
                        log::warn!("audio settings: reading the devices failed: {error}");
                        self.error = Some(error);
                        cx.notify();
                    }
                }
                None => {}
            }
        }
        self.start_job(cx);
    }

    /// Takes over a reading, keeping the sliders that are in use.
    fn apply(&mut self, mut state: AudioState, cx: &mut Context<Self>) {
        let now = Instant::now();
        let mut changed = false;
        for kind in [Kind::Sink, Kind::Source] {
            for device in state.devices_mut(kind) {
                let id = DeviceId {
                    kind,
                    index: device.index,
                };
                if let Some(slider) = self.sliders.get_mut(&id) {
                    if slider.hold_until.is_some_and(|until| now < until) {
                        device.volume = slider.value;
                    } else if (slider.value - device.volume).abs() > f32::EPSILON {
                        slider.value = device.volume;
                        slider.dirty = true;
                        changed = true;
                    }
                } else {
                    let slider = Self::new_slider(id, device.volume, cx);
                    self.sliders.insert(id, slider);
                }
            }
        }
        self.sliders
            .retain(|id, _| state.devices(id.kind).iter().any(|d| d.index == id.index));

        if let Mode::Profiles(card) = self.mode
            && !state.cards.iter().any(|c| c.index == card)
        {
            self.mode = Mode::Cards;
            changed = true;
        }
        if self.state != state {
            self.state = state;
            changed = true;
        }
        if changed {
            cx.notify();
        }
    }

    fn new_slider(id: DeviceId, volume: f32, cx: &mut Context<Self>) -> VolumeSlider {
        let state = cx.new(|_| {
            SliderState::new()
                .min(0.)
                .max(MAX_VOLUME)
                .step(1.)
                .default_value(volume)
        });
        let subscription = cx.subscribe(
            &state,
            move |this, _, event: &SliderEvent, cx| match event {
                SliderEvent::Change(value) => this.volume_moved(id, value.start(), cx),
                SliderEvent::Release(_) => {
                    // The value pactl ends up with may be another than the
                    // slider's, for example on a device with few steps.
                    this.want_read = true;
                    this.start_job(cx);
                }
            },
        );
        VolumeSlider {
            state,
            value: volume,
            dirty: false,
            hold_until: None,
            _subscription: subscription,
        }
    }

    /// Queues `command`.
    fn submit(&mut self, command: Command, cx: &mut Context<Self>) {
        if self.offline {
            return;
        }
        // Of the volumes a moving slider asks for, only the latest counts.
        if let Command::SetVolume(id, _) = &command {
            self.queue
                .retain(|c| !matches!(c, Command::SetVolume(other, _) if other == id));
        }
        self.queue.push(command);
        self.start_job(cx);
    }

    fn volume_moved(&mut self, id: DeviceId, volume: f32, cx: &mut Context<Self>) {
        let Some(slider) = self.sliders.get_mut(&id) else {
            return;
        };
        slider.value = volume;
        slider.dirty = false;
        slider.hold_until = Some(Instant::now() + SLIDER_HOLD);
        if let Some(device) = self.state.device_mut(id) {
            device.volume = volume;
        }
        cx.notify();
        self.submit(Command::SetVolume(id, volume / 100.), cx);
    }

    fn toggle_mute(&mut self, id: DeviceId, cx: &mut Context<Self>) {
        let Some(device) = self.state.device_mut(id) else {
            return;
        };
        device.muted = !device.muted;
        let muted = device.muted;
        cx.notify();
        self.submit(Command::SetMute(id, muted), cx);
    }

    fn set_default(&mut self, id: DeviceId, cx: &mut Context<Self>) {
        for device in self.state.devices_mut(id.kind) {
            device.default = device.index == id.index;
        }
        cx.notify();
        self.submit(Command::SetDefault(id), cx);
    }

    fn set_profile(&mut self, card_index: u32, key: &str, cx: &mut Context<Self>) {
        if let Some(card) = self.state.cards.iter_mut().find(|c| c.index == card_index)
            && let Some(profile) = card.profiles.iter().find(|p| p.key == key)
        {
            card.active = profile.key.clone();
            card.active_name = profile.name.clone();
            card.active_glyph = profile.glyph;
        }
        self.mode = Mode::Cards;
        cx.notify();
        self.submit(
            Command::SetCardProfile {
                card: card_index,
                profile: key.to_string(),
            },
            cx,
        );
    }

    fn set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        if self.mode != mode {
            self.mode = mode;
            cx.notify();
        }
    }

    fn render_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        MaterialTabs::new("audio-tabs", tr("AUDIO.SETTINGS"))
            .container(ColorRole::SURFACE_CONTAINER_LOW)
            .items([
                TabItem::new("sinks", tr("AUDIO.SPEAKERS")).icon(Symbol::VOLUME_UP),
                TabItem::new("sources", tr("AUDIO.MICROPHONES")).icon(Symbol::MIC),
                TabItem::new("cards", tr("AUDIO.CARDS")).icon(Symbol::DEVELOPER_BOARD),
            ])
            .selected(self.mode.tab())
            .on_change(cx.listener(|this, value: &SharedString, _, cx| {
                if let Some(mode) = Mode::from_tab(value) {
                    this.set_mode(mode, cx);
                }
            }))
    }

    /// A device: which one it is and whether it is the default one in the
    /// first row, mute and volume in the second.
    fn render_device(&self, kind: Kind, device: &Device, cx: &mut Context<Self>) -> AnyElement {
        let id = DeviceId {
            kind,
            index: device.index,
        };
        let key = device.index as usize;
        let (on_icon, off_icon) = match kind {
            Kind::Sink => (Symbol::VOLUME_UP, Symbol::VOLUME_OFF),
            Kind::Source => (Symbol::MIC, Symbol::MIC_OFF),
        };
        let on_surface_variant = color(ColorRole::ON_SURFACE_VARIANT);

        let header = div()
            .flex()
            .items_center()
            .gap(rem(4.))
            .child(control(
                ("c-audio-default", key),
                tr("AUDIO.SWITCH_TO_THIS_DEVICE"),
                MaterialRadio::new(("audio-default", key), tr("AUDIO.SWITCH_TO_THIS_DEVICE"))
                    .visible_label(false)
                    .selected(device.default)
                    .on_change(cx.listener(move |this, _: &bool, _, cx| this.set_default(id, cx))),
            ))
            .child(
                Icon::from(device.glyph.symbol())
                    .size(rem(24.))
                    .color(if device.default {
                        color(ColorRole::PRIMARY)
                    } else {
                        on_surface_variant
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .pl(rem(8.))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .truncate()
                            .type_role(TypeRole::TitleSmall)
                            .child(device.name.clone()),
                    )
                    .when(!device.detail.is_empty(), |this| {
                        this.child(
                            div()
                                .truncate()
                                .type_role(TypeRole::BodySmall)
                                .text_color(on_surface_variant)
                                .child(device.detail.clone()),
                        )
                    }),
            );

        let controls = div()
            .flex()
            .items_center()
            .gap(rem(8.))
            .child(control(
                ("c-audio-mute", key),
                "",
                IconButton::new(("audio-mute", key), on_icon, device.name.clone())
                    .variant(IconButtonVariant::Tonal)
                    .toggle(true)
                    .selected(device.muted)
                    .selected_icon(off_icon)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.toggle_mute(id, cx);
                    })),
            ))
            .children(self.sliders.get(&id).map(|slider| {
                div().flex_1().min_w_0().child(
                    MaterialSlider::new(&slider.state, tr("AUDIO.VOLUME"))
                        .size(SliderSize::XSmall)
                        .format(|value| format!("{value:.0}%").into()),
                )
            }))
            .child(
                div()
                    .w(rem(44.))
                    .flex_none()
                    .text_right()
                    .type_role(TypeRole::LabelLarge)
                    .text_color(on_surface_variant)
                    .child(format!("{:.0}%", device.volume)),
            );

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(rem(4.))
            .pl(rem(4.))
            .pr(rem(12.))
            .pt(rem(4.))
            .pb(rem(8.))
            .rounded(RADIUS_LARGE)
            .bg(color(ColorRole::SURFACE_CONTAINER_HIGHEST))
            .border_1()
            .border_color(if device.default {
                color(ColorRole::PRIMARY)
            } else {
                gpui::transparent_black().into()
            })
            .child(header)
            .child(div().pl(rem(8.)).child(controls))
            .into_any_element()
    }

    fn render_cards(&self, cx: &mut Context<Self>) -> AnyElement {
        segmented_list(self.state.cards.iter().map(|card| {
            let index = card.index;
            ListItem::new(("audio-card", index as usize), card.name.clone())
                .supporting(card.active_name.clone())
                .leading(ListLeading::Icon(Icon::from(card.active_glyph.symbol())))
                .trailing(ListTrailing::Icon(Icon::from(Symbol::CHEVRON_RIGHT)))
                .container(ColorRole::SURFACE_CONTAINER_HIGHEST)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.set_mode(Mode::Profiles(index), cx);
                }))
        }))
        .into_any_element()
    }

    /// The profiles of `card`, with a way back to the cards above them.
    fn render_profiles(card: &Card, cx: &mut Context<Self>) -> AnyElement {
        let index = card.index;
        let title = div()
            .flex()
            .items_center()
            .gap(rem(4.))
            .pb(rem(8.))
            .child(control(
                "c-audio-back",
                "",
                IconButton::new("audio-back", Symbol::ARROW_BACK, tr("AUDIO.CARDS"))
                    .button_size(ButtonSize::Medium)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.set_mode(Mode::Cards, cx);
                    })),
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .truncate()
                            .type_role(TypeRole::TitleSmall)
                            .child(tr("AUDIO.SELECT_AUDIO_CARD_PROFILE")),
                    )
                    .child(
                        div()
                            .truncate()
                            .type_role(TypeRole::BodySmall)
                            .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                            .child(card.name.clone()),
                    ),
            );
        let profiles = segmented_list(card.profiles.iter().enumerate().map(|(ix, profile)| {
            let selected = profile.key == card.active;
            let key = profile.key.clone();
            let mut item = ListItem::new(("audio-profile", ix), profile.name.clone())
                .leading(ListLeading::Icon(Icon::from(profile.glyph.symbol())))
                .trailing(ListTrailing::Radio(selected))
                .selected(selected)
                .container(ColorRole::SURFACE_CONTAINER_HIGHEST)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.set_profile(index, &key, cx);
                }));
            if !profile.detail.is_empty() {
                item = item.supporting(profile.detail.clone());
            }
            item
        }));
        div()
            .w_full()
            .flex()
            .flex_col()
            .child(title)
            .child(profiles)
            .into_any_element()
    }

    /// A line of text in place of a list.
    fn render_message(text: SharedString) -> AnyElement {
        div()
            .w_full()
            .py(rem(32.))
            .text_center()
            .type_role(TypeRole::BodyMedium)
            .text_color(color(ColorRole::ON_SURFACE_VARIANT))
            .child(text)
            .into_any_element()
    }

    fn render_content(&self, cx: &mut Context<Self>) -> AnyElement {
        if !self.loaded {
            return Self::render_message(self.error.clone().unwrap_or_else(|| tr("LOADING")));
        }
        let devices = |kind: Kind, cx: &mut Context<Self>| {
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(rem(8.))
                .children(
                    self.state
                        .devices(kind)
                        .iter()
                        .map(|device| self.render_device(kind, device, cx)),
                )
                .into_any_element()
        };
        let empty = match self.mode {
            Mode::Sinks => self.state.sinks.is_empty(),
            Mode::Sources => self.state.sources.is_empty(),
            Mode::Cards => self.state.cards.is_empty(),
            Mode::Profiles(_) => false,
        };
        if empty {
            return Self::render_message(tr("EMPTY"));
        }
        match self.mode {
            Mode::Sinks => devices(Kind::Sink, cx),
            Mode::Sources => devices(Kind::Source, cx),
            Mode::Cards => self.render_cards(cx),
            Mode::Profiles(index) => {
                match self.state.cards.iter().find(|card| card.index == index) {
                    Some(card) => Self::render_profiles(card, cx),
                    None => self.render_cards(cx),
                }
            }
        }
    }
}

impl Render for AudioView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Values that a reading brought for sliders nobody is touching.
        for slider in self.sliders.values_mut().filter(|s| s.dirty) {
            slider.dirty = false;
            let value = slider.value;
            slider
                .state
                .update(cx, |state, cx| state.set_value(value, window, cx));
        }

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .child(div().flex_none().child(self.render_tabs(cx)))
            .child(
                div()
                    .id(("audio-list", self.mode.scroll_id()))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(rem(16.))
                    .py(rem(12.))
                    .child(self.render_content(cx)),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .px(rem(16.))
                    .pt(rem(8.))
                    .pb(rem(16.))
                    .child(control(
                        "c-audio-vr",
                        "",
                        material_button("audio-vr", ButtonVariant::Tonal)
                            .icon(Symbol::HEAD_MOUNTED_DEVICE)
                            .w_full()
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.submit(Command::SwitchToVr, cx);
                            }))
                            .child(tr("AUDIO.AUTO_SWITCH_TO_VR_AUDIO")),
                    )),
            )
    }
}

/// Fills the view with sample devices.
pub fn sample(view: &mut AudioView, cx: &mut Context<AudioView>) {
    let device =
        |index: u32, name: &str, detail: &str, glyph: Glyph, volume: f32, muted: bool| Device {
            index,
            name: name.to_string().into(),
            detail: detail.to_string().into(),
            glyph,
            volume,
            muted,
            default: false,
        };
    let profile = |key: &str, name: &str, detail: &str, glyph: Glyph| Profile {
        key: key.into(),
        name: name.to_string().into(),
        detail: detail.to_string().into(),
        glyph,
    };
    let card = |index: u32, name: &str, active: &str, profiles: Vec<Profile>| {
        let current = profiles.iter().find(|p| p.key == active);
        Card {
            index,
            name: name.to_string().into(),
            active: active.into(),
            active_name: current.map_or_default(|p| p.name.clone()),
            active_glyph: current.map_or(Glyph::Speaker, |p| p.glyph),
            profiles,
        }
    };

    let mut sinks = vec![
        device(
            60,
            "Index HMD",
            "GB202 High Definition Audio Controller Digital Stereo (HDMI 2)",
            Glyph::Vr,
            80.,
            false,
        ),
        device(
            61,
            "Analog Stereo Output",
            "Starship/Matisse HD Audio Controller Analog Stereo",
            Glyph::Analog,
            45.,
            true,
        ),
        device(62, "WH-1000XM5", "", Glyph::Speaker, 100., false),
        device(
            63,
            "HiFi 2.0 channels",
            "USB Audio Speakers",
            Glyph::Speaker,
            120.,
            false,
        ),
        device(
            64,
            "HiFi 2.0 channels",
            "USB Audio S/PDIF Output",
            Glyph::Speaker,
            0.,
            false,
        ),
        device(
            65,
            "HiFi 2.0 channels",
            "USB Audio Front Headphones",
            Glyph::Speaker,
            65.,
            false,
        ),
    ];
    sinks[0].default = true;
    let mut sources = vec![
        device(
            70,
            "Analog Stereo Input",
            "Valve VR Radio & HMD Mic Analog Stereo",
            Glyph::Microphone,
            100.,
            false,
        ),
        device(
            71,
            "Analog Stereo Input",
            "UGREEN 25868 Analog Stereo",
            Glyph::Microphone,
            72.,
            true,
        ),
        device(72, "WH-1000XM5", "", Glyph::Microphone, 90., false),
    ];
    sources[0].default = true;

    let off = || profile("off", "Off", "", Glyph::Off);
    let pro = || profile("pro-audio", "Pro Audio", "", Glyph::Speaker);
    let cards = vec![
        card(
            57,
            "GB202 High Definition Audio Controller",
            "output:hdmi-stereo-extra1",
            vec![
                off(),
                profile(
                    "output:hdmi-stereo",
                    "P275MV MAX",
                    "Digital Stereo (HDMI) Output",
                    Glyph::Display,
                ),
                profile(
                    "output:hdmi-stereo-extra1",
                    "Index HMD",
                    "Digital Stereo (HDMI 2) Output",
                    Glyph::Vr,
                ),
                profile(
                    "output:hdmi-stereo-extra2",
                    "Digital Stereo (HDMI 3) Output",
                    "",
                    Glyph::Display,
                ),
                pro(),
            ],
        ),
        card(
            58,
            "Starship/Matisse HD Audio Controller",
            "output:analog-stereo",
            vec![
                off(),
                profile(
                    "output:analog-stereo",
                    "Analog Stereo Output",
                    "",
                    Glyph::Analog,
                ),
                profile(
                    "output:iec958-stereo",
                    "Digital Stereo (IEC958) Output",
                    "",
                    Glyph::Digital,
                ),
                pro(),
            ],
        ),
        card(
            59,
            "Valve VR Radio & HMD Mic",
            "input:analog-stereo",
            vec![
                off(),
                profile(
                    "input:analog-stereo",
                    "Analog Stereo Input",
                    "",
                    Glyph::Analog,
                ),
                pro(),
            ],
        ),
        card(
            66,
            "Radeon High Definition Audio Controller",
            "off",
            vec![
                off(),
                profile(
                    "output:hdmi-stereo",
                    "Digital Stereo (HDMI) Output",
                    "",
                    Glyph::Display,
                ),
                pro(),
            ],
        ),
    ];

    view.set_sample(
        AudioState {
            sinks,
            sources,
            cards,
        },
        cx,
    );
}
