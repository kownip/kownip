//! [`Deps`] over the real catalog, access service and prober.

use std::sync::Arc;

use async_trait::async_trait;

use super::deps::{Deps, ItemFile};
use crate::start::{choose_file, Items};
use moss_accounts::access;
use moss_catalog::probe::Prober;
use moss_catalog::VideoFile;

/// What a room asks of the rest of moss, answered from the catalog.
pub struct CatalogDeps {
    store: Arc<moss_catalog::Store>,
    access: Arc<access::Service>,
    prober: Arc<dyn Prober>,
}

impl CatalogDeps {
    /// Deps over `store` and `access`; `prober` measures files the scan has
    /// not reached yet.
    pub fn new(
        store: Arc<moss_catalog::Store>,
        access: Arc<access::Service>,
        prober: Arc<dyn Prober>,
    ) -> CatalogDeps {
        CatalogDeps {
            store,
            access,
            prober,
        }
    }

    async fn library_of(&self, item_id: &str) -> Option<String> {
        let item = self.store.item_files(item_id).await.ok()?;
        self.store
            .owner_library_id(&item.owner_kind, item_id)
            .await
            .ok()
    }
}

#[async_trait]
impl Deps for CatalogDeps {
    async fn own_access(&self, user_id: &str, item_id: &str) -> bool {
        let Some(library) = self.library_of(item_id).await else {
            return false;
        };
        self.access
            .allowed(user_id, &library)
            .await
            .unwrap_or(false)
    }

    async fn item_file(&self, item_id: &str, file_id: Option<&str>) -> Option<ItemFile> {
        let item = self.store.item_files(item_id).await.ok()?;
        let mut file: VideoFile = choose_file(&item.files, file_id.unwrap_or(""), true).ok()?;
        if file.duration_ms <= 0 {
            file = self.prober.probe_now(&file.id).await.ok()?;
        }
        if file.duration_ms <= 0 {
            return None;
        }
        Some(ItemFile {
            item_id: item_id.to_string(),
            file_id: file.id,
            duration_ms: file.duration_ms,
        })
    }

    async fn next_item(&self, item_id: &str) -> Option<ItemFile> {
        let next = crate::find_next_episode(&self.store, item_id)
            .await
            .ok()?
            .next?;
        self.item_file(&next.id, None).await
    }

    async fn shareable(&self, item_id: &str) -> bool {
        let Some(library) = self.library_of(item_id).await else {
            return false;
        };
        match self.store.get_library(&library).await {
            Ok(library) => library.lounge_sharing,
            Err(_) => false,
        }
    }
}

#[cfg(test)]
#[path = "catalog_deps_tests.rs"]
mod catalog_deps_tests;
