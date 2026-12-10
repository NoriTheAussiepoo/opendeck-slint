//! `opendeck-webview`: shows one web page for OpenDeck, so that the main process never loads a browser engine.
//!
//! Usage: `opendeck-webview <plugin|inspector> --title <title> --url <url> [--eval <script>] [--debug]`
//!
//! - `plugin` runs an HTML plugin in a hidden window (shown with developer tools when `--debug` is given).
//! - `inspector` shows an action's property inspector.
//!
//! The helper exits when its standard input closes, i.e. when OpenDeck stops it or exits itself.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::io::Read;
use std::time::Duration;

use base64::Engine;
use serde::Deserialize;
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::window::{Icon, Theme, WindowBuilder};
use wry::{NewWindowResponse, WebContext, WebViewBuilder};

const SHIM: &str = include_str!("shim.js");

enum UserEvent {
	Eval(String),
	Exit,
}

#[derive(PartialEq)]
enum Mode {
	Plugin,
	Inspector,
}

struct Args {
	mode: Mode,
	title: String,
	url: String,
	eval: String,
	debug: bool,
}

fn parse_args() -> Result<Args, String> {
	let mut args = std::env::args().skip(1);
	let mode = match args.next().as_deref() {
		Some("plugin") => Mode::Plugin,
		Some("inspector") => Mode::Inspector,
		other => return Err(format!("unknown mode {other:?}")),
	};
	let mut parsed = Args {
		mode,
		title: "OpenDeck".to_owned(),
		url: String::new(),
		eval: String::new(),
		debug: false,
	};
	while let Some(arg) = args.next() {
		match arg.as_str() {
			"--title" => parsed.title = args.next().ok_or("--title needs a value")?,
			"--url" => parsed.url = args.next().ok_or("--url needs a value")?,
			"--eval" => parsed.eval = args.next().ok_or("--eval needs a value")?,
			"--debug" => parsed.debug = true,
			other => return Err(format!("unknown argument {other}")),
		}
	}
	if parsed.url.is_empty() {
		return Err("--url is required".to_owned());
	}
	Ok(parsed)
}

fn icon() -> Option<Icon> {
	let image = image::load_from_memory(include_bytes!("../../ui/app-icon.png")).ok()?.to_rgba8();
	let (width, height) = image.dimensions();
	Icon::from_rgba(image.into_raw(), width, height).ok()
}

