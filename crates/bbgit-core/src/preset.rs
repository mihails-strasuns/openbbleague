//! League rule presets (G8).
//!
//! A preset is a named, versioned, immutable list of steps applied over a ruleset version's
//! documents. Each version pins its parent version; the standard preset of a ruleset is the only
//! one without a parent, and every chain ends in it. Presets live next to their ruleset in
//! `presets/*.json` and are imported with it.

use std::collections::BTreeMap;
use std::path::Path;

use rusqlite::{OptionalExtension, params};
use serde::Deserialize;
use serde_json::Value;

use crate::error::io_err;
use crate::ruleset::schema::SchemaSet;
use crate::ruleset::{self, ImportStatus, canonical, sha256_hex};
use crate::{Db, Error, PresetId, PresetVersionId, Result, RulesetId};

/// One stored preset version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresetVersion {
    /// `<preset>@<version>`.
    pub id: PresetVersionId,
    pub preset_id: PresetId,
    pub name: String,
    pub ruleset_id: RulesetId,
    pub version: i64,
    pub parent_version_id: Option<PresetVersionId>,
    pub steps: Vec<Value>,
    pub content_hash: String,
}

/// A preset version as found in a file.
#[derive(Clone, Debug, Deserialize)]
struct PresetFile {
    id: String,
    name: String,
    ruleset: String,
    version: i64,
    parent: Option<ParentRef>,
    steps: Vec<Value>,
}

#[derive(Clone, Debug, Deserialize)]
struct ParentRef {
    id: String,
    version: i64,
}

/// Result of importing one preset version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresetOutcome {
    pub version: PresetVersionId,
    pub status: ImportStatus,
}

pub fn version_id(preset: &str, version: i64) -> PresetVersionId {
    format!("{preset}@{version}").into()
}

/// Import every `presets/*.json` file of one ruleset directory. Parents may come from the same
/// directory or from an earlier import. Re-importing identical content is a no-op; different
/// content under an existing version is refused.
pub(crate) fn import_presets(
    tx: &rusqlite::Transaction<'_>,
    schemas: &SchemaSet,
    ruleset_dir: &Path,
    ruleset_id: &str,
) -> Result<Vec<PresetOutcome>> {
    let dir = ruleset_dir.join("presets");
    if !dir.is_dir() {
        return Err(Error::Invalid(format!(
            "{}: no presets directory; every ruleset needs a standard preset",
            ruleset_dir.display()
        )));
    }
    let mut files = Vec::new();
    let mut paths: Vec<_> = std::fs::read_dir(&dir)
        .map_err(|e| io_err(&dir, e))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    paths.sort();
    for path in paths {
        let text = std::fs::read_to_string(&path).map_err(|e| io_err(&path, e))?;
        let value: Value = serde_json::from_str(&text)
            .map_err(|e| Error::Invalid(format!("{}: {e}", path.display())))?;
        schemas
            .validate("preset.json", &value)
            .map_err(|e| Error::Invalid(format!("{}: {e}", path.display())))?;
        let file: PresetFile = serde_json::from_value(value)?;
        if file.ruleset != ruleset_id {
            return Err(Error::Invalid(format!(
                "{}: preset is for ruleset '{}', but lives in '{ruleset_id}'",
                path.display(),
                file.ruleset
            )));
        }
        files.push(file);
    }
    let roots = files.iter().filter(|f| f.parent.is_none()).count();
    let stored_root: Option<String> = tx
        .query_row(
            "SELECT pv.id FROM preset_version pv JOIN preset p ON p.id = pv.preset_id \
             WHERE p.ruleset_id = ?1 AND pv.parent_version_id IS NULL LIMIT 1",
            [ruleset_id],
            |r| r.get(0),
        )
        .optional()?;
    let root_ids: Vec<&str> = files
        .iter()
        .filter(|f| f.parent.is_none())
        .map(|f| f.id.as_str())
        .collect();
    if roots == 0 && stored_root.is_none() {
        return Err(Error::Invalid(format!(
            "ruleset '{ruleset_id}' has no standard preset (a preset with \"parent\": null)"
        )));
    }
    if root_ids.windows(2).any(|w| w[0] != w[1]) {
        return Err(Error::Invalid(format!(
            "ruleset '{ruleset_id}' has several standard presets ({}); only one may have no parent",
            root_ids.join(", ")
        )));
    }

    // Store parents before children.
    let mut pending = files;
    let mut outcomes = Vec::new();
    while !pending.is_empty() {
        let before = pending.len();
        let mut rest = Vec::new();
        for file in pending {
            let ready = match &file.parent {
                None => true,
                Some(p) => stored(tx, version_id(&p.id, p.version).as_str())?.is_some(),
            };
            if ready {
                outcomes.push(store(tx, &file, ruleset_id)?);
            } else {
                rest.push(file);
            }
        }
        if rest.len() == before {
            let missing: Vec<String> = rest
                .iter()
                .map(|f| {
                    let p = f.parent.as_ref().expect("roots are always ready");
                    format!(
                        "{} needs {}",
                        version_id(&f.id, f.version),
                        version_id(&p.id, p.version)
                    )
                })
                .collect();
            return Err(Error::Invalid(format!(
                "presets with unknown parents: {}",
                missing.join("; ")
            )));
        }
        pending = rest;
    }

    // Every preset must apply cleanly to every version of its ruleset.
    let versions: Vec<String> = {
        let mut stmt = tx.prepare("SELECT id FROM ruleset_version WHERE ruleset_id = ?1")?;
        stmt.query_map([ruleset_id], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?
    };
    for outcome in &outcomes {
        for v in &versions {
            effective_docs_tx(tx, v, outcome.version.as_str()).map_err(|e| {
                Error::Invalid(format!(
                    "preset {} does not apply to ruleset version {v}: {e}",
                    outcome.version
                ))
            })?;
        }
    }
    Ok(outcomes)
}

fn stored(conn: &rusqlite::Connection, id: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT content_hash FROM preset_version WHERE id = ?1",
            [id],
            |r| r.get(0),
        )
        .optional()?)
}

