//! Who may change what: coaches' own fields, commissioner overrides with reasons, read-only
//! members, derived totals and unknown fields (G4, G5).

mod common;

use bbgit_core::Role;
use bbgit_core::event::Event;
use bbgit_core::team::{self, Args, History, Verb};
use common::world::{World, because, p, rolled, summary, vals};

fn teams() -> World {
    World::new().with_teams()
}

/// The events that touched a path, oldest first.
fn log(w: &World, path: &str) -> Vec<Event> {
    match team::history(&w.db, &w.league(), &w.actor("bob"), Some(path), None).unwrap() {
        History::Events(events) => events,
        History::Trace { .. } => panic!("{path} is derived"),
    }
}

#[test]
fn a_commissioner_adds_spp_with_a_reason() {
    let w = teams();
    let e = w.act(
        "bob",
        Verb::Add,
        &p("spp"),
        because(&["6"], "touchdown, friendly"),
    );
    assert!(summary(&e).contains("spp +6"), "{}", summary(&e));
    assert_eq!(e.reason.as_deref(), Some("touchdown, friendly"));
    assert_eq!(e.actor_role, Role::Commissioner);
    assert_eq!(w.value(&p("spp")), "6");
    w.act("bob", Verb::Sub, &p("spp"), because(&["2"], "typo"));
    assert_eq!(w.value(&p("spp")), "4");
}

#[test]
fn an_override_needs_a_reason() {
    let w = teams();
    w.refused_act("bob", Verb::Add, &p("spp"), vals(&["6"]));
    w.refused_act("bob", Verb::Sub, "Reavers.treasury", vals(&["10k"]));
    w.refused_act("bob", Verb::Set, "Reavers.treasury", vals(&["10k"]));
    w.refused_act("bob", Verb::Add, &p("skills.dodge"), vals(&[]));
    // An empty reason is no reason.
    w.refused_act("bob", Verb::Add, &p("spp"), because(&["6"], ""));
}

#[test]
fn a_coach_cannot_add_sub_or_set_inputs() {
    let w = teams();
    for (verb, path, args) in [
        (Verb::Add, "players.'Sir Gawain'.spp", because(&["6"], "x")),
        (Verb::Sub, "players.'Sir Gawain'.spp", because(&["1"], "x")),
        (Verb::Add, "treasury", because(&["100k"], "x")),
        (Verb::Sub, "treasury", because(&["100k"], "x")),
        (Verb::Set, "treasury", because(&["2000k"], "x")),
        (Verb::Set, "players.'Sir Gawain'.spp", because(&["50"], "x")),
        (Verb::Set, "players.'Sir Gawain'.st", because(&["5"], "x")),
        (
            Verb::Set,
            "players.'Sir Gawain'.fee",
            because(&["10k"], "x"),
        ),
        (
            Verb::Set,
            "players.'Sir Gawain'.status",
            because(&["dead"], "x"),
        ),
        (Verb::Set, "coach", because(&["kate"], "x")),
        (Verb::Set, "rerolls", because(&["8"], "x")),
        (Verb::Add, "rerolls", because(&[], "x")),
        (Verb::Add, "fans", because(&[], "x")),
        (
            Verb::Add,
            "players.'Sir Gawain'.skills.dodge",
            because(&[], "x"),
        ),
        (
            Verb::Add,
            "players.'Sir Gawain'.injuries.casualty",
            rolled(&[], "1", "x"),
        ),
        (
            Verb::Sub,
            "players.'Sir Gawain'.skills.block",
            because(&[], "x"),
        ),
    ] {
        w.refused_act("alice", verb, path, args);
    }
}

#[test]
fn a_coach_sets_the_name_and_number_of_their_own_player() {
    let w = teams();
    w.act(
        "alice",
        Verb::Set,
        "players.'Sir Gawain'.name",
        vals(&["Sir Galahad"]),
    );
    assert!(
        w.team("Reavers")
            .players
            .iter()
            .any(|p| p.name == "Sir Galahad")
    );
    w.act(
        "alice",
        Verb::Set,
        "Reavers.'Sir Galahad'.number",
        vals(&["12"]),
    );
    assert_eq!(w.value("Reavers.'Sir Galahad'.number"), "12");
    // History follows the player across the rename: ids are stored, not names.
    let kinds: Vec<_> = log(&w, "Reavers.'Sir Galahad'")
        .iter()
        .map(|e| e.kind)
        .collect();
    assert!(
        kinds.contains(&bbgit_core::EventKind::TeamBuy)
            && kinds.contains(&bbgit_core::EventKind::TeamSet),
        "{kinds:?}"
    );
}

