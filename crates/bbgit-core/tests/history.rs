//! Looking back: event prefixes, positions (`--at`), the log of a path and its derivation
//! traces, and corrections that append instead of rewriting.

mod common;

use std::collections::HashMap;

use bbgit_core::event::{self, Event};
use bbgit_core::team::{self, History, Log, LogFilter, Step, Verb};
use bbgit_core::{Role, league};
use common::ERRATA;
use common::world::{L, World, because, p, rolled, vals};

const GAWAIN: &str = common::world::GAWAIN;
/// An id seed whose grants share a 4-character event-id prefix within a few events, given
/// this setup. A changed setup only makes the test slower, not wrong.
const PREFIX_SEED: &str = "prefix-1858";

fn teams() -> World {
    World::new().with_teams()
}

fn eid(e: &Event) -> String {
    format!("e:{}", e.id)
}

fn events(w: &World, path: &str) -> Vec<String> {
    match team::history(&w.db, &w.league(), &w.actor("bob"), Some(path), None).unwrap() {
        History::Events(events) => events.iter().map(eid).collect(),
        History::Trace { .. } => panic!("{path} is derived"),
    }
}

/// A derived node's trace: its lines' event ids, the lines as text, and the total.
fn trace(w: &World, path: &str) -> (Vec<String>, String, String) {
    match team::history(&w.db, &w.league(), &w.actor("bob"), Some(path), None).unwrap() {
        History::Trace { lines, total } => {
            let ids = lines
                .iter()
                .flat_map(|l| l.events.iter().map(|e| format!("e:{e}")))
                .collect();
            let text = lines
                .iter()
                .map(|l| format!("{} {}", l.what, l.value))
                .collect::<Vec<_>>()
                .join("\n");
            (ids, text, total)
        }
        History::Events(_) => panic!("{path} is not derived"),
    }
}

fn logged(w: &World, filter: LogFilter) -> Vec<String> {
    match team::log(&w.db, &w.league(), &w.actor("bob"), None, None, &filter).unwrap() {
        Log::Events(events) => events.iter().map(|l| eid(&l.event)).collect(),
        Log::Trace { .. } => panic!("the league log is no trace"),
    }
}

fn correct(w: &World, who: &str, target: &str, reason: &str) -> bbgit_core::Result<Event> {
    team::correct(&w.db, &w.try_actor(who)?, &w.league(), target, reason, None)
}

fn other_league(w: &World) -> Event {
    league::create(&w.db, &w.admin, "other-cup", "other-cup", ERRATA, "kate").unwrap();
    w.switch("other-cup");
    league::add_member(&w.db, &w.actor("kate"), &w.league(), "alice", Role::Coach).unwrap();
    let created = w.new_team("alice", "Wanderers", "human");
    w.switch(L);
    created
}

// ---- Event ids and positions --------------------------------------------------------------

#[test]
fn an_ambiguous_event_prefix_lists_the_candidates() {
    let mut db = common::seeded();
    db.seed_ids(PREFIX_SEED);
    let w = World::on(db);
    w.new_team("alice", "Reavers", "bretonnian");
    // Make events until two share a 4-character prefix; this seed gets there early.
    let mut seen: HashMap<String, String> = HashMap::new();
    let mut pair = None;
    for _ in 0..1500 {
        let id = w.grant("Reavers.treasury", "1").id.to_string();
        if let Some(other) = seen.insert(id[..4].to_owned(), id.clone()) {
            pair = Some((other, id));
            break;
        }
    }
    let (a, b) = pair.expect("no shared 4-char prefix in 1500 events");
    let chain = w.league().chain().unwrap().to_owned();
    let err = event::find(&w.db, &chain, &format!("e:{}", &a[..4]))
        .unwrap_err()
        .to_string();
    assert!(err.contains("ambiguous"), "{err}");
    assert!(
        err.contains(&a[..8]) && err.contains(&b[..8]),
        "lists both:\n{err}"
    );
}

#[test]
fn a_short_or_unknown_event_prefix_is_refused() {
    let w = teams();
    let add = eid(&w.grant(&p("spp"), "6"));
    let chain = w.league().chain().unwrap().to_owned();
    for spec in [&add[..5], "e:00000000", "e:zzzz", "not-an-event"] {
        assert!(event::find(&w.db, &chain, spec).is_err(), "{spec}");
    }
}

