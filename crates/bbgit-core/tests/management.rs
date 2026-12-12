//! Team management through the public API: creating teams, hiring, the buy/sell table, staff,
//! fans, re-rolls and refunds (G5).

mod common;

use bbgit_core::event::Event;
use bbgit_core::team::{self, Args, Verb};
use bbgit_core::{Result, league};
use common::world::{GAWAIN, L, World, because, p, vals};

/// Every action's summary, joined as the success line shows them.
fn summary(e: &Event) -> String {
    e.actions
        .iter()
        .map(|a| a.summary().to_owned())
        .collect::<Vec<_>>()
        .join(" · ")
}

fn warned(e: &Event) -> bool {
    e.warnings().next().is_some()
}

fn create(
    w: &World,
    who: &str,
    name: &str,
    roster: &str,
    coach: Option<&str>,
    choice: Option<&str>,
) -> Result<Event> {
    team::create(
        &w.db,
        &w.try_actor(who)?,
        &w.league(),
        name,
        roster,
        coach,
        choice,
    )
}

fn teams() -> World {
    World::new().with_teams()
}

// ---- team creation ----------------------------------------------------------------------------

#[test]
fn a_coach_creates_a_team_with_the_draft_budget() {
    let w = World::new();
    let e = w.new_team("alice", "Reavers", "bretonnian");
    let line = summary(&e);
    assert!(
        line.contains("Reavers") && line.contains("Bretonnian") && line.contains("treasury 1,000k"),
        "{line}"
    );
    assert_eq!(w.value("Reavers.treasury"), "1,000k");
    assert_eq!(w.value("Reavers.fans"), "1");
    assert_eq!(w.value("Reavers.phase"), "draft");
}

#[test]
fn the_commissioner_creates_a_team_for_a_named_coach() {
    let w = World::new();
    create(&w, "bob", "Wolves", "human", Some("alice"), None).unwrap();
    // alice acts on it without a team prefix: it is her only team.
    w.act("alice", Verb::Buy, "hire.human_lineman", vals(&["Hans"]));
    assert_eq!(w.value("Wolves.treasury"), "950k");
}

#[test]
fn team_creation_refusals() {
    let w = teams();
    let refused = |who: &str, name: &str, roster: &str, coach: Option<&str>| {
        w.refused(|w| create(w, who, name, roster, coach, None))
    };
    refused("alice", "Nopes", "space_marines", None); // unknown roster
    refused("kate", "Reavers", "dwarf", None); // name taken in the league
    refused("bob", "Zeds", "human", Some("zed")); // the coach must be a coach member
    refused("bob", "Bobs", "human", Some("bob"));
    refused("bob", "Ghosts", "human", Some("nobody"));
    refused("alice", "ForKate", "human", Some("kate")); // a coach creates only their own
    refused("admin", "Admins", "human", None); // observers and non-members never write
    refused("zed", "Zeds", "human", None);
    refused("alice", "@Reavers2", "human", None); // names never start with @
    // bob holds only the commissioner role: without a coach the team would have none.
    refused("bob", "Orphans", "human", None);
}

#[test]
fn a_roster_choice_must_be_one_of_the_rosters_options() {
    let w = World::new();
    w.refused(|w| create(w, "alice", "Gnomes", "gnome", None, Some("no_such_league")));
    create(
        &w,
        "alice",
        "Gnomes",
        "gnome",
        None,
        Some("woodland_league"),
    )
    .unwrap();
}

#[test]
fn removing_a_coach_names_the_teams_left_without_one() {
    let w = teams();
    league::remove_member(&w.db, &w.actor("bob"), &w.league(), "alice", None).unwrap();
    let orphaned = team::orphaned_teams(&w.db, &w.league(), "alice").unwrap();
    assert_eq!(orphaned, ["Reavers"]);
}

// ---- hiring -----------------------------------------------------------------------------------

#[test]
fn hiring_charges_the_errata_fee() {
    let w = World::new();
    w.new_team("alice", "Reavers", "bretonnian");
    let e = w.act(
        "alice",
        Verb::Buy,
        "hire.grail_knight",
        vals(&["Sir Gawain"]),
    );
    let line = summary(&e);
    assert!(
        line.contains("Sir Gawain")
            && line.contains("Grail Knight")
            && line.contains("treasury -100k"),
        "{line}"
    );
    assert_eq!(w.value("Reavers.treasury"), "900k");
    assert_eq!(w.value(&p("cv")), "100k");
    assert_eq!(w.value(&p("st")), "4");
    assert!(
        w.value(&p("skills")).contains("Block"),
        "from the positional"
    );
}

