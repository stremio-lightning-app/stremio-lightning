//! Deep `ModsHandle` (consolidating all Mods state under a single `ModsState` mutex and returning
//! typed shell effects) and `AuthHandle` views into `AppStore`.

use std::sync::Arc;

use super::local_settings::LocalSettingsHandle;
pub(crate) use super::mods_state::{toggle_effect, ModsState};
pub use super::mods_state::{DisarmTimer, ModsEffect, ModsOutcome};
use super::store::AppStore;
use super::{ArmedMod, ScreenMask};
use crate::plumbing::logs::{Level, Source};
use crate::plumbing::theme::store as theme_store;
use crate::screens::mods::catalogue::Kind;
use crate::screens::{auth, mods};

pub struct ModsHandle<'a>(pub(crate) &'a Arc<AppStore>);

impl ModsHandle<'_> {
    pub fn view(&self) -> Arc<mods::Data> {
        self.0.snapshot.lock().unwrap().mods.clone()
    }

    pub fn init(&self) -> (Arc<mods::Data>, bool) {
        let shown = mods::builtin::skip_submit_shown(&LocalSettingsHandle(self.0).read());
        let data = self.rebuild(None);
        self.0.mods.lock().unwrap().plugin = data.plugin.clone();
        (data, shown)
    }

    pub fn select_page(&self, id: &str) -> ModsOutcome {
        let page = mods::Page::from_id(id);
        let had_armed = {
            let mut state = self.0.mods.lock().unwrap();
            if page != mods::Page::Settings {
                state.edits = mods::settings::Edits::default();
            }
            state.page = page;
            state.armed.take().is_some()
        };
        if matches!(page, mods::Page::Themes | mods::Page::About) {
            self.reload_installed_themes();
        }
        ModsOutcome {
            data: self.rebuild(None),
            page: Some(page.id()),
            disarm_timer: stop_if(had_armed),
            effect: ModsEffect::None,
        }
    }

    pub fn toggle(&self, filename: &str, enabled: bool) -> Option<ModsOutcome> {
        let (had_armed, page) = {
            let mut state = self.0.mods.lock().unwrap();
            (state.armed.take().is_some(), state.page)
        };
        let Some(kind) = page.kind() else {
            if had_armed {
                self.sync_snapshot_armed(None);
            }
            return None;
        };
        let notice = LocalSettingsHandle(self.0).update(ScreenMask::EMPTY, |extras| match kind {
            Kind::Plugin => {
                mods::builtin::set_enabled(extras, filename, enabled);
                None
            }
            Kind::Theme => mods::catalogue::set_theme_enabled(extras, filename, enabled),
        });
        self.record_notice(kind, filename, notice.as_ref());
        Some(ModsOutcome {
            data: self.rebuild(None),
            page: None,
            disarm_timer: stop_if(had_armed),
            effect: toggle_effect(kind, filename, enabled),
        })
    }

    pub fn pick_plugin(&self, filename: String) -> ModsOutcome {
        let extras = LocalSettingsHandle(self.0).read();
        let next_edits = if filename.is_empty() {
            mods::settings::Edits::default()
        } else {
            mods::settings::edits(&filename, &extras)
        };
        {
            let mut state = self.0.mods.lock().unwrap();
            state.edits = next_edits;
            state.plugin = filename;
        }
        self.select_page(mods::Page::Settings.id())
    }

    pub fn edit_setting(&self, key: &str, value: &serde_json::Value) -> Arc<mods::Data> {
        mods::settings::set_value(&mut self.0.mods.lock().unwrap().edits, key, value);
        self.rebuild(None)
    }

    pub fn save_settings(&self) -> Option<ModsOutcome> {
        let mut edits = self.0.mods.lock().unwrap().edits.clone();
        if edits.filename.is_empty() {
            return None;
        }
        let filename = edits.filename.clone();
        if !edits.dirty() {
            return Some(self.simple_outcome(Some(mods::Notice::said("Nothing to save."))));
        }
        let saved = LocalSettingsHandle(self.0).update_if(ScreenMask::EMPTY, |extras| {
            let saved = mods::settings::save(&mut edits, extras);
            (saved.written, saved)
        });
        self.0.mods.lock().unwrap().edits = edits;
        if saved.written {
            let shown = mods::builtin::skip_submit_shown(&LocalSettingsHandle(self.0).read());
            let _ = saved.values;
            Some(ModsOutcome {
                data: self.rebuild(Some(mods::Notice::said(format!("Saved {filename}.")))),
                page: None,
                disarm_timer: DisarmTimer::Unchanged,
                effect: ModsEffect::SyncSkipSubmitButton(shown),
            })
        } else {
            let msg = format!("{filename}: {}", saved.error);
            Some(self.simple_outcome(Some(mods::Notice::failed(msg))))
        }
    }

    pub fn arm_or_remove(&self, id: &str) -> Option<ModsOutcome> {
        let (page, armed_now) = {
            let mut state = self.0.mods.lock().unwrap();
            let page = state.page;
            page.kind()?;
            let pressed = ArmedMod {
                id: id.to_owned(),
                page: page.id().to_owned(),
            };
            if state.armed.as_ref() != Some(&pressed) {
                state.armed = Some(pressed);
                (page, true)
            } else {
                state.armed = None;
                (page, false)
            }
        };
        if armed_now {
            return Some(ModsOutcome {
                data: self.sync_snapshot_armed(Some(id.to_owned())),
                page: None,
                disarm_timer: DisarmTimer::Start,
                effect: ModsEffect::None,
            });
        }
        let kind = page.kind()?;
        let notice = LocalSettingsHandle(self.0).update(ScreenMask::EMPTY, |extras| match kind {
            Kind::Plugin => mods::catalogue::non_removable_plugin_notice(id),
            Kind::Theme => match mods::builtin::get_theme(id) {
                Some(b) => mods::catalogue::builtin_not_removable(b.name),
                None => {
                    let deleted = theme_store::delete(&self.0.data_dir, id);
                    mods::catalogue::finish_theme_remove(extras, id, deleted)
                }
            },
        });
        if kind == Kind::Theme {
            self.reload_installed_themes();
        }
        self.record_notice(kind, id, Some(&notice));
        Some(ModsOutcome {
            data: self.rebuild(Some(notice)),
            page: None,
            disarm_timer: DisarmTimer::Stop,
            effect: if kind == Kind::Theme {
                ModsEffect::ApplyThemes
            } else {
                ModsEffect::None
            },
        })
    }

    pub fn dismiss_remove(&self) -> Option<Arc<mods::Data>> {
        self.0
            .mods
            .lock()
            .unwrap()
            .armed
            .take()
            .map(|_| self.sync_snapshot_armed(None))
    }

    pub fn disarm_timeout(&self) {
        if self.0.mods.lock().unwrap().armed.take().is_some() {
            let _ = self.sync_snapshot_armed(None);
            self.0.mark_dirty(ScreenMask::MODS);
        }
    }

    pub fn clearing(&self) -> bool {
        self.0.mods.lock().unwrap().clearing
    }

    pub fn set_clearing(&self, armed: bool) -> bool {
        std::mem::replace(&mut self.0.mods.lock().unwrap().clearing, armed)
    }

    pub fn set_export(&self, path: Option<String>) {
        self.0.mods.lock().unwrap().export = path;
    }

    pub fn with_log_selection<R>(
        &self,
        f: impl FnOnce(&mut mods::log_selection::LogSelection) -> R,
    ) -> R {
        f(&mut self.0.mods.lock().unwrap().log_selection)
    }

    pub fn log_selection(&self) -> mods::log_selection::LogSelection {
        self.0.mods.lock().unwrap().log_selection.clone()
    }

    pub fn reload_installed_themes(&self) {
        *self.0.installed_themes.lock().unwrap() = theme_store::list(&self.0.data_dir);
    }

    pub fn rebuild(&self, notice: Option<mods::Notice>) -> Arc<mods::Data> {
        let mut data = self.0.build_mods_data();
        let mut slot = self.0.snapshot.lock().unwrap();
        data.notice = notice.unwrap_or_else(|| slot.mods.notice.clone());
        let arc = Arc::new(data);
        slot.mods = arc.clone();
        drop(slot);
        self.0.mark_dirty(ScreenMask::MODS);
        arc
    }

    pub fn publish_logs(&self) -> Arc<mods::Data> {
        self.0.refresh_mods_logs();
        self.0.snapshot.lock().unwrap().mods.clone()
    }

    fn simple_outcome(&self, notice: Option<mods::Notice>) -> ModsOutcome {
        ModsOutcome {
            data: self.rebuild(notice),
            page: None,
            disarm_timer: DisarmTimer::Unchanged,
            effect: ModsEffect::None,
        }
    }

    fn sync_snapshot_armed(&self, id: Option<String>) -> Arc<mods::Data> {
        let mut slot = self.0.snapshot.lock().unwrap();
        let mut next = (*slot.mods).clone();
        next.armed = id;
        let arc = Arc::new(next);
        slot.mods = arc.clone();
        arc
    }

    fn record_notice(&self, kind: Kind, filename: &str, notice: Option<&mods::Notice>) {
        let Some(notice) = notice else { return };
        let source = match kind {
            Kind::Plugin => Source::Plugin,
            Kind::Theme => Source::Theme,
        };
        let level = if notice.failed {
            Level::Error
        } else {
            Level::Info
        };
        self.0
            .logs
            .record(source, filename, level, notice.text.clone());
    }
}

fn stop_if(had_armed: bool) -> DisarmTimer {
    if had_armed {
        DisarmTimer::Stop
    } else {
        DisarmTimer::Unchanged
    }
}

pub struct AuthHandle<'a>(pub(crate) &'a Arc<AppStore>);
impl AuthHandle<'_> {
    pub fn generation(&self) -> auth::Generation {
        self.0.auth.clone()
    }
}

#[cfg(test)]
#[path = "mods_handle_tests.rs"]
mod tests;
