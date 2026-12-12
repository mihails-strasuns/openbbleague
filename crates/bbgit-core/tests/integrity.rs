//! Stored history edited behind the library's back is caught when a league is next opened, and by
//! `event::verify` (G2, G4).

mod common;

use std::path::{Path, PathBuf};

use bbgit_core::{Db, Error, event, league, ruleset};
use common::world::{World, p};

/// A populated site with teams (see [`World`]) in a database file.
fn on_disk(dir: &Path, teams: bool) -> (World, PathBuf) {
    let path = dir.join("t.db");
    let db = Db::open(&path).unwrap();
    ruleset::import_dir(&db, &common::rulesets_dir()).unwrap();
    let w = World::on(db);
    (if teams { w.with_teams() } else { w }, path)
}

/// Opens the file directly and drops the immutability triggers, as a hand edit would.
fn tamper(path: &Path, sql: &str) {
    let conn = rusqlite::Connection::open(path).unwrap();
    conn.execute_batch("PRAGMA foreign_keys = OFF").unwrap();
    let triggers: Vec<String> = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'trigger'")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    for t in triggers {
        conn.execute_batch(&format!("DROP TRIGGER \"{t}\""))
            .unwrap();
    }
    conn.execute_batch(sql).unwrap();
}

/// Opening the league again after the edit: refused, naming what broke.
fn reopen_fails(path: &Path) -> Error {
    let db = Db::open(path).unwrap();
    league::get(&db, common::world::L).unwrap_err()
}

/// Also checks EVENT-014 (statement on `req_event_014_hand_edit_is_detected`): a changed value is
/// caught when the league is opened, naming its event, whatever the client does next.
#[test]
fn req_event_014_tampered_change_is_caught_on_next_load() {
    let dir = tempfile::tempdir().unwrap();
    let (w, path) = on_disk(dir.path(), true);
    let add = w.grant(&p("spp"), "6");
    w.grant("Reavers.treasury", "10k");
    drop(w);
    tamper(
        &path,
        &format!(
            "UPDATE change SET value = '600' WHERE event_id = '{}'",
            add.id
        ),
    );
    let err = reopen_fails(&path);
    assert!(matches!(err, Error::Integrity(_)), "{err}");
    assert!(err.to_string().contains(add.short_id()), "{err}");
}

#[test]
fn a_tampered_event_header_is_caught() {
    let dir = tempfile::tempdir().unwrap();
    let (w, path) = on_disk(dir.path(), true);
    let add = w.grant(&p("spp"), "6");
    drop(w);
    tamper(
        &path,
        &format!(
            "UPDATE event SET reason = 'nothing to see' WHERE id = '{}'",
            add.id
        ),
    );
    assert!(reopen_fails(&path).to_string().contains(add.short_id()));
}

#[test]
fn a_deleted_middle_event_breaks_the_chain() {
    let dir = tempfile::tempdir().unwrap();
    let (w, path) = on_disk(dir.path(), true);
    let first = w.grant(&p("spp"), "1");
    w.grant(&p("spp"), "2");
    drop(w);
    let id = first.id;
    tamper(
        &path,
        &format!(
            "DELETE FROM change WHERE event_id = '{id}';
             DELETE FROM action WHERE event_id = '{id}';
             DELETE FROM event WHERE id = '{id}';"
        ),
    );
    assert!(matches!(reopen_fails(&path), Error::Integrity(_)));
}

#[test]
fn a_tampered_league_creation_is_caught_before_any_team_exists() {
    let dir = tempfile::tempdir().unwrap();
    let (w, path) = on_disk(dir.path(), false);
    drop(w);
    tamper(&path, "UPDATE change SET value = '\"tampered\"'");
    assert!(reopen_fails(&path).to_string().contains("e:"));
}

#[test]
fn verify_passes_on_a_clean_history() {
    let w = World::new().with_teams();
    w.grant(&p("spp"), "6");
    w.act(
        "alice",
        bbgit_core::team::Verb::Buy,
        &p("skills.tackle"),
        common::world::vals(&[]),
    );
    let v = event::verify(&w.db, w.league().chain().unwrap()).unwrap();
    assert_eq!(v.events, w.events().len());
}

#[test]
fn verify_detects_a_tampered_state_cache() {
    let dir = tempfile::tempdir().unwrap();
    let (w, path) = on_disk(dir.path(), true);
    w.grant(&p("spp"), "6");
    let chain = w.league().chain().unwrap().to_owned();
    drop(w);
    tamper(&path, "UPDATE object_state SET state = '{}'");
    let db = Db::open(&path).unwrap();
    assert!(event::verify(&db, &chain).is_err());
}