#[test]
fn hiring_in_a_base_version_league_costs_95k() {
    let w = World::new();
    league::create(&w.db, &w.admin, "base-cup", "Base", common::BASE, "bob").unwrap();
    w.switch("base-cup");
    w.add_coach("alice");
    w.new_team("alice", "Reavers", "bretonnian");
    w.act(
        "alice",
        Verb::Buy,
        "hire.grail_knight",
        vals(&["Sir Gawain"]),
    );
    assert_eq!(w.value("Reavers.treasury"), "905k");
    assert_eq!(w.value(&p("st")), "3");
}

#[test]
fn numbers_default_to_the_lowest_free_one_and_stay_unique() {
    let w = teams();
    w.act(
        "alice",
        Verb::Buy,
        "hire.bretonnian_squire",
        vals(&["Squire A"]),
    );
    assert_eq!(w.value("Reavers.'Squire A'.number"), "2");
    let numbered = |name: &str, n: i64| Args {
        number: Some(n),
        ..vals(&[name])
    };
    w.act(
        "alice",
        Verb::Buy,
        "hire.bretonnian_squire",
        numbered("Squire B", 7),
    );
    assert_eq!(w.value("Reavers.'Squire B'.number"), "7");
    w.refused_act(
        "alice",
        Verb::Buy,
        "hire.bretonnian_squire",
        numbered("Squire C", 7),
    );
    w.refused_act(
        "alice",
        Verb::Set,
        "Reavers.'Squire B'.number",
        vals(&["1"]),
    );
}

#[test]
fn hiring_beyond_the_treasury_or_the_positional_max_warns_and_goes_ahead() {
    let w = teams();
    w.act("alice", Verb::Buy, "hire.grail_knight", vals(&["Sir Bors"]));
    let third = w.act("alice", Verb::Buy, "hire.grail_knight", vals(&["Sir Kay"]));
    assert!(warned(&third), "max 2");
    w.act(
        "bob",
        Verb::Sub,
        "Reavers.treasury",
        because(&["700k"], "test"),
    );
    let broke = w.act(
        "alice",
        Verb::Buy,
        "hire.bretonnian_squire",
        vals(&["Poor"]),
    );
    assert!(warned(&broke));
    assert_eq!(w.value("Reavers.treasury"), "-50k");
}

#[test]
fn hiring_refusals() {
    let w = teams();
    for path in ["hire.ogre", "hire.dwarf_blitzer", "hire.nonsense", "hire"] {
        w.refused_act("alice", Verb::Buy, path, vals(&["Ogg"]));
    }
    w.refused_act(
        "alice",
        Verb::Buy,
        "hire.bretonnian_squire",
        vals(&["@squire"]),
    );
    w.refused_act("alice", Verb::Buy, "hire.grail_knight", vals(&[]));
    let err = w.refused_act(
        "alice",
        Verb::Buy,
        "Grudgebearers.hire.dwarf_blitzer",
        vals(&["Spy"]),
    );
    assert!(err.contains("not your team"), "{err}");
    w.refused_act("alice", Verb::Sell, "hire.grail_knight", vals(&[]));
}

#[test]
fn nodes_without_a_price_cannot_be_bought() {
    let w = teams();
    for path in [
        "name",
        "Reavers.name",
        "treasury",
        "phase",
        "tv",
        "coach",
        "players",
        "players.'Sir Gawain'",
        "players.'Sir Gawain'.spp",
        "players.'Sir Gawain'.name",
        "players.'Sir Gawain'.number",
        "players.'Sir Gawain'.cv",
        "players.'Sir Gawain'.fee",
        "players.'Sir Gawain'.status",
        "players.'Sir Gawain'.injuries.dead",
        "players.'Sir Gawain'.advancements",
        "staff",
    ] {
        w.refused_act("alice", Verb::Buy, path, vals(&[]));
    }
}

#[test]
fn nodes_that_cannot_be_sold_are_refused() {
    let w = teams();
    for path in [
        "treasury",
        "name",
        "tv",
        "players.'Sir Gawain'.spp",
        "players.'Sir Gawain'.skills.block",
        "players.'Sir Gawain'.st",
    ] {
        w.refused_act("alice", Verb::Sell, path, vals(&[]));
    }
}

// ---- re-rolls, staff, fans --------------------------------------------------------------------

