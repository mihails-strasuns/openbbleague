//! Importing ruleset directories into the database.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use rusqlite::{OptionalExtension, params};
use serde::Deserialize;
use serde_json::Value;

use super::errata::{self, Direction};
use super::schema::SchemaSet;
use super::{VersionKind, canonical, sha256_hex};
use crate::error::io_err;
use crate::{Db, Error, Result};

/// What happened to one version during an import.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportStatus {
    /// Newly stored.
    Created,
    /// Already stored with identical content; nothing changed.
    Unchanged,
}

/// What an import outcome is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportKind {
    RulesetVersion,
    Preset,
}

/// Result of importing one ruleset or preset version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportOutcome {
    pub kind: ImportKind,
    pub version: String,
    pub status: ImportStatus,
    /// Errata steps reverted from the source files to build this version.
    pub reverted_steps: usize,
}

#[derive(Deserialize)]
struct Manifest {
    ruleset: String,
    name: String,
    versions: Vec<ManifestVersion>,
    data_files: Vec<String>,
}

#[derive(Deserialize)]
struct ManifestVersion {
    id: String,
    description: String,
    errata_applied: Vec<String>,
}

/// Import rulesets from `dir`.
///
/// `dir` is either a rulesets root (holding `schema/` and one sub-directory per ruleset) or a
/// single ruleset directory (holding `ruleset.json`, with schemas in `../schema`). Importing
/// the same content twice is a no-op. Importing different content under an existing version
/// id is refused, and nothing is stored (MODEL-005).
pub fn import_dir(db: &Db, dir: &Path) -> Result<Vec<ImportOutcome>> {
    let (schema_dir, ruleset_dirs) = if dir.join("ruleset.json").is_file() {
        let parent = dir.parent().unwrap_or(Path::new("."));
        (parent.join("schema"), vec![dir.to_path_buf()])
    } else {
        let mut dirs: Vec<_> = std::fs::read_dir(dir)
            .map_err(|e| io_err(dir, e))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.join("ruleset.json").is_file())
            .collect();
        dirs.sort();
        (dir.join("schema"), dirs)
    };
    if ruleset_dirs.is_empty() {
        return Err(Error::Invalid(format!(
            "no ruleset directories found in {}",
            dir.display()
        )));
    }
    let schemas = SchemaSet::load(&schema_dir)?;
    let tx = db.conn.unchecked_transaction()?;
    let mut outcomes = Vec::new();
    for ruleset_dir in ruleset_dirs {
        let (ruleset_id, versions) = import_ruleset(&tx, &schemas, &ruleset_dir)?;
        outcomes.extend(versions);
        for p in crate::preset::import_presets(&tx, &schemas, &ruleset_dir, &ruleset_id)? {
            outcomes.push(ImportOutcome {
                kind: ImportKind::Preset,
                version: p.version.into_string(),
                status: p.status,
                reverted_steps: 0,
            });
        }
    }
    tx.commit()?;
    Ok(outcomes)
}

fn read_json(path: &Path) -> Result<Value> {
    let text = std::fs::read_to_string(path).map_err(|e| io_err(path, e))?;
    serde_json::from_str(&text).map_err(|e| Error::Invalid(format!("{}: {e}", path.display())))
}

