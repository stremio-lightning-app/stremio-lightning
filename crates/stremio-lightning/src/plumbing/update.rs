//! Checks the published GitHub Pages release manifest for a newer version.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::time::Duration;

use serde::Deserialize;

use super::self_update::{self, UpdateAsset};

const UPDATE_MANIFEST_URL: &str =
    "https://stremio-lightning-app.github.io/stremio-lightning/latest.json";
const USER_AGENT: &str = "stremio-lightning-updater";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct UpdateInfo {
    pub(crate) current_version: String,
    pub(crate) new_version: Option<String>,
    pub(crate) release_url: Option<String>,
    pub(crate) asset: Option<UpdateAsset>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateManifest {
    version: String,
    #[serde(default)]
    release_url: String,
    #[serde(default)]
    assets: HashMap<String, RawAsset>,
}

#[derive(Deserialize)]
struct RawAsset {
    url: String,
    sha256: String,
}

/// Checks for a newer release. Suppressed in debug builds unless
/// `STREMIO_LIGHTNING_FORCE_UPDATE_CHECK` is set.
pub(crate) async fn check_app_update(current_version: &str) -> Result<UpdateInfo, String> {
    let current = normalize_version(current_version);
    if current == "0.0.0"
        || (cfg!(debug_assertions)
            && std::env::var_os("STREMIO_LIGHTNING_FORCE_UPDATE_CHECK").is_none())
    {
        return Ok(UpdateInfo {
            current_version: current,
            new_version: None,
            release_url: None,
            asset: None,
        });
    }
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| format!("Failed to build update client: {e}"))?;
    check_at(&client, UPDATE_MANIFEST_URL, &current).await
}

pub(crate) fn should_notify<'a>(
    info: &'a UpdateInfo,
    dismissed_version: Option<&str>,
) -> Option<(&'a str, &'a str)> {
    let version = info.new_version.as_deref()?;
    let release_url = info.release_url.as_deref()?;
    let dismissed = dismissed_version.map(normalize_version);
    if dismissed.as_deref() == Some(version) {
        return None;
    }
    Some((version, release_url))
}

async fn check_at(
    client: &reqwest::Client,
    manifest_url: &str,
    current_version: &str,
) -> Result<UpdateInfo, String> {
    let response = client
        .get(manifest_url)
        .header(reqwest::header::USER_AGENT, USER_AGENT)
        .send()
        .await
        .map_err(|e| format!("Failed to check app update: {e}"))?;
    if !response.status().is_success() {
        return Err(format!(
            "App update check failed with status: {}",
            response.status()
        ));
    }
    let manifest = response
        .json::<UpdateManifest>()
        .await
        .map_err(|e| format!("Failed to parse app update response: {e}"))?;
    let latest = normalize_version(&manifest.version);
    let current = normalize_version(current_version);
    let release_url = validate_release_url(&manifest.release_url);
    let (new_version, release_url, asset) = match (is_newer_version(&latest, &current), release_url)
    {
        (true, Some(url)) => {
            let asset = self_update::detect_install_kind()
                .asset_key()
                .and_then(|key| manifest.assets.get(key))
                .and_then(|raw| self_update::validate_asset(&raw.url, &raw.sha256));
            (Some(latest), Some(url), asset)
        }
        _ => (None, None, None),
    };
    Ok(UpdateInfo {
        current_version: current,
        new_version,
        release_url,
        asset,
    })
}

fn validate_release_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
        Some(trimmed.to_owned())
    } else {
        None
    }
}

pub(crate) fn normalize_version(version: &str) -> String {
    version.trim().trim_start_matches('v').to_owned()
}