fn store(
    tx: &rusqlite::Transaction<'_>,
    file: &PresetFile,
    ruleset_id: &str,
) -> Result<PresetOutcome> {
    let id = version_id(&file.id, file.version);
    let parent_id = file.parent.as_ref().map(|p| version_id(&p.id, p.version));
    let parent_hash = match &parent_id {
        Some(p) => stored(tx, p.as_str())?.unwrap_or_default(),
        None => String::new(),
    };
    let steps_text = canonical(&Value::Array(file.steps.clone()));
    let steps_hash = sha256_hex(steps_text.as_bytes());
    let content_hash = sha256_hex(
        format!(
            "{}\0{}\0{ruleset_id}\0{steps_hash}\0{parent_hash}",
            file.id, file.version
        )
        .as_bytes(),
    );
    match stored(tx, id.as_str())? {
        Some(h) if h == content_hash => {
            return Ok(PresetOutcome {
                version: id,
                status: ImportStatus::Unchanged,
            });
        }
        Some(_) => {
            return Err(Error::Conflict(format!(
                "preset version '{id}' already exists with different content; published \
                 preset versions are immutable, so bump \"version\""
            )));
        }
        None => {}
    }
    let owner: Option<String> = tx
        .query_row(
            "SELECT ruleset_id FROM preset WHERE id = ?1",
            [&file.id],
            |r| r.get(0),
        )
        .optional()?;
    match owner {
        Some(r) if r != ruleset_id => {
            return Err(Error::Conflict(format!(
                "preset id '{}' is already used by ruleset '{r}'",
                file.id
            )));
        }
        Some(_) => {}
        None => {
            tx.execute(
                "INSERT INTO preset (id, name, ruleset_id) VALUES (?1, ?2, ?3)",
                params![file.id, file.name, ruleset_id],
            )?;
        }
    }
    tx.execute(
        "INSERT INTO blob (hash, json) VALUES (?1, ?2) ON CONFLICT (hash) DO NOTHING",
        params![steps_hash, steps_text],
    )?;
    tx.execute(
        "INSERT INTO preset_version (id, preset_id, version, parent_version_id, steps_hash, \
         content_hash) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            id,
            file.id,
            file.version,
            parent_id,
            steps_hash,
            content_hash
        ],
    )?;
    Ok(PresetOutcome {
        version: id,
        status: ImportStatus::Created,
    })
}

