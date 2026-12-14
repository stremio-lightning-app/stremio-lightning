//! Startup local bucket loading and Board/Search catalog range sync for `AppStore`.

use stremio_core::constants::{
    LIBRARY_RECENT_STORAGE_KEY, LIBRARY_STORAGE_KEY, NOTIFICATIONS_STORAGE_KEY,
    PROFILE_STORAGE_KEY, SEARCH_HISTORY_STORAGE_KEY, STREAMING_SERVER_URLS_STORAGE_KEY,
    STREAMS_STORAGE_KEY,
};
use stremio_core::runtime::msg::{Action, ActionCatalogsWithExtra};
use stremio_core::runtime::{Env, EnvError, RuntimeAction};
use stremio_core::types::library::LibraryBucket;
use stremio_core::types::notifications::NotificationsBucket;
use stremio_core::types::profile::{Profile, UID};
use stremio_core::types::search_history::SearchHistoryBucket;
use stremio_core::types::server_urls::ServerUrlsBucket;
use stremio_core::types::streams::StreamsBucket;

use super::build::StoredBuckets;
use super::store::AppStore;
use super::AppModelField;
use crate::plumbing::env::AppEnv;
use crate::plumbing::logs::{Level, Logs, Source};
use crate::screens::search;

fn unwrap_or_log<T>(result: Result<Option<T>, EnvError>, key: &str, logs: &Logs) -> Option<T> {
    match result {
        Ok(value) => value,
        Err(err) => {
            logs.record(
                Source::App,
                "Storage",
                Level::Warn,
                format!("Ignoring unreadable {key}: {}", err.message()),
            );
            None
        }
    }
}

pub(crate) fn load_profile(tokio: &tokio::runtime::Handle, logs: &Logs) -> Profile {
    let result = tokio.block_on(AppEnv::get_storage::<Profile>(PROFILE_STORAGE_KEY));
    unwrap_or_log(result, PROFILE_STORAGE_KEY, logs).unwrap_or_default()
}

/// Loads persisted core buckets for `uid`, logging read/parse errors and dropping foreign accounts.
pub(crate) fn load_stored_buckets(
    tokio: &tokio::runtime::Handle,
    uid: UID,
    logs: &Logs,
) -> StoredBuckets {
    let (recent, other, streams, server_urls, notifications, search_history) =
        tokio.block_on(async {
            tokio::join!(
                AppEnv::get_storage::<LibraryBucket>(LIBRARY_RECENT_STORAGE_KEY),
                AppEnv::get_storage::<LibraryBucket>(LIBRARY_STORAGE_KEY),
                AppEnv::get_storage::<StreamsBucket>(STREAMS_STORAGE_KEY),
                AppEnv::get_storage::<ServerUrlsBucket>(STREAMING_SERVER_URLS_STORAGE_KEY),
                AppEnv::get_storage::<NotificationsBucket>(NOTIFICATIONS_STORAGE_KEY),
                AppEnv::get_storage::<SearchHistoryBucket>(SEARCH_HISTORY_STORAGE_KEY),
            )
        });

    let mut library = LibraryBucket::new(uid.clone(), vec![]);
    if let Some(bucket) = unwrap_or_log(recent, LIBRARY_RECENT_STORAGE_KEY, logs) {
        library.merge_bucket(bucket);
    }
    if let Some(bucket) = unwrap_or_log(other, LIBRARY_STORAGE_KEY, logs) {
        library.merge_bucket(bucket);
    }
    let streams = unwrap_or_log(streams, STREAMS_STORAGE_KEY, logs)
        .unwrap_or_else(|| StreamsBucket::new(uid.clone()));
    let server_urls = unwrap_or_log(server_urls, STREAMING_SERVER_URLS_STORAGE_KEY, logs)
        .unwrap_or_else(|| ServerUrlsBucket::new::<AppEnv>(uid.clone()));
    let notifications = unwrap_or_log(notifications, NOTIFICATIONS_STORAGE_KEY, logs)
        .unwrap_or_else(|| NotificationsBucket::new::<AppEnv>(uid.clone(), vec![]));
    let search_history = unwrap_or_log(search_history, SEARCH_HISTORY_STORAGE_KEY, logs)
        .unwrap_or_else(|| SearchHistoryBucket::new(uid.clone()));

    StoredBuckets {
        library,
        streams,
        server_urls,
        notifications,
        search_history,
    }
    .for_uid(uid)
}

impl AppStore {
    pub(crate) fn sync_board_catalogs(&self) {
        let Ok(model) = self.runtime.model() else {
            return;
        };
        let ids: Vec<String> = model
            .ctx
            .profile
            .addons
            .iter()
            .map(|a| a.manifest.id.clone())
            .collect();
        let count = model.board.catalogs.len();
        drop(model);
        let sig = (ids, count);
        let mut known = self.board_catalogs.lock().unwrap();
        if known.as_ref() == Some(&sig) {
            return;
        }
        *known = Some(sig);
        drop(known);
        if count > 0 {
            self.runtime.dispatch(RuntimeAction {
                field: Some(AppModelField::Board),
                action: Action::CatalogsWithExtra(ActionCatalogsWithExtra::LoadRange(
                    0..count.saturating_sub(1),
                )),
            });
        }
    }

    pub(crate) fn sync_search_catalogs(&self) {
        let Ok(model) = self.runtime.model() else {
            return;
        };
        let query = search::active_query(&model);
        let count = model.search.catalogs.len();
        let has_unrequested = model
            .search
            .catalogs
            .iter()
            .any(|cat| cat.first().is_some_and(|p| p.content.is_none()));
        let ids: Vec<String> = model
            .ctx
            .profile
            .addons
            .iter()
            .map(|a| a.manifest.id.clone())
            .collect();
        drop(model);
        if query.is_empty() || count == 0 {
            *self.search_catalogs.lock().unwrap() = None;
            return;
        }
        let sig = (ids, query, count);
        let mut known = self.search_catalogs.lock().unwrap();
        if known.as_ref() == Some(&sig) && !has_unrequested {
            return;
        }
        *known = Some(sig);
        drop(known);
        self.runtime.dispatch(RuntimeAction {
            field: Some(AppModelField::Search),
            action: Action::CatalogsWithExtra(ActionCatalogsWithExtra::LoadRange(
                0..count.saturating_sub(1),
            )),
        });
    }
}
