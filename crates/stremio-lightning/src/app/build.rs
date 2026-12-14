//! Building the app: the initial state, the effects core wants run first, and the loads the
//! window needs before it can show anything.

use crate::plumbing::env::AppEnv;
use futures::channel::mpsc::Receiver;
use stremio_core::models::catalog_with_filters::CatalogWithFilters;
use stremio_core::models::catalogs_with_extra::Selected;
use stremio_core::models::continue_watching_preview::ContinueWatchingPreview;
use stremio_core::models::ctx::Ctx;
use stremio_core::models::installed_addons_with_filters::{
    InstalledAddonsRequest, InstalledAddonsWithFilters, Selected as InstalledSelected,
};
use stremio_core::models::library_with_filters::{
    LibraryRequest, LibraryRequestPage, LibraryWithFilters, NotRemovedFilter,
    Selected as LibrarySelected,
};
use stremio_core::models::local_search::LocalSearch;
use stremio_core::models::streaming_server::StreamingServer;
use stremio_core::runtime::msg::{Action, ActionCatalogsWithExtra, ActionCtx, ActionLoad};
use stremio_core::runtime::{RuntimeAction, RuntimeEvent};
use stremio_core::types::addon::Descriptor;
use stremio_core::types::events::DismissedEventsBucket;
use stremio_core::types::library::LibraryBucket;
use stremio_core::types::notifications::NotificationsBucket;
use stremio_core::types::profile::{Profile, UID};
use stremio_core::types::resource::MetaItemPreview;
use stremio_core::types::search_history::SearchHistoryBucket;
use stremio_core::types::server_urls::ServerUrlsBucket;
use stremio_core::types::streams::StreamsBucket;

use super::{AppModel, AppModelField, AppRuntime};

pub struct StoredBuckets {
    pub library: LibraryBucket,
    pub streams: StreamsBucket,
    pub server_urls: ServerUrlsBucket,
    pub notifications: NotificationsBucket,
    pub search_history: SearchHistoryBucket,
}

impl StoredBuckets {
    pub fn empty(uid: UID) -> Self {
        Self {
            library: LibraryBucket::new(uid.clone(), vec![]),
            streams: StreamsBucket::new(uid.clone()),
            server_urls: ServerUrlsBucket::new::<AppEnv>(uid.clone()),
            notifications: NotificationsBucket::new::<AppEnv>(uid.clone(), vec![]),
            search_history: SearchHistoryBucket::new(uid),
        }
    }

    pub fn for_uid(self, uid: UID) -> Self {
        Self {
            library: if self.library.uid == uid {
                self.library
            } else {
                LibraryBucket::new(uid.clone(), vec![])
            },
            streams: if self.streams.uid == uid {
                self.streams
            } else {
                StreamsBucket::new(uid.clone())
            },
            server_urls: if self.server_urls.uid == uid {
                self.server_urls
            } else {
                ServerUrlsBucket::new::<AppEnv>(uid.clone())
            },
            notifications: if self.notifications.uid == uid {
                self.notifications
            } else {
                NotificationsBucket::new::<AppEnv>(uid.clone(), vec![])
            },
            search_history: if self.search_history.uid == uid {
                self.search_history
            } else {
                SearchHistoryBucket::new(uid)
            },
        }
    }
}

/// The runtime, and the events it will report. The effects the models asked for are already
/// queued inside it, so calling this and then [`load_everything`] is all a caller has to do.
pub fn runtime(profile: Profile) -> (AppRuntime, Receiver<RuntimeEvent<AppEnv, AppModel>>) {
    let uid = profile.uid();
    runtime_with_storage(profile, StoredBuckets::empty(uid))
}

pub fn runtime_with_history(
    profile: Profile,
    search_history: SearchHistoryBucket,
) -> (AppRuntime, Receiver<RuntimeEvent<AppEnv, AppModel>>) {
    let mut buckets = StoredBuckets::empty(profile.uid());
    buckets.search_history = search_history;
    runtime_with_storage(profile, buckets)
}

pub fn runtime_with_storage(
    profile: Profile,
    buckets: StoredBuckets,
) -> (AppRuntime, Receiver<RuntimeEvent<AppEnv, AppModel>>) {
    let uid = profile.uid();
    let StoredBuckets {
        library,
        streams,
        server_urls,
        notifications,
        search_history,
    } = buckets.for_uid(uid.clone());
    // `default()` has nothing to pick from, so a `Load` with no selection would select nothing.
    let (discover, discover_effects) = CatalogWithFilters::<MetaItemPreview>::new(&profile);
    let (installed_addons, installed_effects) = InstalledAddonsWithFilters::new(&profile);
    let (remote_addons, remote_effects) = CatalogWithFilters::<Descriptor>::new(&profile);
    // The preview is built from the buckets rather than defaulted, so a library that came back
    // with the stored session has its row on the first frame. After that the core keeps it in
    // step with the library by itself: it is stremio-core's model, not a second copy of it.
    let (continue_watching_preview, _) = ContinueWatchingPreview::new(&library, &notifications);
    // Web: `useLibrary` dispatches a `Load` with the route's request on mount. There is no route
    // here, so the Library opens on the core's default request -- everything, last watched first.
    let (library_with_filters, library_effects) =
        LibraryWithFilters::<NotRemovedFilter>::new(&library, &notifications);
    let (streaming_server, streaming_effects) = StreamingServer::new::<AppEnv>(&profile);
    let (local_search, local_search_effects) = LocalSearch::new::<AppEnv>();
    let model = AppModel {
        ctx: Ctx::new(
            profile,
            library,
            streams,
            server_urls,
            notifications,
            search_history,
            DismissedEventsBucket::new(uid),
        ),
        board: Default::default(),
        search: Default::default(),
        local_search,
        calendar: Default::default(),
        continue_watching_preview,
        discover,
        library: library_with_filters,
        installed_addons,
        remote_addons,
        addon_details: Default::default(),
        meta_details: Default::default(),
        player: Default::default(),
        streaming_server,
        data_export: Default::default(),
    };

    AppRuntime::new(
        model,
        discover_effects
            .into_iter()
            .chain(installed_effects)
            .chain(remote_effects)
            .chain(library_effects)
            .chain(streaming_effects)
            .chain(local_search_effects)
            .collect(),
        1000,
    )
}

