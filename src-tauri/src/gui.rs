//! The Slint user interface. The tray icon lives for the whole process; the window (and its renderer) exists
//! only while it is shown: closing it drops it, opening it builds a fresh one from the backend's state.

use crate::events::frontend;
use crate::plugins::js_runtime::{self, JsRuntime};
use crate::plugins::kind::Runtime;
use crate::shared::{Action, ActionContext, ActionInstance, ActionState, Category, Context, DEVICES, Profile};
use crate::ui::UiEvent;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::sync::Mutex;
use std::time::Duration;

use image::RgbaImage;
use slint::{ComponentHandle, DataTransfer, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, VecModel};

slint::include_modules!();

// ---------------------------------------------------------------- state

#[derive(Default)]
struct State {
	device: Option<String>,
	profile: Option<Profile>,
	slot: Option<Context>,
	/// A child of the selected multi / toggle action, when one is selected.
	child: Option<ActionContext>,
	edited_state: usize,
	copied: Option<Context>,
	categories: HashMap<String, Category>,
	/// Categories opened in the action library; kept here because replacing the model resets the rows.
	expanded_categories: HashSet<String>,
	icons: HashMap<String, Image>,
	plugin_names: HashMap<String, String>,
	catalogue_loaded: bool,
	application_profiles: crate::application_watcher::ApplicationProfiles,
	/// Edits to the title are applied after typing pauses, to avoid saving the profile on every key press.
	pending_state: Option<(ActionContext, usize, ActionState, u64)>,
}

thread_local! {
	static WINDOW: RefCell<Option<MainWindow>> = const { RefCell::new(None) };
	static TRAY: RefCell<Option<Tray>> = const { RefCell::new(None) };
	static STATE: RefCell<State> = RefCell::new(State::default());
}

struct Notice {
	title: String,
	body: String,
	installation_guide: &'static str,
	bun_installer: bool,
}

static NOTICES: Mutex<VecDeque<Notice>> = Mutex::new(VecDeque::new());

fn with_window(f: impl FnOnce(&MainWindow)) {
	WINDOW.with(|w| {
		if let Some(w) = w.borrow().as_ref() {
			f(w)
		}
	});
}

fn backend(f: impl FnOnce(&Backend<'_>)) {
	with_window(|w| f(&w.global::<Backend>()));
}

/// Runs `future` on the backend runtime, then `then` with its output on the UI thread.
fn spawn<T: Send + 'static>(future: impl Future<Output = T> + Send + 'static, then: impl FnOnce(T) + Send + 'static) {
	crate::runtime().spawn(async move {
		let value = future.await;
		let _ = slint::invoke_from_event_loop(move || then(value));
	});
}

/// Runs `future` on the backend runtime; reports an error as a notice.
fn run_task(future: impl Future<Output = Result<(), frontend::Error>> + Send + 'static) {
	spawn(future, |result| {
		if let Err(error) = result {
			notice("Something went wrong".to_owned(), error.description);
		}
	});
}

fn model<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
	ModelRc::from(Rc::new(VecModel::from(items)))
}

fn to_image(image: &RgbaImage) -> Image {
	Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(image.as_raw(), image.width(), image.height()))
}

// ---------------------------------------------------------------- notices

/// Shows a message in the window (opening it if needed). Callable from any thread.
pub fn notice(title: String, body: String) {
	queue_notice(Notice {
		title,
		body,
		installation_guide: "",
		bun_installer: false,
	});
}

pub fn bun_required() {
	queue_notice(Notice {
		title: "Bun is required".to_owned(),
		body: "JavaScript and TypeScript plugins require Bun 1.1.0 or later. The official Bun installer installs it for your user account.".to_owned(),
		installation_guide: "https://bun.sh/docs/installation",
		bun_installer: true,
	});
}

pub fn deno_required() {
	queue_notice(Notice {
		title: "Deno is required".to_owned(),
		body: "Deno 2.9.0 or later is required for JavaScript and TypeScript plugins. Install or update Deno, then restart OpenDeck. You can also choose Bun or Node.js under Settings → Advanced."
			.to_owned(),
		installation_guide: "https://docs.deno.com/runtime/getting_started/installation/",
		bun_installer: false,
	});
}

fn queue_notice(notice: Notice) {
	if let Ok(mut notices) = NOTICES.lock() {
		notices.push_back(notice);
	}
	let _ = slint::invoke_from_event_loop(|| {
		if WINDOW.with(|w| w.borrow().is_none()) {
			show_window();
		}
		show_next_notice();
	});
}

fn show_next_notice() {
	backend(|b| {
		if b.get_notice_visible() {
			return;
		}
		let Some(next) = NOTICES.lock().ok().and_then(|mut n| n.pop_front()) else { return };
		b.set_notice_title(next.title.into());
		b.set_notice_body(next.body.into());
		b.set_notice_confirm(false);
		b.set_notice_installation_guide(next.installation_guide.into());
		b.set_notice_bun_installer(next.bun_installer);
		b.set_notice_visible(true);
	});
}

// ---------------------------------------------------------------- lifecycle

fn select_backend() {
	if std::env::var_os("SLINT_BACKEND").is_some() {
		return;
	}
	if let Err(error) = slint::BackendSelector::new().backend_name("winit".into()).renderer_name("software".into()).select() {
		log::warn!("Software renderer unavailable ({error}); using Slint's default");
	}
}

/// Runs the UI until the user quits.
pub fn run(start_hidden: bool) {
	select_backend();

	crate::ui::set_sink(|event| {
		let _ = slint::invoke_from_event_loop(move || handle_event(event));
	});

	match Tray::new() {
		Ok(tray) => {
			tray.on_show_window(show_window);
			tray.on_hide_window(destroy_window);
			tray.on_restart(|| {
				destroy_window();
				std::thread::spawn(|| crate::shared::restart());
			});
			tray.on_quit(quit);
			TRAY.with(|t| *t.borrow_mut() = Some(tray));
		}
		Err(error) => log::warn!("Failed to create the tray icon: {error}"),
	}

	let has_tray = TRAY.with(|t| t.borrow().is_some());
	if !start_hidden || !has_tray || NOTICES.lock().is_ok_and(|notices| !notices.is_empty()) {
		show_window();
	}

	if let Err(error) = slint::run_event_loop_until_quit() {
		log::error!("UI event loop failed: {error}");
	}
}