/// Only web pages are opened in the browser, never local files or other schemes.
fn open_externally(url: &str) {
	if url.starts_with("https://") || url.starts_with("http://") {
		let _ = open::that_detached(url);
	}
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum Message {
	OpenUrl {
		url: String,
	},
	Fetch {
		id: u64,
		url: String,
		method: String,
		headers: Vec<(String, String)>,
		body: String,
	},
}

/// Performs a request for the page and returns the script that hands the result back to it.
fn fetch(agent: &ureq::Agent, id: u64, url: String, method: String, headers: Vec<(String, String)>, body: String) -> String {
	let result = (|| -> Result<serde_json::Value, Box<dyn std::error::Error>> {
		let engine = base64::engine::general_purpose::STANDARD;
		let mut request = ureq::http::Request::builder().method(method.as_str()).uri(url.as_str());
		for (name, value) in &headers {
			request = request.header(name, value);
		}
		let request = request.body(engine.decode(body)?)?;
		let response = agent.run(request)?;
		let final_url = ureq::ResponseExt::get_uri(&response).to_string();
		let (parts, body) = response.into_parts();
		let bytes = body.into_with_config().limit(64 * 1024 * 1024).read_to_vec()?;
		let headers: Vec<(String, String)> = parts
			.headers
			.iter()
			.filter_map(|(name, value)| Some((name.to_string(), value.to_str().ok()?.to_owned())))
			// The body has already been decompressed.
			.filter(|(name, _)| !name.eq_ignore_ascii_case("content-encoding") && !name.eq_ignore_ascii_case("content-length"))
			.collect();
		Ok(serde_json::json!({
			"status": parts.status.as_u16(),
			"statusText": parts.status.canonical_reason().unwrap_or(""),
			"headers": headers,
			"url": final_url,
			"body": engine.encode(bytes),
		}))
	})()
	.unwrap_or_else(|error| serde_json::json!({ "error": error.to_string() }));
	format!("window.__opendeckFetchResult({id}, {result});")
}

fn handle_message(message: &str, agent: &ureq::Agent, proxy: &EventLoopProxy<UserEvent>) {
	let Ok(message) = serde_json::from_str::<Message>(message) else { return };
	match message {
		Message::OpenUrl { url } => open_externally(&url),
		Message::Fetch { id, url, method, headers, body } => {
			let (agent, proxy) = (agent.clone(), proxy.clone());
			std::thread::spawn(move || {
				let script = fetch(&agent, id, url, method, headers, body);
				let _ = proxy.send_event(UserEvent::Eval(script));
			});
		}
	}
}

fn main() {
	let args = match parse_args() {
		Ok(args) => args,
		Err(error) => {
			eprintln!("opendeck-webview: {error}");
			std::process::exit(2);
		}
	};

	let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
	let proxy = event_loop.create_proxy();

	// OpenDeck holds our standard input open for as long as it wants us running.
	{
		let proxy = proxy.clone();
		std::thread::spawn(move || {
			let mut buffer = [0u8; 64];
			while matches!(std::io::stdin().read(&mut buffer), Ok(n) if n > 0) {}
			let _ = proxy.send_event(UserEvent::Exit);
		});
	}

	let inspector = args.mode == Mode::Inspector;
	let window = WindowBuilder::new()
		.with_title(&args.title)
		.with_window_icon(icon())
		.with_theme(Some(Theme::Dark))
		.with_inner_size(LogicalSize::new(520.0, 680.0))
		.with_min_inner_size(LogicalSize::new(320.0, 240.0))
		.with_visible(inspector || args.debug)
		.build(&event_loop)
		.expect("failed to create the window");

	let data_dir = dirs::data_local_dir().map(|d| d.join("opendeck").join("webview"));
	let mut context = WebContext::new(data_dir);

	let agent: ureq::Agent = ureq::Agent::config_builder()
		.http_status_as_error(false)
		.timeout_global(Some(Duration::from_secs(60)))
		.user_agent("OpenDeck")
		.build()
		.into();

	let origin = args.url.split('/').take(3).collect::<Vec<_>>().join("/");
	let ipc_proxy = proxy.clone();
	let builder = WebViewBuilder::new_with_web_context(&mut context)
		.with_url(&args.url)
		.with_background_color((30, 30, 30, 255))
		.with_devtools(args.debug)
		.with_initialization_script(SHIM)
		.with_initialization_script(format!("if (window === window.top) {{\n{}\n}}", args.eval))
		.with_ipc_handler(move |request| handle_message(request.body(), &agent, &ipc_proxy))
		// Links that leave OpenDeck's webserver open in the browser instead of replacing the page.
		.with_navigation_handler(move |url| {
			if url.starts_with(&origin) || url.starts_with("about:") || url.starts_with("data:") || url.starts_with("blob:") {
				true
			} else {
				open_externally(&url);
				false
			}
		})
		.with_new_window_req_handler(|url, _| {
			open_externally(&url);
			NewWindowResponse::Deny
		});

	#[cfg(not(target_os = "linux"))]
	let webview = builder.build(&window);
	#[cfg(target_os = "linux")]
	let webview = {
		use tao::platform::unix::WindowExtUnix;
		use wry::WebViewBuilderExtUnix;
		builder.build_gtk(window.default_vbox().expect("no GTK container"))
	};
	let webview = webview.expect("failed to create the web view");
	if args.debug {
		webview.open_devtools();
	}

	event_loop.run(move |event, _, control_flow| {
		*control_flow = ControlFlow::Wait;
		match event {
			Event::UserEvent(UserEvent::Eval(script)) => {
				let _ = webview.evaluate_script(&script);
			}
			Event::UserEvent(UserEvent::Exit) => *control_flow = ControlFlow::Exit,
			Event::WindowEvent {
				event: WindowEvent::CloseRequested, ..
			} => {
				if inspector {
					*control_flow = ControlFlow::Exit;
				} else {
					// A plugin keeps running; only its debugging window goes away.
					window.set_visible(false);
				}
			}
			_ => {}
		}
	});
}
