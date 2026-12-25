//! Asynchronous check for newer GitHub releases.

use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;

pub const RELEASES_URL: &str = "https://github.com/ciccanic/easy-camera/releases/latest";
const LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/ciccanic/easy-camera/releases/latest";

#[derive(Deserialize)]
struct LatestRelease {
    tag_name: String,
}

/// Queries the GitHub `releases/latest` API and returns the latest tag when it
/// is newer than the running version. Network or parsing errors are returned
/// so the caller can log them without disturbing the UI.
pub fn check_for_update() -> Result<Option<String>, String> {
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut response = ureq::get(LATEST_RELEASE_API)
        .header(
            "User-Agent",
            concat!("easyCamera/", env!("CARGO_PKG_VERSION")),
        )
        .header("Accept", "application/vnd.github+json")
        .config()
        .timeout_global(Some(Duration::from_secs(10)))
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::Rustls)
                .unversioned_rustls_crypto_provider(provider)
                .build(),
        )
        .build()
        .call()
        .map_err(|err| err.to_string())?;
    let body = response
        .body_mut()
        .read_to_string()
        .map_err(|err| err.to_string())?;
    let release: LatestRelease =
        serde_json::from_str(&body).map_err(|err| err.to_string())?;
    let latest = release.tag_name.trim();
    if is_newer_version(env!("CARGO_PKG_VERSION"), latest) {
        Ok(Some(latest.to_string()))
    } else {
        Ok(None)
    }
}

fn parse_version(version: &str) -> Vec<u64> {
    let version = version
        .trim()
        .trim_start_matches(|c| c == 'v' || c == 'V');
    let core = version.split(['-', '+']).next().unwrap_or(version);
    core.split('.')
        .map(|part| part.parse::<u64>().unwrap_or(0))
        .collect()
}

pub fn is_newer_version(current: &str, latest: &str) -> bool {
    let current = parse_version(current);
    let latest = parse_version(latest);
    let len = current.len().max(latest.len());
    for index in 0..len {
        let current_part = current.get(index).copied().unwrap_or(0);
        let latest_part = latest.get(index).copied().unwrap_or(0);
        if latest_part != current_part {
            return latest_part > current_part;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::is_newer_version;

    #[test]
    fn compares_release_versions() {
        assert!(is_newer_version("0.1.2", "v0.2.0"));
        assert!(is_newer_version("0.1.2", "0.1.10"));
        assert!(!is_newer_version("0.1.2", "v0.1.2"));
        assert!(!is_newer_version("0.1.2", "0.1.1"));
        assert!(!is_newer_version("0.1.2", "v0.1.2-beta.1"));
    }
}
