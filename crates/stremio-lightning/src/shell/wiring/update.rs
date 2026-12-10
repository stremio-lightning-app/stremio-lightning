//! Startup update check and top-header update button callbacks.

use std::time::Duration;

use slint::{ComponentHandle, Weak};

use super::Wiring;
use crate::app::App;
use crate::plumbing::{links, logs, update};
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
        app.local_extras().dismissed_update_version.clone()
    } else {
        None
    };
    let target = update::should_notify(info, dismissed.as_deref())
        .map(|(version, url)| (version.to_owned(), url.to_owned()));

    if let Some((version, _)) = &target {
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
            Some((version, url)) => {
                ui.set_available_version(version.into());
                ui.set_release_url(url.into());
            }
            None => {
                ui.set_available_version("".into());
                ui.set_release_url("".into());
            }
        }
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
        let url = window.global::<UpdateUi>().get_release_url().to_string();
        if !url.is_empty() {
            links::open(&url);
        }
    }

    fn dismiss_update(&self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let ui = window.global::<UpdateUi>();
        let version = update::normalize_version(ui.get_available_version().as_str());
        ui.set_available_version("".into());
        ui.set_release_url("".into());
        if !version.is_empty() {
            let mut extras = self.app.local_extras();
            extras.dismissed_update_version = Some(version);
            extras.save(self.app.data_dir());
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
