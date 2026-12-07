use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const REPO: &str = "mup-ui/mi-clip";
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

pub struct Release {
    pub version: String,
    pub page: String,
    pub asset_url: String,
    pub asset_name: String,
}

fn wanted_asset_name() -> &'static str {
    if cfg!(windows) {
        "x64-setup.exe"
    } else if cfg!(target_os = "macos") {
        "universal.dmg"
    } else {
        "linux"
    }
}

fn release_from_json(body: &Value) -> Option<Release> {
    let tag = body["tag_name"].as_str()?.trim_start_matches('v').to_string();
    let want = wanted_asset_name();
    let mut fallback = None;
    for a in body["assets"].as_array()? {
        let name = a["name"].as_str().unwrap_or_default();
        let url = a["browser_download_url"].as_str().unwrap_or_default();
        if url.is_empty() {
            continue;
        }
        // exact match first, then a fuzzy match so older asset naming still works
        if name == format!("miclip_{}_{}", tag, want) || name.contains(want) {
            return Some(Release {
                version: tag,
                page: format!("https://github.com/{}/releases/latest", REPO),
                asset_url: url.to_string(),
                asset_name: name.to_string(),
            });
        }
        if fallback.is_none() && name.contains(&tag) {
            fallback = Some((name.to_string(), url.to_string()));
        }
    }
    fallback.map(|(name, url)| Release {
        version: tag,
        page: format!("https://github.com/{}/releases/latest", REPO),
        asset_url: url,
        asset_name: name,
    })
}

/// asks github what the latest release is and whether it has an asset this
/// build can install. returns Ok(None) when we are already up to date.
pub fn check() -> Result<Option<Release>, String> {
    let url = format!("https://api.github.com/repos/{}/releases/latest", REPO);
    let res = ureq::get(&url)
        .set("User-Agent", "miclip")
        .set("Accept", "application/vnd.github+json")
        .timeout(std::time::Duration::from_secs(10))
        .call()
        .map_err(|e| match e {
            ureq::Error::Status(403, r) => {
                let _ = r;
                "github rate limited this ip, try again in a bit".to_string()
            }
            other => other.to_string(),
        })?;
    let body: Value = res.into_json().map_err(|e| e.to_string())?;
    let release = release_from_json(&body);
    match release {
        Some(r) if newer(&r.version) => Ok(Some(r)),
        _ => Ok(None),
    }
}

fn newer(latest: &str) -> bool {
    fn parts(v: &str) -> Vec<u32> {
        v.split('.').filter_map(|p| p.parse().ok()).collect()
    }
    parts(latest) > parts(CURRENT)
}

pub fn download(release: &Release) -> Result<PathBuf, String> {
    let ext = if cfg!(windows) { "exe" } else { "dmg" };
    let path = std::env::temp_dir().join(format!("miclip-{}.{}", release.version, ext));
    let res = ureq::get(&release.asset_url)
        .set("User-Agent", "miclip")
        .timeout(std::time::Duration::from_secs(600))
        .call()
        .map_err(|e| format!("download failed: {}", e))?;
    let mut file = std::fs::File::create(&path).map_err(|e| e.to_string())?;
    std::io::copy(&mut res.into_reader(), &mut file)
        .map_err(|e| format!("download failed: {}", e))?;
    Ok(path)
}

/// runs the downloaded update. the windows installer closes miclip itself,
/// so we just hand over and exit.
pub fn run_installer(path: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        Command::new(path)
            .creation_flags(0x0800_0000)
            .spawn()
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .arg(path)
            .spawn()
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = path;
        Err("in app updates need the installer package, grab the new build from the releases page".into())
    }
}