#[test]
fn rerolls_cost_the_base_price_while_drafting_and_double_once_ready() {
    let w = teams();
    let one = w.act("alice", Verb::Buy, "rerolls", vals(&[]));
    assert!(summary(&one).contains("treasury -60k"), "{}", summary(&one));
    let two = w.act("alice", Verb::Buy, "rerolls", vals(&["2"]));
    assert!(
        summary(&two).contains("treasury -120k"),
        "{}",
        summary(&two)
    );
    assert_eq!(w.value("Reavers.rerolls"), "3");
    assert_eq!(w.value("Reavers.treasury"), "720k");

    w.ready("alice", None);
    assert_eq!(w.value("Reavers.phase"), "ready");
    let late = w.act("alice", Verb::Buy, "rerolls", vals(&[]));
    assert!(
        summary(&late).contains("treasury -120k"),
        "{}",
        summary(&late)
    );
    assert_eq!(
        w.value("Reavers.tv"),
        "340k",
        "every re-roll at the base price: 100k + 4 × 60k"
    );
}

#[test]
fn the_commissioner_can_move_a_team_back_to_its_draft() {
    let w = teams();
    w.ready("alice", Some("Reavers"));
    w.act(
        "bob",
        Verb::Set,
        "Reavers.phase",
        because(&["draft"], "early ready"),
    );
    let e = w.act("alice", Verb::Buy, "rerolls", vals(&[]));
    assert!(summary(&e).contains("treasury -60k"), "{}", summary(&e));
}

#[test]
fn ready_refusals() {
    let w = teams();
    let err = w.refused(|w| w.try_ready("alice", Some("Grudgebearers")));
    assert!(err.to_string().contains("not your team"), "{err}");
    w.refused(|w| w.try_ready("admin", Some("Reavers")));
    w.refused(|w| w.try_ready("zed", Some("Reavers")));
    w.refused(|w| w.try_ready("alice", Some("Nobody")));
    // The phase is not a coach's field.
    w.refused_act("alice", Verb::Set, "Reavers.phase", vals(&["ready"]));
}

#[test]
fn staff_cost_the_leagues_prices() {
    let w = teams();
    let apo = w.act("alice", Verb::Buy, "staff.apothecary", vals(&[]));
    assert!(summary(&apo).contains("treasury -50k"), "{}", summary(&apo));
    let ac = w.act("alice", Verb::Buy, "staff.assistant_coach", vals(&["3"]));
    assert!(summary(&ac).contains("treasury -30k"), "{}", summary(&ac));
    w.act("alice", Verb::Buy, "staff.cheerleader", vals(&[]));
    assert_eq!(w.value("Reavers.treasury"), "810k");
    assert_eq!(w.value("Reavers.staff.assistant_coach"), "3");
    assert_eq!(w.value("Reavers.tv"), "190k", "100k + 50k + 30k + 10k");
    assert!(
        warned(&w.act("alice", Verb::Buy, "staff.apothecary", vals(&[]))),
        "max 1"
    );
    w.refused_act("alice", Verb::Buy, "staff.wizard", vals(&[]));
}

#[test]
fn an_apothecary_for_a_team_that_may_not_have_one_warns() {
    let w = World::new();
    w.new_team("alice", "Rotters", "shambling_undead");
    assert!(warned(&w.act(
        "alice",
        Verb::Buy,
        "staff.apothecary",
        vals(&[])
    )));
}

#[test]
fn fans_cost_5k_and_warn_beyond_the_draft_max_or_once_ready() {
    let w = teams();
    let one = w.act("alice", Verb::Buy, "fans", vals(&[]));
    assert!(summary(&one).contains("treasury -5k") && !warned(&one));
    assert_eq!(w.value("Reavers.fans"), "2");
    assert!(
        warned(&w.act("alice", Verb::Buy, "fans", vals(&["2"]))),
        "4 > 3"
    );
    assert_eq!(w.value("Reavers.fans"), "4");
    w.ready("alice", None);
    assert!(warned(&w.act("alice", Verb::Buy, "fans", vals(&[]))));
    assert_eq!(w.value("Reavers.tv"), "100k", "fans are not in TV");
}

// ---- selling ----------------------------------------------------------------------------------

