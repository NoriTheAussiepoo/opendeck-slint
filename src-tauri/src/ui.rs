//! What the backend tells the user interface. The backend never depends on a window existing: events are
//! handed to a sink that the UI installs while its window is alive, and dropped otherwise.

use crate::shared::{ActionContext, ActionInstance, Context};

use std::sync::RwLock;

#[derive(Clone)]
pub enum UiEvent {
	/// The set of connected devices changed.
	Devices,
	/// An instance's state, image or settings changed (or it was removed).
	UpdateState { context: ActionContext, contents: Option<ActionInstance> },
	/// The rendered image of a slot changed (see `display::rendered`).
	SlotImage(Context),
	/// A device's selected profile changed outside the UI (plugin request, application watcher).
	ProfileSwitched { device: String, profile: String },
	/// The settings were changed outside the UI (e.g. a plugin changed the brightness).
	SettingsChanged,
	/// The list of running applications changed.
	Applications(Vec<String>),
	/// A plugin was reloaded; its property inspector should reload too.
	PluginReloaded(String),
	/// Plugins or their actions changed (installed, removed, registered).
	PluginsChanged,
	/// Show the main window (second instance launched, deep link, tray).
	ShowWindow,
}

type Sink = Box<dyn Fn(UiEvent) + Send + Sync>;

static SINK: RwLock<Option<Sink>> = RwLock::new(None);

/// Installs the function that receives UI events. Replaces any previous one.
pub fn set_sink(sink: impl Fn(UiEvent) + Send + Sync + 'static) {
	*SINK.write().unwrap() = Some(Box::new(sink));
}

pub fn emit(event: UiEvent) {
	if let Some(sink) = SINK.read().unwrap().as_ref() {
		sink(event);
	}
}
