use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context, bail};
use semver::Version;
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum JsRuntime {
	Bun,
	Node,
	#[default]
	#[serde(other)]
	Deno,
}

impl JsRuntime {
	pub fn name(self) -> &'static str {
		match self {
			Self::Bun => "Bun",
			Self::Node => "Node.js",
			Self::Deno => "Deno",
		}
	}

	pub fn id(self) -> &'static str {
		match self {
			Self::Bun => "bun",
			Self::Node => "node",
			Self::Deno => "deno",
		}
	}

	pub fn from_id(value: &str) -> Option<Self> {
		[Self::Deno, Self::Bun, Self::Node].into_iter().find(|runtime| value.trim().eq_ignore_ascii_case(runtime.id()))
	}

	fn minimum(self) -> Version {
		match self {
			Self::Bun => Version::new(1, 1, 0),
			Self::Node => Version::new(20, 0, 0),
			Self::Deno => Version::new(2, 9, 0),
		}
	}

	pub async fn plugin_command(self, entry: &Path, retry_path: Option<&Path>) -> anyhow::Result<Command> {
		let executable = match self {
			Self::Node => {
				let executable = OsStr::new(self.id());
				require_version(self, executable).await?;
				executable.to_owned()
			}
			Self::Deno => match find_runtime(self).await {
				Ok(executable) => executable,
				Err(error) => {
					if !RUNTIME_NOTICE_SHOWN.swap(true, Ordering::Relaxed) {
						crate::gui::deno_required();
					}
					return Err(error);
				}
			},
			Self::Bun => {
				// Serialize probing and draining the retry set so an install cannot miss a waiting plugin.
				let mut waiting = WAITING_FOR_BUN.lock().await;
				match find_runtime(self).await {
					Ok(executable) => {
						if let Some(path) = retry_path {
							waiting.remove(path);
						}
						executable
					}
					Err(error) => {
						if let Some(path) = retry_path {
							waiting.insert(path.to_owned());
						}
						if !RUNTIME_NOTICE_SHOWN.swap(true, Ordering::Relaxed) {
							crate::gui::bun_required();
						}
						return Err(error);
					}
				}
			}
		};

		let mut command = host_command(&executable);
		match self {
			Self::Node => {}
			Self::Deno => {
				// Match the permissions of existing Node.js and Bun plugins, using their packaged dependencies.
				command.args(["run", "--allow-all", "--no-config", "--no-lock", "--cached-only", "--node-modules-dir=manual", "--unstable-detect-cjs"]);
			}
			Self::Bun => {
				command.args(["run", "--no-install"]);
			}
		}
		command.arg(entry);
		Ok(command)
	}
}

pub fn env_override() -> Option<JsRuntime> {
	std::env::var("OPENDECK_JS_RUNTIME").ok().as_deref().and_then(JsRuntime::from_id)
}

pub static SELECTED_RUNTIME: LazyLock<JsRuntime> = LazyLock::new(|| env_override().unwrap_or_else(|| crate::store::get_settings().value.js_runtime));
static RUNTIME_NOTICE_SHOWN: AtomicBool = AtomicBool::new(false);
static WAITING_FOR_BUN: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

fn host_command(executable: &OsStr) -> Command {
	let command = if crate::shared::is_flatpak() {
		let mut command = Command::new("flatpak-spawn");
		command.arg("--host").arg(executable);
		command
	} else {
		Command::new(executable)
	};
	#[cfg(windows)]
	let command = {
		use std::os::windows::process::CommandExt;
		let mut command = command;
		command.creation_flags(0x08000000); // CREATE_NO_WINDOW
		command
	};
	command
}

async fn find_runtime(runtime: JsRuntime) -> anyhow::Result<OsString> {
	let name = runtime.id();
	let executable = OsStr::new(name);
	let path_error = match require_version(runtime, executable).await {
		Ok(()) => return Ok(executable.to_owned()),
		Err(error) => error,
	};

	let Some(home) = dirs::home_dir() else { return Err(path_error) };
	let fallback = home.join(format!(".{name}")).join("bin").join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
	if !crate::shared::is_flatpak() && !fallback.is_file() {
		return Err(path_error);
	}
	require_version(runtime, fallback.as_os_str()).await.with_context(|| format!("{path_error:#} (PATH lookup)"))?;
	Ok(fallback.into_os_string())
}

