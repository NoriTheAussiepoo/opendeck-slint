//! Registers OpenDeck as the handler of `opendeck://`, `openaction://` and `streamdeck://` links. Installers
//! register them on Windows; this covers development builds and Linux.

#[allow(dead_code)]
const SCHEMES: &[&str] = &["opendeck", "openaction", "streamdeck"];

#[cfg(windows)]
pub fn register_all() {
	use winreg::{RegKey, enums::HKEY_CURRENT_USER};
	let Ok(exe) = std::env::current_exe() else { return };
	let classes = RegKey::predef(HKEY_CURRENT_USER);
	for scheme in SCHEMES {
		let result = (|| -> std::io::Result<()> {
			let (key, _) = classes.create_subkey(format!(r"Software\Classes\{scheme}"))?;
			key.set_value("", &format!("URL:{scheme} protocol"))?;
			key.set_value("URL Protocol", &"")?;
			let (command, _) = key.create_subkey(r"shell\open\command")?;
			command.set_value("", &format!("\"{}\" \"%1\"", exe.display()))?;
			Ok(())
		})();
		if let Err(error) = result {
			log::warn!("Failed to register {scheme}:// links: {error}");
		}
	}
}

#[cfg(target_os = "linux")]
pub fn register_all() {
	if crate::shared::is_flatpak() {
		return;
	}
	let Some(dir) = dirs::data_dir().map(|d| d.join("applications")) else { return };
	let Ok(exe) = std::env::current_exe() else { return };
	let file = "opendeck-handler.desktop";
	let mime: String = SCHEMES.iter().map(|s| format!("x-scheme-handler/{s};")).collect();
	let contents = format!(
		"[Desktop Entry]\nType=Application\nName={}\nExec=\"{}\" %u\nTerminal=false\nNoDisplay=true\nMimeType={mime}\n",
		crate::shared::PRODUCT_NAME,
		exe.display()
	);
	if std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(dir.join(file), contents)).is_err() {
		return;
	}
	let _ = std::process::Command::new("update-desktop-database").arg(&dir).output();
	for scheme in SCHEMES {
		let _ = std::process::Command::new("xdg-mime").args(["default", file, &format!("x-scheme-handler/{scheme}")]).output();
	}
}

#[cfg(target_os = "macos")]
pub fn register_all() {}
