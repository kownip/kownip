//! The id of this database (`database_instance`): what tells blobs kept for
//! it from blobs of another database in the same data folder.

use moss_platform::db::{self, Db};

/// This database's id, made the first time it is asked for.
pub async fn get(db: &Db) -> Result<String, db::Error> {
    if let Some(id) = read(db).await? {
        return Ok(id);
    }
    db.query("INSERT INTO database_instance (one, id) VALUES (1, ?) ON CONFLICT (one) DO NOTHING")
        .bind(moss_platform::random::hex(16))
        .execute(db)
        .await?;
    // Another caller may have made it first.
    read(db)
        .await?
        .ok_or_else(|| db::Error::Message("database_instance has no row".into()))
}

async fn read(db: &Db) -> Result<Option<String>, db::Error> {
    let row = db
        .query("SELECT id FROM database_instance WHERE one = 1")
        .fetch_optional(db)
        .await?;
    row.map(|row| row.get("id")).transpose()
}
