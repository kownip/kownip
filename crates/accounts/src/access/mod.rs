//! Roles and the library grants given to roles and users, and answers which
//! libraries a user may see. A user sees a library when they are an
//! administrator, when any of their roles is granted it, or when it is granted
//! to them directly. The default is deny. Port of `internal/accounts/access`.

use std::collections::HashMap;

use async_trait::async_trait;
use thiserror::Error;

use crate::oidc::refresh as oidc_refresh;
use crate::users;
use moss_platform::changes::Change;
use moss_platform::db::{self, Db};
use moss_platform::identity;
use moss_platform::timestamp::Timestamp;

/// A named group of users.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Role {
    /// The role id.
    pub id: String,
    /// The role name.
    pub name: String,
    /// When the role was created.
    pub created_at: Timestamp,
}

/// An access error.
#[derive(Debug, Error)]
pub enum Error {
    /// A role, user or library that does not exist: `resource` is `role`,
    /// `user` or `library`.
    #[error("access: {resource} {id:?} not found")]
    NotFound {
        /// The kind of the missing row.
        resource: &'static str,
        /// Its id.
        id: String,
    },
    /// A role name another role uses.
    #[error("access: role name taken")]
    NameTaken,
    /// The role is the last one an app lets sign in; deleting it would open
    /// the app to everyone.
    #[error("access: role restricts an app")]
    RoleRestrictsClient,
    /// A role name outside the allowed shape.
    #[error("access: invalid role name: {0}")]
    InvalidName(String),
    /// The database failed.
    #[error(transparent)]
    Db(#[from] db::Error),
    /// The users service failed.
    #[error(transparent)]
    Users(#[from] users::Error),
}

/// The result of an access operation.
pub type Result<T> = std::result::Result<T, Error>;

/// Whether `s` is 1-32 characters of `[a-z0-9._-]`.
pub fn validate_name(s: &str) -> Result<()> {
    let bytes = s.as_bytes();
    let ok = (1..=32).contains(&bytes.len())
        && bytes.iter().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'.' || *b == b'_' || *b == b'-'
        });
    if ok {
        return Ok(());
    }
    Err(Error::InvalidName(
        "1-32 characters of a-z, 0-9, dot, underscore or dash".to_string(),
    ))
}