/// Shows the queued notice (e.g. "upgrade required") in a bare window, then returns.
pub fn run_fatal_notice() {
	select_backend();
	let Ok(window) = MainWindow::new() else { return };
	let b = window.global::<Backend>();
	if let Some(next) = NOTICES.lock().ok().and_then(|mut n| n.pop_front()) {
		b.set_notice_title(next.title.into());
		b.set_notice_body(next.body.into());
	}
	b.set_notice_visible(true);
	b.on_notice_answered(|_| {
		let _ = slint::quit_event_loop();
	});
	window.window().on_close_requested(|| {
		let _ = slint::quit_event_loop();
		slint::CloseRequestResponse::HideWindow
	});
	let _ = window.show();
	let _ = slint::run_event_loop_until_quit();
}

fn show_window() {
	if WINDOW.with(|w| w.borrow().is_some()) {
		with_window(|w| {
			let _ = w.show();
			w.window().set_minimized(false);
		});
		return;
	}

	let window = match MainWindow::new() {
		Ok(w) => w,
		Err(error) => {
			log::error!("Failed to create the window: {error}");
			return;
		}
	};
	wire(&window);
	window.window().on_close_requested(|| {
		let keep_running = crate::store::get_settings().value.background;
		// The window can't be dropped from inside its own callback.
		slint::Timer::single_shot(Duration::ZERO, move || if keep_running { destroy_window() } else { quit() });
		slint::CloseRequestResponse::HideWindow
	});
	let _ = window.show();
	WINDOW.with(|w| *w.borrow_mut() = Some(window));

	load_everything();
	show_next_notice();
}

/// Drops the window, its renderer and its models. The backend and the tray keep running.
fn destroy_window() {
	flush_pending_state();
	crate::webview_host::close_all_property_inspectors();
	let window = WINDOW.with(|w| w.borrow_mut().take());
	if let Some(window) = window {
		let _ = window.hide();
		drop(window);
	}
	STATE.with(|s| {
		let mut s = s.borrow_mut();
		s.icons.clear();
		s.profile = None;
	});
	#[cfg(windows)]
	slint::Timer::single_shot(Duration::from_millis(300), trim_working_set);
}

fn quit() {
	destroy_window();
	TRAY.with(|t| t.borrow_mut().take());
	let _ = slint::quit_event_loop();
}

/// Gives pages the window no longer uses back to the system.
#[cfg(windows)]
fn trim_working_set() {
	use windows_sys::Win32::System::ProcessStatus::EmptyWorkingSet;
	use windows_sys::Win32::System::Threading::GetCurrentProcess;
	// SAFETY: both calls only operate on the current process.
	unsafe { EmptyWorkingSet(GetCurrentProcess()) };
}

// ---------------------------------------------------------------- backend events

fn handle_event(event: UiEvent) {
	if let UiEvent::ShowWindow = event {
		show_window();
		return;
	}
	if WINDOW.with(|w| w.borrow().is_none()) {
		return;
	}
	match event {
		UiEvent::Devices => refresh_devices(),
		UiEvent::UpdateState { context, contents } => apply_update_state(context, contents),
		UiEvent::SlotImage(context) => update_slot_image(&context),
		UiEvent::ProfileSwitched { device } => {
			if STATE.with(|s| s.borrow().device.as_deref() == Some(device.as_str())) {
				refresh_profile();
			}
		}
		UiEvent::SettingsChanged => refresh_settings(),
		UiEvent::Applications(apps) => backend(|b| b.set_applications(model(apps.into_iter().map(SharedString::from).collect()))),
		UiEvent::PluginReloaded => {}
		UiEvent::PluginsChanged => {
			refresh_categories();
			refresh_plugins();
		}
		UiEvent::ShowWindow => {}
	}
}

fn load_everything() {
	backend(|b| {
		b.set_build_info(build_info().into());
		b.set_fonts(model(crate::render::font_families().into_iter().map(SharedString::from).collect()));
	});
	refresh_settings();
	refresh_devices();
	refresh_categories();
	spawn(frontend::get_applications(), |apps| {
		backend(|b| b.set_applications(model(apps.into_iter().map(SharedString::from).collect())))
	});
	refresh_application_profiles();
}

fn build_info() -> String {
	format!(
		"{} v{} ({}) on {}",
		crate::shared::PRODUCT_NAME,
		crate::built_info::PKG_VERSION,
		crate::built_info::GIT_COMMIT_HASH_SHORT.unwrap_or("commit unknown"),
		crate::built_info::TARGET
	)
}

// ---------------------------------------------------------------- devices and profiles

fn sorted_devices() -> Vec<crate::shared::DeviceInfo> {
	let mut devices: Vec<_> = DEVICES.iter().map(|d| d.value().clone()).collect();
	devices.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
	devices
}

fn refresh_devices() {
	let devices = sorted_devices();
	let current = STATE.with(|s| {
		let mut s = s.borrow_mut();
		if !s.device.as_ref().is_some_and(|d| devices.iter().any(|x| &x.id == d)) {
			s.device = devices.first().map(|d| d.id.clone());
			s.slot = None;
			s.child = None;
		}
		s.device.clone()
	});
	backend(|b| {
		b.set_devices(model(
			devices
				.iter()
				.map(|d| DeviceItem {
					id: d.id.clone().into(),
					name: d.name.clone().into(),
					rows: d.rows as i32,
					columns: d.columns as i32,
					encoders: d.encoders as i32,
					touchpoints: d.touchpoints as i32,
					infobars: d.infobars as i32,
				})
				.collect(),
		));
		b.set_current_device(devices.iter().position(|d| Some(&d.id) == current.as_ref()).map(|i| i as i32).unwrap_or(-1));
	});
	refresh_profile();
}

fn refresh_profile() {
	let Some(device) = STATE.with(|s| s.borrow().device.clone()) else {
		backend(|b| {
			b.set_profiles(model(vec![]));
			b.set_keys(model(vec![]));
			b.set_encoders(model(vec![]));
			b.set_infobars(model(vec![]));
		});
		rebuild_inspector();
		return;
	};
	let device_for_list = device.clone();
	spawn(
		async move {
			let ids = crate::store::profiles::get_device_profiles(&device_for_list).unwrap_or_default();
			let profile = frontend::profiles::get_selected_profile(device_for_list).await.ok();
			(ids, profile)
		},
		move |(mut ids, profile)| {
			if STATE.with(|s| s.borrow().device.as_deref() != Some(device.as_str())) {
				return;
			}
			ids.sort_by_key(|id| (id.contains('/'), id.to_lowercase()));
			let items: Vec<ProfileItem> = ids
				.iter()
				.map(|id| {
					let (folder, name) = id.rsplit_once('/').unwrap_or(("", id));
					ProfileItem {
						id: id.clone().into(),
						name: name.into(),
						folder: folder.into(),
					}
				})
				.collect();
			let changed_profile = STATE.with(|s| {
				let mut s = s.borrow_mut();
				let changed = s.profile.as_ref().map(|p| &p.id) != profile.as_ref().map(|p| &p.id);
				if changed {
					s.slot = None;
					s.child = None;
				}
				s.profile = profile.clone();
				changed
			});
			backend(|b| {
				b.set_profiles(model(items));
				b.set_profile_ids(model(ids.iter().map(SharedString::from).collect()));
				b.set_current_profile(profile.as_ref().map(|p| p.id.clone()).unwrap_or_default().into());
			});
			let _ = changed_profile;
			rebuild_slots();
			rebuild_inspector();
		},
	);
}