#[test]
fn a_position_in_another_league_is_refused() {
    let w = teams();
    let foreign = eid(&other_league(&w));
    let bob = w.actor("bob");
    assert!(team::show(&w.db, &w.league(), &bob, "Reavers", Some(&foreign)).is_err());
    assert!(team::history(&w.db, &w.league(), &bob, None, Some(&foreign)).is_err());
}

#[test]
fn a_position_before_the_object_existed_is_refused() {
    let w = World::new();
    let created = eid(&w.new_team("alice", "Reavers", "bretonnian"));
    w.act(
        "alice",
        Verb::Buy,
        "hire.grail_knight",
        vals(&["Sir Gawain"]),
    );
    let id = format!("@{}", w.player("Reavers", "Sir Gawain").id);
    let bob = w.actor("bob");
    assert!(team::show(&w.db, &w.league(), &bob, &id, Some(&created)).is_err());
}

#[test]
fn a_position_shows_the_whole_layer_of_a_hire() {
    let w = World::new();
    w.new_team("alice", "Reavers", "bretonnian");
    let hire = eid(&w.act(
        "alice",
        Verb::Buy,
        "hire.grail_knight",
        vals(&["Sir Gawain"]),
    ));
    w.act("alice", Verb::Buy, "staff.apothecary", vals(&[]));
    assert_eq!(w.value_at("Reavers.treasury", Some(&hire)), "900k");
    let then = team::list(&w.db, &w.league(), Some(&hire)).unwrap();
    assert!(then[0].players.iter().any(|p| p.name == "Sir Gawain"));
}

#[test]
fn show_at_an_earlier_event() {
    let w = teams();
    let first = eid(&w.grant(&p("spp"), "6"));
    w.grant(&p("spp"), "4");
    assert_eq!(w.value(&p("spp")), "10");
    assert_eq!(w.value_at(&p("spp"), Some(&first)), "6");
    assert_eq!(
        w.value_at(&p("spp"), Some(&first[..6])),
        "6",
        "a 4-char prefix works"
    );
    // Names resolve against the state at that position.
    w.act(
        "alice",
        Verb::Set,
        "players.'Sir Gawain'.name",
        vals(&["Sir Galahad"]),
    );
    assert_eq!(w.value_at(&p("spp"), Some(&first)), "6");
    let bob = w.actor("bob");
    assert!(team::show(&w.db, &w.league(), &bob, &p("spp"), None).is_err());
}

// ---- The log of a path --------------------------------------------------------------------

#[test]
fn the_log_of_a_player_lists_every_event_that_touched_them() {
    let w = World::new();
    w.new_team("alice", "Reavers", "bretonnian");
    let hire = eid(&w.act(
        "alice",
        Verb::Buy,
        "hire.grail_knight",
        vals(&["Sir Gawain"]),
    ));
    let apo = eid(&w.act("alice", Verb::Buy, "staff.apothecary", vals(&[])));
    let add = eid(&w.grant(&p("spp"), "6"));
    let skill = eid(&w.act("alice", Verb::Buy, &p("skills.dodge"), vals(&[])));
    assert_eq!(
        events(&w, GAWAIN),
        [hire, add, skill],
        "oldest first, no apothecary {apo}"
    );
}

#[test]
fn the_log_of_a_characteristic_is_a_derivation_trace() {
    let w = teams();
    w.grant(&p("spp"), "14");
    let adv = eid(&w.act(
        "bob",
        Verb::Buy,
        &p("st"),
        rolled(&[], "7", "dice override"),
    ));
    let inj = eid(&w.act(
        "bob",
        Verb::Add,
        &p("injuries.broken_shoulder"),
        because(&[], "ruling"),
    ));
    let (ids, text, total) = trace(&w, &p("st"));
    assert!(text.contains('4'), "the rules' base ST 4:\n{text}");
    assert!(ids.contains(&adv) && ids.contains(&inj), "{ids:?}");
    assert_eq!(total, "4");
}

#[test]
fn the_log_of_tv_lists_every_contributor() {
    let w = World::new();
    w.new_team("alice", "Reavers", "bretonnian");
    let hire = eid(&w.act(
        "alice",
        Verb::Buy,
        "hire.grail_knight",
        vals(&["Sir Gawain"]),
    ));
    let rr = eid(&w.act("alice", Verb::Buy, "rerolls", vals(&[])));
    let apo = eid(&w.act("alice", Verb::Buy, "staff.apothecary", vals(&[])));
    let fans = eid(&w.act("alice", Verb::Buy, "fans", vals(&[])));
    let (ids, _, total) = trace(&w, "Reavers.tv");
    for e in [&hire, &rr, &apo] {
        assert!(ids.contains(e), "{e} missing: {ids:?}");
    }
    assert!(!ids.contains(&fans), "fans are not in TV: {ids:?}");
    assert_eq!(total, "210k");
}

