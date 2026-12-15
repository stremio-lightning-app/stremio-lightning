//! Slint-free app update lifecycle orchestrator (`UpdateSession`).
//!
//! Owns the checked update metadata, single `InstallKind` detection, busy guard, progress
//! throttling, dismissal state, and apply-or-fallback decisions so `shell/wiring/update.rs`
//! never reads state back out of Slint `UpdateUi` strings or re-validates assets twice.

use std::path::PathBuf;

use super::self_update::{self, ApplyOutcome, InstallKind, UpdateAsset};
use super::update::{self, UpdateInfo};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct UpdateSnapshot {
    pub(crate) available_version: String,
    pub(crate) release_url: String,
    pub(crate) asset_url: String,
    pub(crate) asset_sha256: String,
    pub(crate) clear_download_status: bool,
    pub(crate) notify_version: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct InstallJob {
    pub(crate) version: String,
    pub(crate) release_url: String,
    pub(crate) asset: UpdateAsset,
    pub(crate) kind: InstallKind,
    pub(crate) dest: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum InstallPlan {
    Busy,
    NoUpdate,
    OpenReleaseUrl(String),
    DownloadAndApply(InstallJob),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ApplyEffect {
    ExitToInstall { log: String },
    OpenedInstaller { log: String },
    FallbackOpenUrl { log: String, url: Option<String> },
}

#[derive(Clone, Debug)]
struct AvailableUpdate {
    version: String,
    release_url: String,
    asset: Option<UpdateAsset>,
    kind: InstallKind,
    stage_path: Option<PathBuf>,
}

#[derive(Default)]
pub(crate) struct UpdateSession {
    available: Option<AvailableUpdate>,
    busy: bool,
}

impl UpdateSession {
    pub(crate) fn record_check(
        &mut self,
        info: &UpdateInfo,
        dismissed_version: Option<&str>,
    ) -> UpdateSnapshot {
        self.record_check_with_kind(info, dismissed_version, self_update::detect_install_kind())
    }

    fn record_check_with_kind(
        &mut self,
        info: &UpdateInfo,
        dismissed_version: Option<&str>,
        kind: InstallKind,
    ) -> UpdateSnapshot {
        let Some((version, release_url)) = update::should_notify(info, dismissed_version) else {
            self.available = None;
            return UpdateSnapshot {
                clear_download_status: true,
                ..UpdateSnapshot::default()
            };
        };
        let version = version.to_owned();
        let release_url = release_url.to_owned();
        let asset = info.asset.clone();
        let stage_path = kind.stage_path(&version);
        let (asset_url, asset_sha256) = match &asset {
            Some(a) => (a.url.clone(), a.sha256.clone()),
            None => (String::new(), String::new()),
        };
        self.available = Some(AvailableUpdate {
            version: version.clone(),
            release_url: release_url.clone(),
            asset,
            kind,
            stage_path,
        });
        UpdateSnapshot {
            available_version: version.clone(),
            release_url,
            asset_url,
            asset_sha256,
            clear_download_status: false,
            notify_version: Some(version),
        }
    }

    pub(crate) fn begin_install(&mut self) -> InstallPlan {
        if self.busy {
            return InstallPlan::Busy;
        }
        let Some(avail) = self.available.as_ref() else {
            return InstallPlan::NoUpdate;
        };
        match (avail.asset.clone(), avail.stage_path.clone()) {
            (Some(asset), Some(dest)) => {
                self.busy = true;
                InstallPlan::DownloadAndApply(InstallJob {
                    version: avail.version.clone(),
                    release_url: avail.release_url.clone(),
                    asset,
                    kind: avail.kind.clone(),
                    dest,
                })
            }
            _ => InstallPlan::OpenReleaseUrl(avail.release_url.clone()),
        }
    }

    pub(crate) fn finish_install(&mut self) {
        self.busy = false;
    }

    pub(crate) fn dismiss(&mut self) -> Option<String> {
        self.busy = false;
        self.available
            .take()
            .map(|a| update::normalize_version(&a.version))
            .filter(|v| !v.is_empty())
    }
}

pub(crate) fn format_progress(
    done: u64,
    total: Option<u64>,
    last_pct: &mut Option<u64>,
) -> Option<String> {
    let total = total.filter(|&t| t > 0)?;
    let pct = (done.saturating_mul(100) / total).min(100);
    if *last_pct == Some(pct) {
        return None;
    }
    *last_pct = Some(pct);
    Some(format!("Downloading {pct}%"))
}

pub(crate) fn resolve_apply_result(
    version: &str,
    release_url: &str,
    result: Result<ApplyOutcome, String>,
) -> ApplyEffect {
    match result {
        Ok(ApplyOutcome::ExitToInstall) => ApplyEffect::ExitToInstall {
            log: format!("Launching update {version} and exiting."),
        },
        Ok(ApplyOutcome::OpenedInstaller) => ApplyEffect::OpenedInstaller {
            log: format!("Opened verified installer for {version}."),
        },
        Err(err) => ApplyEffect::FallbackOpenUrl {
            log: err,
            url: (!release_url.is_empty()).then(|| release_url.to_owned()),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_info(with_asset: bool) -> UpdateInfo {
        UpdateInfo {
            current_version: "0.2.0".to_owned(),
            new_version: Some("0.3.0".to_owned()),
            release_url: Some("https://github.com/stremio-lightning-app/stremio-lightning/releases/tag/v0.3.0".to_owned()),
            asset: with_asset.then(|| UpdateAsset {
                url: "https://github.com/stremio-lightning-app/stremio-lightning/releases/download/v0.3.0/app.AppImage".to_owned(),
                sha256: "a".repeat(64),
            }),
        }
    }

    #[test]
    fn check_install_busy_and_dismiss_flow_without_slint_state() {
        let mut session = UpdateSession::default();
        assert_eq!(session.begin_install(), InstallPlan::NoUpdate);

        // Dismissed version suppresses update notification.
        let suppressed = session.record_check_with_kind(
            &sample_info(true),
            Some("0.3.0"),
            InstallKind::ExternalManaged,
        );
        assert!(suppressed.available_version.is_empty());
        assert!(suppressed.clear_download_status);

        // Unsupported install kind falls back to opening the release URL.
        let snap =
            session.record_check_with_kind(&sample_info(true), None, InstallKind::ExternalManaged);
        assert_eq!(snap.available_version, "0.3.0");
        assert!(matches!(
            session.begin_install(),
            InstallPlan::OpenReleaseUrl(_)
        ));

        // Supported install kind with verified asset starts a DownloadAndApply job and sets busy.
        let kind = InstallKind::LinuxAppImage(PathBuf::from("/tmp/Stremio.AppImage"));
        let snap2 = session.record_check_with_kind(&sample_info(true), None, kind);
        assert_eq!(snap2.notify_version.as_deref(), Some("0.3.0"));
        assert!(matches!(
            session.begin_install(),
            InstallPlan::DownloadAndApply(_)
        ));
        assert_eq!(session.begin_install(), InstallPlan::Busy);

        session.finish_install();
        assert_eq!(session.dismiss().as_deref(), Some("0.3.0"));
        assert_eq!(session.begin_install(), InstallPlan::NoUpdate);
    }

    #[test]
    fn progress_deduplicates_percent_and_apply_maps_fallback() {
        let mut last = None;
        assert_eq!(
            format_progress(50, Some(100), &mut last).as_deref(),
            Some("Downloading 50%")
        );
        assert_eq!(format_progress(50, Some(100), &mut last), None);
        assert_eq!(
            format_progress(100, Some(100), &mut last).as_deref(),
            Some("Downloading 100%")
        );

        assert!(matches!(
            resolve_apply_result(
                "0.3.0",
                "https://example.com",
                Ok(ApplyOutcome::ExitToInstall)
            ),
            ApplyEffect::ExitToInstall { .. }
        ));
        assert!(matches!(
            resolve_apply_result("0.3.0", "https://example.com", Err("boom".to_owned())),
            ApplyEffect::FallbackOpenUrl { url: Some(_), .. }
        ));
    }
}