fn current_device_info() -> Option<crate::shared::DeviceInfo> {
	STATE.with(|s| s.borrow().device.clone()).and_then(|id| DEVICES.get(&id).map(|d| d.clone()))
}

fn slot_context(controller: &str, position: u8) -> Option<Context> {
	STATE.with(|s| {
		let s = s.borrow();
		Some(Context {
			device: s.device.clone()?,
			profile: s.profile.as_ref()?.id.clone(),
			controller: controller.to_owned(),
			position,
		})
	})
}

fn instance_at<'a>(profile: &'a Profile, controller: &str, position: u8) -> Option<&'a ActionInstance> {
	let list = match controller {
		"Encoder" => &profile.sliders,
		"Infobar" => &profile.infobars,
		_ => &profile.keys,
	};
	list.get(position as usize).and_then(|i| i.as_ref())
}

fn instance_at_mut<'a>(profile: &'a mut Profile, controller: &str, position: u8) -> Option<&'a mut Option<ActionInstance>> {
	let list = match controller {
		"Encoder" => &mut profile.sliders,
		"Infobar" => &mut profile.infobars,
		_ => &mut profile.keys,
	};
	list.get_mut(position as usize)
}

fn slot_item(context: &Context, profile: &Profile) -> SlotItem {
	let instance = instance_at(profile, &context.controller, context.position);
	SlotItem {
		controller: context.controller.clone().into(),
		position: context.position as i32,
		image: crate::display::rendered(context).map(|i| to_image(&i)).unwrap_or_default(),
		has_action: instance.is_some(),
		name: instance.map(|i| i.action.name.clone()).unwrap_or_default().into(),
		parent: match instance.map(|i| i.action.uuid.as_str()) {
			Some("opendeck.multiaction") => "multi".into(),
			Some("opendeck.toggleaction") => "toggle".into(),
			_ => "".into(),
		},
	}
}

fn rebuild_slots() {
	let Some(info) = current_device_info() else { return };
	let Some(profile) = STATE.with(|s| s.borrow().profile.clone()) else { return };
	let context = |controller: &str, position: u8| Context {
		device: info.id.clone(),
		profile: profile.id.clone(),
		controller: controller.to_owned(),
		position,
	};
	let keys = (0..info.rows * info.columns + info.touchpoints).map(|p| slot_item(&context("Keypad", p), &profile)).collect();
	let encoders = (0..info.encoders).map(|p| slot_item(&context("Encoder", p), &profile)).collect();
	let infobars = (0..info.infobars).map(|p| slot_item(&context("Infobar", p), &profile)).collect();
	backend(|b| {
		b.set_key_columns(info.columns as i32);
		b.set_keys(model(keys));
		b.set_encoders(model(encoders));
		b.set_infobars(model(infobars));
	});
}

fn slot_model(b: &Backend<'_>, controller: &str) -> ModelRc<SlotItem> {
	match controller {
		"Encoder" => b.get_encoders(),
		"Infobar" => b.get_infobars(),
		_ => b.get_keys(),
	}
}

fn update_slot(context: &Context) {
	let is_current = STATE.with(|s| {
		let s = s.borrow();
		s.device.as_deref() == Some(context.device.as_str()) && s.profile.as_ref().is_some_and(|p| p.id == context.profile)
	});
	if !is_current {
		return;
	}
	let Some(profile) = STATE.with(|s| s.borrow().profile.clone()) else { return };
	let item = slot_item(context, &profile);
	backend(|b| {
		let model = slot_model(b, &context.controller);
		if (context.position as usize) < model.row_count() {
			model.set_row_data(context.position as usize, item);
		}
	});
}

fn update_slot_image(context: &Context) {
	update_slot(context);
	let selected = STATE.with(|s| s.borrow().slot.as_ref() == Some(context));
	if selected {
		rebuild_inspector();
	}
}

fn apply_update_state(context: ActionContext, contents: Option<ActionInstance>) {
	let slot: Context = (&context).into();
	let applied = STATE.with(|s| {
		let mut s = s.borrow_mut();
		if s.device.as_deref() != Some(context.device.as_str()) {
			return false;
		}
		let Some(profile) = s.profile.as_mut() else { return false };
		if profile.id != context.profile {
			return false;
		}
		let Some(entry) = instance_at_mut(profile, &context.controller, context.position) else {
			return false;
		};
		if context.index == 0 {
			*entry = contents;
		} else if let Some(parent) = entry.as_mut()
			&& let Some(children) = parent.children.as_mut()
			&& let Some(child) = children.iter_mut().find(|c| c.context == context)
			&& let Some(contents) = contents
		{
			*child = contents;
		}
		true
	});
	if applied {
		update_slot(&slot);
		if STATE.with(|s| s.borrow().slot.as_ref() == Some(&slot)) {
			rebuild_inspector();
		}
	}
}

/// Reloads the selected profile after a change made through the UI.
fn reload_profile_then_select(slot: Option<Context>) {
	if let Some(slot) = slot {
		STATE.with(|s| {
			let mut s = s.borrow_mut();
			s.slot = Some(slot);
			s.child = None;
			s.edited_state = 0;
		});
	}
	refresh_profile();
}

// ---------------------------------------------------------------- inspector

fn icon_for(source: &str) -> Image {
	if source.is_empty() {
		return Image::default();
	}
	if let Some(image) = STATE.with(|s| s.borrow().icons.get(source).cloned()) {
		return image;
	}
	let state = ActionState {
		image: source.to_owned(),
		show: false,
		..Default::default()
	};
	let image = to_image(&crate::render::render_state(&state, None, 72, 72, crate::render::Flags::default()));
	STATE.with(|s| s.borrow_mut().icons.insert(source.to_owned(), image.clone()));
	image
}

fn icon_path(plugin: &str, icon: &str) -> String {
	if icon.is_empty() || icon.starts_with("data:") || icon.starts_with("opendeck/") || std::path::Path::new(icon).is_absolute() {
		return icon.to_owned();
	}
	crate::shared::convert_icon(crate::shared::config_dir().join("plugins").join(plugin).join(icon).to_string_lossy().into_owned())
}

