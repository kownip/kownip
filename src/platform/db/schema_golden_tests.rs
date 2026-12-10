//! Temporary: proves that the migrations give one fixed schema.
//!
//! The test migrates a fresh database, writes a normalized description of its
//! schema and rows, and compares it with `migrations/schema.sqlite.txt` and
//! `migrations/schema.postgres.txt`. Rewrite both files with
//! `UPDATE_SCHEMA_GOLDEN=1 cargo test --lib schema_golden` (set
//! `KOWNIP_TEST_POSTGRES_DSN` for the Postgres one).
//!
//! Limits of the proof, on purpose:
//! - Names that Postgres or SQLite derive from a table name (primary key,
//!   unique and check constraints, the indexes behind them, SQLite autoindexes
//!   shown as `<auto>`) are left out: a table that was made as `x_new` and
//!   renamed keeps them, and they mean nothing. Constraint definitions and
//!   index names an author chose are kept.
//! - Postgres column positions are counted again, because a dropped column
//!   leaves a gap in `ordinal_position`. The order is kept.
//! - SQLite also records `pragma_table_list` (table kind, without rowid,
//!   strict). SQLite CHECK constraints have no pragma; the Postgres
//!   description covers them.

use super::{dbtest, open, Db};
use crate::platform::config::Config;

/// Columns whose values differ between runs, written as `<volatile>`:
/// `(table, column)`.
const VOLATILE: &[(&str, &str)] = &[];

fn is_volatile(table: &str, column: &str) -> bool {
    VOLATILE.iter().any(|(t, c)| *t == table && *c == column)
}

fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Runs `sql` (with one `?` bound to `arg` when given) and returns the first
/// column of every row as text.
async fn lines(db: &Db, sql: &str, arg: Option<&str>) -> Vec<String> {
    let mut query = db.query(sql);
    if let Some(arg) = arg {
        query = query.bind(arg);
    }
    query
        .fetch_all(db)
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"))
        .iter()
        .map(|row| {
            row.get_index::<Option<String>>(0)
                .unwrap_or_else(|e| panic!("{sql}: {e}"))
                .unwrap_or_else(|| "NULL".to_string())
        })
        .collect()
}

fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

