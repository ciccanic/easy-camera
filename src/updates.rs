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
    let current = env!("CARGO_PKG_VERSION");
    eprintln!(
        "Controllo aggiornamenti: versione corrente {current}, richiesta {LATEST_RELEASE_API}"
    );

    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut response = match ureq::get(LATEST_RELEASE_API)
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
    {
        Ok(response) => response,
        Err(err) => {
            let message = err.to_string();
            eprintln!("Controllo aggiornamenti: richiesta fallita: {message}");
            return Err(message);
        }
    };

    eprintln!(
        "Controllo aggiornamenti: risposta HTTP {}",
        response.status().as_u16()
    );
    let body = match response.body_mut().read_to_string() {
        Ok(body) => body,
        Err(err) => {
            let message = err.to_string();
            eprintln!("Controllo aggiornamenti: lettura risposta fallita: {message}");
            return Err(message);
        }
    };
    eprintln!(
        "Controllo aggiornamenti: corpo risposta ({} byte)",
        body.len()
    );
    let release: LatestRelease = match serde_json::from_str(&body) {
        Ok(release) => release,
        Err(err) => {
            let message = err.to_string();
            eprintln!("Controllo aggiornamenti: analisi JSON fallita: {message}");
            return Err(message);
        }
    };
    let latest = release.tag_name.trim();
    let newer = is_newer_version(current, latest);
    eprintln!(
        "Controllo aggiornamenti: ultima versione GitHub {latest}, aggiornamento disponibile: {newer}"
    );
    if newer {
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
        assert!(is_newer_version("0.1.6", "v1.0.0"));
    }
}
