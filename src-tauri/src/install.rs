//! Install / update bots from GitHub Releases.
//!
//! Bots ship as release assets named `<bin>-linux-x86_64` (+ `.sha256`). The
//! hub downloads the asset, verifies the checksum, stores it under
//! `~/.local/share/argus/bins/<bot>/<version>/<bin>`, and points
//! `~/.local/bin/<bin>` at it so the fleet keeps launching the managed build.

use std::fs;
use std::path::PathBuf;

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::config::{self, FleetConfig};

const ORG: &str = "dilidin2";

#[derive(Serialize, Clone)]
pub struct UpdateInfo {
    pub name: String,
    pub installed: Option<String>,
    pub latest: Option<String>,
    pub update_available: bool,
}

fn bins_dir() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from(".local/share"))
        .join("argus")
        .join("bins")
}

fn bin_link(name: &str) -> Option<PathBuf> {
    dirs::home_dir().map(|h| h.join(".local/bin").join(name))
}

/// The binary file name for a bot (from its fleet `binary` path).
fn bin_name(cfg: &FleetConfig, name: &str) -> Option<String> {
    cfg.bots.iter().find(|b| b.name == name).map(|b| {
        PathBuf::from(&b.binary)
            .file_name()
            .map(|f| f.to_string_lossy().into_owned())
            .unwrap_or_else(|| name.to_string())
    })
}

/// Version currently active for a bot, parsed from the managed symlink, if any.
pub fn installed_version(name: &str) -> Option<String> {
    let link = bin_link(name)?;
    let target = fs::read_link(&link).ok()?;
    let text = target.to_string_lossy().into_owned();
    // .../argus/bins/<name>/<version>/<bin>
    let marker = format!("/bins/{}/", name);
    let idx = text.find(&marker)? + marker.len();
    let rest = &text[idx..];
    let version = rest.split('/').next()?.to_string();
    if version.is_empty() {
        None
    } else {
        Some(version)
    }
}

async fn client() -> reqwest::Result<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent(format!("{ORG}-argus"))
        .build()
}

/// Token for the GitHub API: unauthenticated calls hit the 60/h rate limit.
/// Order: env vars, then `gh auth token` (gh stores it in the keyring).
fn github_token() -> Option<String> {
    for var in ["GH_TOKEN", "GITHUB_TOKEN"] {
        if let Ok(t) = std::env::var(var)
            && !t.trim().is_empty()
        {
            return Some(t);
        }
    }
    let out = std::process::Command::new("gh")
        .args(["auth", "token"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let t = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if t.is_empty() { None } else { Some(t) }
}

async fn latest_release(name: &str) -> Result<(String, String, String), String> {
    let client = client().await.map_err(|e| e.to_string())?;
    let url = format!("https://api.github.com/repos/{ORG}/{name}/releases/latest");
    let mut req = client.get(&url);
    if let Some(tok) = github_token() {
        req = req.bearer_auth(tok);
    }
    let resp: serde_json::Value = req
        .send()
        .await
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;

    let tag = resp["tag_name"]
        .as_str()
        .ok_or("release has no tag")?
        .to_string();
    let assets = resp["assets"].as_array().cloned().unwrap_or_default();
    let find = |suffix: &str| -> Option<String> {
        assets.iter().find_map(|a| {
            let n = a["name"].as_str()?;
            if n.ends_with(suffix) {
                Some(a["browser_download_url"].as_str()?.to_string())
            } else {
                None
            }
        })
    };
    // Asset names are `<bin>-linux-x86_64`; match on the platform suffix.
    let bin_url = find("-linux-x86_64").ok_or("no linux asset in release")?;
    let sha_url = find("-linux-x86_64.sha256").ok_or("no sha256 asset")?;
    Ok((tag, bin_url, sha_url))
}

/// For every bot: installed vs latest release tag.
pub async fn check_updates() -> Vec<UpdateInfo> {
    let cfg = config::load_or_default();
    let mut out = Vec::new();
    for bot in &cfg.bots {
        let installed = installed_version(&bot.name);
        let latest = latest_release(&bot.name)
            .await
            .ok()
            .map(|(tag, _, _)| tag.trim_start_matches('v').to_string());
        let update_available = match (&installed, &latest) {
            (Some(i), Some(l)) => i != l,
            (None, Some(_)) => true,
            _ => false,
        };
        out.push(UpdateInfo {
            name: bot.name.clone(),
            installed,
            latest,
            update_available,
        });
    }
    out
}

/// Download, verify and install the latest release of a bot. Returns the version.
pub async fn install_bot(name: &str) -> Result<String, String> {
    let cfg = config::load_or_default();
    let bin = bin_name(&cfg, name).ok_or("bot not in fleet")?;
    let (tag, bin_url, sha_url) = latest_release(name).await?;
    let version = tag.trim_start_matches('v').to_string();

    let client = client().await.map_err(|e| e.to_string())?;
    let bytes = client
        .get(&bin_url)
        .send()
        .await
        .map_err(|e| e.to_string())?
        .error_for_status()
        .map_err(|e| e.to_string())?
        .bytes()
        .await
        .map_err(|e| e.to_string())?;
    let expected = client
        .get(&sha_url)
        .send()
        .await
        .map_err(|e| e.to_string())?
        .text()
        .await
        .map_err(|e| e.to_string())?;
    let expected_hash = expected
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_lowercase();

    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    let actual = hex::encode(hasher.finalize());
    if !expected_hash.is_empty() && actual != expected_hash {
        return Err(format!("checksum mismatch: {actual} != {expected_hash}"));
    }

    let dest_dir = bins_dir().join(name).join(&version);
    fs::create_dir_all(&dest_dir).map_err(|e| e.to_string())?;
    let dest = dest_dir.join(&bin);
    fs::write(&dest, &bytes).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&dest, fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    }

    // Point ~/.local/bin/<bin> at the managed binary.
    if let Some(link) = bin_link(name) {
        if let Some(parent) = link.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::remove_file(&link);
        #[cfg(unix)]
        std::os::unix::fs::symlink(&dest, &link).map_err(|e| e.to_string())?;
    }

    Ok(version)
}

/// Remove the managed binary and the symlink (never touches other files).
pub fn uninstall_bot(name: &str) -> Result<(), String> {
    let dir = bins_dir().join(name);
    if dir.exists() {
        fs::remove_dir_all(&dir).map_err(|e| e.to_string())?;
    }
    if let Some(link) = bin_link(name)
        && let Ok(target) = fs::read_link(&link)
        && target.starts_with(bins_dir())
    {
        let _ = fs::remove_file(&link);
    }
    Ok(())
}
