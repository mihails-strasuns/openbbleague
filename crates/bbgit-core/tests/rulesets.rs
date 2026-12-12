mod common;

use std::collections::HashSet;

use bbgit_core::Money;
use bbgit_core::ruleset::errata::{self, Direction};
use bbgit_core::ruleset::{self, ImportStatus, VersionKind};
use bbgit_core::team::{self, Args, Verb};
use bbgit_core::{Db, Error, Role, league, user};
use common::*;
use serde_json::Value;

#[test]
fn import_creates_base_and_errata_versions() {
    let db = Db::open_in_memory().unwrap();
    let outcomes = ruleset::import_dir(&db, &rulesets_dir()).unwrap();
    let created: Vec<_> = outcomes
        .iter()
        .filter(|o| o.kind == ruleset::ImportKind::RulesetVersion)
        .map(|o| (o.version.as_str(), o.status))
        .collect();
    assert_eq!(
        created,
        [
            (BASE, ImportStatus::Created),
            (ERRATA, ImportStatus::Created)
        ]
    );
    let base = ruleset::version(&db, BASE).unwrap();
    let errata = ruleset::version(&db, ERRATA).unwrap();
    assert_eq!(
        (base.kind, base.parent_id.as_deref()),
        (VersionKind::Base, None)
    );
    assert_eq!(
        (errata.kind, errata.parent_id.as_deref()),
        (VersionKind::Errata, Some(BASE))
    );
    assert_eq!(errata.errata_applied, ["bb2025_e1_2026_12_09"]);
    assert_ne!(base.content_hash, errata.content_hash);
}

/// MODEL-005: Publishing the December 2026 update's errata on top of `bb2025` produces a new
/// version id, and the original version's content is byte-identical afterwards.
#[test]
fn req_model_005_published_versions_are_immutable() {
    let db = seeded();
    let before = ruleset::documents(&db, ERRATA).unwrap();
    let hash = ruleset::version(&db, ERRATA).unwrap().content_hash;

    // Re-importing identical content is a no-op.
    let again = ruleset::import_dir(&db, &rulesets_dir()).unwrap();
    assert!(again.iter().all(|o| o.status == ImportStatus::Unchanged));

    // Importing changed content under the same version ids is refused...
    let tmp = tempfile::tempdir().unwrap();
    copy_rulesets(tmp.path());
    let teams_path = tmp.path().join("bb2025/inducements.json");
    let mut doc: Value =
        serde_json::from_str(&std::fs::read_to_string(&teams_path).unwrap()).unwrap();
    doc["inducements"][1]["max"] = Value::from(99);
    std::fs::write(&teams_path, doc.to_string()).unwrap();
    let err = ruleset::import_dir(&db, tmp.path()).unwrap_err();
    assert!(matches!(err, Error::Conflict(_)), "{err}");

    // ...and leaves the stored version byte-identical.
    assert_eq!(ruleset::documents(&db, ERRATA).unwrap(), before);
    assert_eq!(ruleset::version(&db, ERRATA).unwrap().content_hash, hash);
}

/// MODEL-002: The pre-errata and post-errata `bb2025` versions both load from the shipped data and
/// differ by exactly the 19 recorded errata changes.
#[test]
fn req_model_002_pre_and_post_errata_differ_by_recorded_changes() {
    let db = seeded();
    let post = ruleset::documents(&db, ERRATA).unwrap();
    let base = ruleset::documents(&db, BASE).unwrap();
    let recorded = post["errata.json"]["changes"].as_array().unwrap().len();
    assert_eq!(recorded, 19);

    let sources = HashSet::from(["bb2025_e1_2026_12_09".to_owned()]);
    let mut reverted_steps = Vec::new();
    for (name, doc) in &post {
        let mut doc = doc.clone();
        reverted_steps.extend(errata::transform(&mut doc, &sources, Direction::Revert).unwrap());
        assert_eq!(
            &doc, &base[name],
            "{name}: reverting errata does not give the base version"
        );
        let mut forward = doc.clone();
        errata::transform(&mut forward, &sources, Direction::Apply).unwrap();
        assert_eq!(
            &forward, &post[name],
            "{name}: re-applying errata does not give the post version"
        );
    }
    let real: Vec<_> = reverted_steps
        .iter()
        .filter(|s| !s.path.contains(".site_"))
        .collect();
    assert_eq!(
        real.len(),
        recorded,
        "errata steps outside site-derived lists: {real:#?}"
    );

    let diffs = ruleset::diff(&db, BASE, ERRATA).unwrap();
    assert!(
        diffs
            .iter()
            .any(|d| d.path.ends_with("[grail_knight].cost"))
    );
}

/// MODEL-003: No field in the ruleset data holds rulebook prose. Free text is limited to short
/// annotations: version descriptions, notes, condition strings and correction reasons.
#[test]
fn req_model_003_no_rulebook_prose() {
    fn longest(v: &Value, path: String, out: &mut Vec<(usize, String)>) {
        match v {
            Value::String(s) => out.push((s.chars().count(), path)),
            Value::Array(a) => a
                .iter()
                .enumerate()
                .for_each(|(i, x)| longest(x, format!("{path}[{i}]"), out)),
            Value::Object(m) => m
                .iter()
                .for_each(|(k, x)| longest(x, format!("{path}.{k}"), out)),
            _ => {}
        }
    }
    let db = seeded();
    let mut strings = Vec::new();
    for (name, doc) in ruleset::documents(&db, ERRATA).unwrap() {
        longest(&doc, name, &mut strings);
    }
    strings.sort();
    let (len, path) = strings.last().unwrap();
    assert!(
        *len <= 300,
        "suspiciously long text ({len} chars) at {path}"
    );

    let tmp = tempfile::tempdir().unwrap();
    copy_rulesets(tmp.path());
    let path = tmp.path().join("bb2025/skills.json");
    let mut doc: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    doc["skills"][0]["description"] = Value::from("When this player is the target of a Pass...");
    std::fs::write(&path, doc.to_string()).unwrap();
    let err = ruleset::import_dir(&Db::open_in_memory().unwrap(), tmp.path()).unwrap_err();
    assert!(
        err.to_string()
            .contains("skills.json does not match its schema"),
        "{err}"
    );
}

