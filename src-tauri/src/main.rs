// Prevents additional console window on Windows in release.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod application_watcher;
mod autostart;
mod catalogue;
mod deep_link;
mod device_sleep;
mod display;
mod elgato;
mod encoder_layouts;
mod events;
mod gui;
mod logger;
mod plugins;
mod power_events;
mod render;
mod shared;
mod single_instance;
mod store;
mod telemetry;
mod ui;
mod webview_host;
mod zip_extract;

mod built_info {
	include!(concat!(env!("OUT_DIR"), "/built.rs"));
}

use events::frontend;
use shared::PRODUCT_NAME;

use std::cmp::Ordering;
use std::sync::OnceLock;
use std::time::Duration;

const SAVE_PROBE: Duration = Duration::from_secs(30);

static RUNTIME: OnceLock<tokio::runtime::Handle> = OnceLock::new();

/// The Tokio runtime the backend runs on. The main thread runs the UI event loop instead.
pub fn runtime() -> &'static tokio::runtime::Handle {
	RUNTIME.get().expect("runtime not started")
}

fn main() {
	log_panics::init();
	let _ = fix_path_env::fix();

	let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("failed to start Tokio runtime");
	let _ = RUNTIME.set(rt.handle().clone());
	let _guard = rt.enter();

	if !single_instance::acquire(|args| {
		runtime().spawn(handle_args(args));
	}) {
		return;
	}

	logger::init();
	log::info!("Starting {PRODUCT_NAME} v{} ({})", built_info::PKG_VERSION, built_info::TARGET);

	let start_hidden = std::env::args().any(|v| v == "--hide");

	if let Some(old) = dirs::config_dir().map(|d| d.join("com.amansprojects.opendeck"))
		&& old.exists()
	{
		let _ = std::fs::rename(old, shared::config_dir());
	}

	if !check_version() {
		gui::run_fatal_notice();
		return;
	}

	let statistics = store::get_settings().value.statistics;
	telemetry::init(statistics);
	telemetry::track_event("app_started", None);

	rt.spawn(async {
		loop {
			elgato::initialise_devices().await;
			tokio::time::sleep(Duration::from_secs(10)).await;
		}
	});

	rt.spawn(async {
		loop {
			tokio::time::sleep(SAVE_PROBE).await;
			if let Err(error) = store::profiles::flush_stale_profiles().await {
				log::error!("Failed to flush stale profiles: {error}");
			}
		}
	});

	plugins::initialise_plugins();
	application_watcher::init_application_watcher();
	device_sleep::init_device_sleep();
	power_events::init_power_events();

	#[cfg(any(target_os = "linux", all(debug_assertions, windows)))]
	deep_link::register_all();

	if store::get_settings().value.updatecheck {
		rt.spawn(async {
			if let Err(error) = check_for_update().await {
				log::warn!("Failed to check for updates: {error}");
			}
		});
	}

	gui::run(start_hidden);
	exit(0);
}

/// Compares this version with the one that last wrote the configuration. Returns `false` if a newer
/// version wrote it (this one must not touch it); queues the install / update notice otherwise.
fn check_version() -> bool {
	let mut settings = store::get_settings();
	let Ok(current_version) = semver::Version::parse(built_info::PKG_VERSION) else { return true };
	let Ok(settings_version) = semver::Version::parse(&settings.value.version) else { return true };
	match (current_version.major, current_version.minor).cmp(&(settings_version.major, settings_version.minor)) {
		Ordering::Less => {
			gui::notice(
				format!("{PRODUCT_NAME} upgrade required"),
				format!(
					"A newer version of {PRODUCT_NAME} created configuration files on this device. This version is v{}; please upgrade to v{} or newer.",
					built_info::PKG_VERSION,
					settings.value.version
				),
			);
			return false;
		}
		Ordering::Greater => {
			let old_version = settings.value.version.clone();
			settings.value.version = built_info::PKG_VERSION.to_owned();
			if old_version == "0.0.0" {
				settings.value.statistics = false;
				gui::notice(
					format!("{PRODUCT_NAME} has successfully been installed"),
					format!(
						"Thanks for installing {PRODUCT_NAME}!\nIf you have any issues, please reach out on any of the support channels listed on GitHub.\n\nSome minimal statistics (such as operating system and plugins installed) will be collected from the next time the app starts.\nIf you do not wish to support development in this way, please disable statistics in the settings."
					),
				);
			} else {
				gui::notice(
					format!("{PRODUCT_NAME} has successfully been updated"),
					format!(
						"{PRODUCT_NAME} has been updated to v{}!\nEvery update brings features, bug fixes, and other improvements.\n\nIf you would like to support development, you can donate on GitHub Sponsors, Ko-fi or Liberapay.",
						built_info::PKG_VERSION
					),
				);
			}
			if let Err(error) = settings.save() {
				log::error!("Failed to save settings: {error}");
			}
		}
		Ordering::Equal => {}
	}
	true
}

