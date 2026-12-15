//! Deep local-settings handle (`LocalSettingsHandle`) on `App`.
//!
//! Owns snapshot reads (`Arc<LocalExtras>`), serialized atomic disk writes to
//! `<data_dir>/settings.json`, and automatic `ScreenMask` invalidation so `shell/` never
//! holds a raw mutex guard over `LocalExtras` or calls `LocalExtras::save()` manually.

use std::sync::Arc;

use super::store::AppStore;
use super::ScreenMask;
use crate::plumbing::local_settings::LocalExtras;

/// Deep handle for reading and transactionally updating local settings (`settings.json`).
pub struct LocalSettingsHandle<'a>(pub(crate) &'a AppStore);

impl LocalSettingsHandle<'_> {
    /// Returns an O(1) shared snapshot of the current `LocalExtras`.
    pub fn read(&self) -> Arc<LocalExtras> {
        self.0.read_local_extras()
    }

    /// Mutates `LocalExtras` under a single serialized lock, atomically persists to disk,
    /// and materializes + marks dirty every screen in `invalidate`.
    pub fn update<R>(&self, invalidate: ScreenMask, f: impl FnOnce(&mut LocalExtras) -> R) -> R {
        self.update_if(invalidate, |extras| (true, f(extras)))
    }

    /// Mutates a working copy of `LocalExtras` under lock and commits, persists, and
    /// invalidates `invalidate` only when `f` returns `(true, out)`.
    pub fn update_if<R>(
        &self,
        invalidate: ScreenMask,
        f: impl FnOnce(&mut LocalExtras) -> (bool, R),
    ) -> R {
        let (changed, out) = {
            let mut guard = self.0.local_extras.lock().unwrap();
            let mut next = (**guard).clone();
            let (changed, out) = f(&mut next);
            if changed {
                let committed = Arc::new(next);
                committed.save(&self.0.data_dir);
                *guard = committed;
            }
            (changed, out)
        };
        if changed && !invalidate.is_empty() {
            let rebuilt = self.0.materialize(invalidate);
            self.0.mark_dirty(rebuilt);
        }
        out
    }

    /// Fallible variant of `update`: commits, persists, and invalidates only on `Ok(v)`.
    pub fn try_update<T, E>(
        &self,
        invalidate: ScreenMask,
        f: impl FnOnce(&mut LocalExtras) -> Result<T, E>,
    ) -> Result<T, E> {
        self.update_if(invalidate, |extras| match f(extras) {
            Ok(v) => (true, Ok(v)),
            Err(e) => (false, Err(e)),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    use crate::app::{App, AppNotice, ScreenMask};
    use crate::plumbing::local_settings::LocalExtras;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "stremio-local-settings-handle-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn transactional_update_persists_invalidates_and_rolls_back_on_err() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let dir = temp_dir("tx");
        let app = App::start(dir.clone(), rt.handle()).unwrap();
        let dirty_notices = Arc::new(AtomicUsize::new(0));
        let notices_c = Arc::clone(&dirty_notices);
        app.set_observer(move |n| {
            if matches!(n, AppNotice::Dirty) {
                notices_c.fetch_add(1, Ordering::SeqCst);
            }
        });
        let _ = app.take_dirty();
        dirty_notices.store(0, Ordering::SeqCst);

        // Snapshot before update stays immutable even after committing a new snapshot.
        let before = app.local_settings().read();
        assert!(!before.wrap_streams);

        app.local_settings().update(ScreenMask::SETTINGS, |extras| {
            extras.wrap_streams = true;
        });
        assert!(!before.wrap_streams);
        assert!(app.local_settings().read().wrap_streams);
        assert!(LocalExtras::load(&dir).wrap_streams);
        assert!(app.take_dirty().contains(ScreenMask::SETTINGS));
        assert!(dirty_notices.load(Ordering::SeqCst) >= 1);

        // Failed try_update must discard mutation, skip disk write, and skip invalidation.
        let res: Result<(), &'static str> =
            app.local_settings()
                .try_update(ScreenMask::SETTINGS, |extras| {
                    extras.wrap_streams = false;
                    Err("rejected")
                });
        assert_eq!(res, Err("rejected"));
        assert!(app.local_settings().read().wrap_streams);
        assert!(LocalExtras::load(&dir).wrap_streams);
        assert!(app.take_dirty().is_empty());

        // update_if with changed == false must also be a no-op.
        let tag = app.local_settings().update_if(ScreenMask::BOARD, |extras| {
            extras.pause_on_lost_focus = true;
            (false, 42)
        });
        assert_eq!(tag, 42);
        assert!(!app.local_settings().read().pause_on_lost_focus);
        assert!(app.take_dirty().is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