#[test]
fn a_field_log_starts_with_the_event_that_created_the_field() {
    let w = World::new();
    let created = eid(&w.new_team("alice", "Reavers", "bretonnian"));
    let rr = eid(&w.act("alice", Verb::Buy, "rerolls", vals(&[])));
    assert_eq!(events(&w, "Reavers.treasury"), [created, rr]);
}

#[test]
fn the_log_filters_by_actor_and_role() {
    let w = teams();
    let add = eid(&w.grant(&p("spp"), "6"));
    let apo = eid(&w.act("alice", Verb::Buy, "staff.apothecary", vals(&[])));
    let by_alice = logged(
        &w,
        LogFilter {
            by: Some("alice".into()),
            ..LogFilter::default()
        },
    );
    assert!(
        by_alice.contains(&apo) && !by_alice.contains(&add),
        "{by_alice:?}"
    );
    let comm = logged(
        &w,
        LogFilter {
            actor_role: Some(Role::Commissioner),
            ..LogFilter::default()
        },
    );
    assert!(comm.contains(&add) && !comm.contains(&apo), "{comm:?}");
    let all = logged(&w, LogFilter::default());
    assert!(all.contains(&add) && all.contains(&apo), "{all:?}");
}

#[test]
fn log_refusals() {
    let w = teams();
    let bob = w.actor("bob");
    let log = |path: Option<&str>, filter: LogFilter| {
        team::log(&w.db, &w.league(), &bob, path, None, &filter)
    };
    assert!(log(Some("Reavers.'Sir Nobody'"), LogFilter::default()).is_err());
    assert!(log(Some("Reavers..spp"), LogFilter::default()).is_err());
    assert!(
        log(
            None,
            LogFilter {
                by: Some("nobody".into()),
                ..LogFilter::default()
            }
        )
        .is_err()
    );
}

// ---- Corrections --------------------------------------------------------------------------

#[test]
fn a_correction_inverts_an_event_without_rewriting_the_past() {
    let w = teams();
    let add = eid(&w.grant(&p("spp"), "6"));
    let fix = correct(&w, "bob", &add, "wrong player").unwrap();
    assert_eq!(fix.kind.as_str(), "event.correct");
    assert_eq!(fix.reason.as_deref(), Some("wrong player"));
    assert_eq!(w.value(&p("spp")), "0");
    assert_eq!(w.value_at(&p("spp"), Some(&add)), "6", "not retroactive");
    assert!(
        format!("{:?}", fix.actions).contains(&add[2..]),
        "names the corrected event"
    );
}

#[test]
fn a_correction_with_a_replacement_is_one_event() {
    let w = teams();
    w.act(
        "alice",
        Verb::Buy,
        "hire.bretonnian_squire",
        vals(&["Lancelot"]),
    );
    let add = eid(&w.grant(&p("spp"), "6"));
    let step = Step::Verb(Verb::Add, "Reavers.Lancelot.spp".into(), vals(&["6"]));
    let before = w.events().len();
    let fix = team::correct(
        &w.db,
        &w.actor("bob"),
        &w.league(),
        &add,
        "wrong player",
        Some(&step),
    )
    .unwrap();
    assert_eq!(w.events().len(), before + 1);
    assert_eq!(w.value(&p("spp")), "0");
    assert_eq!(w.value("Reavers.Lancelot.spp"), "6");
    // No position shows both records or neither: at the correction both changed together.
    let at = eid(&fix);
    assert_eq!(w.value_at("Reavers.Lancelot.spp", Some(&at)), "6");
    assert_eq!(w.value_at(&p("spp"), Some(&at)), "0");
}

#[test]
fn correcting_twice_is_refused_but_correcting_a_correction_is_a_redo() {
    let w = teams();
    let add = eid(&w.grant(&p("spp"), "6"));
    let fix = eid(&correct(&w, "bob", &add, "oops").unwrap());
    let err = w.refused(|w| correct(w, "bob", &add, "again")).to_string();
    assert!(err.contains("corrected"), "{err}");
    correct(&w, "bob", &fix, "it was right").unwrap();
    assert_eq!(w.value(&p("spp")), "6");
}