fn is_newer_version(candidate: &str, installed: &str) -> bool {
    fn parse(version: &str) -> (Vec<u64>, Option<&str>) {
        let (core, pre) = version
            .split_once('-')
            .map_or((version, None), |(core, pre)| (core, Some(pre)));
        (
            core.split('.').map(|p| p.parse().unwrap_or(0)).collect(),
            pre,
        )
    }
    fn pre_key(pre: &str) -> impl Iterator<Item = (u8, u64, &str)> + '_ {
        pre.split('.')
            .map(|id| id.parse().map_or((1, 0, id), |n| (0, n, "")))
    }

    let ((mut candidate_core, candidate_pre), (mut installed_core, installed_pre)) =
        (parse(candidate), parse(installed));
    let len = candidate_core.len().max(installed_core.len());
    candidate_core.resize(len, 0);
    installed_core.resize(len, 0);

    candidate_core
        .cmp(&installed_core)
        .then_with(|| match (candidate_pre, installed_pre) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Greater,
            (Some(_), None) => Ordering::Less,
            (Some(c), Some(i)) => pre_key(c).cmp(pre_key(i)),
        })
        == Ordering::Greater
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn serve_once(body: &'static str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            if let Ok((mut stream, _)) = listener.accept().await {
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf).await;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes()).await;
            }
        });
        format!("http://{addr}/latest.json")
    }

    #[test]
    fn compares_semver_like_versions() {
        assert!(is_newer_version("0.2.0", "0.1.9"));
        assert!(is_newer_version("1.0.0", "1.0.0-beta.1"));
        assert!(!is_newer_version("1.0.0-beta.1", "1.0.0"));
        assert!(!is_newer_version("1.0.0", "1.0.0"));
        assert!(is_newer_version("1.0.0-rc.1", "1.0.0-beta.2"));
        assert!(is_newer_version("1.0.0-beta.10", "1.0.0-beta.2"));
        assert!(is_newer_version("1.1", "1.0.9"));
    }

    #[tokio::test]
    async fn dev_builds_and_zero_version_suppress_update_checks() {
        let zero = check_app_update("0.0.0").await.unwrap();
        assert_eq!(zero.current_version, "0.0.0");
        assert!(zero.new_version.is_none());
        assert!(zero.release_url.is_none());

        let dev = check_app_update("0.1.4").await.unwrap();
        assert_eq!(dev.current_version, "0.1.4");
        assert!(dev.new_version.is_none());
        assert!(dev.release_url.is_none());
    }

    #[tokio::test]
    async fn check_at_parses_release_url_and_rejects_non_http_targets() {
        let client = reqwest::Client::new();
        let valid_url = serve_once(
            r#"{"version":"v0.3.0","releaseUrl":"https://github.com/stremio-lightning-app/stremio-lightning/releases/tag/v0.3.0"}"#,
        )
        .await;
        let info = check_at(&client, &valid_url, "0.2.0").await.unwrap();
        assert_eq!(info.new_version.as_deref(), Some("0.3.0"));
        assert_eq!(
            info.release_url.as_deref(),
            Some("https://github.com/stremio-lightning-app/stremio-lightning/releases/tag/v0.3.0")
        );

        let unsafe_url =
            serve_once(r#"{"version":"0.3.0","releaseUrl":"file:///etc/passwd"}"#).await;
        let rejected = check_at(&client, &unsafe_url, "0.2.0").await.unwrap();
        assert!(rejected.new_version.is_none());
        assert!(rejected.release_url.is_none());
    }

    #[test]
    fn should_notify_respects_dismissed_version_and_allows_newer_release() {
        let info = UpdateInfo {
            current_version: "0.2.0".into(),
            new_version: Some("0.3.0".into()),
            release_url: Some("https://example.com/v0.3.0".into()),
            asset: None,
        };
        assert_eq!(
            should_notify(&info, None),
            Some(("0.3.0", "https://example.com/v0.3.0"))
        );
        assert_eq!(should_notify(&info, Some("0.3.0")), None);
        assert_eq!(should_notify(&info, Some("v0.3.0")), None);
        assert_eq!(
            should_notify(&info, Some("0.2.5")),
            Some(("0.3.0", "https://example.com/v0.3.0"))
        );
    }
}
