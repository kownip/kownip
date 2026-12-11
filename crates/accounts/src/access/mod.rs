//! Library grants given to users, and answers which libraries a user may see.
//! A user sees a library when they are an administrator or when it is granted
//! to them directly. The default is deny. Port of `internal/accounts/access`.

use std::collections::{BTreeSet, HashMap};

use async_trait::async_trait;
use thiserror::Error;

use crate::users;
use moss_platform::changes::Change;
use moss_platform::db::{self, Db};
use moss_platform::identity;
use moss_platform::timestamp::Timestamp;

/// An access error.
#[derive(Debug, Error)]
pub enum Error {
    /// A user or library that does not exist: `resource` is `user` or
    /// `library`.
    #[error("access: {resource} {id:?} not found")]
    NotFound {
        /// The kind of the missing row.
        resource: &'static str,
        /// Its id.
        id: String,
    },
    /// The database failed.
    #[error(transparent)]
    Db(#[from] db::Error),
    /// The users service failed.
    #[error(transparent)]
    Users(#[from] users::Error),
}

/// The result of an access operation.
pub type Result<T> = std::result::Result<T, Error>;

/// Keeps per-user library grants. It reads the users and libraries tables
/// only to check that an id exists.
#[derive(Clone)]
pub struct Store {
    db: Db,
}

impl Store {
    /// A store over `db`.
    pub fn new(db: Db) -> Store {
        Store { db }
    }

    /// The users granted `library_id`.
    pub async fn library_access(&self, library_id: &str) -> Result<Vec<String>> {
        self.require_one(Table::Libraries, library_id).await?;
        column(
            &self.db,
            "SELECT principal_id FROM access_grants WHERE scope_type = 'library' \
             AND scope_id = ? AND principal_type = 'user' ORDER BY principal_id",
            vec![library_id.to_string()],
        )
        .await
    }

    /// Replaces the user grants on `library_id`.
    pub async fn set_library_access(&self, library_id: &str, user_ids: &[String]) -> Result<()> {
        let mut tx = self.db.begin().await?;
        require_all(&mut tx, Table::Libraries, &[library_id.to_string()]).await?;
        require_all(&mut tx, Table::Users, user_ids).await?;
        tx.execute(
            tx.query("DELETE FROM access_grants WHERE scope_type = 'library' AND scope_id = ?")
                .bind(library_id.to_string()),
        )
        .await?;
        let now = Timestamp::now().0;
        for id in user_ids {
            tx.execute(
                tx.query(
                    "INSERT INTO access_grants (principal_type, principal_id, scope_type, scope_id, created_at) \
                     VALUES ('user', ?, 'library', ?, ?)",
                )
                .bind(id.clone())
                .bind(library_id.to_string())
                .bind(now),
            )
            .await?;
        }
        touch_libraries(&mut tx, now, &[library_id.to_string()]).await?;
        // One batch, so a listener reads the new grants before it decides who
        // hears of the library.
        tx.announce(Change::access());
        tx.announce(Change::library(library_id));
        tx.commit().await?;
        Ok(())
    }

    /// The existing libraries granted to `user_id`. A missing user reports
    /// [`Error::NotFound`].
    pub async fn user_libraries(&self, user_id: &str) -> Result<Vec<String>> {
        self.require_one(Table::Users, user_id).await?;
        self.granted_library_ids(user_id).await
    }

    /// Replaces the library grants of `user_id` with `library_ids`.
    pub async fn set_user_libraries(&self, user_id: &str, library_ids: &[String]) -> Result<()> {
        let mut tx = self.db.begin().await?;
        require_all(&mut tx, Table::Users, &[user_id.to_string()]).await?;
        require_all(&mut tx, Table::Libraries, library_ids).await?;
        let previous = tx
            .fetch_all(
                tx.query(
                    "SELECT scope_id FROM access_grants WHERE scope_type = 'library' \
                     AND principal_type = 'user' AND principal_id = ?",
                )
                .bind(user_id.to_string()),
            )
            .await?;
        let mut affected: BTreeSet<String> = BTreeSet::new();
        for row in &previous {
            affected.insert(row.get_index::<String>(0)?);
        }
        for id in library_ids {
            affected.insert(id.clone());
        }
        tx.execute(
            tx.query(
                "DELETE FROM access_grants WHERE scope_type = 'library' \
                 AND principal_type = 'user' AND principal_id = ?",
            )
            .bind(user_id.to_string()),
        )
        .await?;
        let now = Timestamp::now().0;
        for id in library_ids {
            tx.execute(
                tx.query(
                    "INSERT INTO access_grants (principal_type, principal_id, scope_type, scope_id, created_at) \
                     VALUES ('user', ?, 'library', ?, ?)",
                )
                .bind(user_id.to_string())
                .bind(id.clone())
                .bind(now),
            )
            .await?;
        }
        let affected_ids: Vec<String> = affected.into_iter().collect();
        touch_libraries(&mut tx, now, &affected_ids).await?;
        tx.announce(Change::access_for(user_id));
        for id in &affected_ids {
            tx.announce(Change::library(id));
        }
        tx.commit().await?;
        Ok(())
    }

    /// The libraries granted to `user_id`. It ignores the admin flag.
    pub async fn granted_library_ids(&self, user_id: &str) -> Result<Vec<String>> {
        column(&self.db, GRANTED_LIBRARIES, vec![user_id.to_string()]).await
    }

    /// As [`Store::granted_library_ids`], on one held connection.
    pub(crate) async fn granted_library_ids_on(
        &self,
        db: &mut db::DbRef<'_>,
        user_id: &str,
    ) -> Result<Vec<String>> {
        column_on(db, GRANTED_LIBRARIES, vec![user_id.to_string()]).await
    }

    /// Every library id.
    pub async fn all_library_ids(&self) -> Result<Vec<String>> {
        column(&self.db, "SELECT id FROM libraries ORDER BY id", Vec::new()).await
    }

    /// As [`Store::all_library_ids`], on one held connection.
    pub(crate) async fn all_library_ids_on(&self, db: &mut db::DbRef<'_>) -> Result<Vec<String>> {
        column_on(db, "SELECT id FROM libraries ORDER BY id", Vec::new()).await
    }

    async fn pair_map(&self, query: &str) -> Result<HashMap<String, Vec<String>>> {
        let rows = self.db.query(query).fetch_all(&self.db).await?;
        let mut out: HashMap<String, Vec<String>> = HashMap::new();
        for row in &rows {
            let key: String = row.get_index(0)?;
            let value: String = row.get_index(1)?;
            out.entry(key).or_default().push(value);
        }
        Ok(out)
    }

    /// Per user id, the libraries granted to that user directly.
    pub async fn user_library_map(&self) -> Result<HashMap<String, Vec<String>>> {
        self.pair_map(
            "SELECT principal_id, scope_id FROM access_grants WHERE scope_type = 'library' \
             AND principal_type = 'user' AND scope_id IN (SELECT id FROM libraries) \
             ORDER BY principal_id, scope_id",
        )
        .await
    }

    async fn require_one(&self, table: Table, id: &str) -> Result<()> {
        let query = format!("SELECT 1 FROM {} WHERE id = ?", table.as_sql());
        let row = self
            .db
            .query(&query)
            .bind(id.to_string())
            .fetch_optional(&self.db)
            .await?;
        match row {
            Some(_) => Ok(()),
            None => Err(not_found(table, id)),
        }
    }
}

/// Runs `query` and returns its single text column.
async fn column(db: &Db, query: &str, args: Vec<String>) -> Result<Vec<String>> {
    let mut q = db.query(query);
    for arg in args {
        q = q.bind(arg);
    }
    let rows = q.fetch_all(db).await?;
    let mut out = Vec::with_capacity(rows.len());
    for row in &rows {
        out.push(row.get_index::<String>(0)?);
    }
    Ok(out)
}

/// The libraries granted to a user that still exist.
const GRANTED_LIBRARIES: &str = "SELECT DISTINCT g.scope_id FROM access_grants g \
    WHERE g.scope_type = 'library' AND g.principal_type = 'user' AND g.principal_id = ? \
    AND g.scope_id IN (SELECT id FROM libraries) ORDER BY g.scope_id";

/// [`column`] on a connection the caller holds.
async fn column_on(db: &mut db::DbRef<'_>, query: &str, args: Vec<String>) -> Result<Vec<String>> {
    let mut q = db.query(query);
    for arg in args {
        q = q.bind(arg);
    }
    let rows = q.fetch_all_on(db).await?;
    let mut out = Vec::with_capacity(rows.len());
    for row in &rows {
        out.push(row.get_index::<String>(0)?);
    }
    Ok(out)
}

/// Moves `libraries.updated_at` so cached title lists for affected libraries revalidate.
async fn touch_libraries(tx: &mut db::Tx, now: i64, library_ids: &[String]) -> Result<()> {
    for id in library_ids {
        tx.execute(
            tx.query(
                "UPDATE libraries SET updated_at = CASE WHEN updated_at >= ? THEN updated_at + 1 ELSE ? END WHERE id = ?",
            )
            .bind(now)
            .bind(now)
            .bind(id.clone()),
        )
        .await?;
    }
    Ok(())
}

/// A table whose rows the access store checks for by id.
#[derive(Debug, Clone, Copy)]
enum Table {
    Users,
    Libraries,
}

impl Table {
    const fn as_sql(self) -> &'static str {
        match self {
            Self::Users => "users",
            Self::Libraries => "libraries",
        }
    }

    /// The resource a missing row is reported as.
    const fn resource(self) -> &'static str {
        match self {
            Self::Users => "user",
            Self::Libraries => "library",
        }
    }
}

