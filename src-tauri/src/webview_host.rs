//! Web content (HTML plugins and property inspectors) runs in a separate helper process, `opendeck-webview`,
//! so the main process never loads a browser engine. The helper exists only while something needs it.

use std::path::PathBuf;
use std::process::Command;

const HELPER: &str = if cfg!(windows) { "opendeck-webview.exe" } else { "opendeck-webview" };

pub fn helper_path() -> Result<PathBuf, anyhow::Error> {
	let exe = std::env::current_exe()?;
	let path = exe.parent().ok_or_else(|| anyhow::anyhow!("no executable directory"))?.join(HELPER);
	if path.exists() {
		Ok(path)
	} else {
		Err(anyhow::anyhow!("the web content helper ({}) is missing", path.display()))
	}
}

/// A hidden window that runs an HTML plugin. With `debug` the window and its developer tools are shown.
pub fn plugin_command(title: &str, url: &str, init_script: &str, debug: bool) -> Result<Command, anyhow::Error> {
	let mut command = Command::new(helper_path()?);
	command.args(["plugin", "--title", title, "--url", url, "--eval", init_script]);
	// The helper exits when this pipe closes, so it never outlives OpenDeck.
	command.stdin(std::process::Stdio::piped());
	if debug {
		command.arg("--debug");
	}
	Ok(command)
}

static PROPERTY_INSPECTORS: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<crate::shared::ActionContext, std::process::Child>>> =
	std::sync::LazyLock::new(Default::default);

fn webserver_url(path: &str) -> String {
	let path = path.replace(std::path::MAIN_SEPARATOR, "/");
	let encoded: Vec<String> = path.split('/').map(|s| urlencoding::encode(s).into_owned()).collect();
	format!("http://127.0.0.1:{}/{}", *crate::plugins::PORT_BASE + 2, encoded.join("/").trim_start_matches('/'))
}

/// Opens the property inspector of an instance in its own window. An inspector that is already open is
/// closed and opened again, which brings it to the front.
pub fn open_property_inspector(instance: &crate::shared::ActionInstance) -> Result<(), anyhow::Error> {
	let helper = helper_path()?;
	let context = instance.context.clone();
	close_property_inspector(&context);

	let device = crate::shared::DEVICES.get(&context.device).map(|d| d.clone());
	let coordinates = match (context.controller.as_str(), &device) {
		("Encoder", _) | (_, None) => serde_json::json!({ "row": 0, "column": context.position }),
		(_, Some(device)) => serde_json::json!({ "row": context.position / device.columns.max(1), "column": context.position % device.columns.max(1) }),
	};
	let action_info = serde_json::json!({
		"action": instance.action.uuid,
		"context": context.to_string(),
		"device": context.device,
		"payload": {
			"settings": instance.settings,
			"coordinates": coordinates,
			"controller": context.controller,
			"state": instance.current_state,
			"isInMultiAction": context.index != 0,
		},
	});
	let manifest = crate::plugins::manifest::read_manifest(&crate::shared::config_dir().join("plugins").join(&instance.action.plugin))?;
	let info = crate::runtime().block_on(crate::plugins::info_param::make_info(instance.action.plugin.clone(), manifest.version, false));
	let script = format!(
		r#"(() => {{
			const opendeckInit = () => {{
				try {{
					if (document.readyState !== "complete") throw new Error("not ready");
					const args = [{port}, {context}, "registerPropertyInspector", {info}, {action_info}];
					if (typeof connectOpenActionSocket === "function") connectOpenActionSocket(...args);
					else connectElgatoStreamDeckSocket(...args);
				}} catch (e) {{
					setTimeout(opendeckInit, 10);
				}}
			}};
			opendeckInit();
		}})();"#,
		port = *crate::plugins::PORT_BASE,
		context = serde_json::to_string(&context.to_string())?,
		info = serde_json::to_string(&serde_json::to_string(&info)?)?,
		action_info = serde_json::to_string(&action_info.to_string())?,
	);

	let child = Command::new(helper)
		.args(["inspector", "--title", &format!("{} — {}", instance.action.name, crate::shared::PRODUCT_NAME), "--url"])
		.arg(webserver_url(&instance.action.property_inspector))
		.args(["--eval", &script])
		.stdin(std::process::Stdio::piped())
		.spawn()?;
	PROPERTY_INSPECTORS.lock().unwrap().insert(context.clone(), child);

	crate::runtime().spawn(async move {
		let _ = crate::events::outbound::property_inspector::property_inspector_did_appear(context.clone(), "propertyInspectorDidAppear").await;
		// Report the disappearance once the window is closed.
		loop {
			tokio::time::sleep(std::time::Duration::from_millis(500)).await;
			let exited = match PROPERTY_INSPECTORS.lock().unwrap().get_mut(&context) {
				Some(child) => !matches!(child.try_wait(), Ok(None)),
				None => true,
			};
			if exited {
				PROPERTY_INSPECTORS.lock().unwrap().remove(&context);
				let _ = crate::events::outbound::property_inspector::property_inspector_did_appear(context, "propertyInspectorDidDisappear").await;
				break;
			}
		}
	});
	Ok(())
}

pub fn close_property_inspector(context: &crate::shared::ActionContext) {
	if let Some(mut child) = PROPERTY_INSPECTORS.lock().unwrap().remove(context) {
		let _ = child.kill();
		let _ = child.wait();
	}
}

/// Closes the property inspectors of an instance that is going away (and of its children, for a parent).
pub fn close_property_inspectors_of(context: &crate::shared::ActionContext) {
	let slot: crate::shared::Context = context.into();
	let matching: Vec<_> = PROPERTY_INSPECTORS
		.lock()
		.unwrap()
		.keys()
		.filter(|c| *c == context || (context.index == 0 && crate::shared::Context::from(*c) == slot))
		.cloned()
		.collect();
	for c in matching {
		close_property_inspector(&c);
	}
}

/// Closes every open property inspector (the main window went away).
pub fn close_all_property_inspectors() {
	let children: Vec<_> = PROPERTY_INSPECTORS.lock().unwrap().drain().collect();
	for (_, mut child) in children {
		let _ = child.kill();
		let _ = child.wait();
	}
}