fn plugin_name(id: &str) -> String {
	// Built-in actions (multi/toggle action) belong to the "opendeck" pseudo-plugin.
	if id.is_empty() || id == "opendeck" {
		return crate::shared::PRODUCT_NAME.to_owned();
	}
	if let Some(name) = STATE.with(|s| s.borrow().plugin_names.get(id).cloned()) {
		return name;
	}
	let name = crate::plugins::manifest::read_manifest(&crate::shared::config_dir().join("plugins").join(id))
		.map(|m| m.name)
		.unwrap_or_else(|_| id.to_owned());
	STATE.with(|s| s.borrow_mut().plugin_names.insert(id.to_owned(), name.clone()));
	name
}

fn slot_label(context: &Context) -> String {
	let n = context.position as u32 + 1;
	match context.controller.as_str() {
		"Encoder" => format!("Dial {n}"),
		"Infobar" => "Touch strip".to_owned(),
		_ => {
			let info = current_device_info();
			match info {
				Some(info) if context.position >= info.rows * info.columns => format!("Touch point {}", context.position - info.rows * info.columns + 1),
				_ => format!("Key {n}"),
			}
		}
	}
}

/// The instance the inspector edits: the selected child, or the slot's instance.
fn inspected_instance() -> Option<ActionInstance> {
	STATE.with(|s| {
		let s = s.borrow();
		let slot = s.slot.as_ref()?;
		let instance = instance_at(s.profile.as_ref()?, &slot.controller, slot.position)?;
		match &s.child {
			Some(child) => instance.children.as_ref()?.iter().find(|c| &c.context == child).cloned(),
			None => Some(instance.clone()),
		}
	})
}

fn rebuild_inspector() {
	let (slot, child_selected, edited_state, copied) = STATE.with(|s| {
		let s = s.borrow();
		(s.slot.clone(), s.child.is_some(), s.edited_state, s.copied.is_some())
	});
	let Some(slot) = slot else {
		backend(|b| {
			b.set_inspector(InspectorData::default());
			b.set_selected_controller("".into());
			b.set_selected_position(-1);
			b.set_has_copied(copied);
		});
		return;
	};

	let instance = inspected_instance();
	let mut data = InspectorData {
		has_slot: true,
		has_instance: instance.is_some(),
		slot_label: slot_label(&slot).into(),
		..Default::default()
	};
	let mut state = StateData::default();
	let mut edited = edited_state;

	if let Some(instance) = &instance {
		data.context = instance.context.to_string().into();
		data.action_name = instance.action.name.clone().into();
		data.plugin_name = plugin_name(&instance.action.plugin).into();
		data.icon = icon_for(&icon_path(&instance.action.plugin, &instance.action.icon));
		data.has_property_inspector = !instance.action.property_inspector.is_empty();
		data.state_count = instance.states.len() as i32;
		data.current_state = instance.current_state as i32;
		if child_selected {
			data.action_name = format!("{} (in a {})", instance.action.name, "multi or toggle action").into();
		}
		data.parent = match (child_selected, instance.action.uuid.as_str()) {
			(false, "opendeck.multiaction") => "multi".into(),
			(false, "opendeck.toggleaction") => "toggle".into(),
			_ => "".into(),
		};
		if let Some(children) = instance.children.as_ref().filter(|_| !child_selected) {
			let delays = instance.settings.get("delays").and_then(|d| d.as_array()).cloned().unwrap_or_default();
			data.children = model(
				children
					.iter()
					.enumerate()
					.map(|(i, c)| ChildItem {
						context: c.context.to_string().into(),
						name: c.action.name.clone().into(),
						icon: icon_for(&icon_path(&c.action.plugin, &c.action.icon)),
						delay: if i == 0 { 0 } else { delays.get(i - 1).and_then(|d| d.as_i64()).unwrap_or(100) as i32 },
					})
					.collect(),
			);
		}

		edited = edited.min(instance.states.len().saturating_sub(1));
		if let Some(s) = instance.states.get(edited) {
			let fallback = instance.action.states.get(edited).map(|a| a.image.clone()).unwrap_or_else(|| instance.action.icon.clone());
			let image_source = s.image_override.clone().unwrap_or_else(|| s.image.clone());
			let preview = ActionState {
				image: if image_source.is_empty() { fallback.clone() } else { image_source },
				image_override: None,
				show: false,
				..s.clone()
			};
			state = StateData {
				image: to_image(&crate::render::render_state(&preview, Some(&fallback), 144, 144, crate::render::Flags::default())),
				text: s.text.clone().into(),
				show: s.show,
				family: s.family.clone().into(),
				style: s.style.clone().into(),
				size: s.size.0 as i32,
				colour: s.colour.clone().into(),
				stroke_colour: s.stroke_colour.clone().into(),
				stroke_size: s.stroke_size.0 as i32,
				alignment: s.alignment.clone().into(),
				underline: s.underline,
				background: s.background_colour.clone().into(),
				image_scale: s.image_scale as i32,
			};
		}
	}

	STATE.with(|s| s.borrow_mut().edited_state = edited);
	backend(|b| {
		b.set_selected_controller(slot.controller.clone().into());
		b.set_selected_position(slot.position as i32);
		b.set_inspector(data);
		b.set_state(state);
		b.set_edited_state(edited as i32);
		b.set_has_copied(copied);
	});
}

fn select_slot(controller: &str, position: i32) {
	let Some(context) = slot_context(controller, position as u8) else { return };
	STATE.with(|s| {
		let mut s = s.borrow_mut();
		if s.slot.as_ref() != Some(&context) {
			s.edited_state = 0;
		}
		s.slot = Some(context);
		s.child = None;
	});
	rebuild_inspector();
}

/// Applies one field edit to the edited state, then saves it after a short pause.
fn edit_state(field: &str, value: &str) {
	let Some(instance) = inspected_instance() else { return };
	let index = STATE.with(|s| s.borrow().edited_state);
	let Some(mut state) = instance.states.get(index).cloned() else { return };
	let number = || value.parse::<f64>().map(|v| v.round().max(0.0) as u16).unwrap_or(0);
	match field {
		"text" => state.text = value.to_owned(),
		"show" => state.show = value == "true",
		"family" => state.family = value.to_owned(),
		"style" => state.style = value.to_owned(),
		"size" => state.size = crate::shared::FontSize(number().max(1)),
		"colour" => state.colour = value.to_owned(),
		"stroke_colour" => state.stroke_colour = value.to_owned(),
		"stroke_size" => state.stroke_size = crate::shared::FontSize(number()),
		"alignment" => state.alignment = value.to_owned(),
		"underline" => state.underline = value == "true",
		"background_colour" => state.background_colour = value.to_owned(),
		"image_scale" => state.image_scale = number().clamp(10, 255) as u8,
		_ => return,
	}
	set_state(instance.context, index, state, field == "text");
}

