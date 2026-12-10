//! Logs to stdout and to `<log_dir>/OpenDeck.log` (the file the Tauri builds wrote).

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::sync::Mutex;

use log::{LevelFilter, Log, Metadata, Record};

const MAX_SIZE: u64 = 4 * 1024 * 1024;

struct Logger {
	file: Option<Mutex<File>>,
}

impl Log for Logger {
	fn enabled(&self, metadata: &Metadata) -> bool {
		let target_is_ours = metadata.target().starts_with("opendeck");
		metadata.level() <= if target_is_ours { LevelFilter::Debug } else { LevelFilter::Info }
	}

	fn log(&self, record: &Record) {
		if !self.enabled(record.metadata()) {
			return;
		}
		let line = format!(
			"[{}][{}][{}] {}\n",
			chrono::Local::now().format("%Y-%m-%d][%H:%M:%S"),
			record.target(),
			record.level(),
			record.args()
		);
		let _ = std::io::stdout().write_all(line.as_bytes());
		if let Some(file) = &self.file
			&& let Ok(mut file) = file.lock()
		{
			let _ = file.write_all(line.as_bytes());
		}
	}

	fn flush(&self) {
		if let Some(file) = &self.file
			&& let Ok(mut file) = file.lock()
		{
			let _ = file.flush();
		}
	}
}

pub fn init() {
	let dir = crate::shared::log_dir();
	let _ = std::fs::create_dir_all(&dir);
	let path = dir.join(format!("{}.log", crate::shared::PRODUCT_NAME));
	if std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_SIZE) {
		let _ = std::fs::rename(&path, path.with_extension("old.log"));
	}
	let file = OpenOptions::new().create(true).append(true).open(&path).ok().map(Mutex::new);
	if log::set_boxed_logger(Box::new(Logger { file })).is_ok() {
		log::set_max_level(LevelFilter::Debug);
	}
}
