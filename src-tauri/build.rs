use std::fs;
use std::path::Path;

/// Builds each builtin plugin in `../plugins` into `target/plugins/<id>`: its assets, plus its binary
/// installed under `<id>/<target triple>/bin`.
fn build_builtin_plugins() -> Result<(), std::io::Error> {
	let target = std::env::var("TARGET").unwrap();
	for entry in fs::read_dir("../plugins")?.flatten() {
		let out_dir = Path::new("target").join("plugins").join(entry.file_name());
		match fs::remove_dir_all(&out_dir) {
			Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error),
			_ => {}
		}
		copy_dir(&entry.path().join("assets"), &out_dir)?;
		let root = fs::canonicalize(&out_dir)?.join(&target);
		let status = std::process::Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned()))
			.args(["install", "--path", ".", "--target", &target, "--root"])
			.arg(&root)
			.current_dir(entry.path())
			// The plugin is its own project: do not inherit this build's target directory or profile settings.
			.env_remove("CARGO_TARGET_DIR")
			.env_remove("CARGO_BUILD_TARGET")
			.env_remove("RUSTFLAGS")
			.env_remove("CARGO_ENCODED_RUSTFLAGS")
			.status()?;
		if !status.success() {
			panic!("Failed to build plugin {}: status code {:?}", entry.file_name().to_string_lossy(), status.code());
		}
	}
	Ok(())
}

fn copy_dir(src: &Path, dst: &Path) -> Result<(), std::io::Error> {
	fs::create_dir_all(dst)?;
	for entry in fs::read_dir(src)?.flatten() {
		if entry.file_type()?.is_dir() {
			copy_dir(&entry.path(), &dst.join(entry.file_name()))?;
		} else {
			fs::copy(entry.path(), dst.join(entry.file_name()))?;
		}
	}
	Ok(())
}

fn main() {
	println!("cargo:rerun-if-changed=../plugins");
	if std::env::var_os("OPENDECK_SKIP_BUILTIN_PLUGINS").is_none()
		&& let Err(error) = build_builtin_plugins()
	{
		if cfg!(debug_assertions) {
			println!("cargo:warning=Failed to build builtin plugins: {error}");
		} else {
			panic!("Failed to build builtin plugins: {error}");
		}
	}

	// Embed the application icon and version info in opendeck.exe.
	#[cfg(windows)]
	{
		println!("cargo:rerun-if-changed=icons/icon.ico");
		let mut resource = winresource::WindowsResource::new();
		resource.set_icon("icons/icon.ico").set("ProductName", "OpenDeck").set("FileDescription", "OpenDeck");
		resource.compile().expect("failed to embed Windows resources");
	}

	built::write_built_file().expect("failed to acquire build-time information");

	slint_build::compile_with_config("ui/app.slint", slint_build::CompilerConfiguration::new().with_style("fluent-dark".into())).expect("failed to compile ui/app.slint");
}