/// The repository whose releases this build follows.
const RELEASES_URL: &str = "https://api.github.com/repos/NoriTheAussiepoo/opendeck-slint/releases/latest";

async fn check_for_update() -> Result<(), anyhow::Error> {
	let res = reqwest::Client::new()
		.get(RELEASES_URL)
		.header("Accept", "application/vnd.github+json")
		.header("User-Agent", "OpenDeck")
		.send()
		.await?
		.json::<serde_json::Value>()
		.await?;
	let Some(tag_name) = res.get("tag_name").and_then(|t| t.as_str()) else { return Ok(()) };
	if semver::Version::parse(built_info::PKG_VERSION)? < semver::Version::parse(tag_name.trim_start_matches('v'))? {
		gui::notice(
			format!("{PRODUCT_NAME} update available"),
			format!(
				"A new version of {PRODUCT_NAME}, {tag_name}, is available.\nUpdate description:\n\n{}",
				res.get("body").and_then(|v| v.as_str()).unwrap_or("No description").trim()
			),
		);
	}
	Ok(())
}

/// Handles the arguments of a later launch (deep links and command-line requests).
async fn handle_args(args: Vec<String>) {
	let flag = |name: &str| args.iter().position(|x| x.to_lowercase().trim() == name).and_then(|pos| args.get(pos + 1).cloned());

	if let Some(pos) = args.iter().position(|x| x.starts_with("openaction://") || x.starts_with("streamdeck://"))
		&& let Ok(url) = reqwest::Url::parse(&args[pos])
		&& let Some(mut path) = url.path_segments()
	{
		if url.host_str() == Some("plugins")
			&& path.next() == Some("message")
			&& let Some(plugin_id) = path.next()
		{
			if !url.query_pairs().any(|(k, v)| k == url.scheme() && v == "hidden") {
				ui::emit(ui::UiEvent::ShowWindow);
			}
			let plugin_id = if url.scheme() == "streamdeck" { format!("{plugin_id}.sdPlugin") } else { plugin_id.to_owned() };
			if let Err(error) = events::outbound::deep_link::did_receive_deep_link(&plugin_id, args[pos].clone()).await {
				log::error!("Failed to process deep link for plugin {plugin_id}: {error}");
			}
		}
	} else if let Some(plugin_id) = flag("--reload-plugin") {
		frontend::plugins::reload_plugin(plugin_id).await;
	} else if let Some(device_id) = flag("--sleep-device") {
		if let Err(error) = device_sleep::sleep_device(device_id).await {
			log::error!("Failed to sleep device: {error}");
		}
	} else if let Some(device_id) = flag("--wake-device") {
		if let Err(error) = device_sleep::wake_device(&device_id).await {
			log::error!("Failed to wake device: {error}");
		}
	} else if let Some(message) = flag("--process-message") {
		events::inbound::process_incoming_message(Ok(tokio_tungstenite::tungstenite::Message::Text(message.into())), "", true).await;
	} else {
		ui::emit(ui::UiEvent::ShowWindow);
	}
}

/// Shuts down cleanly (blank the devices, stop plugins, save profiles, send statistics) and exits.
pub fn exit(code: i32) -> ! {
	let shutdown = async {
		let device_ids = shared::DEVICES.iter().filter(|entry| !entry.id.starts_with("sd-")).map(|entry| entry.id.clone()).collect::<Vec<_>>();
		for id in device_ids {
			let _ = events::outbound::devices::clear_screen(id).await;
		}

		#[cfg(windows)]
		{
			tokio::time::sleep(Duration::from_millis(750)).await;
			plugins::deactivate_plugins().await;
		}

		match store::profiles::flush_stale_profiles().await {
			Ok(_) => log::info!("Successfully flushed all stale profiles on exit"),
			Err(error) => log::error!("Failed to flush stale profiles on exit: {error}"),
		}

		elgato::reset_devices().await;
		let _ = tokio::time::timeout(Duration::from_secs(3), telemetry::flush()).await;
	};

	// Called from the UI thread or from a runtime task: run the shutdown on the runtime's workers and wait.
	let (tx, rx) = std::sync::mpsc::channel();
	runtime().spawn(async move {
		shutdown.await;
		let _ = tx.send(());
	});
	let _ = rx.recv_timeout(Duration::from_secs(10));
	log::logger().flush();
	std::process::exit(code)
}