async fn describe_sqlite(db: &Db) -> String {
    let mut out = String::new();
    let tables = lines(
        db,
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name <> 'schema_migrations' \
         ORDER BY name",
        None,
    )
    .await;
    for table in &tables {
        out.push_str(&format!("table {table}\n"));
        for line in lines(
            db,
            "SELECT type || ' ncol=' || ncol || ' wr=' || wr || ' strict=' || strict \
             FROM pragma_table_list(?) WHERE schema = 'main'",
            Some(table),
        )
        .await
        {
            out.push_str(&format!("  kind {line}\n"));
        }
        for line in lines(
            db,
            "SELECT cid || '|' || name || '|' || type || '|' || \"notnull\" || '|' || \
             quote(dflt_value) || '|' || pk || '|' || hidden FROM pragma_table_xinfo(?) \
             ORDER BY cid",
            Some(table),
        )
        .await
        {
            out.push_str(&format!("  column {line}\n"));
        }

        let mut indexes = Vec::new();
        for index in lines(
            db,
            "SELECT name FROM pragma_index_list(?) ORDER BY name",
            Some(table),
        )
        .await
        {
            let head = db
                .query(
                    "SELECT CASE WHEN origin = 'c' THEN name ELSE '<auto>' END || ' unique=' || \
                     \"unique\" || ' origin=' || origin || ' partial=' || partial AS r, partial \
                     FROM pragma_index_list(?) WHERE name = ?",
                )
                .bind(table.as_str())
                .bind(index.as_str())
                .fetch_one(db)
                .await
                .unwrap_or_else(|e| panic!("index_list {table}.{index}: {e}"));
            let head_text: String = head.get_index(0).unwrap();
            let partial: i64 = head.get_index(1).unwrap();
            let mut block = format!("  index {head_text}\n");
            let columns = db
                .query(
                    "SELECT seqno || '|' || cid || '|' || quote(name) || '|' || \"desc\" || '|' || \
                     coll || '|' || key AS r, cid FROM pragma_index_xinfo(?) ORDER BY seqno",
                )
                .bind(index.as_str())
                .fetch_all(db)
                .await
                .unwrap_or_else(|e| panic!("index_xinfo {index}: {e}"));
            let mut expression = false;
            for column in &columns {
                let text: String = column.get_index(0).unwrap();
                let cid: i64 = column.get_index(1).unwrap();
                expression |= cid == -2;
                block.push_str(&format!("    col {text}\n"));
            }
            if partial != 0 || expression {
                for sql in lines(
                    db,
                    "SELECT sql FROM sqlite_master WHERE type = 'index' AND name = ?",
                    Some(&index),
                )
                .await
                {
                    block.push_str(&format!("    sql {}\n", collapse(&sql)));
                }
            }
            indexes.push(block);
        }
        indexes.sort();
        for block in indexes {
            out.push_str(&block);
        }

        for line in lines(
            db,
            "SELECT id || '|' || seq || '|' || \"table\" || '|' || \"from\" || '|' || \
             quote(\"to\") || '|' || on_update || '|' || on_delete || '|' || \"match\" \
             FROM pragma_foreign_key_list(?) ORDER BY id, seq",
            Some(table),
        )
        .await
        {
            out.push_str(&format!("  fk {line}\n"));
        }

        let columns = lines(
            db,
            "SELECT name FROM pragma_table_xinfo(?) WHERE hidden = 0 ORDER BY cid",
            Some(table),
        )
        .await;
        out.push_str(&rows(db, table, &columns, "quote", "'|'").await);
    }
    for line in lines(
        db,
        "SELECT type || ' ' || name || ' on ' || tbl_name || ': ' || sql FROM sqlite_master \
         WHERE type IN ('trigger', 'view') ORDER BY type, name",
        None,
    )
    .await
    {
        out.push_str(&format!("{}\n", collapse(&line)));
    }
    out
}

/// Every row of `table`, sorted, one line each. `quote` is the dialect's
/// function that writes a value as a SQL literal.
async fn rows(db: &Db, table: &str, columns: &[String], quote: &str, sep: &str) -> String {
    if columns.is_empty() {
        return String::new();
    }
    let parts: Vec<String> = columns
        .iter()
        .map(|column| {
            if is_volatile(table, column) {
                "'<volatile>'".to_string()
            } else if db.is_postgres() {
                format!("{quote}({}::text)", quote_ident(column))
            } else {
                format!("{quote}({})", quote_ident(column))
            }
        })
        .collect();
    let sql = format!(
        "SELECT {} AS r FROM {}",
        parts.join(&format!(" || {sep} || ")),
        quote_ident(table)
    );
    let mut found = lines(db, &sql, None).await;
    found.sort();
    found
        .into_iter()
        .map(|line| format!("  row {line}\n"))
        .collect()
}