#[test]
fn selling_refunds_in_full_while_drafting_and_nothing_after() {
    let w = teams();
    w.act("alice", Verb::Buy, "staff.apothecary", vals(&[]));
    w.act("alice", Verb::Sell, "staff.apothecary", vals(&[]));
    assert_eq!(w.value("Reavers.treasury"), "900k");
    assert_eq!(w.value("Reavers.staff.apothecary"), "0");

    w.act("alice", Verb::Buy, "staff.apothecary", vals(&[]));
    w.act("alice", Verb::Buy, "rerolls", vals(&[]));
    w.ready("alice", None);
    w.act("alice", Verb::Sell, "staff.apothecary", vals(&[]));
    assert_eq!(w.value("Reavers.treasury"), "790k");
    assert!(warned(&w.act("alice", Verb::Sell, "rerolls", vals(&[]))));
    assert_eq!(w.value("Reavers.treasury"), "790k");
}

const HALF_REFUND: &str = r#"{"id":"half","name":"Half refunds","ruleset":"bb2025","version":1,
 "parent":{"id":"bb2025-standard","version":1},
 "steps":[{"op":"set","path":"draft.sell_refund_percent","value":{"drafting":50,"ready":10}}]}"#;

#[test]
fn selling_refunds_what_the_leagues_preset_says() {
    let w = World::with_presets(&[("half.json", HALF_REFUND)]);
    w.new_league("half", Some("half")).unwrap();
    w.switch("half");
    w.add_coach("alice");
    w.new_team("alice", "Reavers", "bretonnian");
    w.act("alice", Verb::Buy, "staff.apothecary", vals(&[]));
    let sold = w.act("alice", Verb::Sell, "staff.apothecary", vals(&[]));
    assert_eq!(
        w.value("Reavers.treasury"),
        "975k",
        "half of 50k back while drafting"
    );
    assert_eq!(
        sold.actions[0].inputs["refund"]["rule"],
        "league.json#draft/sell_refund_percent/drafting"
    );
}

const TV_AT_PRICE: &str = r#"{"id":"tvprice","name":"Re-rolls at price","ruleset":"bb2025","version":1,
 "parent":{"id":"bb2025-standard","version":1},
 "steps":[{"op":"set","path":"draft.rerolls.mid_league_counts_at_base_value_for_tv","value":false}]}"#;

#[test]
fn mid_league_rerolls_count_at_their_price_when_the_preset_says() {
    let w = World::with_presets(&[("tvprice.json", TV_AT_PRICE)]);
    w.new_league("tvp", Some("tvprice")).unwrap();
    w.switch("tvp");
    w.add_coach("alice");
    w.new_team("alice", "Reavers", "bretonnian");
    w.act("alice", Verb::Buy, "rerolls", vals(&[]));
    w.ready("alice", None);
    w.act("alice", Verb::Buy, "rerolls", vals(&[]));
    // One at the draft price, one bought after the draft at double.
    assert_eq!(w.value("Reavers.tv"), "180k");

    // Under the standard preset both count at 60k.
    w.switch(L);
    w.new_team("alice", "Raiders", "bretonnian");
    w.act("alice", Verb::Buy, "Raiders.rerolls", vals(&[]));
    w.ready("alice", Some("Raiders"));
    w.act("alice", Verb::Buy, "Raiders.rerolls", vals(&[]));
    assert_eq!(w.value("Raiders.tv"), "120k");
}

#[test]
fn an_overflowing_adjustment_is_refused() {
    let w = teams();
    w.act(
        "bob",
        Verb::Add,
        &p("st"),
        because(&["9223372036854775807"], "x"),
    );
    let err = w.refused_act("bob", Verb::Add, &p("st"), because(&["1"], "x"));
    assert!(err.contains("overflows"), "{err}");
    w.value(&p("st"));
    w.value("Reavers.tv");
}

#[test]
fn selling_a_player_fires_them_with_the_draft_refund() {
    let w = teams();
    w.act("alice", Verb::Sell, "players.'Sir Gawain'", vals(&[]));
    assert_eq!(w.value("Reavers.treasury"), "1,000k");
    // A unique inactive player still resolves by name.
    assert_eq!(w.value(&p("status")), "fired");
    assert_eq!(w.value("Reavers.tv"), "0k");

    w.act(
        "alice",
        Verb::Buy,
        "hire.grail_knight",
        vals(&["Sir Lancelot"]),
    );
    w.ready("alice", None);
    w.act("alice", Verb::Sell, "players.'Sir Lancelot'", vals(&[]));
    assert_eq!(w.value("Reavers.treasury"), "900k");
    let _ = GAWAIN;
}

#[test]
fn a_coach_cannot_sell_another_coachs_player() {
    let w = teams();
    let err = w.refused_act(
        "alice",
        Verb::Sell,
        "Grudgebearers.players.Thorin",
        vals(&[]),
    );
    assert!(
        err.contains("not your team") && !err.contains("not found"),
        "{err}"
    );
}
