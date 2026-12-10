//! Start OpenDeck (hidden, in the tray) when the user logs in.

#[cfg(windows)]
// Only release builds register themselves to start at login.
#[cfg_attr(debug_assertions, allow(dead_code))]
pub fn set(enabled: bool) -> Result<(), anyhow::Error> {
	use winreg::{RegKey, enums::HKEY_CURRENT_USER};
	let (key, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(r"Software\Microsoft\Windows\CurrentVersion\Run")?;
	let name = crate::shared::PRODUCT_NAME;
	if enabled {
		let exe = std::env::current_exe()?;
		key.set_value(name, &format!("\"{}\" --hide", exe.display()))?;
	} else if key.get_raw_value(name).is_ok() {
		key.delete_value(name)?;
	}
	Ok(())
}

#[cfg(target_os = "linux")]
pub fn set(enabled: bool) -> Result<(), anyhow::Error> {
	let dir = dirs::config_dir().ok_or_else(|| anyhow::anyhow!("no configuration directory"))?.join("autostart");
	let path = dir.join(format!("{}.desktop", crate::shared::PRODUCT_NAME));
	if enabled {
		std::fs::create_dir_all(&dir)?;
		let exec = if crate::shared::is_flatpak() {
			"flatpak run me.amankhanna.opendeck --hide".to_owned()
		} else {
			format!("\"{}\" --hide", std::env::current_exe()?.display())
		};
		std::fs::write(
			path,
			format!(
				"[Desktop Entry]\nType=Application\nVersion=1.0\nName={name}\nComment={name} startup script\nExec={exec}\nStartupNotify=false\nTerminal=false\n",
				name = crate::shared::PRODUCT_NAME
			),
		)?;
	} else if path.exists() {
		std::fs::remove_file(path)?;
	}
	Ok(())
}

#[cfg(target_os = "macos")]
pub fn set(_enabled: bool) -> Result<(), anyhow::Error> {
	Err(anyhow::anyhow!("autostart is not implemented on macOS"))
}