fn import_ruleset(
    tx: &rusqlite::Transaction<'_>,
    schemas: &SchemaSet,
    dir: &Path,
) -> Result<(String, Vec<ImportOutcome>)> {
    let manifest_value = read_json(&dir.join("ruleset.json"))?;
    schemas.validate("ruleset.json", &manifest_value)?;
    let manifest: Manifest = serde_json::from_value(manifest_value.clone())?;

    let mut latest = BTreeMap::new();
    latest.insert("ruleset.json".to_owned(), manifest_value);
    for file in &manifest.data_files {
        let doc = read_json(&dir.join(file))?;
        schemas.validate(file, &doc)?;
        latest.insert(file.clone(), doc);
    }

    check_version_names(&manifest, latest.get("errata.json"))
        .map_err(|e| Error::Invalid(format!("{}: {e}", dir.display())))?;

    // The source files hold the values of the version with every errata applied.
    let all_errata: HashSet<String> = manifest
        .versions
        .iter()
        .flat_map(|v| v.errata_applied.iter().cloned())
        .collect();
    let newest = manifest
        .versions
        .last()
        .ok_or_else(|| Error::Invalid(format!("{}: manifest lists no versions", dir.display())))?;
    if newest
        .errata_applied
        .iter()
        .cloned()
        .collect::<HashSet<_>>()
        != all_errata
    {
        return Err(Error::Invalid(format!(
            "{}: the last version must include every errata document",
            dir.display()
        )));
    }

    tx.execute(
        "INSERT INTO ruleset (id, name) VALUES (?1, ?2) ON CONFLICT (id) DO NOTHING",
        params![manifest.ruleset, manifest.name],
    )?;

    let mut outcomes = Vec::new();
    let mut parent: Option<String> = None;
    for mv in &manifest.versions {
        let keep: HashSet<String> = mv.errata_applied.iter().cloned().collect();
        let revert: HashSet<String> = all_errata.difference(&keep).cloned().collect();
        let mut docs = latest.clone();
        let mut reverted = 0;
        for doc in docs.values_mut() {
            reverted += errata::transform(doc, &revert, Direction::Revert)?.len();
        }
        let blobs: BTreeMap<&String, (String, String)> = docs
            .iter()
            .map(|(name, doc)| {
                let text = canonical(doc);
                (name, (sha256_hex(text.as_bytes()), text))
            })
            .collect();
        let manifest_hash = blobs
            .iter()
            .map(|(name, (hash, _))| format!("{name}\0{hash}\n"))
            .collect::<String>();
        let content_hash = sha256_hex(manifest_hash.as_bytes());

        let existing: Option<String> = tx
            .query_row(
                "SELECT content_hash FROM ruleset_version WHERE id = ?1",
                [&mv.id],
                |r| r.get(0),
            )
            .optional()?;
        let status = match existing {
            Some(hash) if hash == content_hash => ImportStatus::Unchanged,
            Some(_) => {
                return Err(Error::Conflict(format!(
                    "ruleset version '{}' already exists with different content; published \
                     versions are immutable, so give the changed data a new version id",
                    mv.id
                )));
            }
            None => {
                let kind = if mv.errata_applied.is_empty() {
                    VersionKind::Base
                } else {
                    VersionKind::Errata
                };
                tx.execute(
                    "INSERT INTO ruleset_version \
                     (id, ruleset_id, kind, parent_id, description, errata_applied, content_hash) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        mv.id,
                        manifest.ruleset,
                        kind.as_str(),
                        parent,
                        mv.description,
                        serde_json::to_string(&mv.errata_applied)?,
                        content_hash
                    ],
                )?;
                for (name, (hash, text)) in &blobs {
                    tx.execute(
                        "INSERT INTO blob (hash, json) VALUES (?1, ?2) ON CONFLICT (hash) DO NOTHING",
                        params![hash, text],
                    )?;
                    tx.execute(
                        "INSERT INTO ruleset_doc (version_id, name, hash) VALUES (?1, ?2, ?3)",
                        params![mv.id, name, hash],
                    )?;
                }
                ImportStatus::Created
            }
        };
        outcomes.push(ImportOutcome {
            kind: ImportKind::RulesetVersion,
            version: mv.id.clone(),
            status,
            reverted_steps: reverted,
        });
        parent = Some(mv.id.clone());
    }
    Ok((manifest.ruleset, outcomes))
}

/// The id of a ruleset's `seq`-th errata release (from 1), published on `date` (`YYYY-MM-DD`):
/// `<ruleset>_e<seq>_<YYYY>_<MM>_<DD>`, e.g. `bb2025_e1_2026_12_09`. The version with that
/// release applied takes the same id.
fn errata_id(ruleset: &str, seq: usize, date: &str) -> String {
    format!("{ruleset}_e{seq}_{}", date.replace('-', "_"))
}

/// The id of a ruleset's version before any errata: `<ruleset>_base`.
fn base_id(ruleset: &str) -> String {
    format!("{ruleset}_base")
}