/// [`Error::NotFound`] for row `id` of `table`.
fn not_found(table: Table, id: &str) -> Error {
    Error::NotFound {
        resource: table.resource(),
        id: id.to_string(),
    }
}

/// Returns [`Error::NotFound`] unless every id exists in `table`.
async fn require_all(tx: &mut db::Tx, table: Table, ids: &[String]) -> Result<()> {
    for id in ids {
        let query = format!("SELECT 1 FROM {} WHERE id = ?", table.as_sql());
        let row = tx.fetch_optional(tx.query(&query).bind(id.clone())).await?;
        if row.is_none() {
            return Err(not_found(table, id));
        }
    }
    Ok(())
}

/// Manages per-user library grants and answers access questions.
pub struct Service {
    store: Store,
    users: std::sync::Arc<users::Service>,
}

impl Service {
    /// A service. `users` supplies the administrator flag.
    pub fn new(store: Store, users: std::sync::Arc<users::Service>) -> Service {
        Service { store, users }
    }

    /// The store, for the handlers that list grants.
    pub fn store(&self) -> &Store {
        &self.store
    }

    /// The users granted `library_id`.
    pub async fn library_access(&self, library_id: &str) -> Result<Vec<String>> {
        self.store.library_access(library_id).await
    }

    /// Replaces the user grants on `library_id`.
    pub async fn set_library_access(&self, library_id: &str, user_ids: &[String]) -> Result<()> {
        self.store
            .set_library_access(library_id, &unique(user_ids))
            .await
    }

