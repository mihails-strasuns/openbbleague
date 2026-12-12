//! Player development: chosen and random skills, characteristic improvements on a D8, and the
//! lasting injuries a casualty roll applies.

mod common;

use bbgit_core::event::Event;
use bbgit_core::team::{Args, Verb};
use common::world::{World, because, p, rolled, summary, vals};

fn teams() -> World {
    World::new().with_teams()
}

fn warned(e: &Event) -> bool {
    e.warnings().next().is_some()
}

fn kind(kind: &str, roll: Option<&str>) -> Args {
    Args {
        kind: Some(kind.to_owned()),
        roll: roll.map(str::to_owned),
        ..vals(&[])
    }
}

fn kind_by_bob(kind: &str, roll: &str) -> Args {
    Args {
        kind: Some(kind.to_owned()),
        ..rolled(&[], roll, "dice override")
    }
}

fn dice(roll: &str) -> Args {
    Args {
        roll: Some(roll.to_owned()),
        ..vals(&[])
    }
}

// ---- Skills -------------------------------------------------------------------------------

#[test]
fn a_chosen_secondary_with_too_few_spp_warns_and_records() {
    let w = teams();
    w.grant(&p("spp"), "6");
    let e = w.act("alice", Verb::Buy, &p("skills.dodge"), vals(&[]));
    let s = summary(&e);
    assert!(
        s.contains("advancement 1")
            && s.contains("Dodge")
            && s.contains("chosen secondary")
            && s.contains("spp -10"),
        "{s}"
    );
    let warning: Vec<_> = e.warnings().collect();
    assert!(warning.iter().any(|w| w.contains("10")), "{warning:?}");
    assert_eq!(w.value(&p("spp")), "-4");
    assert!(w.value(&p("skills")).contains("Dodge"));
    // CV: 100k + 40k secondary + 10k elite (Dodge is elite).
    assert_eq!(w.value(&p("cv")), "150k");
    assert_eq!(w.value("Reavers.tv"), "150k");
    // The warning is stored on the event.
    assert!(warned(&w.last()));
}

#[test]
fn chosen_primary_costs_rise_with_the_advancement_number() {
    let w = teams();
    w.grant(&p("spp"), "40");
    let first = summary(&w.act("alice", Verb::Buy, &p("skills.tackle"), vals(&[])));
    assert!(
        first.contains("chosen primary") && first.contains("spp -6"),
        "{first}"
    );
    let second = summary(&w.act("alice", Verb::Buy, &p("skills.guard"), vals(&[])));
    assert!(second.contains("spp -8"), "{second}");
    let third = summary(&w.act("alice", Verb::Buy, &p("skills.sidestep"), vals(&[])));
    assert!(
        third.contains("chosen secondary") && third.contains("spp -16"),
        "{third}"
    );
    assert_eq!(w.value(&p("spp")), "10");
    // CV: 100k + 20k (tackle) + 30k (guard, elite) + 40k (sidestep).
    assert_eq!(w.value(&p("cv")), "190k");
}

#[test]
fn a_random_primary_uses_the_cheaper_cost() {
    let w = teams();
    w.grant(&p("spp"), "3");
    // D6,D6 = 4,4 on the General table is Tackle.
    let e = w.act(
        "bob",
        Verb::Buy,
        &p("skills.tackle"),
        kind_by_bob("random_primary", "4,4"),
    );
    let s = summary(&e);
    assert!(s.contains("random primary") && s.contains("spp -3"), "{s}");
    assert!(!warned(&e));
    assert_eq!(w.value(&p("spp")), "0");
    assert_eq!(w.value(&p("cv")), "120k");
}

#[test]
fn a_random_primary_needs_valid_rolls() {
    let w = teams();
    w.grant(&p("spp"), "20");
    let path = p("skills.tackle");
    w.refused_act("alice", Verb::Buy, &path, kind("random_primary", None));
    for roll in ["7,1", "0,4", "4", "4,4,4", "a,b", "D6,D6"] {
        w.refused_act(
            "alice",
            Verb::Buy,
            &path,
            kind("random_primary", Some(roll)),
        );
    }
}

#[test]
fn an_unknown_advancement_kind_is_refused() {
    let w = teams();
    w.grant(&p("spp"), "20");
    w.refused_act(
        "alice",
        Verb::Buy,
        &p("skills.tackle"),
        kind("wizardry", None),
    );
}

#[test]
fn a_skill_outside_access_or_a_duplicate_warns_and_goes_ahead() {
    let w = teams();
    w.grant(&p("spp"), "40");
    // Block is already a positional skill.
    assert!(warned(&w.act(
        "alice",
        Verb::Buy,
        &p("skills.block"),
        vals(&[])
    )));
    // Which kind and cost a skill outside both primary and secondary access gets is not
    // specified; only the warning is checked.
    assert!(warned(&w.act(
        "alice",
        Verb::Buy,
        &p("skills.dirty_player"),
        vals(&[])
    )));
    assert!(w.value(&p("skills")).contains("Dirty Player"));
}

// ---- Characteristics ----------------------------------------------------------------------

#[test]
fn a_characteristic_advancement_on_a_d8() {
    let w = teams();
    w.grant(&p("spp"), "14");
    let e = w.act(
        "bob",
        Verb::Buy,
        &p("st"),
        rolled(&[], "7", "dice override"),
    );
    assert!(summary(&e).contains("spp -14"), "{}", summary(&e));
    assert!(!warned(&e));
    assert_eq!(w.value(&p("st")), "5");
    assert_eq!(w.value(&p("spp")), "0");
    // CV: 100k + 60k (ST).
    assert_eq!(w.value(&p("cv")), "160k");
}

