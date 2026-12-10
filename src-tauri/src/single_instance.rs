//! One OpenDeck per user. A second launch hands its arguments (deep links, `--reload-plugin`, ...) to the
//! running instance over a local socket and exits.

use std::io::{BufRead, BufReader, Write};
use std::time::Duration;

use interprocess::local_socket::{GenericFilePath, GenericNamespaced, ListenerOptions, Name, Stream, prelude::*};

fn socket_name() -> std::io::Result<Name<'static>> {
	#[cfg(unix)]
	let id = format!("opendeck-{}.sock", unsafe { libc::getuid() });
	#[cfg(not(unix))]
	let id = "opendeck.sock".to_owned();

	if GenericNamespaced::is_supported() {
		id.to_ns_name::<GenericNamespaced>()
	} else {
		std::env::temp_dir().join(id).to_fs_name::<GenericFilePath>()
	}
}

/// Returns `false` if another instance is running (the arguments were handed to it); `true` if this process
/// is now the only instance, in which case `on_args` receives the arguments of every later launch.
pub fn acquire(on_args: impl Fn(Vec<String>) + Send + 'static) -> bool {
	let Ok(name) = socket_name() else { return true };

	// After a restart the old process may still be shutting down: wait for it to let go.
	if std::env::var_os("OPENDECK_RESTARTING").is_some() {
		for _ in 0..100 {
			if Stream::connect(name.clone()).is_err() {
				break;
			}
			std::thread::sleep(Duration::from_millis(100));
		}
		// SAFETY: called on the main thread before any other thread is started.
		unsafe { std::env::remove_var("OPENDECK_RESTARTING") };
	} else if let Ok(mut stream) = Stream::connect(name.clone()) {
		let args: Vec<String> = std::env::args().collect();
		let mut line = serde_json::to_string(&args).unwrap_or_default();
		line.push('\n');
		let _ = stream.write_all(line.as_bytes());
		let _ = stream.flush();
		return false;
	}

	let listener = match ListenerOptions::new().name(name).try_overwrite(true).create_sync() {
		Ok(listener) => listener,
		Err(error) => {
			log::warn!("Failed to create single-instance socket: {error}");
			return true;
		}
	};

	std::thread::spawn(move || {
		for stream in listener.incoming().flatten() {
			let mut line = String::new();
			if BufReader::new(stream).read_line(&mut line).is_ok()
				&& let Ok(args) = serde_json::from_str::<Vec<String>>(&line)
			{
				on_args(args);
			}
		}
	});

	true
}
