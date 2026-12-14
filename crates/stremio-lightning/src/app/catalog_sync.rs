//! Startup local bucket loading and Board/Search catalog range sync for `AppStore`.

use stremio_core::constants::{
    LIBRARY_RECENT_STORAGE_KEY, LIBRARY_STORAGE_KEY, NOTIFICATIONS_STORAGE_KEY,
    SEARCH_HISTORY_STORAGE_KEY, STREAMING_SERVER_URLS_STORAGE_KEY, STREAMS_STORAGE_KEY,
};
use stremio_core::runtime::msg::{Action, ActionCatalogsWithExtra};
use stremio_core::runtime::{Env, RuntimeAction};
use stremio_core::types::library::LibraryBucket;
use stremio_core::types::notifications::NotificationsBucket;
use stremio_core::types::profile::UID;
use stremio_core::types::search_history::SearchHistoryBucket;
use stremio_core::types::server_urls::ServerUrlsBucket;
use stremio_core::types::streams::StreamsBucket;

use super::build::StoredBuckets;
use super::store::AppStore;
use super::AppModelField;
use crate::plumbing::env::AppEnv;
use crate::screens::search;

/// Loads persisted core buckets for `uid`, ignoring missing, corrupt, or foreign-account files.
pub(crate) fn load_stored_buckets(tokio: &tokio::runtime::Handle, uid: UID) -> StoredBuckets {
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
    if let Ok(Some(bucket)) = recent {
        library.merge_bucket(bucket);
    }
    if let Ok(Some(bucket)) = other {
        library.merge_bucket(bucket);
    }
    let streams = match streams {
        Ok(Some(bucket)) if bucket.uid == uid => bucket,
        _ => StreamsBucket::new(uid.clone()),
    };
    let server_urls = match server_urls {
        Ok(Some(bucket)) if bucket.uid == uid => bucket,
        _ => ServerUrlsBucket::new::<AppEnv>(uid.clone()),
    };
    let notifications = match notifications {
        Ok(Some(bucket)) if bucket.uid == uid => bucket,
        _ => NotificationsBucket::new::<AppEnv>(uid.clone(), vec![]),
    };
    let search_history = match search_history {
        Ok(Some(bucket)) if bucket.uid == uid => bucket,
        _ => SearchHistoryBucket::new(uid),
    };

    StoredBuckets {
        library,
        streams,
        server_urls,
        notifications,
        search_history,
    }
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