    /// The libraries granted directly to `user_id`.
    pub async fn user_libraries(&self, user_id: &str) -> Result<Vec<String>> {
        self.store.user_libraries(user_id).await
    }

    /// Replaces the library grants of `user_id`.
    pub async fn set_user_libraries(&self, user_id: &str, library_ids: &[String]) -> Result<()> {
        self.store
            .set_user_libraries(user_id, &unique(library_ids))
            .await
    }

    /// Per user id, the libraries granted to that user directly.
    pub async fn user_library_map(&self) -> Result<HashMap<String, Vec<String>>> {
        self.store.user_library_map().await
    }

    /// The ids of the libraries `user_id` may see: all of them for an
    /// administrator, else those granted directly.
    pub async fn libraries(&self, user_id: &str) -> Result<Vec<String>> {
        match self.visible(user_id).await? {
            None => Ok(Vec::new()),
            Some(true) => self.store.all_library_ids().await,
            Some(false) => self.store.granted_library_ids(user_id).await,
        }
    }

    /// As [`Service::libraries`], on one held connection: a request path that
    /// holds a connection checks what it may see without taking a second
    /// (handoff O34).
    pub(crate) async fn libraries_on(
        &self,
        db: &mut db::DbRef<'_>,
        user_id: &str,
    ) -> Result<Vec<String>> {
        match self.visible_on(db, user_id).await? {
            None => Ok(Vec::new()),
            Some(true) => self.store.all_library_ids_on(db).await,
            Some(false) => self.store.granted_library_ids_on(db, user_id).await,
        }
    }

    /// Whether `user_id` may see `library_id`.
    pub async fn allowed(&self, user_id: &str, library_id: &str) -> Result<bool> {
        Ok(self
            .libraries(user_id)
            .await?
            .iter()
            .any(|id| id == library_id))
    }

    /// Whether `user_id` is an enabled user (`Some(admin)`), or not a user at
    /// all (`None`).
    async fn visible(&self, user_id: &str) -> Result<Option<bool>> {
        match self.users.by_id(user_id).await {
            Ok(user) => {
                if user.disabled {
                    Ok(None)
                } else {
                    Ok(Some(user.is_admin))
                }
            }
            Err(users::Error::NotFound) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// [`Service::visible`] on one held connection.
    async fn visible_on(&self, db: &mut db::DbRef<'_>, user_id: &str) -> Result<Option<bool>> {
        match self.users.by_id_on(db, user_id).await {
            Ok(user) => {
                if user.disabled {
                    Ok(None)
                } else {
                    Ok(Some(user.is_admin))
                }
            }
            Err(users::Error::NotFound) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
}

/// Drops repeated ids, keeping order.
fn unique(ids: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        if !out.iter().any(|seen| seen == id) {
            out.push(id.clone());
        }
    }
    out
}

#[async_trait]
impl identity::Access for Service {
    async fn libraries(&self, user_id: &str) -> std::result::Result<Vec<String>, identity::Error> {
        Service::libraries(self, user_id)
            .await
            .map_err(|e| Box::new(e) as identity::Error)
    }

    async fn libraries_on(
        &self,
        db: &mut db::DbRef<'_>,
        user_id: &str,
    ) -> std::result::Result<Vec<String>, identity::Error> {
        Service::libraries_on(self, db, user_id)
            .await
            .map_err(|e| Box::new(e) as identity::Error)
    }
}

#[cfg(test)]
mod tests;
