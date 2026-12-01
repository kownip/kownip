//! `/dav/library/`: the export tree ([`crate::export::tree`]) as a WebDAV
//! root.
//!
//! The root lists the library folders the key's user may see; under each
//! are the folders of its files' export paths, then the files. A folder
//! exists only while a file is under it. Listing reads the catalog's rows
//! under the folder only ([`tree::folder`]: sizes, times and versions; no
//! marker, no source, no write); a file's bytes are read only by GET,
//! through the byte server.

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use axum::extract::Request;
use axum::response::Response;
use http::StatusCode;

use super::{internal, Error, Props, Resource, Root};
use crate::catalog::{self, Store};
use crate::export::bytes::{self, text_page, Disposition};
use crate::export::keys::Holder;
use crate::export::tree;
use crate::platform::identity;
use crate::playback::mediabytes::Counter;
use crate::storage::stream::Opener;

/// The root's folder name under `/dav/`.
pub const NAME: &str = "library";

/// The export tree root.
pub struct Library {
    store: Arc<Store>,
    access: Option<Arc<dyn identity::Access>>,
    counter: Arc<Counter>,
    opener: Option<Arc<dyn Opener>>,
}

impl Library {
    /// The root over the catalog `store`. `access` limits what a key's user
    /// sees (`None`: every library); `opener` opens on-demand files (`None`:
    /// the process's opener); served bytes are counted by `counter`.
    pub fn new(
        store: Arc<Store>,
        access: Option<Arc<dyn identity::Access>>,
        counter: Arc<Counter>,
        opener: Option<Arc<dyn Opener>>,
    ) -> Library {
        Library {
            store,
            access,
            counter,
            opener,
        }
    }

    /// The visible library folders: `(library id, folder name)`, by name.
    async fn folders(&self, holder: &Holder) -> Result<Vec<(String, String)>, Error> {
        let libraries = tree::libraries(self.store.db()).await?;
        // Folder names are made over every library, so a name means the same
        // library whoever looks.
        let folders = tree::library_folders(&libraries);
        let visible = identity::visible(Some(&holder.user), self.access.as_deref()).await?;
        let mut out: Vec<(String, String)> =
            folders.into_iter().filter(|(id, _)| visible(id)).collect();
        out.sort_by(|a, b| a.1.cmp(&b.1));
        Ok(out)
    }
}

#[async_trait]
impl Root for Library {
    fn name(&self) -> &'static str {
        NAME
    }

    async fn find(&self, holder: &Holder, path: &[String]) -> Result<Option<Resource>, Error> {
        let folders = self.folders(holder).await?;
        let Some(first) = path.first() else {
            let newest = tree::newest(self.store.db()).await?;
            let children = folders
                .into_iter()
                .map(|(id, name)| Props::folder(vec![name], newest.get(&id).copied()))
                .collect();
            let modified = newest.values().copied().max();
            return Ok(Some(Resource::Folder {
                props: Props::folder(Vec::new(), modified),
                children,
            }));
        };
        let Some((library_id, _)) = folders.iter().find(|(_, name)| name == first) else {
            return Ok(None);
        };
        let names: HashMap<String, String> = folders.iter().cloned().collect();
        let db = self.store.db();
        // A folder: the rows under it. The library folder is one even empty.
        let listed = tree::folder(db, library_id, &path[1..].join("/")).await?;
        if path.len() == 1 || !listed.is_empty() {
            return Ok(Some(folder_resource(&names, path, &listed)));
        }
        // Else a file: one of its parent folder's own files.
        let (name, parent) = path.split_last().expect("two segments or more");
        let parent_rows = tree::folder(db, library_id, &parent[1..].join("/")).await?;
        Ok(tree::entries_in(&names, &parent_rows.files)
            .iter()
            .find(|entry| entry.name() == name.as_str())
            .map(|entry| Resource::File {
                props: file_props(entry, path.to_vec()),
                id: entry.file_id.clone(),
            }))
    }

    async fn read(&self, holder: &Holder, id: &str, request: Request) -> Response {
        let method = request.method().clone();
        let file = match self.store.get_video_file(id).await {
            Ok(file) if !file.removed() => file,
            Ok(_) | Err(catalog::Error::NotFound) => {
                return text_page(StatusCode::NOT_FOUND, &method)
            }
            Err(e) => return internal("look the file up", &e, &method),
        };
        match identity::can_see(Some(&holder.user), self.access.as_deref(), &file.library_id).await
        {
            Ok(true) => {}
            Ok(false) => return text_page(StatusCode::NOT_FOUND, &method),
            Err(e) => return internal("check library access", e.as_ref(), &method),
        }
        let library = match self.store.get_library(&file.library_id).await {
            Ok(library) => library,
            Err(catalog::Error::NotFound) => return text_page(StatusCode::NOT_FOUND, &method),
            Err(e) => return internal("look the library up", &e, &method),
        };
        let response = bytes::serve(
            &file,
            &library.root_path,
            Disposition::Inline,
            self.opener.clone(),
            request,
        )
        .await;
        self.counter.wrap(None, response)
    }
}

/// The folder at `path` (`<library folder>/...`) from its rows `listed`:
/// its subfolders and files, sorted by name. A folder's time is the newest
/// of the files under it.
fn folder_resource(
    names: &HashMap<String, String>,
    path: &[String],
    listed: &tree::Folder,
) -> Resource {
    let child = |name: &str| {
        let mut child = path.to_vec();
        child.push(name.to_string());
        child
    };
    let mut children: Vec<Props> = listed
        .folders
        .iter()
        .map(|(name, newest)| Props::folder(child(name), Some(*newest)))
        .collect();
    children.extend(
        tree::entries_in(names, &listed.files)
            .iter()
            .map(|entry| file_props(entry, child(entry.name()))),
    );
    children.sort_by(|a, b| a.path.cmp(&b.path));
    let modified = children.iter().filter_map(|props| props.modified).max();
    Resource::Folder {
        props: Props::folder(path.to_vec(), modified),
        children,
    }
}

/// What a PROPFIND lists of the file `entry` at `path`.
fn file_props(entry: &tree::Entry, path: Vec<String>) -> Props {
    Props {
        path,
        collection: false,
        size: Some(entry.size),
        content_type: Some(bytes::content_type(entry.name())),
        modified: Some(entry.modified),
        etag: bytes::etag(&entry.version),
    }
}
