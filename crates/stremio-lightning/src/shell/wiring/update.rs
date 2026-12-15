//! Startup update check, verified in-app download/apply, and header button callbacks.
//!
//! Projects typed `plumbing::update_session` state onto `UpdateUi` and dispatches effects
//! without reading state back out of Slint strings or re-validating assets.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use slint::{ComponentHandle, Weak};

use super::Wiring;
use crate::app::{App, ScreenMask};
use crate::plumbing::update_session::{
    format_progress, resolve_apply_result, ApplyEffect, InstallPlan, UpdateSession, UpdateSnapshot,
};
use crate::plumbing::{links, logs, self_update, update};
use crate::screens::mods;
use crate::{MainWindow, UpdateUi};

const STARTUP_CHECK_DELAY: Duration = Duration::from_secs(5);

fn project_snapshot(window: &Weak<MainWindow>, snap: UpdateSnapshot) {
    let _ = window.upgrade_in_event_loop(move |window| {
        let ui = window.global::<UpdateUi>();
        ui.set_available_version(snap.available_version.into());
        ui.set_release_url(snap.release_url.into());
        ui.set_asset_url(snap.asset_url.into());
        ui.set_asset_sha256(snap.asset_sha256.into());
        if snap.clear_download_status {
            ui.set_download_status("".into());
        }
    });
}

pub(super) fn apply_update_info(
    app: &App,
    session: &Arc<Mutex<UpdateSession>>,
    window: &Weak<MainWindow>,
    info: &update::UpdateInfo,
    respect_dismissed: bool,
) {
    let dismissed = if respect_dismissed {
        app.local_settings().read().dismissed_update_version.clone()
    } else {
        None
    };
    let snap = session
        .lock()
        .unwrap()
        .record_check(info, dismissed.as_deref());
    if let Some(version) = &snap.notify_version {
        if respect_dismissed {
            app.logs().record(
                logs::Source::App,
                "Update",
                logs::Level::Info,
                format!("A newer version is available: {version}."),
            );
        }
    }
    project_snapshot(window, snap);
}

fn set_status(window: &Weak<MainWindow>, status: String) {
    let _ = window.upgrade_in_event_loop(move |w| {
        w.global::<UpdateUi>().set_download_status(status.into());
    });
}

impl Wiring {
    pub(crate) fn spawn_startup_update_check(&self) {
        let app = self.app.clone();
        let session = self.update_session.clone();
        let window = self.window.clone();
        self.handle.spawn(async move {
            tokio::time::sleep(STARTUP_CHECK_DELAY).await;
            match update::check_app_update(mods::about::VERSION).await {
                Ok(info) => apply_update_info(&app, &session, &window, &info, true),
                Err(error) => {
                    app.logs()
                        .record(logs::Source::App, "Update", logs::Level::Warn, &error);
                }
            }
        });
    }

    fn open_update_release(&self) {
        let plan = self.update_session.lock().unwrap().begin_install();
        match plan {
            InstallPlan::Busy | InstallPlan::NoUpdate => {}
            InstallPlan::OpenReleaseUrl(url) => {
                if !url.is_empty() {
                    links::open(&url);
                }
            }
            InstallPlan::DownloadAndApply(job) => {
                if let Some(window) = self.window.upgrade() {
                    window
                        .global::<UpdateUi>()
                        .set_download_status("Downloading...".into());
                }
                let app = self.app.clone();
                let session = self.update_session.clone();
                let weak = self.window.clone();
                self.handle.spawn(async move {
                    let mut last_pct = None;
                    let dl =
                        self_update::download_and_verify(&job.asset, &job.dest, |done, tot| {
                            if let Some(text) = format_progress(done, tot, &mut last_pct) {
                                set_status(&weak, text);
                            }
                        })
                        .await;

                    if let Err(err) = dl {
                        session.lock().unwrap().finish_install();
                        app.logs()
                            .record(logs::Source::App, "Update", logs::Level::Warn, &err);
                        set_status(&weak, String::new());
                        if !job.release_url.is_empty() {
                            links::open(&job.release_url);
                        }
                        return;
                    }

                    set_status(&weak, "Installing...".into());
                    let effect = resolve_apply_result(
                        &job.version,
                        &job.release_url,
                        self_update::apply_update(&job.kind, &job.dest),
                    );
                    session.lock().unwrap().finish_install();
                    match effect {
                        ApplyEffect::ExitToInstall { log } => {
                            app.logs()
                                .record(logs::Source::App, "Update", logs::Level::Info, log);
                            let _ = slint::quit_event_loop();
                        }
                        ApplyEffect::OpenedInstaller { log } => {
                            set_status(&weak, String::new());
                            app.logs()
                                .record(logs::Source::App, "Update", logs::Level::Info, log);
                        }
                        ApplyEffect::FallbackOpenUrl { log, url } => {
                            app.logs()
                                .record(logs::Source::App, "Update", logs::Level::Warn, log);
                            set_status(&weak, String::new());
                            if let Some(url) = url {
                                links::open(&url);
                            }
                        }
                    }
                });
            }
        }
    }

    fn dismiss_update(&self) {
        let dismissed = self.update_session.lock().unwrap().dismiss();
        project_snapshot(
            &self.window,
            UpdateSnapshot {
                clear_download_status: true,
                ..UpdateSnapshot::default()
            },
        );
        if let Some(version) = dismissed {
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
