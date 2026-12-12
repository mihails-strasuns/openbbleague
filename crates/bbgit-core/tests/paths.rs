//! Team paths as the API takes them: the team prefix a coach may leave out, quoting, object
//! ids as roots, and the order names resolve in.

mod common;

use bbgit_core::team::Verb;
use bbgit_core::{Role, league};
use common::ERRATA;
use common::world::{World, because, p, vals};

fn teams() -> World {
    World::new().with_teams()
}

fn add(w: &World, path: &str, n: &str) {
    w.act("bob", Verb::Add, path, because(&[n], "x"));
}

fn refused_add(w: &World, path: &str) -> String {
    w.refused_act("bob", Verb::Add, path, because(&["1"], "x"))
}

fn id_of(w: &World, team: &str, name: &str) -> String {
    format!("@{}", w.player(team, name).id)
}

// ---- The team prefix ----------------------------------------------------------------------

#[test]
fn a_coach_of_one_team_may_omit_the_team_prefix() {
    let w = teams();
    w.act("alice", Verb::Buy, "staff.apothecary", vals(&[]));
    w.act("alice", Verb::Set, "'Sir Gawain'.number", vals(&["5"]));
    w.act(
        "alice",
        Verb::Set,
        "players.'Sir Gawain'.number",
        vals(&["6"]),
    );
    assert_eq!(w.value(&p("number")), "6");
}

#[test]
fn a_commissioner_omitting_the_team_prefix_is_refused_naming_candidates() {
    let w = teams();
    let err = refused_add(&w, "'Sir Gawain'.spp");
    assert!(
        err.contains("Reavers") && err.contains("Grudgebearers"),
        "{err}"
    );
    refused_add(&w, "treasury");
}

#[test]
fn a_coach_of_two_teams_must_give_the_prefix() {
    let w = teams();
    w.new_team("kate", "Hammers", "dwarf");
    let err = w.refused_act("kate", Verb::Buy, "hire.dwarf_blitzer", vals(&["Gimli"]));
    assert!(
        err.contains("Grudgebearers") && err.contains("Hammers"),
        "{err}"
    );
    w.act(
        "kate",
        Verb::Buy,
        "Hammers.hire.dwarf_blitzer",
        vals(&["Gimli"]),
    );
}

#[test]
fn a_coach_without_a_team_omitting_the_prefix_is_refused() {
    let w = World::new();
    w.new_team("alice", "Reavers", "bretonnian");
    w.refused_act("kate", Verb::Buy, "staff.apothecary", vals(&[]));
}

#[test]
fn an_unknown_team_or_player_is_not_found() {
    let w = teams();
    let err = refused_add(&w, "Nobodies.treasury");
    assert!(
        err.to_lowercase().contains("not found") || err.contains("Nobodies"),
        "{err}"
    );
    refused_add(&w, "Reavers.'Sir Nobody'.spp");
    w.refused_act("alice", Verb::Set, "'Sir Nobody'.name", vals(&["X"]));
}

#[test]
fn player_names_match_exactly() {
    let w = teams();
    for path in [
        "Reavers.Sir.spp",
        "Reavers.'sir gawain'.spp",
        "Reavers.'Sir Gawain '.spp",
    ] {
        refused_add(&w, path);
    }
}

#[test]
fn a_team_in_another_league_is_not_reachable() {
    let w = teams();
    league::create(&w.db, &w.admin, "other-cup", "other-cup", ERRATA, "kate").unwrap();
    w.switch("other-cup");
    league::add_member(&w.db, &w.actor("kate"), &w.league(), "alice", Role::Coach).unwrap();
    w.new_team("alice", "Wanderers", "human");
    w.switch(common::world::L);
    refused_add(&w, "Wanderers.treasury");
    // alice coaches one team in each league, so inference still works in each.
    w.act("alice", Verb::Buy, "staff.cheerleader", vals(&[]));
    w.switch("other-cup");
    w.act("alice", Verb::Buy, "staff.cheerleader", vals(&[]));
}

