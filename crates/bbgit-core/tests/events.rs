//! The event core: atomic layers, replay, hash chain, corrections (G2, G3, G4).

mod common;

use bbgit_core::event::{self, CorrectTarget, Workspace};
use bbgit_core::{ActionVerb, EventKind};
use bbgit_core::{Actor, Db, Error, Role, league, user};
use common::{ERRATA, rulesets_dir};
use serde_json::{Value, json};

struct World {
    db: Db,
    chain: String,
    commissioner: Actor,
    coach: Actor,
}

fn world_at(db: Db) -> World {
    let admin = Actor::site_admin(user::bootstrap_admin(&db, "admin", "Admin").unwrap());
    user::create(&db, &admin, "bob", "Bob").unwrap();
    user::create(&db, &admin, "alice", "Alice").unwrap();
    let cup = league::create(&db, &admin, "cup", "Cup", ERRATA, "bob").unwrap();
    league::add_member(
        &db,
        &league::actor(&db, &cup, user::get(&db, "bob").unwrap(), None).unwrap(),
        &cup,
        "alice",
        Role::Coach,
    )
    .unwrap();
    let commissioner = league::actor(&db, &cup, user::get(&db, "bob").unwrap(), None).unwrap();
    let coach = league::actor(&db, &cup, user::get(&db, "alice").unwrap(), None).unwrap();
    World {
        chain: cup.chain().unwrap().to_owned(),
        db,
        commissioner,
        coach,
    }
}

fn world() -> World {
    world_at(common::seeded())
}

fn owner(a: &Actor) -> event::Owner {
    event::owner_user(a).unwrap()
}

/// One event creating a thing with some state.
fn thing(w: &World) -> String {
    let mut ws = Workspace::begin(&w.db, &w.chain).unwrap();
    ws.action(
        ActionVerb::New,
        None,
        "",
        "thing",
        json!({}),
        owner(&w.coach),
    );
    let id = ws
        .create("thing", json!({ "spp": 0, "skills": [], "name": "Gawain" }))
        .unwrap();
    ws.commit(EventKind::TeamBatch, &w.coach, None, json!([]))
        .unwrap();
    id.into_string()
}

fn state(w: &World, id: &str) -> Value {
    event::current_state(&w.db, id).unwrap()
}

#[test]
fn users_and_leagues_get_objects_through_events() {
    let w = world();
    let site = event::chain_events(&w.db, event::SITE_CHAIN).unwrap();
    let kinds: Vec<&str> = site.iter().map(|e| e.kind.as_str()).collect();
    assert_eq!(kinds, ["user.new", "user.new", "user.new"]);
    let league_events = event::chain_events(&w.db, &w.chain).unwrap();
    assert_eq!(league_events[0].kind, EventKind::LeagueNew);
    assert_eq!(state(&w, &w.chain)["preset_version"], "bb2025-standard@1");
    assert_eq!(event::verify(&w.db, event::SITE_CHAIN).unwrap().events, 3);
}

/// EVENT-001: Replaying a team's draft and every layer from scratch gives exactly the same state as
/// the stored current state.
#[test]
fn req_event_001_replay_matches_cached_state() {
    let w = world();
    let a = thing(&w);
    let b = thing(&w);
    for n in 1..=3 {
        let mut ws = Workspace::begin(&w.db, &w.chain).unwrap();
        ws.action(
            ActionVerb::Buy,
            Some(&a),
            "",
            "a",
            json!({}),
            owner(&w.coach),
        );
        ws.add(&a, "spp", 2 * n).unwrap();
        ws.push(&a, "skills", json!({ "skill": format!("s{n}") }))
            .unwrap();
        ws.cell_add(&b, "st", 1).unwrap();
        ws.set(&b, "name", json!(format!("B{n}"))).unwrap();
        ws.commit(EventKind::TeamBatch, &w.coach, None, json!([]))
            .unwrap();
    }
    let mut ws = Workspace::begin(&w.db, &w.chain).unwrap();
    ws.action(
        ActionVerb::Set,
        Some(&b),
        "fee",
        "b.fee",
        json!({}),
        owner(&w.commissioner),
    );
    ws.cell_set(&b, "fee", 160_000).unwrap();
    ws.commit(EventKind::TeamSet, &w.commissioner, Some("pin"), json!([]))
        .unwrap();
    let last = event::chain_events(&w.db, &w.chain).unwrap();
    let target = last[2].id.clone();
    event::correct(
        Workspace::begin(&w.db, &w.chain).unwrap(),
        &w.commissioner,
        &CorrectTarget::parse(&target).unwrap(),
        "wrong",
        None,
    )
    .unwrap();

    let v = event::verify(&w.db, &w.chain).unwrap();
    assert!(v.objects >= 3);
    let head = event::head(&w.db, &w.chain).unwrap().unwrap();
    let replayed = event::states_at(&w.db, &w.chain, head).unwrap();
    assert_eq!(replayed[&a], state(&w, &a));
    assert_eq!(replayed[&b], state(&w, &b));
}