/// The loads that fill every screen on startup, in the order the window needs them.
pub fn load_everything(runtime: &AppRuntime) {
    // Scoped to `Board` so Board and Search `CatalogsWithExtra` models stay isolated.
    runtime.dispatch(RuntimeAction {
        field: Some(AppModelField::Board),
        action: Action::Load(ActionLoad::CatalogsWithExtra(Selected {
            r#type: None,
            extra: vec![],
        })),
    });
    runtime.dispatch(RuntimeAction {
        field: Some(AppModelField::Board),
        action: Action::CatalogsWithExtra(ActionCatalogsWithExtra::LoadRange(0..8)),
    });
    runtime.dispatch(RuntimeAction {
        field: Some(AppModelField::LocalSearch),
        action: Action::Load(ActionLoad::LocalSearch),
    });

    // Load Discover's default type and catalog (first addon catalog, e.g. Movie / Popular).
    // Scoped to `AppModelField::Discover` so `remote_addons` stays unloaded -- web's Addons route
    // opens on the account's installed addons rather than Cinemeta's marketplace.
    runtime.dispatch(RuntimeAction {
        field: Some(AppModelField::Discover),
        action: Action::Load(ActionLoad::CatalogWithFilters(None)),
    });
    runtime.dispatch(RuntimeAction {
        field: None,
        action: Action::Load(ActionLoad::InstalledAddonsWithFilters(InstalledSelected {
            request: InstalledAddonsRequest { r#type: None },
        })),
    });
    runtime.dispatch(RuntimeAction {
        field: None,
        action: Action::Load(ActionLoad::LibraryWithFilters(LibrarySelected {
            request: LibraryRequest {
                r#type: None,
                sort: Default::default(),
                page: LibraryRequestPage::default(),
            },
        })),
    });
}

/// Re-reads the parts of the account another client may have changed: the library (which carries
/// every `watched` mark and the one watch position per title), the user's profile, the installed
/// addons and the notifications.
///
/// Web: `src/App/App.js` dispatches exactly these four on mount and again on every window focus,
/// which is how a mark made in the browser shows up in another client.
pub fn pull_from_api(runtime: &AppRuntime) {
    runtime.dispatch(RuntimeAction {
        field: None,
        action: Action::Ctx(ActionCtx::PullAddonsFromAPI),
    });
    runtime.dispatch(RuntimeAction {
        field: None,
        action: Action::Ctx(ActionCtx::PullUserFromAPI { token: None }),
    });
    runtime.dispatch(RuntimeAction {
        field: None,
        action: Action::Ctx(ActionCtx::SyncLibraryWithAPI),
    });
    runtime.dispatch(RuntimeAction {
        field: None,
        action: Action::Ctx(ActionCtx::PullNotifications),
    });
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use stremio_core::types::profile::UserId;

    use super::*;

    #[test]
    fn stored_buckets_for_uid_drops_foreign_accounts() {
        let foreign = Some(UserId("other-user".to_owned()));
        let active = Some(UserId("active-user".to_owned()));
        let mut buckets = StoredBuckets::empty(foreign.clone());
        buckets.search_history = serde_json::from_value(json!({
            "uid": "other-user",
            "items": { "dune": "2026-10-03T00:00:00Z" }
        }))
        .expect("search history");
        buckets.server_urls = serde_json::from_value(json!({
            "uid": "other-user",
            "items": { "http://192.168.1.99:11470/": "2026-10-03T00:00:00Z" }
        }))
        .expect("server urls");

        let filtered = buckets.for_uid(active.clone());
        assert_eq!(filtered.library.uid, active);
        assert_eq!(filtered.streams.uid, active);
        assert_eq!(filtered.server_urls.uid, active);
        assert_eq!(filtered.notifications.uid, active);
        assert_eq!(filtered.search_history.uid, active);
        assert!(filtered.search_history.items.is_empty());
        assert!(!filtered
            .server_urls
            .items
            .keys()
            .any(|u| u.as_str() == "http://192.168.1.99:11470/"));
    }
}