const SELECT: &str = "SELECT pv.id, pv.preset_id, p.name, p.ruleset_id, pv.version, \
                      pv.parent_version_id, b.json, pv.content_hash \
                      FROM preset_version pv JOIN preset p ON p.id = pv.preset_id \
                      JOIN blob b ON b.hash = pv.steps_hash";

fn from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<PresetVersion> {
    let steps: String = row.get(6)?;
    Ok(PresetVersion {
        id: row.get(0)?,
        preset_id: row.get(1)?,
        name: row.get(2)?,
        ruleset_id: row.get(3)?,
        version: row.get(4)?,
        parent_version_id: row.get(5)?,
        steps: serde_json::from_str(&steps).unwrap_or_default(),
        content_hash: row.get(7)?,
    })
}

fn get_conn(conn: &rusqlite::Connection, id: &str) -> Result<PresetVersion> {
    conn.query_row(&format!("{SELECT} WHERE pv.id = ?1"), [id], from_row)
        .optional()?
        .ok_or_else(|| Error::NotFound(format!("preset version '{id}'")))
}

/// Every preset version, optionally of one ruleset, by preset and version.
pub fn list(db: &Db, ruleset: Option<&str>) -> Result<Vec<PresetVersion>> {
    let mut stmt = db.conn.prepare(&format!(
        "{SELECT} WHERE ?1 IS NULL OR p.ruleset_id = ?1 \
         ORDER BY pv.parent_version_id IS NOT NULL, pv.preset_id, pv.version"
    ))?;
    Ok(stmt
        .query_map([ruleset], from_row)?
        .collect::<rusqlite::Result<_>>()?)
}

/// Resolve `id` or `id@version` to a stored version; a bare id means its latest version.
pub fn resolve(db: &Db, spec: &str) -> Result<PresetVersion> {
    if spec.contains('@') {
        return get_conn(&db.conn, spec);
    }
    let latest: Option<String> = db
        .conn
        .query_row(
            "SELECT id FROM preset_version WHERE preset_id = ?1 ORDER BY version DESC LIMIT 1",
            [spec],
            |r| r.get(0),
        )
        .optional()?;
    match latest {
        Some(id) => get_conn(&db.conn, &id),
        None => {
            let known: Vec<String> = list(db, None)?
                .into_iter()
                .map(|p| p.preset_id.into_string())
                .collect();
            Err(Error::NotFound(format!(
                "preset '{spec}' (known: {})",
                if known.is_empty() {
                    "none".to_owned()
                } else {
                    known.join(", ")
                }
            )))
        }
    }
}

/// The standard (parentless) preset of a ruleset, latest version.
pub fn standard(db: &Db, ruleset_id: &str) -> Result<PresetVersion> {
    let id: Option<String> = db
        .conn
        .query_row(
            "SELECT pv.id FROM preset_version pv JOIN preset p ON p.id = pv.preset_id \
             WHERE p.ruleset_id = ?1 AND pv.parent_version_id IS NULL \
             ORDER BY pv.version DESC LIMIT 1",
            [ruleset_id],
            |r| r.get(0),
        )
        .optional()?;
    match id {
        Some(id) => get_conn(&db.conn, &id),
        None => Err(Error::NotFound(format!(
            "standard preset for ruleset '{ruleset_id}' (re-run `bbgit ruleset import`)"
        ))),
    }
}

/// A preset version by id.
pub fn get(db: &Db, id: &str) -> Result<PresetVersion> {
    get_conn(&db.conn, id)
}

/// The ruleset version's documents with the preset chain applied, root first. Also returns the
/// warnings of steps whose `previous` no longer matches the base.
pub fn effective_docs(
    db: &Db,
    ruleset_version: &str,
    preset_version: &str,
) -> Result<(BTreeMap<String, Value>, Vec<String>)> {
    effective_docs_tx(&db.conn, ruleset_version, preset_version)
}