#[test]
fn a_coach_renames_their_team() {
    let w = teams();
    w.act("alice", Verb::Set, "Reavers.name", vals(&["Lyonesse"]));
    assert!(
        w.team("Lyonesse")
            .players
            .iter()
            .any(|p| p.name == "Sir Gawain")
    );
    w.refused(|w| team::show(&w.db, &w.league(), &w.actor("alice"), "Reavers", None).map(|s| s.0));
}

#[test]
fn another_coachs_team_is_not_your_team_never_not_found() {
    let w = teams();
    let thorin = format!("@{}", w.player("Grudgebearers", "Thorin").id.short());
    for (verb, path, args) in [
        (Verb::Set, "Grudgebearers.Thorin.name", vals(&["Spy"])),
        (
            Verb::Set,
            "Grudgebearers.players.Thorin.number",
            vals(&["9"]),
        ),
        (Verb::Buy, "Grudgebearers.Thorin.skills.guard", vals(&[])),
        (Verb::Buy, "Grudgebearers.staff.apothecary", vals(&[])),
        (Verb::Buy, "Grudgebearers.rerolls", vals(&[])),
        (Verb::Set, "Grudgebearers.name", vals(&["Losers"])),
        // A path through the player's id is no way around it.
        (Verb::Set, &format!("{thorin}.name"), vals(&["Spy"])),
    ] {
        let err = w.refused_act("alice", verb, path, args);
        assert!(
            err.contains("not your team") && !err.contains("not found"),
            "{path}: {err}"
        );
    }
}

#[test]
fn observers_and_non_members_read_but_never_write() {
    let w = teams();
    for who in ["admin", "zed"] {
        let actor = w.actor(who);
        let shown = team::show(&w.db, &w.league(), &actor, "Reavers", None).unwrap();
        assert!(matches!(shown.0, team::Shown::Team(t) if t.players.len() == 1));
        team::history(&w.db, &w.league(), &actor, None, None).unwrap();
        for (verb, path, args) in [
            (Verb::Buy, "Reavers.staff.apothecary", vals(&[])),
            (Verb::Sell, "Reavers.players.'Sir Gawain'", vals(&[])),
            (Verb::Set, "Reavers.'Sir Gawain'.name", vals(&["X"])),
            (Verb::Add, "Reavers.'Sir Gawain'.spp", because(&["1"], "x")),
            (Verb::Sub, "Reavers.treasury", because(&["1"], "x")),
        ] {
            w.refused_act(who, verb, path, args);
        }
        w.refused(|w| w.try_ready(who, Some("Reavers")));
        w.refused(|w| {
            team::create(
                &w.db,
                &w.try_actor(who)?,
                &w.league(),
                "Mine",
                "human",
                None,
                None,
            )
        });
    }
}

#[test]
fn a_dual_role_user_overrides_only_as_commissioner() {
    let w = teams();
    bbgit_core::league::add_member(&w.db, &w.actor("bob"), &w.league(), "bob", Role::Coach)
        .unwrap();
    let override_spp = || because(&["6"], "x");
    // Holding both roles, bob acts as a coach unless he names the commissioner role.
    w.refused_act("bob", Verb::Add, &p("spp"), override_spp());
    w.refused_act("bob:coach", Verb::Add, &p("spp"), override_spp());
    let e = w.act("bob:commissioner", Verb::Add, &p("spp"), override_spp());
    assert_eq!(e.actor_role, Role::Commissioner);
    // As a coach, bob has no team of his own.
    let err = w.refused_act(
        "bob:coach",
        Verb::Buy,
        "Reavers.staff.apothecary",
        vals(&[]),
    );
    assert!(err.contains("not your team"), "{err}");
}

#[test]
fn the_commissioner_reassigns_a_team_to_another_coach() {
    let w = teams();
    w.add_coach("zed");
    w.act(
        "bob",
        Verb::Set,
        "Reavers.coach",
        because(&["zed"], "alice left"),
    );
    w.act("zed", Verb::Buy, "staff.cheerleader", vals(&[]));
    let err = w.refused_act("alice", Verb::Buy, "Reavers.staff.cheerleader", vals(&[]));
    assert!(err.contains("not your team"), "{err}");
}

#[test]
fn a_team_is_coached_only_by_a_coach_member() {
    let w = teams();
    w.refused_act("bob", Verb::Set, "Reavers.coach", because(&["zed"], "x"));
    w.refused_act("bob", Verb::Set, "Reavers.coach", because(&["nobody"], "x"));
}

