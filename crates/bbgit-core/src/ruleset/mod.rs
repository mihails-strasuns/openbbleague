//! Rulesets: immutable, versioned sets of JSON documents (G1, G6).
//!
//! A ruleset (e.g. `bb2025`) has one or more versions (e.g. `bb2025_base`,
//! `bb2025_e1_2026_12_09`). Each version is the full set of data documents, stored
//! content-addressed so identical documents are shared. Versions never change once stored
//! (MODEL-005): the database refuses updates and deletes.

mod diff;
pub mod errata;
mod import;
pub mod schema;
mod view;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use rusqlite::{OptionalExtension, params};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::error::io_err;
use crate::{Db, Error, Result, RulesetId, RulesetVersionId};

pub use diff::{Difference, diff};
pub use import::{ImportKind, ImportOutcome, ImportStatus, import_dir};
pub use view::{
    Category, Positional, Skill, SkillRef, Team, categories, skills, skills_in, team, teams,
};

/// The kind of a ruleset version.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VersionKind {
    /// The rulebook as first published.
    Base,
    /// A base with one or more errata documents applied.
    Errata,
}

impl VersionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            VersionKind::Base => "base",
            VersionKind::Errata => "errata",
        }
    }

    fn parse(s: &str) -> Result<Self> {
        match s {
            "base" => Ok(VersionKind::Base),
            "errata" => Ok(VersionKind::Errata),
            other => Err(Error::Invalid(format!(
                "unknown ruleset version kind {other}"
            ))),
        }
    }
}

/// One stored ruleset version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    pub id: RulesetVersionId,
    pub ruleset_id: RulesetId,
    pub ruleset_name: String,
    pub kind: VersionKind,
    pub parent_id: Option<RulesetVersionId>,
    pub description: String,
    /// Errata document ids (from `errata.json`) included in this version.
    pub errata_applied: Vec<String>,
    pub content_hash: String,
    pub created_at: String,
}

const VERSION_SELECT: &str = "SELECT v.id, v.ruleset_id, r.name, v.kind, v.parent_id, v.description, \
     v.errata_applied, v.content_hash, v.created_at \
     FROM ruleset_version v JOIN ruleset r ON r.id = v.ruleset_id";

fn version_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<(Version, String, String)> {
    let kind: String = row.get(3)?;
    let errata: String = row.get(6)?;
    Ok((
        Version {
            id: row.get(0)?,
            ruleset_id: row.get(1)?,
            ruleset_name: row.get(2)?,
            kind: VersionKind::Base,
            parent_id: row.get(4)?,
            description: row.get(5)?,
            errata_applied: Vec::new(),
            content_hash: row.get(7)?,
            created_at: row.get(8)?,
        },
        kind,
        errata,
    ))
}

fn finish((mut v, kind, errata): (Version, String, String)) -> Result<Version> {
    v.kind = VersionKind::parse(&kind)?;
    v.errata_applied = serde_json::from_str(&errata)?;
    Ok(v)
}