fn set_state(context: ActionContext, index: usize, state: ActionState, debounce: bool) {
	// Reflect the edit locally at once.
	let slot: Context = (&context).into();
	STATE.with(|s| {
		let mut s = s.borrow_mut();
		let Some(profile) = s.profile.as_mut() else { return };
		let Some(Some(top)) = instance_at_mut(profile, &slot.controller, slot.position) else { return };
		let target = if context.index == 0 {
			Some(top)
		} else {
			top.children.as_mut().and_then(|c| c.iter_mut().find(|c| c.context == context))
		};
		if let Some(target) = target
			&& let Some(entry) = target.states.get_mut(index)
		{
			*entry = state.clone();
		}
	});
	rebuild_inspector();

	static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
	let generation = GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
	STATE.with(|s| s.borrow_mut().pending_state = Some((context, index, state, generation)));
	if debounce {
		slint::Timer::single_shot(Duration::from_millis(400), move || {
			if STATE.with(|s| s.borrow().pending_state.as_ref().is_some_and(|p| p.3 == generation)) {
				flush_pending_state();
			}
		});
	} else {
		flush_pending_state();
	}
}

fn flush_pending_state() {
	if let Some((context, index, state, _)) = STATE.with(|s| s.borrow_mut().pending_state.take()) {
		run_task(async move { frontend::instances::set_state(context, index as u16, state).await });
	}
}

fn choose_image() {
	let Some(instance) = inspected_instance() else { return };
	let index = STATE.with(|s| s.borrow().edited_state);
	spawn(
		async {
			let file = rfd::AsyncFileDialog::new()
				.add_filter("Images", &["png", "jpg", "jpeg", "gif", "webp", "bmp", "svg"])
				.pick_file()
				.await?;
			let bytes = std::fs::read(file.path()).ok()?;
			crate::render::resize_to_data_url(&bytes)
		},
		move |data_url| {
			let Some(data_url) = data_url else { return };
			let Some(mut state) = instance.states.get(index).cloned() else { return };
			state.image = data_url;
			state.image_override = None;
			set_state(instance.context, index, state, false);
		},
	);
}

fn reset_image() {
	let Some(instance) = inspected_instance() else { return };
	let index = STATE.with(|s| s.borrow().edited_state);
	let Some(mut state) = instance.states.get(index).cloned() else { return };
	state.image = instance
		.action
		.states
		.get(index)
		.map(|s| s.image.clone())
		.filter(|i| !i.is_empty())
		.unwrap_or_else(|| instance.action.icon.clone());
	state.image_override = None;
	set_state(instance.context, index, state, false);
}

// ---------------------------------------------------------------- drag and drop

fn transfer(text: String) -> DataTransfer {
	let mut data = DataTransfer::default();
	data.set_plain_text(text.into());
	data
}

enum Dragged {
	Action(Box<Action>),
	Slot(Context),
}

fn dragged(data: &DataTransfer) -> Option<Dragged> {
	let text = data.plain_text().ok()?;
	if let Some(uuid) = text.strip_prefix("opendeck-action:") {
		return find_action(uuid).map(|a| Dragged::Action(Box::new(a)));
	}
	if let Some(rest) = text.strip_prefix("opendeck-slot:") {
		let (controller, position) = rest.split_once(':')?;
		return slot_context(controller, position.parse().ok()?).map(Dragged::Slot);
	}
	None
}

fn find_action(uuid: &str) -> Option<Action> {
	STATE.with(|s| s.borrow().categories.values().flat_map(|c| c.actions.iter()).find(|a| a.uuid == uuid).cloned())
}

fn can_drop_on_slot(data: &DataTransfer, controller: &str, position: i32) -> bool {
	let Some(target) = slot_context(controller, position as u8) else { return false };
	let occupant = STATE.with(|s| s.borrow().profile.as_ref().and_then(|p| instance_at(p, controller, position as u8).cloned()));
	match dragged(data) {
		Some(Dragged::Action(action)) => match occupant {
			None => action.controllers.iter().any(|c| c == controller),
			Some(parent) => parent.children.is_some() && controller == "Keypad" && action.supported_in_multi_actions && action.children_allowed(),
		},
		Some(Dragged::Slot(source)) => source != target && source.controller == target.controller && occupant.is_none(),
		None => false,
	}
}

fn drop_on_slot(data: &DataTransfer, controller: &str, position: i32, copy: bool) {
	let Some(target) = slot_context(controller, position as u8) else { return };
	match dragged(data) {
		Some(Dragged::Action(action)) => {
			let target2 = target.clone();
			spawn(frontend::instances::create_instance(*action, target), move |result| match result {
				Ok(_) => reload_profile_then_select(Some(target2)),
				Err(error) => notice("Could not add the action".to_owned(), error.description),
			});
		}
		Some(Dragged::Slot(source)) => {
			let target2 = target.clone();
			spawn(frontend::instances::move_instance(source, target, copy), move |result| match result {
				Ok(_) => reload_profile_then_select(Some(target2)),
				Err(error) => notice("Could not move the action".to_owned(), error.description),
			});
		}
		None => {}
	}
}

trait ChildrenAllowed {
	fn children_allowed(&self) -> bool;
}

impl ChildrenAllowed for Action {
	/// Multi and toggle actions cannot be nested.
	fn children_allowed(&self) -> bool {
		!matches!(self.uuid.as_str(), "opendeck.multiaction" | "opendeck.toggleaction")
	}
}

fn plugin_files(data: &DataTransfer) -> Vec<std::path::PathBuf> {
	data.file_paths()
		.map(|paths| {
			paths
				.filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("streamDeckPlugin") || e.eq_ignore_ascii_case("zip")))
				.map(|p| p.to_path_buf())
				.collect()
		})
		.unwrap_or_default()
}

// ---------------------------------------------------------------- actions library

fn refresh_categories() {
	spawn(frontend::get_categories(), |categories| {
		STATE.with(|s| s.borrow_mut().categories = categories);
		apply_search();
	});
}

