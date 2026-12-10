//! Anonymous usage statistics, sent to the same Aptabase instance (and in the same format) as the Tauri
//! plugin used. Nothing is queued or sent while statistics are disabled in the settings.

use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

const APP_KEY: &str = "A-SH-3841489320";
const URL: &str = "https://aptabase.amankhanna.me/api/v0/events";

static QUEUE: Mutex<Vec<Value>> = Mutex::new(Vec::new());
static ENABLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

static SESSION_ID: LazyLock<String> = LazyLock::new(|| {
	let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
	(now.as_secs() * 100_000_000 + (now.subsec_nanos() as u64 % 100_000_000)).to_string()
});

static SYSTEM_PROPS: LazyLock<Value> = LazyLock::new(|| {
	let info = os_info::get();
	let os_name = match info.os_type() {
		os_info::Type::Macos => "macOS".to_owned(),
		os_info::Type::Windows => "Windows".to_owned(),
		_ if std::env::var("container").is_ok() => "Flatpak".to_owned(),
		other => other.to_string(),
	};
	json!({
		"isDebug": cfg!(debug_assertions),
		"osName": os_name,
		"osVersion": info.version().to_string(),
		"locale": sys_locale::get_locale().unwrap_or_default(),
		"engineName": "Slint",
		"engineVersion": "",
		"appVersion": crate::built_info::PKG_VERSION,
		"sdkVersion": concat!("opendeck-telemetry@", env!("CARGO_PKG_VERSION")),
	})
});

/// Telemetry is dormant in this fork: nothing is queued or sent, whatever the setting says. The code is kept
/// so it can be pointed at a server of our own later.
const ACTIVE: bool = false;

/// Starts sending queued events periodically, if statistics are enabled.
pub fn init(enabled: bool) {
	let enabled = ACTIVE && enabled;
	ENABLED.store(enabled, std::sync::atomic::Ordering::Relaxed);
	if !enabled {
		return;
	}
	tokio::spawn(async {
		loop {
			tokio::time::sleep(Duration::from_secs(60)).await;
			flush().await;
		}
	});
}

pub fn track_event(name: &str, props: Option<Value>) {
	if !ENABLED.load(std::sync::atomic::Ordering::Relaxed) {
		return;
	}
	let event = json!({
		"timestamp": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
		"sessionId": *SESSION_ID,
		"eventName": name,
		"systemProps": *SYSTEM_PROPS,
		"props": props,
	});
	if let Ok(mut queue) = QUEUE.lock() {
		queue.push(event);
	}
}

pub async fn flush() {
	let events: Vec<Value> = match QUEUE.lock() {
		Ok(mut queue) => std::mem::take(&mut *queue),
		Err(_) => return,
	};
	if events.is_empty() {
		return;
	}
	let client = reqwest::Client::new();
	for chunk in events.chunks(25) {
		let result = client
			.post(URL)
			.header("App-Key", APP_KEY)
			.timeout(Duration::from_secs(10))
			.json(&chunk)
			.send()
			.await;
		if let Err(error) = result {
			log::debug!("Failed to send statistics: {error}");
		}
	}
}