/// Every stored version, in import order.
pub fn versions(db: &Db) -> Result<Vec<Version>> {
    let mut stmt = db
        .conn
        .prepare(&format!("{VERSION_SELECT} ORDER BY v.rowid"))?;
    let rows = stmt
        .query_map([], version_from_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    rows.into_iter().map(finish).collect()
}

/// One version by id.
pub fn version(db: &Db, id: &str) -> Result<Version> {
    let row = db
        .conn
        .query_row(
            &format!("{VERSION_SELECT} WHERE v.id = ?1"),
            [id],
            version_from_row,
        )
        .optional()?
        .ok_or_else(|| Error::NotFound(format!("ruleset version '{id}'")))?;
    finish(row)
}

/// The most recently imported version, if any.
pub fn latest_version(db: &Db) -> Result<Option<Version>> {
    Ok(versions(db)?.pop())
}

/// One document of a version, e.g. `teams.json`.
pub fn document(db: &Db, version_id: &str, name: &str) -> Result<Value> {
    let json: String = db
        .conn
        .query_row(
            "SELECT b.json FROM ruleset_doc d JOIN blob b ON b.hash = d.hash \
             WHERE d.version_id = ?1 AND d.name = ?2",
            params![version_id, name],
            |r| r.get(0),
        )
        .optional()?
        .ok_or_else(|| {
            Error::NotFound(format!("document {name} in ruleset version '{version_id}'"))
        })?;
    Ok(serde_json::from_str(&json)?)
}

/// All documents of a version, by file name.
pub fn documents(db: &Db, version_id: &str) -> Result<BTreeMap<String, Value>> {
    version(db, version_id)?;
    documents_conn(&db.conn, version_id)
}

pub(crate) fn documents_conn(
    conn: &rusqlite::Connection,
    version_id: &str,
) -> Result<BTreeMap<String, Value>> {
    let mut stmt = conn.prepare(
        "SELECT d.name, b.json FROM ruleset_doc d JOIN blob b ON b.hash = d.hash \
         WHERE d.version_id = ?1 ORDER BY d.name",
    )?;
    let rows = stmt
        .query_map([version_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if rows.is_empty() {
        return Err(Error::NotFound(format!("ruleset version '{version_id}'")));
    }
    rows.into_iter()
        .map(|(name, json)| Ok((name, serde_json::from_str(&json)?)))
        .collect()
}

/// Write every document of a version into `dir` as pretty-printed JSON (MODEL-004).
pub fn export(db: &Db, version_id: &str, dir: &Path) -> Result<Vec<PathBuf>> {
    std::fs::create_dir_all(dir).map_err(|e| io_err(dir, e))?;
    let mut written = Vec::new();
    for (name, doc) in documents(db, version_id)? {
        let path = dir.join(&name);
        let text = serde_json::to_string_pretty(&doc)? + "\n";
        std::fs::write(&path, text).map_err(|e| io_err(&path, e))?;
        written.push(path);
    }
    Ok(written)
}

/// Canonical JSON text: object keys sorted at every level, no whitespace.
pub(crate) fn canonical(value: &Value) -> String {
    fn sorted(v: &Value) -> Value {
        match v {
            Value::Object(map) => {
                let ordered: BTreeMap<&String, Value> =
                    map.iter().map(|(k, v)| (k, sorted(v))).collect();
                Value::Object(ordered.into_iter().map(|(k, v)| (k.clone(), v)).collect())
            }
            Value::Array(items) => Value::Array(items.iter().map(sorted).collect()),
            other => other.clone(),
        }
    }
    sorted(value).to_string()
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// Check a stored ruleset version against its content hash: every document still hashes to what
/// was imported, and together they give the version's hash. History refers to rule values
/// (G1), so rules edited outside bbgit would silently change past views.
pub fn verify_version(db: &Db, id: &str) -> Result<()> {
    use rusqlite::OptionalExtension;
    let stored: String = db
        .conn
        .query_row(
            "SELECT content_hash FROM ruleset_version WHERE id = ?1",
            [id],
            |r| r.get(0),
        )
        .optional()?
        .ok_or_else(|| Error::NotFound(format!("ruleset version '{id}'")))?;
    let mut stmt = db.conn.prepare(
        "SELECT d.name, d.hash, b.json FROM ruleset_doc d JOIN blob b ON b.hash = d.hash \
         WHERE d.version_id = ?1",
    )?;
    let docs = stmt
        .query_map([id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut manifest = std::collections::BTreeMap::new();
    for (name, hash, json) in docs {
        if sha256_hex(json.as_bytes()) != hash {
            return Err(Error::Integrity(format!(
                "ruleset version {id}: {name} was changed outside bbgit"
            )));
        }
        manifest.insert(name, hash);
    }
    let text: String = manifest
        .iter()
        .map(|(name, hash)| format!("{name}\0{hash}\n"))
        .collect();
    if sha256_hex(text.as_bytes()) != stored {
        return Err(Error::Integrity(format!(
            "ruleset version {id} no longer matches its content hash"
        )));
    }
    Ok(())
}

/// The ruleset version a request is about: the one named, else the league's, else the newest.
pub fn in_scope(
    db: &Db,
    explicit: Option<&str>,
    league: Option<&crate::league::League>,
) -> Result<RulesetVersionId> {
    if let Some(v) = explicit {
        return Ok(v.into());
    }
    if let Some(l) = league {
        return Ok(l.ruleset_version_id.clone());
    }
    Ok(latest_version(db)?
        .ok_or_else(|| {
            Error::NotFound("no rulesets imported yet (run `bbgit ruleset import <dir>`)".into())
        })?
        .id)
}