#[test]
fn a_d8_that_does_not_allow_the_characteristic_warns() {
    let w = teams();
    w.grant(&p("spp"), "14");
    assert!(warned(&w.act(
        "bob",
        Verb::Buy,
        &p("st"),
        rolled(&[], "1", "dice override")
    )));
}

#[test]
fn a_characteristic_advancement_needs_a_valid_d8() {
    let w = teams();
    w.grant(&p("spp"), "30");
    w.refused_act("alice", Verb::Buy, &p("st"), vals(&[]));
    for roll in ["9", "0", "-1", "x", "7,7"] {
        w.refused_act("alice", Verb::Buy, &p("st"), dice(roll));
    }
}

#[test]
fn a_third_improvement_of_one_characteristic_warns() {
    let w = teams();
    w.grant(&p("spp"), "60");
    w.act(
        "bob",
        Verb::Buy,
        &p("st"),
        rolled(&[], "7", "dice override"),
    );
    let two = w.act(
        "bob",
        Verb::Buy,
        &p("st"),
        rolled(&[], "8", "dice override"),
    );
    assert!(summary(&two).contains("spp -16"), "{}", summary(&two));
    let three = w.act(
        "bob",
        Verb::Buy,
        &p("st"),
        rolled(&[], "7", "dice override"),
    );
    assert!(summary(&three).contains("spp -20"), "{}", summary(&three));
    assert!(warned(&three));
}

#[test]
fn a_skill_instead_of_a_characteristic_costs_the_characteristic_price() {
    let w = teams();
    w.grant(&p("spp"), "14");
    let e = w.act(
        "bob",
        Verb::Buy,
        &p("skills.sidestep"),
        kind_by_bob("characteristic", "8"),
    );
    assert!(summary(&e).contains("spp -14"), "{}", summary(&e));
    assert!(w.value(&p("skills")).contains("Sidestep"));
}

// ---- Injuries -----------------------------------------------------------------------------

#[test]
fn a_casualty_roll_applies_a_lasting_injury() {
    let w = teams();
    let e = w.act(
        "bob",
        Verb::Add,
        &p("injuries.casualty"),
        rolled(&[], "13,6", "match 1"),
    );
    // Broken Shoulder: ST -1.
    assert_eq!(w.value(&p("st")), "3");
    assert!(w.value(&p("injuries")).contains("Broken"));
    // The rule that applied it owns the change, with the dice as its inputs.
    let owner = &e.actions[0].owner;
    assert!(
        owner.rule().is_some_and(|r| r.contains("casualty")),
        "{owner:?}"
    );
    assert!(owner.inputs().to_string().contains("13"), "{owner:?}");
}

#[test]
fn a_dead_casualty_kills_the_player_who_stays_queryable() {
    let w = teams();
    let before = w.grant(&p("spp"), "2");
    let id = format!("@{}", w.player("Reavers", "Sir Gawain").id);
    w.act(
        "bob",
        Verb::Add,
        &p("injuries.casualty"),
        rolled(&[], "16", "m1"),
    );
    assert_eq!(w.value(&format!("{id}.status")), "dead");
    assert_eq!(w.value(&format!("{id}.spp")), "2");
    // Earlier positions still show them active, and TV dropped them.
    let then = format!("e:{}", before.id);
    assert_eq!(w.value_at(&format!("{id}.status"), Some(&then)), "active");
    assert_eq!(w.team("Reavers").tv.to_string(), "0k");
    assert_eq!(w.value_at("Reavers.tv", Some(&then)), "100k");
}

#[test]
fn a_seriously_hurt_player_counts_out_of_tv_for_the_next_game() {
    let w = teams();
    w.act(
        "bob",
        Verb::Add,
        &p("injuries.casualty"),
        rolled(&[], "9", "m1"),
    );
    assert_eq!(w.team("Reavers").tv.to_string(), "0k");
}

#[test]
fn an_injury_by_id_is_a_commissioner_choice() {
    let w = teams();
    w.act(
        "bob",
        Verb::Add,
        &p("injuries.broken_shoulder"),
        because(&[], "ruling"),
    );
    assert_eq!(w.value(&p("st")), "3");
    w.act(
        "bob",
        Verb::Sub,
        &p("injuries.broken_shoulder"),
        because(&[], "undo"),
    );
    assert_eq!(w.value(&p("st")), "4");
    w.act(
        "bob",
        Verb::Add,
        &p("injuries.dead"),
        because(&[], "ruling"),
    );
    assert_eq!(w.player("Reavers", "Sir Gawain").status.as_str(), "dead");
}

#[test]
fn bad_casualty_rolls_are_refused() {
    let w = teams();
    // 13 alone misses the D6 a lasting injury needs.
    for roll in ["17", "0", "13", "13,7", "x"] {
        w.refused_act(
            "bob",
            Verb::Add,
            &p("injuries.casualty"),
            rolled(&[], roll, "x"),
        );
    }
    w.refused_act("bob", Verb::Add, &p("injuries.casualty"), because(&[], "x"));
}

#[test]
fn removing_an_injury_or_skill_the_player_lacks_is_refused() {
    let w = teams();
    w.refused_act(
        "bob",
        Verb::Sub,
        &p("injuries.broken_shoulder"),
        because(&[], "x"),
    );
    w.refused_act("bob", Verb::Sub, &p("skills.dodge"), because(&[], "x"));
}