/// Check the naming pattern: each errata release in `errata.json` is named by [`errata_id`]
/// with its position and date, in order; a version without errata is [`base_id`]; a version
/// with errata applies the releases in order from the first, and takes the last one's id.
fn check_version_names(
    manifest: &Manifest,
    errata: Option<&Value>,
) -> std::result::Result<(), String> {
    let ruleset = &manifest.ruleset;
    let documents = errata
        .and_then(|e| e["documents"].as_array())
        .map(Vec::as_slice)
        .unwrap_or_default();
    let mut releases = Vec::new();
    for (i, d) in documents.iter().enumerate() {
        let (id, date) = (
            d["id"].as_str().unwrap_or(""),
            d["date"].as_str().unwrap_or(""),
        );
        let want = errata_id(ruleset, i + 1, date);
        if id != want {
            return Err(format!(
                "errata release {} ({date}) must be named '{want}', not '{id}'",
                i + 1
            ));
        }
        releases.push(want);
    }
    for v in &manifest.versions {
        let n = v.errata_applied.len();
        let want = match v.errata_applied.last() {
            None => base_id(ruleset),
            Some(last) => {
                if releases.get(..n) != Some(&v.errata_applied[..]) {
                    return Err(format!(
                        "version '{}' must apply the errata releases in order from the first",
                        v.id
                    ));
                }
                last.clone()
            }
        };
        if v.id != want {
            return Err(format!("version '{}' must be named '{want}'", v.id));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn manifest(versions: &[(&str, &[&str])]) -> Manifest {
        Manifest {
            ruleset: "bb2025".into(),
            name: "Blood Bowl".into(),
            versions: versions
                .iter()
                .map(|(id, applied)| ManifestVersion {
                    id: (*id).into(),
                    description: String::new(),
                    errata_applied: applied.iter().map(|s| (*s).to_owned()).collect(),
                })
                .collect(),
            data_files: vec![],
        }
    }

    fn errata(ids_dates: &[(&str, &str)]) -> Value {
        json!({"documents": ids_dates.iter()
            .map(|(id, date)| json!({"id": id, "date": date}))
            .collect::<Vec<_>>()})
    }

    const E1: &str = "bb2025_e1_2026_12_09";
    const E2: &str = "bb2025_e2_2027_03_01";

    #[test]
    fn ids_are_base_sequence_and_date() {
        assert_eq!(errata_id("bb2025", 1, "2026-12-09"), E1);
        assert_eq!(
            errata_id("bb2025", 12, "2030-01-31"),
            "bb2025_e12_2030_01_31"
        );
        assert_eq!(base_id("bb2025"), "bb2025_base");
    }

    #[test]
    fn well_named_versions_pass() {
        let e = errata(&[(E1, "2026-12-09"), (E2, "2027-03-01")]);
        let m = manifest(&[("bb2025_base", &[]), (E1, &[E1]), (E2, &[E1, E2])]);
        assert_eq!(check_version_names(&m, Some(&e)), Ok(()));
        assert_eq!(
            check_version_names(&manifest(&[("bb2025_base", &[])]), None),
            Ok(())
        );
    }

    #[test]
    fn a_release_named_off_pattern_is_refused() {
        let base = manifest(&[("bb2025_base", &[])]);
        for docs in [
            errata(&[("dc_2026_11", "2026-12-09")]),
            errata(&[("bb2025_e1_2026_12_10", "2026-12-09")]),
            errata(&[("bb2025_e2_2026_12_09", "2026-12-09")]),
            errata(&[(E2, "2027-03-01"), (E1, "2026-12-09")]),
        ] {
            assert!(check_version_names(&base, Some(&docs)).is_err(), "{docs}");
        }
    }

    #[test]
    fn a_version_named_off_pattern_is_refused() {
        let e = errata(&[(E1, "2026-12-09"), (E2, "2027-03-01")]);
        for m in [
            manifest(&[("bb2025", &[])]),
            manifest(&[("bb2025_post", &[E1])]),
            manifest(&[(E2, &[E2])]),
            manifest(&[(E2, &[E2, E1])]),
            manifest(&[("bb2025_e3_2028_01_01", &[E1, E2, "bb2025_e3_2028_01_01"])]),
        ] {
            assert!(check_version_names(&m, Some(&e)).is_err());
        }
    }
}