async fn describe_postgres(db: &Db) -> String {
    let schema = lines(db, "SELECT current_schema()::text", None)
        .await
        .remove(0);
    let strip = |text: &str| text.replace(&format!("{schema}."), "");
    let mut out = String::new();
    let tables = lines(
        db,
        "SELECT table_name::text FROM information_schema.tables \
         WHERE table_schema = current_schema() AND table_type = 'BASE TABLE' \
         AND table_name <> 'schema_migrations' ORDER BY table_name",
        None,
    )
    .await;
    for table in &tables {
        out.push_str(&format!("table {table}\n"));
        // The position is counted again, because a dropped column leaves a
        // gap in `ordinal_position`.
        for line in lines(
            db,
            "SELECT concat_ws('|', row_number() OVER (ORDER BY ordinal_position), column_name, \
             data_type, is_nullable, coalesce(column_default, 'NULL'), \
             coalesce(character_maximum_length::text, ''), \
             coalesce(numeric_precision::text, '')) FROM information_schema.columns \
             WHERE table_schema = current_schema() AND table_name = ? ORDER BY ordinal_position",
            Some(table),
        )
        .await
        {
            out.push_str(&format!("  column {}\n", strip(&line)));
        }
        for line in lines(
            db,
            "SELECT i.indexdef FROM pg_indexes i WHERE i.schemaname = current_schema() \
             AND i.tablename = ? AND NOT EXISTS (SELECT 1 FROM pg_constraint c \
             WHERE c.contype IN ('p', 'u', 'x') AND c.conindid = \
             (quote_ident(i.schemaname) || '.' || quote_ident(i.indexname))::regclass) \
             ORDER BY i.indexname",
            Some(table),
        )
        .await
        {
            out.push_str(&format!("  index {}\n", strip(&line)));
        }
        let mut constraints: Vec<String> = lines(
            db,
            "SELECT contype::text || ' ' || pg_get_constraintdef(oid) FROM pg_constraint \
             WHERE conrelid = (quote_ident(current_schema()) || '.' || quote_ident(?))::regclass",
            Some(table),
        )
        .await
        .into_iter()
        .map(|line| strip(&line))
        .collect();
        constraints.sort();
        for line in constraints {
            out.push_str(&format!("  constraint {line}\n"));
        }
        let columns = lines(
            db,
            "SELECT column_name::text FROM information_schema.columns \
             WHERE table_schema = current_schema() AND table_name = ? ORDER BY ordinal_position",
            Some(table),
        )
        .await;
        out.push_str(&rows(db, table, &columns, "quote_nullable", "'|'").await);
    }
    for line in lines(
        db,
        "SELECT concat_ws('|', event_object_table, trigger_name, event_manipulation, \
         action_timing, action_statement) FROM information_schema.triggers \
         WHERE trigger_schema = current_schema() ORDER BY 1",
        None,
    )
    .await
    {
        out.push_str(&format!("trigger {}\n", collapse(&strip(&line))));
    }
    for line in lines(
        db,
        "SELECT table_name || ': ' || view_definition FROM information_schema.views \
         WHERE table_schema = current_schema() ORDER BY table_name",
        None,
    )
    .await
    {
        out.push_str(&format!("view {}\n", collapse(&strip(&line))));
    }
    out
}

fn check(file: &str, got: &str) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("migrations")
        .join(file);
    if std::env::var_os("UPDATE_SCHEMA_GOLDEN").is_some() {
        std::fs::write(&path, got).unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
        return;
    }
    let want =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    if got == want {
        return;
    }
    let first = want
        .lines()
        .zip(got.lines())
        .position(|(w, g)| w != g)
        .unwrap_or_else(|| want.lines().count().min(got.lines().count()));
    let context = |text: &str| {
        text.lines()
            .skip(first.saturating_sub(3))
            .take(12)
            .collect::<Vec<_>>()
            .join("\n")
    };
    panic!(
        "{file} differs from the migrated schema at line {}:\n--- want\n{}\n--- got\n{}",
        first + 1,
        context(&want),
        context(got),
    );
}

#[tokio::test]
async fn schema_golden_sqlite() {
    let db = open(&Config {
        db_driver: "sqlite".to_string(),
        db_dsn: ":memory:".to_string(),
        ..Config::default()
    })
    .await
    .unwrap();
    db.migrate().await.unwrap();
    check("schema.sqlite.txt", &describe_sqlite(&db).await);
    db.close().await;
}

#[tokio::test]
async fn schema_golden_postgres() {
    if std::env::var(dbtest::ENV_POSTGRES_DSN)
        .unwrap_or_default()
        .is_empty()
    {
        eprintln!("KOWNIP_TEST_POSTGRES_DSN not set: skipping");
        return;
    }
    let db = dbtest::open_test_db().await;
    check("schema.postgres.txt", &describe_postgres(db.db()).await);
}
