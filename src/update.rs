use serde_json::Value;

pub const REPO: &str = "mup-ui/mi-clip";
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

/// asks github what the latest release is. returns Some((version, url)) when
/// a newer version exists, None when this build is up to date.
pub fn check() -> Result<Option<(String, String)>, String> {
    let url = format!("https://api.github.com/repos/{}/releases/latest", REPO);
    let res = ureq::get(&url)
        .set("User-Agent", "miclip")
        .set("Accept", "application/vnd.github+json")
        .timeout(std::time::Duration::from_secs(10))
        .call()
        .map_err(|e| e.to_string())?;
    let body: Value = res.into_json().map_err(|e| e.to_string())?;
    let tag = body["tag_name"]
        .as_str()
        .ok_or_else(|| "no tag in response".to_string())?
        .trim_start_matches('v')
        .to_string();
    if newer(&tag) {
        Ok(Some((
            tag,
            format!("https://github.com/{}/releases/latest", REPO),
        )))
    } else {
        Ok(None)
    }
}

fn newer(latest: &str) -> bool {
    fn parts(v: &str) -> Vec<u32> {
        v.split('.').filter_map(|p| p.parse().ok()).collect()
    }
    parts(latest) > parts(CURRENT)
}