/// EVENT-002: No query returns a state holding part of a layer, e.g. a post-game layer's winnings
/// without its expensive-mistakes result. State positions are layer boundaries only.
#[test]
fn req_event_002_positions_are_layer_boundaries() {
    let w = world();
    let a = thing(&w);
    let mut ws = Workspace::begin(&w.db, &w.chain).unwrap();
    ws.action(
        ActionVerb::Result,
        Some(&a),
        "",
        "a",
        json!({}),
        owner(&w.coach),
    );
    ws.add(&a, "treasury", 70_000).unwrap();
    ws.action(
        ActionVerb::ExpensiveMistakes,
        Some(&a),
        "",
        "a",
        json!({}),
        owner(&w.coach),
    );
    ws.add(&a, "treasury", -20_000).unwrap();
    let e = ws
        .commit(EventKind::TeamBatch, &w.coach, None, json!([]))
        .unwrap();
    let before = event::states_at(&w.db, &w.chain, e.seq - 1).unwrap();
    let after = event::states_at(&w.db, &w.chain, e.seq).unwrap();
    assert_eq!(before[&a].get("treasury"), None);
    assert_eq!(after[&a]["treasury"], 50_000);
    assert_eq!(e.actions.len(), 2);
}

#[test]
fn a_change_that_cannot_apply_refuses_the_whole_event() {
    let w = world();
    let a = thing(&w);
    let before_events = event::chain_events(&w.db, &w.chain).unwrap().len();
    let mut ws = Workspace::begin(&w.db, &w.chain).unwrap();
    ws.action(
        ActionVerb::Set,
        Some(&a),
        "",
        "a",
        json!({}),
        owner(&w.coach),
    );
    ws.add(&a, "spp", 5).unwrap();
    assert!(ws.add(&a, "name", 1).is_err());
    drop(ws);
    assert_eq!(state(&w, &a)["spp"], 0);
    assert_eq!(
        event::chain_events(&w.db, &w.chain).unwrap().len(),
        before_events
    );
    // The workspace released its lock: a new event still works.
    thing(&w);
}

/// EVENT-014: Editing a stored layer's content outside the system, e.g. by hand in the data file, is
/// detected and reported, naming the layer, the next time the data is loaded.
#[test]
fn req_event_014_hand_edit_is_detected() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.db");
    let (chain, target) = {
        let db = Db::open(&path).unwrap();
        bbgit_core::ruleset::import_dir(&db, &rulesets_dir()).unwrap();
        let w = world_at(db);
        let a = thing(&w);
        let mut ws = Workspace::begin(&w.db, &w.chain).unwrap();
        ws.action(
            ActionVerb::Spp,
            Some(&a),
            "spp",
            "a.spp",
            json!({}),
            owner(&w.commissioner),
        );
        ws.add(&a, "spp", 2).unwrap();
        let e = ws
            .commit(EventKind::TeamBatch, &w.commissioner, Some("td"), json!([]))
            .unwrap();
        event::check_chain(&w.db, &w.chain).unwrap();
        (w.chain.clone(), e.id)
    };
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute_batch("DROP TRIGGER change_no_update").unwrap();
    conn.execute(
        "UPDATE change SET value = '20' WHERE event_id = ?1",
        [&target],
    )
    .unwrap();
    drop(conn);

    let db = Db::open(&path).unwrap();
    let err = event::check_chain(&db, &chain).unwrap_err();
    assert!(matches!(err, Error::Integrity(_)), "{err}");
    assert!(err.to_string().contains(&target[..8]), "{err}");
}