#[test]
fn correcting_one_action_by_its_number() {
    let w = teams();
    let add = eid(&w.grant(&p("spp"), "6"));
    // Actions count from 1; a plain command has exactly one.
    w.refused(|w| correct(w, "bob", &format!("{add}/5"), "x"));
    w.refused(|w| correct(w, "bob", &format!("{add}/x"), "x"));
    correct(&w, "bob", &format!("{add}/1"), "x").unwrap();
    assert_eq!(w.value(&p("spp")), "0");
}

#[test]
fn only_a_commissioner_corrects() {
    let w = teams();
    let apo = eid(&w.act("alice", Verb::Buy, "staff.apothecary", vals(&[])));
    for who in ["alice", "kate", "zed"] {
        w.refused(|w| correct(w, who, &apo, "mine"));
    }
    let admin = w.admin.clone();
    w.refused(|w| team::correct(&w.db, &admin, &w.league(), &apo, "admin", None));
    w.add_coach("bob");
    // Holding both roles, bob acts as a coach by default.
    w.refused(|w| correct(w, "bob", &apo, "as coach"));
    w.refused(|w| correct(w, "bob:coach", &apo, "as coach"));
    correct(&w, "bob:commissioner", &apo, "ok").unwrap();
    assert_eq!(w.value("Reavers.treasury"), "900k");
}

#[test]
fn correction_refusals() {
    let w = teams();
    let add = eid(&w.grant(&p("spp"), "6"));
    w.refused(|w| correct(w, "bob", &add, ""));
    w.refused(|w| correct(w, "bob", &add, "  "));
    w.refused(|w| correct(w, "bob", "e:00000000", "x"));
    // A failing replacement refuses the whole correction; the original stays uncorrected.
    let bad = Step::Verb(Verb::Add, "Reavers.Nobody.spp".into(), vals(&["6"]));
    let bob = w.actor("bob");
    w.refused(|w| team::correct(&w.db, &bob, &w.league(), &add, "x", Some(&bad)));
    // A replacement must be a change, not a ready or a new team.
    let ready = Step::Ready(Some("Reavers".into()));
    w.refused(|w| team::correct(&w.db, &bob, &w.league(), &add, "x", Some(&ready)));
    correct(&w, "bob", &add, "now").unwrap();
}

#[test]
fn correcting_a_hire_voids_the_player_and_refunds() {
    let w = teams();
    let hire = eid(&w.act(
        "alice",
        Verb::Buy,
        "hire.bretonnian_squire",
        vals(&["Oops"]),
    ));
    correct(&w, "bob", &hire, "misclick").unwrap();
    assert_eq!(w.value("Reavers.treasury"), "900k");
    assert_eq!(w.value("Reavers.Oops.status"), "void");
    assert_eq!(w.value("Reavers.tv"), "100k");
}

#[test]
fn correcting_a_team_new_takes_the_team_out_of_the_league() {
    let w = World::new();
    let created = eid(&w.new_team("alice", "Reavers", "bretonnian"));
    correct(&w, "bob", &created, "wrong roster").unwrap();
    assert!(team::list(&w.db, &w.league(), None).unwrap().is_empty());
    w.refused_act("alice", Verb::Buy, "Reavers.rerolls", vals(&[]));
    // The name is free again, and the coach's own team is the new one.
    w.new_team("alice", "Reavers", "human");
    w.act("alice", Verb::Buy, "rerolls", vals(&[]));
    assert_eq!(w.value("Reavers.rerolls"), "1");
}

#[test]
fn derived_traces_carry_the_reasons_of_commissioner_changes() {
    let w = teams();
    w.act("bob", Verb::Add, &p("st"), because(&["1"], "errata fix"));
    w.act(
        "bob",
        Verb::Add,
        &p("skills.tackle"),
        because(&[], "league award"),
    );
    let reasons = |path: &str| -> Vec<String> {
        let bob = w.actor("bob");
        match team::log(
            &w.db,
            &w.league(),
            &bob,
            Some(path),
            None,
            &LogFilter::default(),
        ) {
            Ok(Log::Trace { reasons, .. }) => reasons
                .into_iter()
                .flatten()
                .map(|r| {
                    format!(
                        "{} ({})",
                        r.text,
                        r.by.map(|h| h.to_string()).unwrap_or_default()
                    )
                })
                .collect(),
            other => panic!("{path} is no trace: {other:?}"),
        }
    };
    assert_eq!(reasons(&p("st")), ["errata fix (bob)"]);
    assert_eq!(reasons(&p("skills")), ["league award (bob)"]);
    assert!(reasons(&p("ma")).is_empty());
}