fn apply_search() {
	let search = WINDOW.with(|w| w.borrow().as_ref().map(|w| w.global::<Backend>().get_search().to_lowercase())).unwrap_or_default();
	let (categories, expanded) = STATE.with(|s| (s.borrow().categories.clone(), s.borrow().expanded_categories.clone()));
	let mut names: Vec<&String> = categories.keys().collect();
	// OpenDeck's own category first, then alphabetical.
	names.sort_by_key(|n| (n.as_str() != crate::shared::PRODUCT_NAME, n.to_lowercase()));
	let items: Vec<CategoryItem> = names
		.into_iter()
		.filter_map(|name| {
			let category = &categories[name];
			let actions: Vec<ActionItem> = category
				.actions
				.iter()
				.filter(|a| a.visible_in_action_list)
				.filter(|a| search.is_empty() || a.name.to_lowercase().contains(&search) || name.to_lowercase().contains(&search))
				.map(|a| ActionItem {
					uuid: a.uuid.clone().into(),
					plugin: a.plugin.clone().into(),
					name: a.name.clone().into(),
					tooltip: a.tooltip.clone().into(),
					icon: icon_for(&icon_path(&a.plugin, &a.icon)),
					keypad: a.controllers.iter().any(|c| c == "Keypad"),
					encoder: a.controllers.iter().any(|c| c == "Encoder"),
				})
				.collect();
			if actions.is_empty() {
				return None;
			}
			let plugin = category.actions.first().map(|a| a.plugin.clone()).unwrap_or_default();
			Some(CategoryItem {
				name: name.clone().into(),
				expanded: expanded.contains(name),
				icon: category.icon.as_deref().map(|i| icon_for(&icon_path(&plugin, i))).unwrap_or_default(),
				actions: model(actions),
			})
		})
		.collect();
	backend(|b| b.set_categories(model(items)));
}

fn toggle_category(name: &str) {
	let expanded = STATE.with(|s| {
		let categories = &mut s.borrow_mut().expanded_categories;
		!categories.remove(name) && categories.insert(name.to_owned())
	});
	backend(|b| {
		let categories = b.get_categories();
		if let Some((i, mut row)) = categories.iter().enumerate().find(|(_, c)| c.name == name) {
			row.expanded = expanded;
			categories.set_row_data(i, row);
		}
	});
}

// ---------------------------------------------------------------- plugins

fn refresh_plugins() {
	spawn(frontend::plugins::list_plugins(), |plugins| {
		let Ok(mut plugins) = plugins else { return };
		plugins.sort_by_cached_key(|p| p.name.to_lowercase());
		let items: Vec<PluginItem> = plugins
			.into_iter()
			.map(|p| PluginItem {
				stream_deck: p.kind.stream_deck,
				opendeck: p.kind.opendeck,
				language: p.kind.code.language.into(),
				runtime: match p.kind.code.runtime {
					Runtime::Missing => PluginRuntime::Missing,
					Runtime::Native => PluginRuntime::Native,
					Runtime::Bundled(_) => PluginRuntime::Bundled,
					Runtime::External(_) => PluginRuntime::External,
					Runtime::Webview => PluginRuntime::Webview,
				},
				runtime_name: match p.kind.code.runtime {
					Runtime::Bundled(name) | Runtime::External(name) => name.into(),
					_ => "".into(),
				},
				wine: p.kind.wine,
				icon: icon_for(&p.icon),
				id: p.id.into(),
				name: p.name.into(),
				author: p.author.into(),
				version: p.version.into(),
				builtin: p.builtin,
				registered: p.registered,
				has_settings: p.has_settings_interface,
			})
			.collect();
		let installed: Vec<String> = items.iter().map(|p| p.id.to_string()).collect();
		backend(|b| {
			b.set_plugins(model(items));
			let catalogue = b.get_catalogue();
			for i in 0..catalogue.row_count() {
				if let Some(mut row) = catalogue.row_data(i) {
					row.installed = installed.iter().any(|id| id.trim_end_matches(".sdPlugin") == row.id.as_str());
					catalogue.set_row_data(i, row);
				}
			}
		});
	});
}

fn load_catalogue() {
	if STATE.with(|s| s.borrow().catalogue_loaded) {
		return;
	}
	STATE.with(|s| s.borrow_mut().catalogue_loaded = true);
	backend(|b| b.set_catalogue_loading(true));
	spawn(crate::catalogue::fetch(), |result| {
		backend(|b| b.set_catalogue_loading(false));
		match result {
			Ok(entries) => {
				let items: Vec<CatalogueItem> = entries
					.into_iter()
					.map(|e| CatalogueItem {
						id: e.id.into(),
						name: e.name.into(),
						author: e.author.into(),
						description: e.description.into(),
						repository: e.repository.into(),
						installed: false,
						source: e.source.into(),
					})
					.collect();
				backend(|b| b.set_catalogue(model(items)));
				refresh_plugins();
			}
			Err(error) => {
				STATE.with(|s| s.borrow_mut().catalogue_loaded = false);
				notice("Could not load the plugin catalogue".to_owned(), error.to_string());
			}
		}
	});
}

fn install(name: String, request: crate::catalogue::InstallRequest) {
	backend(|b| b.set_busy_message(format!("Installing {name}…").into()));
	spawn(crate::catalogue::install(request), move |result| {
		backend(|b| b.set_busy_message("".into()));
		match result {
			Ok(()) => notice(format!("{name} installed"), format!("{name} was installed.")),
			Err(error) => notice(format!("Could not install {name}"), error.to_string()),
		}
		refresh_plugins();
		refresh_categories();
	});
}

// ---------------------------------------------------------------- settings

fn refresh_settings() {
	spawn(frontend::settings::get_settings(), |s| {
		backend(|b| {
			let env_override = js_runtime::env_override();
			b.set_js_runtime_override(env_override.map_or("", JsRuntime::name).into());
			b.set_settings(SettingsData {
				language: s.language.into(),
				brightness: s.brightness as i32,
				sleep_timeout_minutes: s.sleep_timeout_minutes as i32,
				sleep_when_computer_locked: s.sleep_when_computer_locked,
				rotation: s.rotation as i32,
				background: s.background,
				autolaunch: s.autolaunch,
				updatecheck: s.updatecheck,
				statistics: s.statistics,
				separatewine: s.separatewine,
				developer: s.developer,
				disableelgato: s.disableelgato,
				js_runtime: s.js_runtime.id().into(),
			})
		});
	});
}

fn save_settings(data: SettingsData) {
	let mut settings = crate::store::get_settings().value;
	settings.language = data.language.into();
	settings.brightness = data.brightness.clamp(0, 100) as u8;
	settings.sleep_timeout_minutes = data.sleep_timeout_minutes.clamp(0, u16::MAX as i32) as u16;
	settings.sleep_when_computer_locked = data.sleep_when_computer_locked;
	settings.rotation = (data.rotation.rem_euclid(360)) as u16;
	settings.background = data.background;
	settings.autolaunch = data.autolaunch;
	settings.updatecheck = data.updatecheck;
	settings.statistics = data.statistics;
	settings.separatewine = data.separatewine;
	settings.developer = data.developer;
	settings.disableelgato = data.disableelgato;
	if let Some(runtime) = JsRuntime::from_id(data.js_runtime.as_str()) {
		settings.js_runtime = runtime;
	}
	run_task(async move { frontend::settings::set_settings(settings).await });
}