fn effective_docs_tx(
    conn: &rusqlite::Connection,
    ruleset_version: &str,
    preset_version: &str,
) -> Result<(BTreeMap<String, Value>, Vec<String>)> {
    let mut chain = Vec::new();
    let mut next = Some(PresetVersionId::from(preset_version));
    while let Some(id) = next {
        let pv = get_conn(conn, id.as_str())?;
        next = pv.parent_version_id.clone();
        chain.push(pv);
    }
    let rv_ruleset: RulesetId = conn
        .query_row(
            "SELECT ruleset_id FROM ruleset_version WHERE id = ?1",
            [ruleset_version],
            |r| r.get(0),
        )
        .optional()?
        .ok_or_else(|| Error::NotFound(format!("ruleset version '{ruleset_version}'")))?;
    if chain[0].ruleset_id != rv_ruleset {
        return Err(Error::Invalid(format!(
            "preset {} is for ruleset '{}', not '{rv_ruleset}'",
            chain[0].id, chain[0].ruleset_id
        )));
    }
    let mut docs = ruleset::documents_conn(conn, ruleset_version)?;
    let mut warnings = Vec::new();
    for pv in chain.iter().rev() {
        for (i, step) in pv.steps.iter().enumerate() {
            apply_step(&mut docs, step)
                .map_err(|e| Error::Invalid(format!("{} step {}: {e}", pv.id, i + 1)))?
                .into_iter()
                .for_each(|w| warnings.push(format!("{} step {}: {w}", pv.id, i + 1)));
        }
    }
    Ok((docs, warnings))
}