#[test]
fn derived_totals_cannot_be_set_or_adjusted() {
    let w = teams();
    for (verb, path, val) in [
        (Verb::Set, "Reavers.tv", "500k"),
        (Verb::Add, "Reavers.tv", "10k"),
        (Verb::Sub, "Reavers.tv", "10k"),
        (Verb::Set, "Reavers.'Sir Gawain'.cv", "50k"),
        (Verb::Add, "Reavers.'Sir Gawain'.cv", "10k"),
        (Verb::Sub, "Reavers.'Sir Gawain'.cv", "10k"),
        (Verb::Set, "Reavers.'Sir Gawain'.skills", "dodge"),
        (Verb::Set, "Reavers.'Sir Gawain'.advancements", "0"),
        (Verb::Set, "Reavers.players", "0"),
        (Verb::Set, "Reavers.staff", "0"),
        (Verb::Add, "Reavers.'Sir Gawain'.name", "1"),
        (Verb::Add, "Reavers.name", "1"),
    ] {
        w.refused_act("bob", verb, path, because(&[val], "x"));
    }
}

#[test]
fn unknown_fields_stats_and_ids_are_refused() {
    let w = teams();
    for (verb, path) in [
        (Verb::Set, "Reavers.'Sir Gawain'.luck"),
        (Verb::Set, "Reavers.colour"),
        (Verb::Add, "Reavers.'Sir Gawain'.skills.flying"),
        (Verb::Add, "Reavers.'Sir Gawain'.injuries.stubbed_toe"),
        (Verb::Add, "Reavers.staff.wizard"),
        (Verb::Set, "Reavers.'Sir Gawain'.st.base"),
    ] {
        w.refused_act("bob", verb, path, because(&["1"], "x"));
    }
    w.refused_act(
        "alice",
        Verb::Buy,
        "players.'Sir Gawain'.skills.flying",
        vals(&[]),
    );
    let roll = Args {
        roll: Some("8".into()),
        ..Args::default()
    };
    w.refused_act("alice", Verb::Buy, "players.'Sir Gawain'.luck", roll);
}

#[test]
fn the_commissioner_pins_a_characteristic() {
    let w = teams();
    w.act("bob", Verb::Set, &p("st"), because(&["5"], "house"));
    assert_eq!(w.value(&p("st")), "5");
    // An add after the pin adjusts on top of it.
    w.act("bob", Verb::Add, &p("st"), because(&["1"], "house"));
    assert_eq!(w.value(&p("st")), "6");
}

#[test]
fn a_grant_is_no_advancement() {
    let w = teams();
    w.act("bob", Verb::Add, &p("skills.dodge"), because(&[], "prize"));
    assert!(w.value(&p("skills")).contains("Dodge"));
    w.grant(&p("spp"), "6");
    let e = w.act("alice", Verb::Buy, &p("skills.tackle"), vals(&[]));
    assert!(
        summary(&e).contains("advancement 1") && summary(&e).contains("spp -6"),
        "{}",
        summary(&e)
    );
    w.act(
        "bob",
        Verb::Sub,
        &p("skills.dodge"),
        because(&[], "revoked"),
    );
    assert!(!w.value(&p("skills")).contains("Dodge"));
}

#[test]
fn money_is_gold_or_thousands_only() {
    let w = teams();
    w.act("bob", Verb::Add, "Reavers.treasury", because(&["10k"], "x"));
    w.act(
        "bob",
        Verb::Add,
        "Reavers.treasury",
        because(&["10000"], "x"),
    );
    assert_eq!(w.value("Reavers.treasury"), "920k");
    for bad in ["10m", "10kk", "1.5k", "k", "ten", "10 k", "-10k"] {
        w.refused_act("bob", Verb::Add, "Reavers.treasury", because(&[bad], "x"));
    }
}

#[test]
fn counts_are_whole_numbers_and_default_to_one() {
    let w = teams();
    w.refused_act("bob", Verb::Add, &p("spp"), because(&["six"], "x"));
    w.refused_act("alice", Verb::Buy, "rerolls", vals(&["two"]));
    w.refused_act("alice", Verb::Buy, "staff.apothecary", vals(&["1.5"]));
    w.act("bob", Verb::Add, &p("spp"), because(&[], "x"));
    assert_eq!(w.value(&p("spp")), "1");
    w.act("alice", Verb::Buy, "staff.cheerleader", vals(&[]));
    assert_eq!(w.value("Reavers.staff.cheerleader"), "1");
}