fn refresh_application_profiles() {
	spawn(frontend::get_application_profiles(), |profiles| {
		STATE.with(|s| s.borrow_mut().application_profiles = profiles);
		push_application_profiles();
	});
}

fn push_application_profiles() {
	let device = STATE.with(|s| s.borrow().device.clone()).unwrap_or_default();
	let mut rows: Vec<AppProfileRow> = STATE.with(|s| {
		s.borrow()
			.application_profiles
			.iter()
			.filter_map(|(app, devices)| {
				devices.get(&device).map(|profile| AppProfileRow {
					application: app.clone().into(),
					profile: profile.clone().into(),
				})
			})
			.collect()
	});
	rows.sort_by_cached_key(|r| (r.application != "opendeck_default", r.application.to_lowercase()));
	backend(|b| b.set_application_profiles(model(rows)));
}

fn save_application_profiles() {
	let value = STATE.with(|s| s.borrow().application_profiles.clone());
	push_application_profiles();
	run_task(async move { frontend::set_application_profiles(value).await });
}

// ---------------------------------------------------------------- wiring

fn wire(window: &MainWindow) {
	window
		.global::<Util>()
		.on_parse_color(|value| crate::render::parse_colour_rgba(&value).map(|(r, g, b, a)| slint::Color::from_argb_u8(a, r, g, b)).unwrap_or_default());

	window.global::<Util>().on_contains(|haystack, needle| haystack.to_lowercase().contains(&needle.to_lowercase()));

	let b = window.global::<Backend>();

	b.on_select_device(|index| {
		let devices = sorted_devices();
		let Some(device) = devices.get(index as usize) else { return };
		STATE.with(|s| {
			let mut s = s.borrow_mut();
			s.device = Some(device.id.clone());
			s.profile = None;
			s.slot = None;
			s.child = None;
		});
		backend(|b| b.set_current_device(index));
		refresh_profile();
		push_application_profiles();
	});

	b.on_select_profile(|id| {
		let Some(device) = STATE.with(|s| s.borrow().device.clone()) else { return };
		flush_pending_state();
		let id = id.to_string();
		spawn(frontend::profiles::set_selected_profile(device, id), |result| {
			if let Err(error) = result {
				notice("Could not switch profile".to_owned(), error.description);
			}
			refresh_profile();
		});
	});
	b.on_new_profile(|id| {
		let Some(device) = STATE.with(|s| s.borrow().device.clone()) else { return };
		let id = id.trim().trim_matches('/').to_string();
		if id.is_empty() {
			return;
		}
		spawn(frontend::profiles::set_selected_profile(device, id), |result| {
			if let Err(error) = result {
				notice("Could not create the profile".to_owned(), error.description);
			}
			refresh_profile();
		});
	});
	b.on_rename_profile(|old, new| {
		let Some(device) = STATE.with(|s| s.borrow().device.clone()) else { return };
		let (old, new) = (old.to_string(), new.trim().trim_matches('/').to_string());
		if new.is_empty() || crate::store::profiles::get_device_profiles(&device).unwrap_or_default().contains(&new) {
			notice("Could not rename the profile".to_owned(), format!("A profile named \"{new}\" already exists."));
			return;
		}
		STATE.with(|s| {
			for devices in s.borrow_mut().application_profiles.values_mut() {
				if devices.get(&device) == Some(&old) {
					devices.insert(device.clone(), new.clone());
				}
			}
		});
		save_application_profiles();
		spawn(frontend::profiles::rename_profile(device, old, new, false), |result| {
			if let Err(error) = result {
				notice("Could not rename the profile".to_owned(), error.description);
			}
			refresh_profile();
		});
	});
	b.on_duplicate_profile(|id| {
		let Some(device) = STATE.with(|s| s.borrow().device.clone()) else { return };
		let existing = crate::store::profiles::get_device_profiles(&device).unwrap_or_default();
		let id = id.to_string();
		let mut new = format!("{id} copy");
		let mut n = 1;
		while existing.contains(&new) {
			n += 1;
			new = format!("{id} copy {n}");
		}
		spawn(frontend::profiles::rename_profile(device, id, new, true), |result| {
			if let Err(error) = result {
				notice("Could not duplicate the profile".to_owned(), error.description);
			}
			refresh_profile();
		});
	});
	b.on_delete_profile(|id| {
		let Some(device) = STATE.with(|s| s.borrow().device.clone()) else { return };
		let id = id.to_string();
		STATE.with(|s| {
			for devices in s.borrow_mut().application_profiles.values_mut() {
				if devices.get(&device) == Some(&id) {
					devices.remove(&device);
				}
			}
		});
		save_application_profiles();
		spawn(frontend::profiles::delete_profile(device, id), |_| refresh_profile());
	});

	b.on_select_slot(|controller, position| select_slot(&controller, position));
	b.on_select_child(|context| {
		let Ok(context) = context.parse::<ActionContext>() else { return };
		STATE.with(|s| {
			let mut s = s.borrow_mut();
			s.child = Some(context);
			s.edited_state = 0;
		});
		rebuild_inspector();
	});
	b.on_press_slot(|controller, position| {
		let Some(context) = slot_context(&controller, position as u8) else { return };
		run_task(async move { frontend::instances::trigger_virtual_press(context).await });
	});
	b.on_clear_slot(|controller, position| {
		let Some(context) = slot_context(&controller, position as u8) else { return };
		let action_context = ActionContext::from_context(context.clone(), 0);
		spawn(frontend::instances::remove_instance(action_context), move |result| {
			if let Err(error) = result {
				notice("Could not remove the action".to_owned(), error.description);
			}
			reload_profile_then_select(Some(context));
		});
	});
	b.on_copy_slot(|controller, position| {
		let context = slot_context(&controller, position as u8);
		STATE.with(|s| s.borrow_mut().copied = context);
		backend(|b| b.set_has_copied(true));
	});
	b.on_paste_slot(|controller, position| {
		let Some(target) = slot_context(&controller, position as u8) else { return };
		let Some(source) = STATE.with(|s| s.borrow().copied.clone()) else { return };
		let target2 = target.clone();
		spawn(frontend::instances::move_instance(source, target, true), move |result| match result {
			Ok(_) => reload_profile_then_select(Some(target2)),
			Err(error) => notice("Could not paste the action".to_owned(), error.description),
		});
	});
	b.on_open_property_inspector(|| {
		let Some(instance) = inspected_instance() else { return };
		if let Err(error) = crate::webview_host::open_property_inspector(&instance) {
			notice("Could not open the action settings".to_owned(), error.to_string());
		}
	});
	b.on_set_state_index(|index| {
		STATE.with(|s| s.borrow_mut().edited_state = index.max(0) as usize);
		rebuild_inspector();
	});
	b.on_set_current_state(|index| {
		let Some(instance) = inspected_instance() else { return };
		let context = instance.context.clone();
		run_task(async move {
			let mut locks = crate::store::profiles::acquire_locks_mut().await;
			if let Some(instance) = crate::store::profiles::get_instance_mut(&context, &mut locks).await?
				&& (index as usize) < instance.states.len()
			{
				instance.current_state = index as u16;
			}
			crate::store::profiles::save_profile_now(&context.device, &mut locks).await?;
			frontend::instances::update_state(context, &mut locks).await?;
			Ok(())
		});
	});
	b.on_edit_state(|field, value| edit_state(&field, &value));
	b.on_choose_image(choose_image);
	b.on_reset_image(reset_image);
	b.on_set_child_delay(|index, delay| {
		let Some(slot) = STATE.with(|s| s.borrow().slot.clone()) else { return };
		let parent = ActionContext::from_context(slot, 0);
		// The first child has no delay before it: delay `i` belongs to child `i + 1`.
		let index = (index.max(1) - 1) as usize;
		spawn(frontend::instances::set_child_delay(parent, index, delay.max(0) as u64), |_| refresh_profile());
	});
	b.on_remove_child(|context| {
		let Ok(context) = context.parse::<ActionContext>() else { return };
		spawn(frontend::instances::remove_instance(context), |result| {
			if let Err(error) = result {
				notice("Could not remove the action".to_owned(), error.description);
			}
			refresh_profile();
		});
	});

	b.on_action_drag_data(|uuid| transfer(format!("opendeck-action:{uuid}")));
	b.on_slot_drag_data(|controller, position| transfer(format!("opendeck-slot:{controller}:{position}")));
	b.on_can_drop_on_slot(|data, controller, position| can_drop_on_slot(&data, &controller, position));
	b.on_drop_on_slot(|data, controller, position, copy| drop_on_slot(&data, &controller, position, copy));
	b.on_can_drop_on_parent(|data| matches!(dragged(&data), Some(Dragged::Action(a)) if a.supported_in_multi_actions && a.children_allowed()));
	b.on_drop_on_parent(|data| {
		let Some(slot) = STATE.with(|s| s.borrow().slot.clone()) else { return };
		drop_on_slot(&data, &slot.controller, slot.position as i32, false);
	});
	b.on_can_drop_file(|data| !plugin_files(&data).is_empty());
	b.on_drop_file(|data| {
		for path in plugin_files(&data) {
			let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
			install(name, crate::catalogue::InstallRequest::File(path));
		}
	});

	b.on_search_changed(|_| apply_search());
	b.on_toggle_category(|name| toggle_category(&name));

	b.on_refresh_plugins(refresh_plugins);
	b.on_load_catalogue(load_catalogue);
	b.on_install_plugin_file(|| {
		spawn(rfd::AsyncFileDialog::new().add_filter("Stream Deck plugin", &["streamDeckPlugin", "zip"]).pick_file(), |file| {
			let Some(file) = file else { return };
			let path = file.path().to_path_buf();
			let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
			install(name, crate::catalogue::InstallRequest::File(path));
		});
	});
	b.on_install_from_catalogue(|source, id| {
		let name = backend_catalogue_name(&id).unwrap_or_else(|| id.to_string());
		install(
			name,
			crate::catalogue::InstallRequest::Catalogue {
				source: source.to_string(),
				id: id.to_string(),
			},
		);
	});
	b.on_remove_plugin(|id| {
		let id = id.to_string();
		spawn(frontend::plugins::remove_plugin(id), |result| {
			if let Err(error) = result {
				notice("Could not remove the plugin".to_owned(), error.description);
			}
			refresh_plugins();
			refresh_categories();
			refresh_profile();
		});
	});
	b.on_reload_plugin(|id| {
		let id = id.to_string();
		spawn(frontend::plugins::reload_plugin(id), |_| refresh_plugins());
	});
	b.on_plugin_settings(|id| run_task(frontend::plugins::show_settings_interface(id.to_string())));

	b.on_set_settings(save_settings);
	b.on_set_application_profile(|app, profile| {
		let Some(device) = STATE.with(|s| s.borrow().device.clone()) else { return };
		STATE.with(|s| {
			s.borrow_mut().application_profiles.entry(app.to_string()).or_default().insert(device, profile.to_string());
		});
		save_application_profiles();
	});
	b.on_remove_application_profile(|app| {
		let Some(device) = STATE.with(|s| s.borrow().device.clone()) else { return };
		STATE.with(|s| {
			let mut s = s.borrow_mut();
			if let Some(devices) = s.application_profiles.get_mut(app.as_str()) {
				devices.remove(&device);
				if devices.is_empty() {
					s.application_profiles.remove(app.as_str());
				}
			}
		});
		save_application_profiles();
	});
	b.on_open_config_directory(|| run_task(async { frontend::settings::open_config_directory() }));
	b.on_open_log_directory(|| run_task(async { frontend::settings::open_log_directory() }));
	b.on_backup_config(|| {
		spawn(frontend::settings::backup_config_directory(), |result| match result {
			Ok(true) => notice("Backup complete".to_owned(), "Your configuration was saved.".to_owned()),
			Ok(false) => {}
			Err(error) => notice("Backup failed".to_owned(), error.description),
		});
	});
	b.on_restore_config(|| run_task(frontend::settings::restore_config_directory()));
	b.on_restart(|| {
		destroy_window();
		std::thread::spawn(|| crate::shared::restart());
	});
	b.on_open_url(|url| {
		let _ = open::that_detached(url.as_str());
	});
	b.on_notice_answered(|accepted| {
		backend(|b| {
			if accepted && b.get_notice_visible() && b.get_notice_bun_installer() {
				spawn(js_runtime::install_bun(), |result| match result {
					Ok(()) => notice("Bun is ready".to_owned(), "OpenDeck is starting installed plugins that were waiting for Bun.".to_owned()),
					Err(error) => notice("Could not install Bun".to_owned(), format!("{error:#}")),
				});
			}
			b.set_notice_visible(false);
		});
		slint::Timer::single_shot(Duration::from_millis(50), show_next_notice);
	});
}

fn backend_catalogue_name(id: &str) -> Option<String> {
	let mut name = None;
	backend(|b| {
		let catalogue = b.get_catalogue();
		name = catalogue.iter().find(|c| c.id == id).map(|c| c.name.to_string());
	});
	name
}