#[test]
fn duplicate_active_player_names_are_ambiguous_until_an_id_is_used() {
    let w = teams();
    w.act(
        "alice",
        Verb::Buy,
        "hire.bretonnian_squire",
        vals(&["Squire"]),
    );
    w.act(
        "alice",
        Verb::Buy,
        "hire.bretonnian_squire",
        vals(&["Squire"]),
    );
    let err = refused_add(&w, "Reavers.Squire.spp");
    assert!(err.to_lowercase().contains("ambiguous"), "{err}");
    let id = format!("@{}", w.team("Reavers").players.last().unwrap().id);
    add(&w, &format!("{id}.spp"), "1");
    assert_eq!(w.value(&format!("{id}.spp")), "1");
}

// ---- Path syntax --------------------------------------------------------------------------

#[test]
fn quoted_segments_may_contain_dots() {
    let w = teams();
    w.act(
        "alice",
        Verb::Buy,
        "hire.bretonnian_squire",
        vals(&["Dr. Gore"]),
    );
    add(&w, "Reavers.'Dr. Gore'.spp", "2");
    add(&w, "Reavers.\"Dr. Gore\".spp", "1");
    assert_eq!(w.value("Reavers.'Dr. Gore'.spp"), "3");
    refused_add(&w, "Reavers.Dr. Gore.spp");
}

#[test]
fn quoting_is_optional_without_dots() {
    let w = teams();
    add(&w, "Reavers.Sir Gawain.spp", "2");
    add(&w, "Reavers.players.'Sir Gawain'.spp", "1");
    add(&w, "'Reavers'.'Sir Gawain'.spp", "1");
    assert_eq!(w.value(&p("spp")), "4");
}

#[test]
fn team_names_with_dots_need_quoting() {
    let w = World::new();
    w.new_team("alice", "St. Elmo", "human");
    add(&w, "'St. Elmo'.treasury", "5k");
    assert_eq!(w.value("'St. Elmo'.treasury"), "1,005k");
    refused_add(&w, "St. Elmo.treasury");
}

#[test]
fn malformed_paths_are_refused() {
    let w = teams();
    for path in [
        "",
        ".",
        "Reavers..spp",
        "Reavers.'Sir Gawain'..spp",
        "Reavers.treasury.",
        ".treasury",
        "Reavers.'Sir Gawain.spp",
        "Reavers.\"Sir Gawain'.spp",
        "Reavers.'Sir Gawain'x.spp",
        "Reavers.''.spp",
        "@",
        "@.spp",
        "Reavers.@.spp",
    ] {
        refused_add(&w, path);
    }
    w.refused_act("alice", Verb::Buy, "staff..apothecary", vals(&[]));
}

#[test]
fn field_names_win_over_player_names_without_a_prefix() {
    // Resolution order: a field of the inferred team before a player of that team.
    let w = teams();
    w.act(
        "alice",
        Verb::Buy,
        "hire.bretonnian_squire",
        vals(&["treasury"]),
    );
    assert_eq!(w.value("Reavers.treasury"), "850k");
    add(&w, "Reavers.players.treasury.spp", "3");
    assert_eq!(w.value("Reavers.players.treasury.spp"), "3");
}

#[test]
fn object_ids_work_as_path_roots() {
    let w = teams();
    let id = id_of(&w, "Reavers", "Sir Gawain");
    add(&w, &format!("{id}.spp"), "2");
    add(&w, &format!("{}.spp", &id[..5]), "1");
    assert_eq!(w.value(&p("spp")), "3");
    // The coach can use it for their own player.
    w.act("alice", Verb::Set, &format!("{id}.number"), vals(&["9"]));
    // Too short, unknown, not hex.
    refused_add(&w, &format!("{}.spp", &id[..4]));
    refused_add(&w, "@00000000.spp");
    refused_add(&w, "@zzzzzzzz.spp");
}

#[test]
fn an_inactive_player_with_a_reused_name_needs_its_id() {
    let w = teams();
    let old = id_of(&w, "Reavers", "Sir Gawain");
    w.act("alice", Verb::Sell, "players.'Sir Gawain'", vals(&[]));
    w.act(
        "alice",
        Verb::Buy,
        "hire.grail_knight",
        vals(&["Sir Gawain"]),
    );
    // The name now means the active one, which took the lowest free number again.
    assert_eq!(w.value(&p("status")), "active");
    assert_eq!(w.value(&p("number")), "1");
    assert_eq!(w.value(&format!("{old}.status")), "fired");
    add(&w, &format!("{old}.spp"), "1");
    assert_eq!(w.value(&format!("{old}.spp")), "1");
    assert_eq!(w.value(&p("spp")), "0");
}
