//! SQLite connection and schema migrations.
//!
//! Migrations are numbered SQL files embedded in the binary. They only run forward, are tracked
//! with `PRAGMA user_version`, and a released migration is never edited: schema changes are
//! always a new file appended to [`MIGRATIONS`].

use std::path::Path;

use rusqlite::Connection;

use crate::id::IdGen;
use crate::{Error, Result};

/// Embedded migrations, in order. Index `i` upgrades schema version `i` to `i + 1`.
const MIGRATIONS: &[(&str, &str)] = &[
    (
        "0001_rulesets",
        include_str!("migrations/0001_rulesets.sql"),
    ),
    ("0002_users", include_str!("migrations/0002_users.sql")),
    ("0003_leagues", include_str!("migrations/0003_leagues.sql")),
    ("0004_presets", include_str!("migrations/0004_presets.sql")),
    ("0005_events", include_str!("migrations/0005_events.sql")),
    ("0006_signers", include_str!("migrations/0006_signers.sql")),
];

/// The schema version this build migrates to.
pub const LATEST_VERSION: i64 = MIGRATIONS.len() as i64;

/// An open, fully migrated bbgit database.
pub struct Db {
    pub(crate) conn: Connection,
    pub(crate) ids: IdGen,
    /// Inside [`Db::transaction`]: workspaces neither begin nor commit their own transaction.
    pub(crate) in_tx: std::cell::Cell<bool>,
}

impl Db {
    /// Open (or create) the database file at `path` and migrate it to [`LATEST_VERSION`].
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::init(Connection::open(path)?)
    }

    /// A private in-memory database, mainly for tests.
    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(mut conn: Connection) -> Result<Self> {
        configure(&conn)?;
        migrate(&mut conn, LATEST_VERSION)?;
        let db = Db {
            conn,
            ids: IdGen::from_env(),
            in_tx: std::cell::Cell::new(false),
        };
        crate::user::backfill(&db)?;
        crate::league::backfill(&db)?;
        Ok(db)
    }

    /// Run `f` in one transaction: every event it commits is stored, or none is. Used where one
    /// layer calls for another (a completed result and the server's rolls). Nested calls join
    /// the outer transaction.
    pub fn transaction<T>(&self, f: impl FnOnce() -> Result<T>) -> Result<T> {
        if self.in_tx.get() {
            return f();
        }
        self.conn
            .execute_batch("BEGIN IMMEDIATE; PRAGMA defer_foreign_keys = ON;")?;
        self.in_tx.set(true);
        let result = f();
        self.in_tx.set(false);
        match result {
            Ok(v) => match self.conn.execute_batch("COMMIT") {
                Ok(()) => Ok(v),
                Err(e) => {
                    let _ = self.conn.execute_batch("ROLLBACK");
                    self.reset_issued();
                    Err(e.into())
                }
            },
            Err(e) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                self.reset_issued();
                Err(e)
            }
        }
    }

    /// The schema version stored in the database.
    pub fn schema_version(&self) -> Result<i64> {
        user_version(&self.conn)
    }
}

fn configure(conn: &Connection) -> Result<()> {
    conn.pragma_update(None, "foreign_keys", true)?;
    // In-memory databases answer "memory"; that is fine.
    let _mode: String = conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0))?;
    Ok(())
}

fn user_version(conn: &Connection) -> Result<i64> {
    Ok(conn.query_row("PRAGMA user_version", [], |r| r.get(0))?)
}

/// Apply migrations until the schema reaches `target`.
pub(crate) fn migrate(conn: &mut Connection, target: i64) -> Result<()> {
    let current = user_version(conn)?;
    if current > LATEST_VERSION {
        return Err(Error::DbTooNew {
            found: current,
            supported: LATEST_VERSION,
        });
    }
    for (index, (_name, sql)) in MIGRATIONS.iter().enumerate().take(target as usize) {
        let to = index as i64 + 1;
        if to <= current {
            continue;
        }
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", to)?;
        tx.commit()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schema_dump(conn: &Connection) -> Vec<(String, String, String)> {
        let mut stmt = conn
            .prepare(
                "SELECT type, name, coalesce(sql, '') FROM sqlite_schema \
                 WHERE name NOT LIKE 'sqlite_%' ORDER BY type, name",
            )
            .unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    }

    #[test]
    fn fresh_db_reaches_latest_version() {
        let db = Db::open_in_memory().unwrap();
        assert_eq!(db.schema_version().unwrap(), LATEST_VERSION);
    }

    #[test]
    fn reopening_is_a_no_op() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        let before = schema_dump(&Db::open(&path).unwrap().conn);
        let db = Db::open(&path).unwrap();
        assert_eq!(db.schema_version().unwrap(), LATEST_VERSION);
        assert_eq!(schema_dump(&db.conn), before);
    }

    #[test]
    fn newer_db_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        drop(Db::open(&path).unwrap());
        let conn = Connection::open(&path).unwrap();
        conn.pragma_update(None, "user_version", LATEST_VERSION + 1)
            .unwrap();
        drop(conn);
        match Db::open(&path) {
            Err(Error::DbTooNew { found, supported }) => {
                assert_eq!((found, supported), (LATEST_VERSION + 1, LATEST_VERSION));
            }
            other => panic!("expected DbTooNew, got {:?}", other.err()),
        }
    }

    /// Upgrading from every earlier version must give exactly the schema of a fresh build.
    #[test]
    fn upgrade_from_each_version_matches_fresh_build() {
        let fresh = schema_dump(&Db::open_in_memory().unwrap().conn);
        for start in 0..LATEST_VERSION {
            let mut conn = Connection::open_in_memory().unwrap();
            configure(&conn).unwrap();
            migrate(&mut conn, start).unwrap();
            assert_eq!(user_version(&conn).unwrap(), start);
            migrate(&mut conn, LATEST_VERSION).unwrap();
            assert_eq!(
                schema_dump(&conn),
                fresh,
                "upgrade from version {start} differs"
            );
        }
    }
}