/// Keeps roles, memberships and grants. It reads the users and libraries tables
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

    /// Announces a committed change of which libraries a user may see: a
    /// role deleted, a user's roles replaced, a library's grants replaced.
    /// The exports listen for it.
    fn changed(&self) {
        self.db.announce(vec![Change::access()]);
    }

    /// Inserts `role`. A taken name reports [`Error::NameTaken`].
    pub async fn create_role(&self, role: &Role) -> Result<()> {
        let existing = self
            .db
            .query("SELECT 1 FROM roles WHERE name = ?")
            .bind(role.name.clone())
            .fetch_optional(&self.db)
            .await?;
        if existing.is_some() {
            return Err(Error::NameTaken);
        }
        let result = self
            .db
            .query("INSERT INTO roles (id, name, created_at) VALUES (?, ?, ?)")
            .bind(role.id.clone())
            .bind(role.name.clone())
            .bind(role.created_at.0)
            .execute(&self.db)
            .await;
        match result {
            Err(e) if is_unique_violation(&e) => Err(Error::NameTaken),
            Err(e) => Err(Error::Db(e)),
            Ok(_) => Ok(()),
        }
    }

    /// Every role ordered by name.
    pub async fn list_roles(&self) -> Result<Vec<Role>> {
        let rows = self
            .db
            .query("SELECT id, name, created_at FROM roles ORDER BY name")
            .fetch_all(&self.db)
            .await?;
        rows.iter().map(scan_role).collect()
    }

    /// The role `id` after renaming it, or [`Error::NotFound`].
    pub async fn rename_role(&self, id: &str, name: &str) -> Result<Role> {
        let holder = self
            .db
            .query("SELECT id FROM roles WHERE name = ?")
            .bind(name.to_string())
            .fetch_optional(&self.db)
            .await?;
        if let Some(row) = holder {
            if row.get::<String>("id")? != id {
                return Err(Error::NameTaken);
            }
        }
        let n = match self
            .db
            .query("UPDATE roles SET name = ? WHERE id = ?")
            .bind(name.to_string())
            .bind(id.to_string())
            .execute(&self.db)
            .await
        {
            Err(e) if is_unique_violation(&e) => return Err(Error::NameTaken),
            Err(e) => return Err(Error::Db(e)),
            Ok(n) => n,
        };
        if n == 0 {
            return Err(not_found(Table::Roles, id));
        }
        let row = self
            .db
            .query("SELECT id, name, created_at FROM roles WHERE id = ?")
            .bind(id.to_string())
            .fetch_one(&self.db)
            .await?;
        scan_role(&row)
    }

    /// Removes role `id` with its memberships and grants in one transaction.
    /// A role that is the last one of an app is refused
    /// ([`Error::RoleRestrictsClient`]): the app would turn open to everyone.
    /// Members who only qualified through the role lose their refresh tokens
    /// for apps that list other roles.
    pub async fn delete_role(&self, id: &str) -> Result<()> {
        let mut tx = self.db.begin().await?;
        let last = tx
            .fetch_optional(
                tx.query(
                    "SELECT 1 FROM oidc_client_roles WHERE role_id = ? AND client_id IN \
                     (SELECT client_id FROM oidc_client_roles GROUP BY client_id \
                      HAVING COUNT(*) = 1) LIMIT 1",
                )
                .bind(id.to_string()),
            )
            .await?;
        if last.is_some() {
            return Err(Error::RoleRestrictsClient);
        }
        let n = tx
            .execute(
                tx.query("DELETE FROM roles WHERE id = ?")
                    .bind(id.to_string()),
            )
            .await?;
        if n == 0 {
            return Err(not_found(Table::Roles, id));
        }
        for statement in [
            "DELETE FROM user_roles WHERE role_id = ?",
            "DELETE FROM access_grants WHERE principal_type = 'role' AND principal_id = ?",
            "DELETE FROM oidc_client_roles WHERE role_id = ?",
            // A provider only stops giving the role to the accounts it makes.
            "DELETE FROM signin_provider_roles WHERE role_id = ?",
        ] {
            tx.execute(tx.query(statement).bind(id.to_string())).await?;
        }
        oidc_refresh::revoke_unqualified(&mut tx, Timestamp::now().0, None, None).await?;
        tx.commit().await?;
        self.changed();
        Ok(())
    }

    /// The ids of the roles `user_id` holds. A missing user reports
    /// [`Error::NotFound`].
    pub async fn user_role_ids(&self, user_id: &str) -> Result<Vec<String>> {
        self.require_one(Table::Users, user_id).await?;
        column(
            &self.db,
            "SELECT role_id FROM user_roles WHERE user_id = ? ORDER BY role_id",
            vec![user_id.to_string()],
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

    /// Replaces the roles of `user_id` with `role_ids`.
    pub async fn set_user_roles(&self, user_id: &str, role_ids: &[String]) -> Result<()> {
        let mut tx = self.db.begin().await?;
        require_all(&mut tx, Table::Users, &[user_id.to_string()]).await?;
        require_all(&mut tx, Table::Roles, role_ids).await?;
        tx.execute(
            tx.query("DELETE FROM user_roles WHERE user_id = ?")
                .bind(user_id.to_string()),
        )
        .await?;
        for id in role_ids {
            tx.execute(
                tx.query("INSERT INTO user_roles (user_id, role_id) VALUES (?, ?)")
                    .bind(user_id.to_string())
                    .bind(id.clone()),
            )
            .await?;
        }
        oidc_refresh::revoke_unqualified(&mut tx, Timestamp::now().0, Some(user_id), None).await?;
        tx.commit().await?;
        self.changed();
        Ok(())
    }

    /// The roles and users granted `library_id`.
    pub async fn library_access(&self, library_id: &str) -> Result<(Vec<String>, Vec<String>)> {
        self.require_one(Table::Libraries, library_id).await?;
        const BASE: &str = "SELECT principal_id FROM access_grants WHERE scope_type = 'library' \
                            AND scope_id = ? AND principal_type = ? ORDER BY principal_id";
        let roles = column(
            &self.db,
            BASE,
            vec![library_id.to_string(), "role".to_string()],
        )
        .await?;
        let users = column(
            &self.db,
            BASE,
            vec![library_id.to_string(), "user".to_string()],
        )
        .await?;
        Ok((roles, users))
    }

    /// Replaces the grants on `library_id`.
    pub async fn set_library_access(
        &self,
        library_id: &str,
        role_ids: &[String],
        user_ids: &[String],
    ) -> Result<()> {
        let mut tx = self.db.begin().await?;
        require_all(&mut tx, Table::Libraries, &[library_id.to_string()]).await?;
        require_all(&mut tx, Table::Roles, role_ids).await?;
        require_all(&mut tx, Table::Users, user_ids).await?;
        tx.execute(
            tx.query("DELETE FROM access_grants WHERE scope_type = 'library' AND scope_id = ?")
                .bind(library_id.to_string()),
        )
        .await?;
        let now = Timestamp::now().0;
        for (kind, ids) in [("role", role_ids), ("user", user_ids)] {
            for id in ids {
                tx.execute(
                    tx.query(
                        "INSERT INTO access_grants (principal_type, principal_id, scope_type, scope_id, created_at) \
                         VALUES (?, ?, 'library', ?, ?)",
                    )
                    .bind(kind)
                    .bind(id.clone())
                    .bind(library_id.to_string())
                    .bind(now),
                )
                .await?;
            }
        }
        // A change of who may see the library moves its stamp, so the cached
        // title lists of everyone who could see it revalidate.
        tx.execute(
            tx.query(
                "UPDATE libraries SET updated_at = CASE WHEN updated_at >= ? THEN updated_at + 1 ELSE ? END WHERE id = ?",
            )
            .bind(now)
            .bind(now)
            .bind(library_id.to_string()),
        )
        .await?;
        // One batch, so a listener reads the new grants before it decides who
        // hears of the library.
        tx.announce(Change::access());
        tx.announce(Change::library(library_id));
        tx.commit().await?;
        Ok(())
    }

    /// The libraries granted to `user_id`, by role or directly. It ignores the
    /// admin flag.
    pub async fn granted_library_ids(&self, user_id: &str) -> Result<Vec<String>> {
        column(
            &self.db,
            GRANTED_LIBRARIES,
            vec![user_id.to_string(), user_id.to_string()],
        )
        .await
    }

    /// As [`Store::granted_library_ids`], on one held connection.
    pub(crate) async fn granted_library_ids_on(
        &self,
        db: &mut db::DbRef<'_>,
        user_id: &str,
    ) -> Result<Vec<String>> {
        column_on(
            db,
            GRANTED_LIBRARIES,
            vec![user_id.to_string(), user_id.to_string()],
        )
        .await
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

    /// Per user id, the ids of the roles the user holds.
    pub async fn user_role_map(&self) -> Result<HashMap<String, Vec<String>>> {
        self.pair_map(
            "SELECT user_id, role_id FROM user_roles WHERE user_id IN (SELECT id FROM users) \
             ORDER BY user_id, role_id",
        )
        .await
    }

    /// Per role id, the ids of the users who hold the role.
    pub async fn role_member_map(&self) -> Result<HashMap<String, Vec<String>>> {
        self.pair_map(
            "SELECT role_id, user_id FROM user_roles WHERE user_id IN (SELECT id FROM users) \
             ORDER BY role_id, user_id",
        )
        .await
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

    /// Per role id, the libraries granted to that role.
    pub async fn role_library_map(&self) -> Result<HashMap<String, Vec<String>>> {
        self.pair_map(
            "SELECT principal_id, scope_id FROM access_grants WHERE scope_type = 'library' \
             AND principal_type = 'role' AND scope_id IN (SELECT id FROM libraries) \
             ORDER BY principal_id, scope_id",
        )
        .await
    }
}

fn scan_role(row: &db::Row) -> Result<Role> {
    Ok(Role {
        id: row.get("id")?,
        name: row.get("name")?,
        created_at: Timestamp(row.get("created_at")?),
    })
}

fn is_unique_violation(err: &db::Error) -> bool {
    let message = err.to_string().to_lowercase();
    message.contains("unique") || message.contains("duplicate key")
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

/// The libraries a user is granted, directly or through a role, that exist.
const GRANTED_LIBRARIES: &str = "SELECT DISTINCT g.scope_id FROM access_grants g \
    WHERE g.scope_type = 'library' AND ( \
        (g.principal_type = 'user' AND g.principal_id = ?) \
        OR (g.principal_type = 'role' AND g.principal_id IN (SELECT role_id FROM user_roles WHERE user_id = ?))) \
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

/// A table whose rows the access store checks for by id.
#[derive(Debug, Clone, Copy)]
enum Table {
    Users,
    Roles,
    Libraries,
}

impl Table {
    const fn as_sql(self) -> &'static str {
        match self {
            Self::Users => "users",
            Self::Roles => "roles",
            Self::Libraries => "libraries",
        }
    }

    /// The resource a missing row is reported as.
    const fn resource(self) -> &'static str {
        match self {
            Self::Users => "user",
            Self::Roles => "role",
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

/// Manages roles and grants and answers access questions.
pub struct Service {
    store: Store,
    users: std::sync::Arc<users::Service>,
}

impl Service {
    /// A service. `users` supplies the administrator flag.
    pub fn new(store: Store, users: std::sync::Arc<users::Service>) -> Service {
        Service { store, users }
    }

    /// The store, for the handlers that list roles and grants.
    pub fn store(&self) -> &Store {
        &self.store
    }

    /// Creates a role named `name`.
    pub async fn create_role(&self, name: &str) -> Result<Role> {
        validate_name(name)?;
        let id = moss_platform::random::hex(16);
        let role = Role {
            id,
            name: name.to_string(),
            created_at: Timestamp::now(),
        };
        self.store.create_role(&role).await?;
        Ok(role)
    }

    /// Every role ordered by name.
    pub async fn list_roles(&self) -> Result<Vec<Role>> {
        self.store.list_roles().await
    }

    /// Renames role `id`.
    pub async fn rename_role(&self, id: &str, name: &str) -> Result<Role> {
        validate_name(name)?;
        self.store.rename_role(id, name).await
    }

    /// Deletes role `id` with its memberships and grants.
    pub async fn delete_role(&self, id: &str) -> Result<()> {
        self.store.delete_role(id).await
    }

    /// The role ids of `user_id`.
    pub async fn user_roles(&self, user_id: &str) -> Result<Vec<String>> {
        self.store.user_role_ids(user_id).await
    }

    /// Replaces the roles of `user_id`.
    pub async fn set_user_roles(&self, user_id: &str, role_ids: &[String]) -> Result<()> {
        self.store.set_user_roles(user_id, &unique(role_ids)).await
    }

    /// The roles and users granted `library_id`.
    pub async fn library_access(&self, library_id: &str) -> Result<(Vec<String>, Vec<String>)> {
        self.store.library_access(library_id).await
    }

    /// Replaces the grants on `library_id`.
    pub async fn set_library_access(
        &self,
        library_id: &str,
        role_ids: &[String],
        user_ids: &[String],
    ) -> Result<()> {
        self.store
            .set_library_access(library_id, &unique(role_ids), &unique(user_ids))
            .await
    }

    /// The role and library view of every user and role, read in one pass.
    pub async fn all_grants(&self) -> Result<Grants> {
        Ok(Grants {
            user_roles: self.store.user_role_map().await?,
            user_libraries: self.store.user_library_map().await?,
            role_members: self.store.role_member_map().await?,
            role_libraries: self.store.role_library_map().await?,
        })
    }

    /// The ids of the libraries `user_id` may see: all of them for an
    /// administrator, else those granted through a role or directly.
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

/// The role and library view of every user and role. Each map is keyed by a
/// user or role id; a missing key means none.
#[derive(Debug, Clone, Default)]
pub struct Grants {
    /// A user id to the ids of the roles they hold.
    pub user_roles: HashMap<String, Vec<String>>,
    /// A user id to the libraries granted to them directly.
    pub user_libraries: HashMap<String, Vec<String>>,
    /// A role id to the ids of the users who hold it.
    pub role_members: HashMap<String, Vec<String>>,
    /// A role id to the libraries granted to it.
    pub role_libraries: HashMap<String, Vec<String>>,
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
