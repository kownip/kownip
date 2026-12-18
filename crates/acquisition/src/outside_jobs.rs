//! Which jobs of the built-in Usenet downloaders other apps added (the SABnzbd API, an
//! NZB put in the WebDAV share). Such a job is in none of kownip's own categories and no
//! grab names it.

use std::collections::HashSet;

use crate::clients::model::ClientSettings;
use crate::clients::store::{Store, Stored};
use moss_download::ClientKind;

/// How many ids one query asks for.
const IDS_PER_QUERY: usize = 500;

/// The categories kownip's own downloads go to: those of its built-in Usenet `clients`.
pub fn own_categories(clients: &[Stored<ClientSettings>]) -> HashSet<String> {
    clients
        .iter()
        .filter(|c| c.settings.client_kind() == ClientKind::BuiltinUsenet)
        .map(|c| c.connection().category().to_string())
        .collect()
}

/// The ids of those of `jobs` (id and category) that other apps added.
pub async fn outside<'j>(
    clients: &Store,
    jobs: impl IntoIterator<Item = (&'j str, &'j str)>,
) -> Result<HashSet<String>, crate::clients::store::Error> {
    let own = own_categories(&clients.list_clients().await?);
    let mut outside: HashSet<String> = jobs
        .into_iter()
        .filter(|(_, category)| !own.contains(*category))
        .map(|(id, _)| id.to_string())
        .collect();
    let db = clients.db();
    let ids: Vec<String> = outside.iter().cloned().collect();
    for ids in ids.chunks(IDS_PER_QUERY) {
        let marks = vec!["?"; ids.len()].join(", ");
        let sql = format!("SELECT client_item_id FROM grabs WHERE client_item_id IN ({marks})");
        let mut query = db.query(&sql);
        for id in ids {
            query = query.bind(id.as_str());
        }
        for row in query.fetch_all(&db).await? {
            outside.remove(&row.get::<String>("client_item_id")?);
        }
    }
    Ok(outside)
}