/// EVENT-003: After match 8, the commissioner corrects an injury wrongly recorded in match 5. The
/// player's current state shows no injury. Match 5's view, and the states after matches 5-8, still
/// show the injury as recorded. The correction is a commissioner layer positioned after match 8,
/// and it names the layer it corrects.
///
/// EVENT-003 (core): a correction inverts one action of an earlier multi-action event; states
/// before it still show what was recorded, and it names what it corrects.
#[test]
fn req_event_003_correction_of_one_action() {
    let w = world();
    let a = thing(&w);
    let mut ws = Workspace::begin(&w.db, &w.chain).unwrap();
    ws.action(
        ActionVerb::Winnings,
        Some(&a),
        "",
        "a",
        json!({}),
        owner(&w.coach),
    );
    ws.add(&a, "treasury", 60_000).unwrap();
    ws.action(
        ActionVerb::Casualty,
        Some(&a),
        "",
        "a",
        json!({}),
        owner(&w.coach),
    );
    ws.push(&a, "injuries", json!({ "result": "smashed_knee" }))
        .unwrap();
    let match5 = ws
        .commit(EventKind::TeamBatch, &w.coach, None, json!([]))
        .unwrap();
    for _ in 6..=8 {
        let mut ws = Workspace::begin(&w.db, &w.chain).unwrap();
        ws.action(
            ActionVerb::Winnings,
            Some(&a),
            "",
            "a",
            json!({}),
            owner(&w.coach),
        );
        ws.add(&a, "treasury", 10_000).unwrap();
        ws.commit(EventKind::TeamBatch, &w.coach, None, json!([]))
            .unwrap();
    }
    let after8 = event::head(&w.db, &w.chain).unwrap().unwrap();

    // A coach cannot correct.
    let target = CorrectTarget::parse(&format!("e:{}/2", &match5.id[..8])).unwrap();
    let err = event::correct(
        Workspace::begin(&w.db, &w.chain).unwrap(),
        &w.coach,
        &target,
        "x",
        None,
    )
    .unwrap_err();
    assert!(matches!(err, Error::PermissionDenied(_)), "{err}");

    let fix = event::correct(
        Workspace::begin(&w.db, &w.chain).unwrap(),
        &w.commissioner,
        &target,
        "it was a badly hurt",
        None,
    )
    .unwrap();
    assert_eq!(fix.seq, after8 + 1);
    assert_eq!(fix.corrects[0]["event"], match5.id.as_str());
    assert_eq!(fix.corrects[0]["action"], 1);
    let now = state(&w, &a);
    assert_eq!(now["injuries"], json!([]));
    assert_eq!(now["treasury"], 90_000, "only the injury action is undone");
    for seq in match5.seq..=after8 {
        let then = event::states_at(&w.db, &w.chain, seq).unwrap();
        assert_eq!(then[&a]["injuries"].as_array().unwrap().len(), 1);
    }

    // The same action cannot be corrected twice; the correction itself can be (a redo).
    let again = event::correct(
        Workspace::begin(&w.db, &w.chain).unwrap(),
        &w.commissioner,
        &target,
        "again",
        None,
    )
    .unwrap_err();
    assert!(matches!(again, Error::Conflict(_)), "{again}");
    event::correct(
        Workspace::begin(&w.db, &w.chain).unwrap(),
        &w.commissioner,
        &CorrectTarget::parse(&fix.id).unwrap(),
        "it was a smashed knee after all",
        None,
    )
    .unwrap();
    assert_eq!(state(&w, &a)["injuries"].as_array().unwrap().len(), 1);
    event::verify(&w.db, &w.chain).unwrap();
}

#[test]
fn undoing_a_pin_keeps_later_adjustments() {
    let w = world();
    let a = thing(&w);
    let pin = {
        let mut ws = Workspace::begin(&w.db, &w.chain).unwrap();
        ws.action(
            ActionVerb::Set,
            Some(&a),
            "st",
            "a.st",
            json!({}),
            owner(&w.commissioner),
        );
        ws.cell_set(&a, "st", 4).unwrap();
        ws.commit(EventKind::TeamSet, &w.commissioner, Some("x"), json!([]))
            .unwrap()
    };
    let mut ws = Workspace::begin(&w.db, &w.chain).unwrap();
    ws.action(
        ActionVerb::Casualty,
        Some(&a),
        "st",
        "a.st",
        json!({}),
        owner(&w.commissioner),
    );
    ws.cell_add(&a, "st", -1).unwrap();
    ws.commit(EventKind::TeamSet, &w.commissioner, Some("x"), json!([]))
        .unwrap();
    event::correct(
        Workspace::begin(&w.db, &w.chain).unwrap(),
        &w.commissioner,
        &CorrectTarget::parse(&pin.id).unwrap(),
        "pin was wrong",
        None,
    )
    .unwrap();
    assert_eq!(state(&w, &a)["st"], json!({ "add": -1 }));
}

#[test]
fn undoing_a_set_that_changed_since_is_skipped_with_a_warning() {
    let w = world();
    let a = thing(&w);
    let rename = |name: &str| {
        let mut ws = Workspace::begin(&w.db, &w.chain).unwrap();
        ws.action(
            ActionVerb::Set,
            Some(&a),
            "name",
            "a.name",
            json!({}),
            owner(&w.coach),
        );
        ws.set(&a, "name", json!(name)).unwrap();
        ws.commit(EventKind::TeamSet, &w.coach, None, json!([]))
            .unwrap()
    };
    let first = rename("Lancelot");
    rename("Percival");
    let fix = event::correct(
        Workspace::begin(&w.db, &w.chain).unwrap(),
        &w.commissioner,
        &CorrectTarget::parse(&first.id).unwrap(),
        "typo",
        None,
    )
    .unwrap();
    assert_eq!(state(&w, &a)["name"], "Percival");
    assert_eq!(fix.warnings().count(), 1);
}

#[test]
fn event_prefixes_resolve_within_the_chain() {
    let w = world();
    thing(&w);
    let all = event::chain_events(&w.db, &w.chain).unwrap();
    let e = &all[1];
    assert_eq!(
        event::find(&w.db, &w.chain, &format!("e:{}", &e.id[..6]))
            .unwrap()
            .id,
        e.id
    );
    assert!(event::find(&w.db, &w.chain, "e:12").is_err(), "too short");
    let site = event::chain_events(&w.db, event::SITE_CHAIN).unwrap();
    let err = event::find(&w.db, &w.chain, &site[0].id[..8]).unwrap_err();
    assert!(err.to_string().contains("another league"), "{err}");
}