fn parse_version(runtime: JsRuntime, output: &[u8]) -> anyhow::Result<Version> {
	let value = std::str::from_utf8(output)?.trim();
	let value = if runtime == JsRuntime::Deno {
		value
			.strip_prefix("deno ")
			.and_then(|value| value.split_ascii_whitespace().next())
			.context("expected Deno version banner")?
	} else {
		value
	};
	Ok(Version::parse(value.strip_prefix('v').unwrap_or(value))?)
}

fn check_version(runtime: JsRuntime, output: &[u8]) -> anyhow::Result<()> {
	let version = parse_version(runtime, output).context("invalid runtime version output")?;
	if version < runtime.minimum() {
		bail!("found version {version}");
	}
	Ok(())
}

async fn require_version(runtime: JsRuntime, executable: &OsStr) -> anyhow::Result<()> {
	let probe = async {
		let mut command = tokio::process::Command::from(host_command(executable));
		let output = tokio::time::timeout(Duration::from_secs(5), command.kill_on_drop(true).stdin(Stdio::null()).arg("--version").output())
			.await
			.context("runtime version check timed out")??;
		if !output.status.success() {
			bail!("version check failed ({}): {}", output.status, String::from_utf8_lossy(&output.stderr).trim());
		}
		check_version(runtime, &output.stdout)
	};
	probe.await.with_context(|| format!("{} {} or later is required", runtime.name(), runtime.minimum()))
}

/// Run only from the confirmation callback. The official installer uses the current user's account.
pub async fn install_bun() -> anyhow::Result<()> {
	#[cfg(windows)]
	let command = {
		let mut command = host_command(OsStr::new("powershell.exe"));
		command.args(["-NoProfile", "-NonInteractive", "-Command", "$ErrorActionPreference = 'Stop'; irm https://bun.sh/install.ps1 | iex"]);
		command
	};
	#[cfg(unix)]
	let command = {
		let mut command = host_command(OsStr::new("bash"));
		command.args(["-o", "pipefail", "-c", "curl -fsSL https://bun.sh/install | bash"]);
		command
	};

	let output = tokio::process::Command::from(command)
		.kill_on_drop(true)
		.stdin(Stdio::null())
		.output()
		.await
		.context("could not launch the Bun installer")?;
	if !output.status.success() {
		bail!(
			"Bun installer exited with {}.\n{}\n{}",
			output.status,
			String::from_utf8_lossy(&output.stdout).trim(),
			String::from_utf8_lossy(&output.stderr).trim()
		);
	}

	let waiting = {
		let mut waiting = WAITING_FOR_BUN.lock().await;
		find_runtime(JsRuntime::Bun).await.context("Bun is still unavailable after running the installer")?;
		std::mem::take(&mut *waiting)
	};
	for path in waiting {
		if path.is_dir() {
			super::initialise_installed_plugin(path).await;
		}
	}
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn checks_numeric_versions_and_rejects_invalid_output() {
		assert!(check_version(JsRuntime::Node, b"v9.11.2\r\n").is_err());
		assert!(check_version(JsRuntime::Node, b"v20.0.0\r\n").is_ok());
		assert!(check_version(JsRuntime::Bun, b"1.0.99").is_err());
		assert!(check_version(JsRuntime::Bun, b"1.1.0-canary.1").is_err());
		assert!(check_version(JsRuntime::Bun, b"1.10.0\n").is_ok());
		assert!(check_version(JsRuntime::Bun, b"\xff").is_err());
		assert!(check_version(JsRuntime::Deno, b"deno 2.9.9 (stable, release, x86_64-pc-windows-msvc)\r\nv8 15.8\r\n").is_ok());
		assert!(check_version(JsRuntime::Deno, b"deno 1.40.1 (release)\n").is_err());
		assert!(check_version(JsRuntime::Deno, b"bun 2.9.9\n").is_err());
	}
}
