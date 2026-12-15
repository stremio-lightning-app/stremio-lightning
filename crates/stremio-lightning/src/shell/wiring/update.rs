//! Startup update check, verified in-app download/apply, and header button callbacks.

use std::time::Duration;

use slint::{ComponentHandle, Weak};

use super::Wiring;
use crate::app::{App, ScreenMask};
use crate::plumbing::{links, logs, self_update, update};
use crate::screens::mods;
use crate::{MainWindow, UpdateUi};

const STARTUP_CHECK_DELAY: Duration = Duration::from_secs(5);

pub(super) fn apply_update_info(
    app: &App,
    window: &Weak<MainWindow>,
    info: &update::UpdateInfo,
    respect_dismissed: bool,
) {
    let dismissed = if respect_dismissed {
        app.local_settings().read().dismissed_update_version.clone()
    } else {
        None
    };
    let target = update::should_notify(info, dismissed.as_deref())
        .map(|(version, url)| (version.to_owned(), url.to_owned(), info.asset.clone()));

    if let Some((version, _, _)) = &target {
        if respect_dismissed {
            app.logs().record(
                logs::Source::App,
                "Update",
                logs::Level::Info,
                format!("A newer version is available: {version}."),
            );
        }
    }

    let _ = window.upgrade_in_event_loop(move |window| {
        let ui = window.global::<UpdateUi>();
        match target {
            Some((version, url, asset)) => {
                ui.set_available_version(version.into());
                ui.set_release_url(url.into());
                match asset {
                    Some(a) => {
                        ui.set_asset_url(a.url.into());
                        ui.set_asset_sha256(a.sha256.into());
                    }
                    None => {
                        ui.set_asset_url("".into());
                        ui.set_asset_sha256("".into());
                    }
                }
            }
            None => {
                ui.set_available_version("".into());
                ui.set_release_url("".into());
                ui.set_asset_url("".into());
                ui.set_asset_sha256("".into());
                ui.set_download_status("".into());
            }
        }
    });
}

fn set_status(window: &Weak<MainWindow>, status: String) {
    let _ = window.upgrade_in_event_loop(move |w| {
        w.global::<UpdateUi>().set_download_status(status.into());
    });
}

impl Wiring {
    pub(crate) fn spawn_startup_update_check(&self) {
        let app = self.app.clone();
        let window = self.window.clone();
        self.handle.spawn(async move {
            tokio::time::sleep(STARTUP_CHECK_DELAY).await;
            match update::check_app_update(mods::about::VERSION).await {
                Ok(info) => apply_update_info(&app, &window, &info, true),
                Err(error) => {
                    app.logs()
                        .record(logs::Source::App, "Update", logs::Level::Warn, &error);
                }
            }
        });
    }

    fn open_update_release(&self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let ui = window.global::<UpdateUi>();
        if !ui.get_download_status().is_empty() {
            return;
        }
        let version = ui.get_available_version().to_string();
        let release_url = ui.get_release_url().to_string();
        let asset_url = ui.get_asset_url().to_string();
        let asset_sha = ui.get_asset_sha256().to_string();

        let kind = self_update::detect_install_kind();
        let Some(dest) = kind.stage_path(&version) else {
            if !release_url.is_empty() {
                links::open(&release_url);
            }
            return;
        };
        let Some(asset) = self_update::validate_asset(&asset_url, &asset_sha) else {
            if !release_url.is_empty() {
                links::open(&release_url);
            }
            return;
        };

        ui.set_download_status("Downloading...".into());
        let app = self.app.clone();
        let weak = self.window.clone();
        self.handle.spawn(async move {
            let mut last_pct: Option<u64> = None;
            let dl = self_update::download_and_verify(&asset, &dest, |done, total| {
                if let Some(total) = total.filter(|&t| t > 0) {
                    let pct = (done.saturating_mul(100) / total).min(100);
                    if last_pct != Some(pct) {
                        last_pct = Some(pct);
                        set_status(&weak, format!("Downloading {pct}%"));
                    }
                }
            })
            .await;

            if let Err(err) = dl {
                app.logs()
                    .record(logs::Source::App, "Update", logs::Level::Warn, &err);
                set_status(&weak, String::new());
                if !release_url.is_empty() {
                    links::open(&release_url);
                }
                return;
            }

            set_status(&weak, "Installing...".into());
            match self_update::apply_update(&kind, &dest) {
                Ok(self_update::ApplyOutcome::ExitToInstall) => {
                    app.logs().record(
                        logs::Source::App,
                        "Update",
                        logs::Level::Info,
                        format!("Launching update {version} and exiting."),
                    );
                    let _ = slint::quit_event_loop();
                }
                Ok(self_update::ApplyOutcome::OpenedInstaller) => {
                    set_status(&weak, String::new());
                    app.logs().record(
                        logs::Source::App,
                        "Update",
                        logs::Level::Info,
                        format!("Opened verified installer for {version}."),
                    );
                }
                Err(err) => {
                    app.logs()
                        .record(logs::Source::App, "Update", logs::Level::Warn, &err);
                    set_status(&weak, String::new());
                    if !release_url.is_empty() {
                        links::open(&release_url);
                    }
                }
            }
        });
    }

    fn dismiss_update(&self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let ui = window.global::<UpdateUi>();
        let version = update::normalize_version(ui.get_available_version().as_str());
        ui.set_available_version("".into());
        ui.set_release_url("".into());
        ui.set_asset_url("".into());
        ui.set_asset_sha256("".into());
        ui.set_download_status("".into());
        if !version.is_empty() {
            self.app
                .local_settings()
                .update(ScreenMask::EMPTY, |extras| {
                    extras.dismissed_update_version = Some(version);
                });
        }
    }
}

pub(super) fn wire(window: &MainWindow, wiring: &Wiring) {
    let ui = window.global::<UpdateUi>();
    let w = wiring.clone();
    ui.on_open_release(move || w.open_update_release());
    let w = wiring.clone();
    ui.on_dismiss(move || w.dismiss_update());
}
