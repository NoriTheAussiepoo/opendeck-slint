//! Works out what a plugin is made of, for display only: which API it targets, its language, and what runs it.

use super::js_runtime;
use super::manifest::PluginManifest;

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::SystemTime;

use memchr::memmem;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Runtime {
	/// No entry point for this platform.
	Missing,
	/// Machine code that needs nothing else.
	Native,
	/// Ships with the named runtime.
	Bundled(&'static str),
	/// Needs the named runtime to be installed.
	External(&'static str),
	Webview,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Code {
	/// Empty if it could not be recognised.
	pub language: &'static str,
	pub runtime: Runtime,
}

#[derive(Debug, PartialEq, Eq)]
pub struct PluginKind {
	/// Targets the Elgato Stream Deck SDK.
	pub stream_deck: bool,
	/// Targets OpenDeck (the OpenAction API).
	pub opendeck: bool,
	pub code: Code,
	pub wine: bool,
}

const fn code(language: &'static str, runtime: Runtime) -> Code {
	Code { language, runtime }
}

/// Reads the plugin's binary the first time it is seen, so call this off the async workers.
pub fn detect(base_path: &Path, manifest: &PluginManifest) -> PluginKind {
	// Elgato requires both of these fields and knows neither Linux nor per-target code paths.
	let stream_deck = manifest.sdk_version.is_some() || manifest.software.is_some();
	let extended = manifest.code_paths.is_some() || manifest.code_path_linux.is_some() || manifest.os.iter().any(|os| os.platform == "linux");
	let entry = manifest.entry_point();
	PluginKind {
		stream_deck,
		opendeck: extended || !stream_deck,
		code: entry.as_ref().map_or(code("", Runtime::Missing), |entry| inspect(&base_path.join(&entry.code_path))),
		wine: entry.is_some_and(|entry| entry.wine),
	}
}

fn inspect(path: &Path) -> Code {
	let extension = path.extension().map(|v| v.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
	match extension.as_str() {
		"html" | "htm" | "xhtml" => code("JavaScript", Runtime::Webview),
		"js" | "mjs" | "cjs" => code("JavaScript", Runtime::External(js_runtime::SELECTED_RUNTIME.name())),
		"ts" => code("TypeScript", Runtime::External(js_runtime::SELECTED_RUNTIME.name())),
		"py" => code("Python", Runtime::External("Python")),
		"bat" | "cmd" | "ps1" | "sh" => code("Shell script", Runtime::External("a shell")),
		_ => inspect_binary(path),
	}
}

fn inspect_binary(path: &Path) -> Code {
	type Cache = HashMap<PathBuf, (u64, Option<SystemTime>, Code)>;
	static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(Default::default);

	// Windows appends ".exe" when a manifest leaves it out.
	let mut path = path.to_path_buf();
	if !path.is_file() {
		path.as_mut_os_string().push(".exe");
	}
	let Ok(metadata) = path.metadata() else { return code("", Runtime::Missing) };
	let (length, modified) = (metadata.len(), metadata.modified().ok());
	if let Some((l, m, code)) = CACHE.lock().unwrap().get(&path)
		&& (*l, *m) == (length, modified)
	{
		return *code;
	}

	match scan(&path) {
		Ok(code) => {
			CACHE.lock().unwrap().insert(path, (length, modified, code));
			code
		}
		Err(error) => {
			log::warn!("Failed to inspect plugin binary {}: {error}", path.display());
			code("", Runtime::Native)
		}
	}
}

/// Byte strings that compilers and packagers leave in their output.
const MARKERS: [&[u8]; 14] = [
	b"NODE_SEA_FUSE_",
	b"\n---- Bun! ----\n",
	b"d3n0l4nd",
	// PyInstaller's archive cookie, and Nuitka.
	b"MEI\x0c\x0b\x0a\x0b\x0e",
	b"NUITKA_ONEFILE_PARENT",
	// SHA-256 of ".net core bundle", in every .NET launcher.
	b"\x8b\x12\x02\xb9\x6a\x61\x20\x38\x72\x7b\x93\x02\x14\xd7\xa0\x32\x13\xf5\xb9\xe6\xef\xae\x33\x18\xee\x3b\x2d\xce\x24\xb3\x6a\xae",
	// The runtime itself, inside a self-contained single file.
	b"DotNetRuntimeInfo",
	// .NET compiled ahead of time.
	b"DotNetRuntimeDebugHeader",
	b"\xff Go buildinf:",
	b"/rustc/",
	b".?AV",
	b"GLIBCXX_",
	b"libc++",
	b"CXXABI_",
];

fn scan(path: &Path) -> std::io::Result<Code> {
	let mut file = std::fs::File::open(path)?;
	let mut head = [0; 2];
	let read = file.read(&mut head)?;
	if &head[..read] == b"#!" {
		let mut line = String::new();
		std::io::BufRead::read_line(&mut std::io::BufReader::new(file.take(256)), &mut line)?;
		return Ok(if line.contains("python") {
			code("Python", Runtime::External("Python"))
		} else {
			code("Shell script", Runtime::External("a shell"))
		});
	}
	if has_clr_header(&mut file).unwrap_or(false) {
		return Ok(code(".NET", Runtime::External(".NET Framework")));
	}

	file.seek(SeekFrom::Start(0))?;
	let found = find_markers(file)?;
	let [node, bun, deno, pyinstaller, nuitka, dotnet, dotnet_runtime, dotnet_aot, go, rust, cpp @ ..] = found;

	// Packagers first: their output also carries the marks of the language the runtime is written in.
	Ok(if node {
		code("JavaScript", Runtime::Bundled("Node.js"))
	} else if bun {
		code("JavaScript", Runtime::Bundled("Bun"))
	} else if deno {
		code("JavaScript", Runtime::Bundled("Deno"))
	} else if pyinstaller || nuitka {
		code("Python", Runtime::Bundled("Python"))
	} else if dotnet {
		code(
			".NET",
			if dotnet_runtime || ships_dotnet(path) {
				Runtime::Bundled(".NET")
			} else {
				Runtime::External(".NET")
			},
		)
	} else if dotnet_aot {
		code(".NET", Runtime::Native)
	} else if go {
		code("Go", Runtime::Native)
	} else if rust {
		code("Rust", Runtime::Native)
	} else if cpp.contains(&true) {
		code("C/C++", Runtime::Native)
	} else {
		code("", Runtime::Native)
	})
}

/// Reads in chunks, as plugins can be over 100 MB.
fn find_markers(mut reader: impl Read) -> std::io::Result<[bool; MARKERS.len()]> {
	const CHUNK: usize = 1 << 20;
	let finders = MARKERS.map(memmem::Finder::new);
	// Carried between chunks so a marker across the boundary is still seen.
	let overlap = MARKERS.iter().map(|m| m.len()).max().unwrap_or(1) - 1;
	let mut found = [false; MARKERS.len()];
	let mut buffer = Vec::with_capacity(CHUNK + overlap);
	while reader.by_ref().take(CHUNK as u64).read_to_end(&mut buffer)? > 0 {
		for (found, finder) in found.iter_mut().zip(&finders) {
			*found = *found || finder.find(&buffer).is_some();
		}
		buffer.drain(..buffer.len().saturating_sub(overlap));
	}
	Ok(found)
}

/// Whether a Windows executable is itself a .NET assembly, as .NET Framework ones are.
fn has_clr_header(file: &mut (impl Read + Seek)) -> std::io::Result<bool> {
	let mut read = |offset: u64, length: usize| -> std::io::Result<Vec<u8>> {
		let mut bytes = vec![0; length];
		file.seek(SeekFrom::Start(offset))?;
		file.read_exact(&mut bytes)?;
		Ok(bytes)
	};
	if read(0, 2)? != b"MZ" {
		return Ok(false);
	}
	let pe = u32::from_le_bytes(read(0x3c, 4)?.try_into().unwrap()) as u64;
	if read(pe, 4)? != b"PE\0\0" {
		return Ok(false);
	}
	let optional = pe + 24;
	let directories = if read(optional, 2)? == [0x0b, 0x02] { 112 } else { 96 };
	// Entry 14 of the data directories describes the CLR header; all zeroes means there is none.
	Ok(read(optional + directories + 14 * 8, 8)? != [0; 8])
}

/// Whether the .NET runtime sits next to the launcher.
fn ships_dotnet(launcher: &Path) -> bool {
	["hostfxr.dll", "libhostfxr.so", "libhostfxr.dylib"].iter().any(|name| launcher.with_file_name(name).is_file())
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;

	fn manifest(extra: serde_json::Value) -> PluginManifest {
		let mut manifest = json!({ "Name": "", "Author": "", "Version": "1", "Icon": "", "Actions": [], "OS": [{ "Platform": "windows" }, { "Platform": "mac" }] });
		json_patch::merge(&mut manifest, &extra);
		serde_json::from_value(manifest).unwrap()
	}

	fn scan_bytes(name: &str, bytes: &[u8]) -> Code {
		let dir = std::env::temp_dir().join(format!("opendeck-kind-{}-{name}", std::process::id()));
		std::fs::create_dir_all(&dir).unwrap();
		std::fs::write(dir.join("plugin"), bytes).unwrap();
		let code = inspect(&dir.join("plugin"));
		std::fs::remove_dir_all(dir).unwrap();
		code
	}

	#[test]
	fn tells_the_apis_apart() {
		let kind = |extra| {
			let kind = detect(Path::new("."), &manifest(extra));
			(kind.stream_deck, kind.opendeck)
		};
		assert_eq!(kind(json!({ "SDKVersion": 2, "Software": { "MinimumVersion": "6.5" } })), (true, false));
		assert_eq!(kind(json!({ "CodePaths": {} })), (false, true));
		assert_eq!(kind(json!({})), (false, true));
		assert_eq!(kind(json!({ "SDKVersion": 2, "OS": [{ "Platform": "linux" }] })), (true, true));
	}

	#[test]
	fn recognises_scripts_by_extension() {
		assert_eq!(inspect(Path::new("app.HTML")), code("JavaScript", Runtime::Webview));
		assert!(matches!(
			inspect(Path::new("plugin.mjs")),
			Code {
				language: "JavaScript",
				runtime: Runtime::External(_)
			}
		));
		assert_eq!(inspect(Path::new("does-not-exist")).runtime, Runtime::Missing);
	}

	#[test]
	fn recognises_binaries() {
		assert_eq!(scan_bytes("rust", b"\x7fELF../rustc/abc"), code("Rust", Runtime::Native));
		assert_eq!(scan_bytes("go", b"\x7fELF..\xff Go buildinf:"), code("Go", Runtime::Native));
		// Deno is written in Rust.
		assert_eq!(scan_bytes("deno", b"\x7fELF../rustc/..d3n0l4nd"), code("JavaScript", Runtime::Bundled("Deno")));
		assert_eq!(scan_bytes("unknown", b"\x7fELF"), code("", Runtime::Native));
		assert_eq!(scan_bytes("shebang", b"#!/usr/bin/env python3\n"), code("Python", Runtime::External("Python")));
	}

	#[test]
	fn finds_markers_across_chunks() {
		let mut bytes = vec![0; (1 << 20) - 3];
		bytes.extend_from_slice(b"/rustc/");
		assert_eq!(scan_bytes("boundary", &bytes).language, "Rust");
	}
}
