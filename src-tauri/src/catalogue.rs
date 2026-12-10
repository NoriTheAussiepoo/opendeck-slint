//! The plugin catalogues: open-source OpenAction plugins (installed from their GitHub releases) and the
//! archive of repackaged Elgato plugins.

use std::path::PathBuf;

use serde::Deserialize;

const OPENACTION_CATALOGUE: &str = "https://openactionapi.github.io/plugins/catalogue.json";
const ARCHIVE_CATALOGUE: &str = "https://plugins.amankhanna.me/catalogue.json";
const ARCHIVE_DOWNLOAD: &str = "https://plugins.amankhanna.me/rezipped/";

pub struct Entry {
	pub id: String,
	pub name: String,
	pub author: String,
	pub description: String,
	pub repository: String,
	/// "openaction" or "archive".
	pub source: String,
}

#[derive(Deserialize)]
struct OpenActionPlugin {
	name: String,
	author: String,
	repository: String,
	download_url: Option<String>,
}

#[derive(Deserialize)]
struct ArchivePlugin {
	id: String,
	name: String,
	#[serde(default)]
	author: String,
}

fn client() -> reqwest::Client {
	reqwest::Client::builder().user_agent("OpenDeck").build().unwrap_or_default()
}

async fn openaction_catalogue() -> Result<std::collections::HashMap<String, OpenActionPlugin>, anyhow::Error> {
	Ok(client().get(OPENACTION_CATALOGUE).send().await?.error_for_status()?.json().await?)
}

/// Both catalogues, sorted by name. A catalogue that fails to load is skipped if the other loads.
pub async fn fetch() -> Result<Vec<Entry>, anyhow::Error> {
	let (openaction, archive) = tokio::join!(openaction_catalogue(), async {
		Ok::<Vec<ArchivePlugin>, anyhow::Error>(client().get(ARCHIVE_CATALOGUE).send().await?.error_for_status()?.json().await?)
	});
	if let (Err(a), Err(_)) = (&openaction, &archive) {
		return Err(anyhow::anyhow!("{a}"));
	}

	let mut entries: Vec<Entry> = openaction
		.unwrap_or_default()
		.into_iter()
		.map(|(id, p)| Entry {
			id,
			name: p.name,
			author: p.author,
			description: String::new(),
			repository: p.repository,
			source: "openaction".to_owned(),
		})
		.collect();
	entries.extend(archive.unwrap_or_default().into_iter().map(|p| Entry {
		id: p.id,
		name: p.name,
		author: p.author,
		description: String::new(),
		repository: String::new(),
		source: "archive".to_owned(),
	}));
	entries.sort_by_key(|e| e.name.to_lowercase());
	Ok(entries)
}

pub enum InstallRequest {
	File(PathBuf),
	Catalogue { source: String, id: String },
}

/// Picks the plugin archive from a GitHub release: the only one, or the one naming this platform.
fn pick_asset(assets: &[serde_json::Value]) -> Option<String> {
	let candidates: Vec<(&str, &str)> = assets
		.iter()
		.filter_map(|a| Some((a.get("name")?.as_str()?, a.get("browser_download_url")?.as_str()?)))
		.filter(|(name, _)| {
			let name = name.to_lowercase();
			name.ends_with(".streamdeckplugin") || name.ends_with(".zip")
		})
		.collect();
	let platform: &[&str] = if cfg!(windows) {
		&["windows", "win"]
	} else if cfg!(target_os = "macos") {
		&["mac", "darwin"]
	} else {
		&["linux"]
	};
	candidates
		.iter()
		.find(|(name, _)| platform.iter().any(|p| name.to_lowercase().contains(p)))
		.or(candidates.first())
		.map(|(_, url)| (*url).to_owned())
}

async fn github_download_url(repository: &str) -> Result<String, anyhow::Error> {
	let path = repository
		.trim_end_matches('/')
		.split("github.com/")
		.nth(1)
		.ok_or_else(|| anyhow::anyhow!("not a GitHub repository: {repository}"))?;
	let releases: Vec<serde_json::Value> = client()
		.get(format!("https://api.github.com/repos/{path}/releases"))
		.header("Accept", "application/vnd.github+json")
		.send()
		.await?
		.error_for_status()?
		.json()
		.await?;
	let release = releases
		.iter()
		.find(|r| !r.get("prerelease").and_then(|p| p.as_bool()).unwrap_or(false))
		.or(releases.first())
		.ok_or_else(|| anyhow::anyhow!("the repository has no releases"))?;
	let assets = release.get("assets").and_then(|a| a.as_array()).cloned().unwrap_or_default();
	pick_asset(&assets).ok_or_else(|| anyhow::anyhow!("the latest release has no plugin archive"))
}

pub async fn install(request: InstallRequest) -> Result<(), anyhow::Error> {
	let (url, file, fallback_id) = match request {
		InstallRequest::File(path) => (None, Some(path.to_string_lossy().into_owned()), None),
		InstallRequest::Catalogue { source, id } if source == "archive" => (Some(format!("{ARCHIVE_DOWNLOAD}{id}.zip")), None, Some(id)),
		InstallRequest::Catalogue { id, .. } => {
			let mut catalogue = openaction_catalogue().await?;
			let plugin = catalogue.remove(&id).ok_or_else(|| anyhow::anyhow!("{id} is not in the catalogue"))?;
			let url = match plugin.download_url {
				Some(url) => url,
				None => github_download_url(&plugin.repository).await?,
			};
			(Some(url), None, Some(id))
		}
	};
	crate::events::frontend::plugins::install_plugin(url, file, fallback_id)
		.await
		.map_err(|e| anyhow::anyhow!(e.description))
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn picks_platform_asset() {
		let assets = serde_json::json!([
			{ "name": "plugin-mac.streamDeckPlugin", "browser_download_url": "mac" },
			{ "name": "plugin-linux.streamDeckPlugin", "browser_download_url": "linux" },
			{ "name": "plugin-windows.streamDeckPlugin", "browser_download_url": "windows" },
			{ "name": "source.tar.gz", "browser_download_url": "src" }
		]);
		let picked = pick_asset(assets.as_array().unwrap()).unwrap();
		assert_eq!(picked, if cfg!(windows) { "windows" } else { "linux" });
	}
}