/// Apply one step. Returns a warning when `previous` is given and differs from the base.
pub fn apply_step(docs: &mut BTreeMap<String, Value>, step: &Value) -> Result<Option<String>> {
    let s = |k: &str| step.get(k).and_then(Value::as_str);
    let op = s("op").ok_or_else(|| Error::Invalid("step has no op".into()))?;
    let doc_name = s("doc").unwrap_or("league.json");
    let path = s("path").ok_or_else(|| Error::Invalid("step has no path".into()))?;
    let value = step.get("value").cloned().unwrap_or(Value::Null);
    let previous = step.get("previous");
    let doc = docs
        .get_mut(doc_name)
        .ok_or_else(|| Error::Invalid(format!("no document {doc_name}")))?;
    let segments: Vec<&str> = path.split('.').collect();
    let (last, parents) = segments.split_last().expect("split never yields nothing");

    let mut parent = &mut *doc;
    for seg in parents {
        parent = parent.get_mut(*seg).ok_or_else(|| {
            Error::Invalid(format!("{doc_name}: no '{seg}' on the way to {path}"))
        })?;
    }
    let mut old = None;
    match step.get("key").and_then(Value::as_object) {
        None => {
            let obj = parent
                .as_object_mut()
                .ok_or_else(|| Error::Invalid(format!("{doc_name}: {path} is not in an object")))?;
            match op {
                "set" => {
                    old = Some(obj.insert((*last).to_owned(), value).unwrap_or(Value::Null));
                }
                "add" => {
                    let list = obj
                        .get_mut(*last)
                        .and_then(Value::as_array_mut)
                        .ok_or_else(|| {
                            Error::Invalid(format!("{doc_name}: {path} is not a list"))
                        })?;
                    list.push(value);
                }
                "remove" if value.is_null() => {
                    old = Some(obj.remove(*last).ok_or_else(|| {
                        Error::Invalid(format!("{doc_name}: nothing at {path} to remove"))
                    })?);
                }
                "remove" => {
                    let list = obj
                        .get_mut(*last)
                        .and_then(Value::as_array_mut)
                        .ok_or_else(|| {
                            Error::Invalid(format!("{doc_name}: {path} is not a list"))
                        })?;
                    let at = list.iter().position(|x| *x == value).ok_or_else(|| {
                        Error::Invalid(format!("{doc_name}: {value} is not in {path}"))
                    })?;
                    list.remove(at);
                }
                other => return Err(Error::Invalid(format!("unknown op '{other}'"))),
            }
        }
        Some(key) => {
            let list = parent
                .get_mut(*last)
                .and_then(Value::as_array_mut)
                .ok_or_else(|| Error::Invalid(format!("{doc_name}: {path} is not a list")))?;
            let matches: Vec<usize> = list
                .iter()
                .enumerate()
                .filter(|(_, el)| key.iter().all(|(k, v)| el.get(k) == Some(v)))
                .map(|(i, _)| i)
                .collect();
            let [at] = matches[..] else {
                return Err(Error::Invalid(format!(
                    "{doc_name}: key {} matches {} elements of {path}, expected one",
                    Value::Object(key.clone()),
                    matches.len()
                )));
            };
            match (op, s("attr")) {
                ("set", Some(attr)) => {
                    let el = list[at].as_object_mut().ok_or_else(|| {
                        Error::Invalid(format!("{doc_name}: element of {path} is not an object"))
                    })?;
                    old = Some(el.insert(attr.to_owned(), value).unwrap_or(Value::Null));
                }
                ("set", None) => old = Some(std::mem::replace(&mut list[at], value)),
                ("add", Some(attr)) => list[at]
                    .get_mut(attr)
                    .and_then(Value::as_array_mut)
                    .ok_or_else(|| Error::Invalid(format!("{doc_name}: {attr} is not a list")))?
                    .push(value),
                ("remove", Some(attr)) => {
                    let inner = list[at]
                        .get_mut(attr)
                        .and_then(Value::as_array_mut)
                        .ok_or_else(|| {
                            Error::Invalid(format!("{doc_name}: {attr} is not a list"))
                        })?;
                    let pos = inner.iter().position(|x| *x == value).ok_or_else(|| {
                        Error::Invalid(format!("{doc_name}: {value} is not in {attr}"))
                    })?;
                    inner.remove(pos);
                }
                ("remove", None) => {
                    list.remove(at);
                }
                (other, _) => {
                    return Err(Error::Invalid(format!(
                        "op '{other}' with a key needs an attr"
                    )));
                }
            }
        }
    }
    Ok(match (previous, old) {
        (Some(p), Some(o)) if *p != o => Some(format!(
            "{doc_name} {path}: expected {p} under the house rule, found {o}"
        )),
        _ => None,
    })
}

/// A stored preset version's hashed fields: preset, version, ruleset, parent, steps hash, steps
/// JSON and content hash.
type StoredVersion = (String, i64, String, Option<String>, String, String, String);

/// Check a stored preset version, and the parents it is pinned to, against their content hashes
/// (see [`crate::ruleset::verify_version`]).
pub fn verify_version(db: &Db, id: &str) -> Result<()> {
    let row: Option<StoredVersion> = db
        .conn
        .query_row(
            "SELECT pv.preset_id, pv.version, p.ruleset_id, pv.parent_version_id, \
             pv.steps_hash, b.json, pv.content_hash \
             FROM preset_version pv JOIN preset p ON p.id = pv.preset_id \
             JOIN blob b ON b.hash = pv.steps_hash WHERE pv.id = ?1",
            [id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            },
        )
        .optional()?;
    let (preset_id, version, ruleset_id, parent, steps_hash, json, stored) =
        row.ok_or_else(|| Error::NotFound(format!("preset version '{id}'")))?;
    if sha256_hex(json.as_bytes()) != steps_hash {
        return Err(Error::Integrity(format!(
            "preset version {id}: its steps were changed outside bbgit"
        )));
    }
    let parent_hash = match &parent {
        Some(p) => {
            verify_version(db, p)?;
            get(db, p)?.content_hash
        }
        None => String::new(),
    };
    let hash = sha256_hex(
        format!("{preset_id}\0{version}\0{ruleset_id}\0{steps_hash}\0{parent_hash}").as_bytes(),
    );
    if hash != stored {
        return Err(Error::Integrity(format!(
            "preset version {id} no longer matches its content hash"
        )));
    }
    Ok(())
}