/// MODEL-004: Importing the `bb2025` JSON into a fresh SQLite database and exporting it again gives
/// JSON equivalent to the original.
#[test]
fn req_model_004_import_export_round_trip() {
    let db = seeded();
    let out = tempfile::tempdir().unwrap();
    let written = ruleset::export(&db, ERRATA, &out.path().join("bb2025")).unwrap();
    assert!(written.len() >= 9);
    for path in &written {
        let name = path.file_name().unwrap();
        let exported: Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let source: Value = serde_json::from_str(
            &std::fs::read_to_string(rulesets_dir().join("bb2025").join(name)).unwrap(),
        )
        .unwrap();
        assert_eq!(exported, source, "{name:?} differs after the round trip");
    }
}

#[test]
fn typed_views_follow_the_version() {
    let db = seeded();
    let knight = |v: &str| {
        ruleset::team(&db, v, "bretonnian")
            .unwrap()
            .positionals
            .into_iter()
            .find(|p| p.id == "grail_knight")
            .unwrap()
    };
    let (old, new) = (knight(BASE), knight(ERRATA));
    assert_eq!((old.cost, old.st), (Money::k(95), 3));
    assert_eq!((new.cost, new.st), (Money::k(100), 4));
    let applied = ruleset::version(&db, ERRATA).unwrap().errata_applied;
    assert_eq!(
        new.errata_fields(&applied),
        HashSet::from(["cost".to_owned(), "st".to_owned()])
    );
    assert!(old.errata_fields(&[]).is_empty());
    assert_eq!(ruleset::teams(&db, ERRATA).unwrap().len(), 31);
    assert_eq!(ruleset::skills(&db, ERRATA).unwrap().len(), 110);
}

#[test]
fn stored_versions_refuse_direct_edits() {
    let db = seeded();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.db");
    drop(db);
    let db = Db::open(&path).unwrap();
    ruleset::import_dir(&db, &rulesets_dir()).unwrap();
    drop(db);
    let conn = rusqlite::Connection::open(&path).unwrap();
    let err = conn
        .execute("UPDATE ruleset_version SET description = 'x'", [])
        .unwrap_err();
    assert!(err.to_string().contains("immutable"), "{err}");
    let err = conn.execute("DELETE FROM ruleset_doc", []).unwrap_err();
    assert!(err.to_string().contains("immutable"), "{err}");
}

/// MODEL-001: Adding a made-up team roster to a ruleset data file makes it draftable, with no code
/// change.
#[test]
fn req_model_001_a_new_roster_in_the_data_is_draftable() {
    fn strip_errata(v: &mut Value) {
        match v {
            Value::Object(m) => {
                m.remove("errata");
                m.values_mut().for_each(strip_errata);
            }
            Value::Array(a) => a.iter_mut().for_each(strip_errata),
            _ => {}
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    copy_rulesets(tmp.path());
    let path = tmp.path().join("bb2025/teams.json");
    let mut doc: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let mut rats = doc["teams"][0].clone();
    strip_errata(&mut rats);
    rats["id"] = "gutter_rats".into();
    rats["name"] = "Gutter Rats".into();
    for p in rats["positionals"].as_array_mut().unwrap() {
        let id = format!("rat_{}", p["id"].as_str().unwrap());
        p["name"] = id.clone().into();
        p["id"] = id.into();
    }
    rats["positionals"][0]["cost"] = 45_000.into();
    doc["teams"].as_array_mut().unwrap().push(rats);
    std::fs::write(&path, serde_json::to_string_pretty(&doc).unwrap()).unwrap();

    let db = Db::open_in_memory().unwrap();
    ruleset::import_dir(&db, tmp.path()).unwrap();
    let (db, admin) = site_on(db);
    let cup = league::create(&db, &admin, "cup", "Cup", ERRATA, "bob").unwrap();
    let bob = league::actor(&db, &cup, user::get(&db, "bob").unwrap(), None).unwrap();
    league::add_member(&db, &bob, &cup, "alice", Role::Coach).unwrap();
    let alice = league::actor(&db, &cup, user::get(&db, "alice").unwrap(), None).unwrap();
    team::create(&db, &alice, &cup, "Sewer Kings", "gutter_rats", None, None).unwrap();
    for (pos, name) in [
        ("rat_eagle_warrior", "Squeak"),
        ("rat_jaguar_warrior", "Gnaw"),
    ] {
        let args = Args {
            values: vec![name.to_owned()],
            ..Args::default()
        };
        team::act(&db, &alice, &cup, Verb::Buy, &format!("hire.{pos}"), &args).unwrap();
    }
    let t = &team::list(&db, &cup, None).unwrap()[0];
    assert_eq!(t.players.len(), 2);
    assert_eq!(t.treasury, Money::k(1_000 - 45 - 110));
}
