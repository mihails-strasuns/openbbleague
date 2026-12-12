//! Matches: the result layer, signing and contesting it, the server's rolls.

mod common;

use bbgit_core::Money;
use bbgit_core::dice::Scripted;
use bbgit_core::event::{self, Event};
use bbgit_core::matches::{self, MatchStatus, Report};
use bbgit_core::team::{self, Args, Shown, Verb};
use bbgit_core::{ActionVerb, EventKind, PlayerStatus};
use bbgit_core::{Actor, Db, Error, Role, league, user};
use serde_json::{Value, json};

const RESULT: &str = "
score 2 1
fan_factor 2 2
stalled Dwarfs
Reavers.'Sir Gawain' touchdown
Reavers.'Sir Gawain' touchdown
Dwarfs.Grimli touchdown
Dwarfs.Bomber casualty Reavers.Lance --roll 13,3
mvp Reavers 'Sir Gawain' Lance Kay Percival Tristan Gareth
mvp Dwarfs Bomber Grimli Thorin Balin Dwalin Gloin
";

/// Fans then MVP: Reavers win (D6 4 ≥ 1: +1), Dwarfs lose (D6 1, not < 1: no change), MVPs are
/// Reavers nominee 1 and Dwarfs nominee 5.
const ROLLS: [u32; 4] = [4, 1, 1, 5];

struct L {
    db: Db,
    cup: league::League,
    bob: Actor,
    alice: Actor,
    kate: Actor,
}

fn hire(db: &Db, who: &Actor, cup: &league::League, pos: &str, name: &str) {
    let args = Args {
        values: vec![name.to_owned()],
        ..Args::default()
    };
    team::act(db, who, cup, Verb::Buy, &format!("hire.{pos}"), &args).unwrap();
}

fn setup() -> L {
    setup_on(common::seeded())
}

fn setup_on(db: Db) -> L {
    setup_version(db, common::ERRATA, &[])
}

/// The league on `version`, with `extra` (positional, name) hires for the Dwarfs.
fn setup_version(db: Db, version: &str, extra: &[(&str, &str)]) -> L {
    let (db, admin) = common::site_on(db);
    user::create(&db, &admin, "kate", "Kate").unwrap();
    let cup = league::create(&db, &admin, "cup", "Cup", version, "bob").unwrap();
    let bob = league::actor(&db, &cup, user::get(&db, "bob").unwrap(), None).unwrap();
    for c in ["alice", "kate"] {
        league::add_member(&db, &bob, &cup, c, Role::Coach).unwrap();
    }
    let alice = league::actor(&db, &cup, user::get(&db, "alice").unwrap(), None).unwrap();
    let kate = league::actor(&db, &cup, user::get(&db, "kate").unwrap(), None).unwrap();
    team::create(&db, &alice, &cup, "Reavers", "bretonnian", None, None).unwrap();
    team::create(&db, &kate, &cup, "Dwarfs", "dwarf", None, None).unwrap();
    hire(&db, &alice, &cup, "grail_knight", "Sir Gawain");
    for n in ["Lance", "Kay", "Percival", "Tristan", "Gareth"] {
        hire(&db, &alice, &cup, "bretonnian_squire", n);
    }
    hire(&db, &kate, &cup, "dwarf_blitzer", "Grimli");
    hire(&db, &kate, &cup, "troll_slayer", "Bomber");
    for n in ["Thorin", "Balin", "Dwalin", "Gloin"] {
        hire(&db, &kate, &cup, "dwarf_lineman", n);
    }
    for (pos, name) in extra {
        hire(&db, &kate, &cup, pos, name);
    }
    team::ready(
        &db,
        &alice,
        &cup,
        Some("Reavers"),
        &mut bbgit_core::dice::Scripted::new(&[]),
    )
    .unwrap();
    team::ready(
        &db,
        &kate,
        &cup,
        Some("Dwarfs"),
        &mut bbgit_core::dice::Scripted::new(&[]),
    )
    .unwrap();
    L {
        db,
        cup,
        bob,
        alice,
        kate,
    }
}

impl L {
    fn submit(&self, who: &Actor, text: &str) -> bbgit_core::Result<matches::Submitted> {
        let report = Report::parse("Reavers", "Dwarfs", text)?;
        matches::submit(
            &self.db,
            who,
            &self.cup,
            &report,
            &mut Scripted::new(&ROLLS),
        )
    }

    fn sign(&self, who: &Actor, result: &Event) -> bbgit_core::Result<matches::SignedResult> {
        matches::sign(
            &self.db,
            who,
            &self.cup,
            &format!("e:{}", result.id),
            &mut Scripted::new(&ROLLS),
        )
    }

    fn value(&self, path: &str) -> String {
        match team::show(&self.db, &self.cup, &self.bob, path, None)
            .unwrap()
            .0
        {
            Shown::Value(v) => v,
            Shown::Lines(l) => l.join(", "),
            other => panic!("{other:?}"),
        }
    }

    fn money(&self, path: &str) -> i64 {
        Money::parse(&self.value(path)).unwrap().as_gp()
    }

    fn state(&self, team_name: &str, player: &str) -> Value {
        let teams = team::list(&self.db, &self.cup, None).unwrap();
        let t = teams.iter().find(|t| t.name == team_name).unwrap();
        let p = t.players.iter().find(|p| p.name == player).unwrap();
        event::current_state(&self.db, &p.id).unwrap()
    }

    fn act(
        &self,
        who: &Actor,
        verb: Verb,
        path: &str,
        values: &[&str],
    ) -> bbgit_core::Result<Event> {
        let args = Args {
            values: values.iter().map(|s| s.to_string()).collect(),
            reason: (who.role == Role::Commissioner).then(|| "test".to_owned()),
            ..Args::default()
        };
        team::act(&self.db, who, &self.cup, verb, path, &args)
    }

    fn events(&self) -> usize {
        event::chain_events(&self.db, self.cup.chain().unwrap())
            .unwrap()
            .len()
    }
}

fn action<'a>(e: &'a Event, verb: ActionVerb, path: &str) -> &'a event::Action {
    e.actions
        .iter()
        .find(|a| a.verb == verb && a.typed_path == path)
        .unwrap_or_else(|| panic!("no {verb} {path} in {:#?}", e.actions))
}

/// EVENT-024: Alice submits Reavers 2-1 Dwarfs: Sir Gawain scores two touchdowns, a Dwarf Blitzer
/// scores one, and Bomber causes a casualty on Lance with the table dice 13,3. One layer, signed by
/// Alice, records the score, each SPP event and the casualty with its dice. Gawain gains 6 SPP, the
/// Dwarf Blitzer 2 and Bomber 3 (both Brawlin' Brutes), each recorded as a reference to its award
/// rule. Lance has the injury those dice give. The match shows as pending confirmation.
#[test]
fn req_event_024_one_layer_records_the_result_with_references() {
    let l = setup();
    let s = l.submit(&l.alice, RESULT).unwrap();
    let e = &s.result;
    assert!(s.rolls.is_none(), "pending: nothing rolled yet");
    assert_eq!(e.kind, EventKind::MatchResult);
    assert_eq!(e.actor_user, l.alice.user.object_id.clone().unwrap());
    let sigs = event::signatures(&l.db, &e.id).unwrap();
    assert_eq!(sigs.len(), 1);
    assert_eq!(sigs[0].user, e.actor_user);
    assert!(e.actions[0].summary().contains("Reavers 2-1 Dwarfs"));
    // Each SPP event is its own action, its award a reference to the rule.
    let td = action(e, ActionVerb::Spp, "Reavers.'Sir Gawain'");
    assert_eq!(
        td.changes[0].value,
        json!({ "$rule": "league.json#spp/awards/touchdown/spp" })
    );
    let brute_td = action(e, ActionVerb::Spp, "Dwarfs.Grimli");
    assert_eq!(
        brute_td.changes[0].value,
        json!({ "$rule": "league.json#spp/team_rule_overrides/touchdown/spp" })
    );
    let brute_cas = action(e, ActionVerb::Spp, "Dwarfs.Bomber");
    assert_eq!(brute_cas.inputs["event"], "casualty");
    assert_eq!(
        brute_cas.changes[0].value,
        json!({ "$rule": "league.json#spp/team_rule_overrides/casualty/spp" })
    );
    assert_eq!(l.value("Reavers.'Sir Gawain'.spp"), "6");
    assert_eq!(l.value("Dwarfs.Grimli.spp"), "2");
    assert_eq!(l.value("Dwarfs.Bomber.spp"), "3");
    // The casualty, with its table dice.
    let cas = action(e, ActionVerb::Casualty, "Reavers.Lance");
    assert_eq!(cas.owner.rule().unwrap(), "casualty_table");
    assert_eq!(cas.owner.inputs()["roll"], json!([13, 3]));
    let lance = l.state("Reavers", "Lance");
    assert_eq!(lance["injuries"][0]["injury"], "smashed_knee");
    assert_eq!(lance["injuries"][0]["roll"], json!([13, 3]));
    let st = matches::status(&l.db, e).unwrap();
    assert!(
        matches!(&st, MatchStatus::Pending { missing, contested: None } if missing == &["kate"]),
        "{st:?}"
    );
    assert_eq!(st.label(), "pending: needs kate's signature");
    event::verify(&l.db, l.cup.chain().unwrap()).unwrap();
}

/// EVENT-025: Winnings come from the result's facts and the league's rules. Both teams have 1
/// Dedicated Fan and roll a 2 on the D3 at the table (fan factor 3 each); the Dwarfs stall. The
/// Reavers collect 60k ((6 / 2 + 2 + 1) × 10k) and the Dwarfs 40k ((6 / 2 + 1 + 0) × 10k). Had the
/// Reavers rolled a 3 (Fan Attendance 7), nothing is rounded: they collect 65k ((3.5 + 2 + 1) ×
/// 10k).
#[test]
fn req_event_025_winnings_from_the_facts_and_the_rules_unrounded() {
    let l = setup();
    let (r, d) = (l.money("Reavers.treasury"), l.money("Dwarfs.treasury"));
    let s = l.submit(&l.alice, RESULT).unwrap();
    assert_eq!(l.money("Reavers.treasury") - r, 60_000);
    assert_eq!(l.money("Dwarfs.treasury") - d, 40_000);
    let w = action(&s.result, ActionVerb::Winnings, "Reavers");
    assert_eq!(w.owner.rule().unwrap(), "winnings");
    assert!(w.summary().contains("treasury +60k"), "{}", w.summary());
    assert!(
        event::expr::references(&w.changes[0].value)
            .contains(&"league.json#winnings/multiplier".to_owned())
    );

    // Fan attendance 7: the half is kept, (3.5 + 2 + 1) × 10k.
    let l = setup();
    let r = l.money("Reavers.treasury");
    l.submit(
        &l.alice,
        &RESULT.replace("fan_factor 2 2", "fan_factor 3 2"),
    )
    .unwrap();
    assert_eq!(l.money("Reavers.treasury") - r, 65_000);
}

/// EVENT-031: While the Reavers 2-1 Dwarfs result is pending, every value it changed is locked:
/// Alice cannot spend Gawain's new SPP or the Reavers' winnings, and the commissioner cannot
/// override Lance's injury. Each refusal names the pending result. Values it did not change stay
/// open: Alice can rename Lance. Once Kate signs, the locks are gone with no further layer.
#[test]
fn req_event_031_a_pending_result_locks_what_it_changed() {
    let l = setup();
    let e = l.submit(&l.alice, RESULT).unwrap().result;
    let short = e.short_id().to_owned();
    // Gawain's new SPP.
    let err = l
        .act(
            &l.alice,
            Verb::Buy,
            "Reavers.'Sir Gawain'.skills.block",
            &[],
        )
        .unwrap_err();
    assert!(matches!(err, Error::Conflict(_)), "{err}");
    assert!(err.to_string().contains(&short), "{err}");
    // The Reavers' winnings.
    let err = l
        .act(&l.alice, Verb::Buy, "hire.bretonnian_squire", &["Bors"])
        .unwrap_err();
    assert!(
        err.to_string().contains("treasury") && err.to_string().contains(&short),
        "{err}"
    );
    // Lance's injury, even for the commissioner.
    let err = l
        .act(
            &l.bob,
            Verb::Sub,
            "Reavers.Lance.injuries.smashed_knee",
            &[],
        )
        .unwrap_err();
    assert!(err.to_string().contains(&short), "{err}");
    // What it did not change stays open.
    l.act(&l.alice, Verb::Set, "Reavers.Lance.name", &["Lancelot"])
        .unwrap();
    // Kate's signature releases everything, with no further layer of its own.
    let before = l.events();
    let signed = l.sign(&l.kate, &e).unwrap();
    assert!(signed.completed);
    assert_eq!(l.events(), before + 1, "only the server's rolls");
    l.act(&l.alice, Verb::Buy, "hire.bretonnian_squire", &["Bors"])
        .unwrap();
    assert!(
        event::locks(&l.db, l.cup.chain().unwrap())
            .unwrap()
            .is_empty()
    );
}

/// EVENT-026: Kate, the Dwarfs' coach, confirms by signing the result layer; no new layer is
/// recorded for it, and the match is complete. The server then records its post-game rolls in one
/// layer it signs, naming the signatures that completed the result: each team's dedicated fans roll
/// and each team's MVP roll among the six players who played that its coach nominated in the
/// result, numbered 1 to 6. The MVP gains 4 SPP. Each roll names its rule and its dice.
#[test]
fn req_event_026_the_last_signature_completes_and_the_server_rolls() {
    let l = setup();
    let e = l.submit(&l.alice, RESULT).unwrap().result;
    let before = l.events();
    let signed = l.sign(&l.kate, &e).unwrap();
    assert_eq!(
        matches::status(&l.db, &signed.result).unwrap(),
        MatchStatus::Complete
    );
    let rolls = signed.rolls.unwrap();
    assert_eq!(l.events(), before + 1);
    assert_eq!(rolls.kind, EventKind::MatchRolls);
    assert_eq!(rolls.actor_role, Role::Server);
    let sigs = event::signatures(&l.db, &rolls.id).unwrap();
    assert_eq!(sigs.len(), 1);
    assert!(sigs[0].valid);
    // It names the signatures that completed the result.
    let completes = &rolls.actions[0].inputs["completes"];
    assert_eq!(completes["result"], json!(e.id));
    let who: Vec<&str> = completes["signatures"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["user"].as_str().unwrap())
        .collect();
    assert_eq!(
        who,
        [
            l.alice.user.object_id.as_deref().unwrap(),
            l.kate.user.object_id.as_deref().unwrap()
        ]
    );
    // Dedicated fans: each roll names its rule and dice.
    let fans = action(&rolls, ActionVerb::Fans, "Reavers");
    assert_eq!(fans.owner.rule().unwrap(), "dedicated_fans_update");
    assert_eq!(fans.owner.inputs()["roll"], 4);
    assert_eq!(l.value("Reavers.fans"), "2");
    assert_eq!(l.value("Dwarfs.fans"), "1");
    // MVP: nominee 1 of the Reavers, nominee 5 of the Dwarfs, +4 SPP as the rule's.
    let mvp = action(&rolls, ActionVerb::Mvp, "Reavers.'Sir Gawain'");
    assert_eq!(mvp.owner.rule().unwrap(), "mvp");
    assert_eq!(mvp.owner.inputs()["roll"], json!([1]));
    assert_eq!(mvp.owner.inputs()["nominees"].as_array().unwrap().len(), 6);
    assert_eq!(
        mvp.changes[0].value,
        json!({ "$rule": "league.json#spp/awards/mvp/spp" })
    );
    assert_eq!(l.value("Reavers.'Sir Gawain'.spp"), "10");
    action(&rolls, ActionVerb::Mvp, "Dwarfs.Dwalin");
    assert_eq!(l.value("Dwarfs.Dwalin.spp"), "4");
    event::verify(&l.db, l.cup.chain().unwrap()).unwrap();
}

#[test]
fn an_mvp_roll_naming_no_nominee_is_rolled_again() {
    let l = setup();
    let text = RESULT.replace(
        "mvp Dwarfs Bomber Grimli Thorin Balin Dwalin Gloin",
        "mvp Dwarfs Bomber Grimli",
    );
    let report = Report::parse("Reavers", "Dwarfs", &text).unwrap();
    let s = matches::submit(
        &l.db,
        &l.bob,
        &l.cup,
        &report,
        &mut Scripted::new(&[4, 1, 1, 6, 3, 2]),
    )
    .unwrap();
    assert!(
        s.result
            .warnings()
            .any(|w| w.contains("Dwarfs nominates 2 players")),
        "{:?}",
        s.result.warnings().collect::<Vec<_>>()
    );
    let rolls = s.rolls.unwrap();
    let mvp = action(&rolls, ActionVerb::Mvp, "Dwarfs.Grimli");
    assert_eq!(mvp.owner.inputs()["roll"], json!([6, 3, 2]));
}

/// EVENT-015: A match result signed by only one coach is reported as pending confirmation. It is
/// complete only once both coaches have signed it.
#[test]
fn req_event_015_pending_until_both_coaches_have_signed() {
    let l = setup();
    let e = l.submit(&l.alice, RESULT).unwrap().result;
    assert!(matches!(
        matches::status(&l.db, &e).unwrap(),
        MatchStatus::Pending { .. }
    ));
    l.sign(&l.kate, &e).unwrap();
    assert_eq!(matches::status(&l.db, &e).unwrap(), MatchStatus::Complete);
    let roles: Vec<_> = event::signed_by(&l.db, &e.id)
        .unwrap()
        .into_iter()
        .map(|s| (s.role.unwrap(), s.signed_at.is_some()))
        .collect();
    assert_eq!(roles, [(Role::Coach, true), (Role::Coach, true)]);
}

/// EVENT-018: A roll the server has made cannot be made again: asking for a second roll for the same
/// advancement, signing a result twice or resubmitting it is refused. Only the commissioner can
/// undo a server roll, by correcting it.
#[test]
fn req_event_018_a_result_is_signed_and_submitted_once() {
    let l = setup();
    let e = l.submit(&l.alice, RESULT).unwrap().result;
    let err = l.sign(&l.alice, &e).unwrap_err();
    assert!(
        err.to_string().contains("signed") && err.to_string().contains("already"),
        "{err}"
    );
    l.sign(&l.kate, &e).unwrap();
    let err = l.sign(&l.kate, &e).unwrap_err();
    assert!(err.to_string().contains("complete already"), "{err}");
    let err = l.submit(&l.alice, RESULT).unwrap_err();
    assert!(matches!(err, Error::Conflict(_)), "{err}");
}

/// EVENT-027: A coach cannot submit a result involving a team whose previous match is still pending
/// or contested, or whose post-game is unfinished. Each refusal names the blocking match.
#[test]
fn req_event_027_a_team_plays_again_only_when_its_last_match_is_settled() {
    let l = setup();
    let e = l.submit(&l.alice, RESULT).unwrap().result;
    let err = l.submit(&l.kate, RESULT).unwrap_err();
    assert!(err.to_string().contains("pending"), "{err}");
    assert!(err.to_string().contains(e.short_id()), "{err}");
    assert!(err.to_string().contains("Reavers 2-1 Dwarfs"), "{err}");
    l.sign(&l.kate, &e).unwrap();
    let err = l.submit(&l.kate, RESULT).unwrap_err();
    assert!(err.to_string().contains("post-game"), "{err}");
    assert!(err.to_string().contains(e.short_id()), "{err}");
    team::ready(
        &l.db,
        &l.alice,
        &l.cup,
        Some("Reavers"),
        &mut bbgit_core::dice::Scripted::new(&[5, 1]),
    )
    .unwrap();
    let err = l.submit(&l.kate, RESULT).unwrap_err();
    assert!(err.to_string().contains("Dwarfs's post-game"), "{err}");
    team::ready(
        &l.db,
        &l.kate,
        &l.cup,
        Some("Dwarfs"),
        &mut bbgit_core::dice::Scripted::new(&[5, 1]),
    )
    .unwrap();
    // Lance, hurt in that match, misses this one.
    let err = l.submit(&l.kate, RESULT).unwrap_err();
    assert!(err.to_string().contains("Lance misses this match"), "{err}");
    let again = l
        .submit(&l.kate, &RESULT.replace(" Lance Kay", " Kay"))
        .unwrap();
    assert!(matches!(
        matches::status(&l.db, &again.result).unwrap(),
        MatchStatus::Pending { missing, .. } if missing == ["alice"]
    ));
    // A team still drafting cannot play.
    let late = team::create(&l.db, &l.kate, &l.cup, "Late", "dwarf", None, None);
    late.unwrap();
    let report = Report::parse("Late", "Reavers", "score 0 0\nfan_factor 1 1").unwrap();
    let err = matches::submit(&l.db, &l.bob, &l.cup, &report, &mut Scripted::new(&[])).unwrap_err();
    assert!(err.to_string().contains("Late is still drafting"), "{err}");
}

/// EVENT-032: Kate contests the pending result with a reason, recorded in a layer that changes no
/// value. The commissioner then either signs it, which completes it as entered (a commissioner's
/// signature completes any result at once, whoever else has signed), or corrects it, which inverts
/// it (with a replacement result if one is given) and releases its locks. A correction of only part
/// of a pending result is refused.
#[test]
fn req_event_032_a_contest_is_resolved_by_the_commissioner() {
    // Signing it as entered.
    let l = setup();
    let e = l.submit(&l.alice, RESULT).unwrap().result;
    let err = matches::contest(&l.db, &l.alice, &l.cup, "last", "no").unwrap_err();
    assert!(matches!(err, Error::PermissionDenied(_)), "{err}");
    let err = matches::contest(&l.db, &l.kate, &l.cup, "last", " ").unwrap_err();
    assert!(err.to_string().contains("--reason"), "{err}");
    let c = matches::contest(&l.db, &l.kate, &l.cup, "last", "Grimli scored twice").unwrap();
    assert_eq!(c.kind, EventKind::MatchContest);
    assert!(c.actions.iter().all(|a| a.changes.is_empty()));
    assert_eq!(c.reason.as_deref(), Some("Grimli scored twice"));
    assert_eq!(matches::status(&l.db, &e).unwrap().label(), "contested");
    let s = l.sign(&l.bob, &e).unwrap();
    assert!(s.completed && s.rolls.is_some());
    assert_eq!(matches::status(&l.db, &e).unwrap(), MatchStatus::Complete);

    // Or correcting it: the whole result, which releases its locks.
    let l = setup();
    let e = l.submit(&l.alice, RESULT).unwrap().result;
    matches::contest(&l.db, &l.kate, &l.cup, "last", "wrong score").unwrap();
    let err = team::correct(
        &l.db,
        &l.bob,
        &l.cup,
        &format!("e:{}/2", e.id),
        "partial",
        None,
    )
    .unwrap_err();
    assert!(err.to_string().contains("whole event"), "{err}");
    let r = l.money("Reavers.treasury");
    team::correct(
        &l.db,
        &l.bob,
        &l.cup,
        &format!("e:{}", e.id),
        "replayed",
        None,
    )
    .unwrap();
    assert!(matches!(
        matches::status(&l.db, &e).unwrap(),
        MatchStatus::Corrected { .. }
    ));
    assert_eq!(r - l.money("Reavers.treasury"), 60_000);
    assert_eq!(l.value("Reavers.'Sir Gawain'.spp"), "0");
    assert!(
        event::locks(&l.db, l.cup.chain().unwrap())
            .unwrap()
            .is_empty()
    );
    // Both teams are back to ready and can play again.
    l.submit(&l.alice, RESULT).unwrap();
}

/// EVENT-016: When the other coach explicitly contests a match result, neither team can have a
/// further match recorded until the commissioner resolves it, by signing it as entered or by
/// correcting it (EVENT-032).
#[test]
fn req_event_016_a_contested_result_blocks_both_teams() {
    let l = setup();
    let e = l.submit(&l.alice, RESULT).unwrap().result;
    matches::contest(&l.db, &l.kate, &l.cup, "last", "wrong").unwrap();
    let err = l.submit(&l.bob, RESULT).unwrap_err();
    assert!(err.to_string().contains("contested"), "{err}");
    assert!(err.to_string().contains(e.short_id()), "{err}");
}

#[test]
fn a_commissioners_result_is_complete_at_once() {
    let l = setup();
    let s = l.submit(&l.bob, RESULT).unwrap();
    assert_eq!(
        matches::status(&l.db, &s.result).unwrap(),
        MatchStatus::Complete
    );
    assert_eq!(s.rolls.unwrap().kind, EventKind::MatchRolls);
}

/// EVENT-010: In one post-game layer, a coach's skill purchase names that coach as its owner, and a
/// casualty roll names the rule that fired it together with its dice values. The layer itself
/// records who submitted it and when.
#[test]
fn req_event_010_each_fact_names_its_owner() {
    let l = setup();
    let e = l.submit(&l.alice, RESULT).unwrap().result;
    let alice = l.alice.user.object_id.clone().unwrap();
    let td = action(&e, ActionVerb::Spp, "Reavers.'Sir Gawain'");
    assert_eq!(td.owner.user().unwrap(), alice.as_str());
    let cas = action(&e, ActionVerb::Casualty, "Reavers.Lance");
    assert_eq!(cas.owner.kind(), "rule");
    assert_eq!(cas.owner.inputs()["roll"], json!([13, 3]));
    assert_eq!(e.actor_user, alice);
    assert!(!e.created_at.is_empty());
    // In the post-game, a coach's skill purchase names that coach.
    l.sign(&l.kate, &e).unwrap();
    let buy = l
        .act(
            &l.alice,
            Verb::Buy,
            "Reavers.'Sir Gawain'.skills.block",
            &[],
        )
        .unwrap();
    assert_eq!(buy.actions[0].owner.user().unwrap(), alice.as_str());
}

/// EVENT-033: A league with no fixed rounds (open ladder or challenge games) accepts a match
/// between any two of its teams.
#[test]
fn req_event_033_any_two_teams_can_play() {
    let l = setup();
    let (db, admin) = (&l.db, Actor::site_admin(user::get(&l.db, "admin").unwrap()));
    user::create(db, &admin, "zoe", "Zoe").unwrap();
    league::add_member(db, &l.bob, &l.cup, "zoe", Role::Coach).unwrap();
    let zoe = league::actor(db, &l.cup, user::get(db, "zoe").unwrap(), None).unwrap();
    team::create(db, &zoe, &l.cup, "Rangers", "dwarf", None, None).unwrap();
    team::ready(
        db,
        &zoe,
        &l.cup,
        Some("Rangers"),
        &mut bbgit_core::dice::Scripted::new(&[]),
    )
    .unwrap();
    let play = |home: &str, away: &str| {
        let r = Report::parse(home, away, "score 1 0\nfan_factor 1 1").unwrap();
        matches::submit(db, &l.bob, &l.cup, &r, &mut Scripted::new(&[3, 3])).unwrap();
        for (who, t) in [
            (&l.alice, "Reavers"),
            (&l.kate, "Dwarfs"),
            (&zoe, "Rangers"),
        ] {
            if t == home || t == away {
                team::ready(
                    db,
                    who,
                    &l.cup,
                    Some(t),
                    &mut bbgit_core::dice::Scripted::new(&[5, 1]),
                )
                .unwrap();
            }
        }
    };
    play("Reavers", "Rangers");
    play("Rangers", "Dwarfs");
    play("Dwarfs", "Reavers");
}

impl L {
    /// A completed Reavers 2-1 Dwarfs.
    fn played(&self) -> Event {
        let e = self.submit(&self.alice, RESULT).unwrap().result;
        self.sign(&self.kate, &e).unwrap();
        e
    }

    fn ready(&self, who: &Actor, t: &str, dice: &[u32]) -> bbgit_core::Result<team::Ready> {
        team::ready(&self.db, who, &self.cup, Some(t), &mut Scripted::new(dice))
    }
}

/// EVENT-028: A coach declares their team ready to end its post-game. With 250k in the treasury,
/// the server rolls expensive mistakes in its own layer: a 1 is a Minor Incident, and the server's
/// D3 roll of 2 costs 20k. With 90k nothing is rolled.
#[test]
fn req_event_028_ending_the_post_game_rolls_expensive_mistakes() {
    let l = setup();
    l.played();
    l.act(&l.bob, Verb::Set, "Reavers.treasury", &["250k"])
        .unwrap();
    l.act(&l.bob, Verb::Set, "Dwarfs.treasury", &["90k"])
        .unwrap();
    let r = l.ready(&l.alice, "Reavers", &[1, 2]).unwrap();
    assert_eq!(r.ready.kind, EventKind::TeamReady);
    let m = r.mistakes.unwrap();
    assert_eq!(
        (m.kind.as_str(), m.actor_role.as_str()),
        ("team.roll", "server")
    );
    let a = &m.actions[0];
    assert_eq!(a.owner.rule().unwrap(), "expensive_mistakes");
    assert_eq!(a.owner.inputs()["roll"], 1);
    assert_eq!(a.owner.inputs()["outcome"], "minor_incident");
    assert_eq!(
        a.owner.inputs()["effect"],
        json!({ "dice": "D3", "roll": 2 })
    );
    assert_eq!(a.inputs["treasury"], 250_000);
    assert!(
        a.summary().contains("Minor Incident, D3 2 · treasury -20k"),
        "{}",
        a.summary()
    );
    assert_eq!(l.money("Reavers.treasury"), 230_000);
    // Below the threshold nothing is rolled.
    let r = l.ready(&l.kate, "Dwarfs", &[]).unwrap();
    assert!(r.mistakes.is_none());
    assert_eq!(l.money("Dwarfs.treasury"), 90_000);
}

#[test]
fn expensive_mistakes_major_and_catastrophe() {
    let l = setup();
    l.played();
    // Major Incident: half of 355k is 177.5k, down to 175k.
    l.act(&l.bob, Verb::Set, "Reavers.treasury", &["355k"])
        .unwrap();
    let m = l
        .ready(&l.alice, "Reavers", &[1])
        .unwrap()
        .mistakes
        .unwrap();
    assert_eq!(m.actions[0].owner.inputs()["outcome"], "major_incident");
    assert_eq!(l.money("Reavers.treasury"), 175_000);
    // Catastrophe: only 2D6 × 10k is kept.
    l.act(&l.bob, Verb::Set, "Dwarfs.treasury", &["550k"])
        .unwrap();
    let m = l
        .ready(&l.kate, "Dwarfs", &[1, 3, 4])
        .unwrap()
        .mistakes
        .unwrap();
    assert_eq!(m.actions[0].owner.inputs()["outcome"], "catastrophe");
    assert_eq!(m.actions[0].owner.inputs()["effect"]["roll"], json!([3, 4]));
    assert_eq!(l.money("Dwarfs.treasury"), 70_000);
}

#[test]
fn players_who_missed_a_match_recover_at_its_post_game() {
    let l = setup();
    l.played();
    // Lance was hurt in this match: he misses the next one.
    let r = l.ready(&l.alice, "Reavers", &[6, 1]).unwrap();
    assert!(
        r.ready
            .actions
            .iter()
            .all(|a| a.verb != ActionVerb::Recover)
    );
    assert!(matches::misses_next_game(&l.state("Reavers", "Lance")));
    l.ready(&l.kate, "Dwarfs", &[6]).unwrap();
    let report = RESULT
        .replace("Dwarfs.Bomber casualty Reavers.Lance --roll 13,3\n", "")
        .replace(" Lance Kay", " Kay");
    let e = l.submit(&l.alice, &report).unwrap().result;
    l.sign(&l.kate, &e).unwrap();
    // Having missed it, he is fit again once that post-game ends, by the rule.
    let r = l.ready(&l.alice, "Reavers", &[6, 1]).unwrap();
    let recover = r
        .ready
        .actions
        .iter()
        .find(|a| a.verb == ActionVerb::Recover)
        .unwrap();
    assert_eq!(recover.owner.rule().unwrap(), "prepare_for_next_fixture");
    assert_eq!(recover.typed_path, "Reavers.Lance");
    let lance = l.state("Reavers", "Lance");
    assert!(!matches::misses_next_game(&lance));
    assert_eq!(
        lance["injuries"].as_array().unwrap().len(),
        1,
        "the injury itself stays"
    );
}

#[test]
fn a_post_game_ends_on_its_own_not_in_a_batch() {
    let l = setup();
    l.played();
    let err = team::batch(
        &l.db,
        &l.alice,
        &l.cup,
        &[team::Step::Ready(Some("Reavers".into()))],
        None,
    )
    .unwrap_err();
    assert!(err.to_string().contains("on its own"), "{err}");
}

fn kinds(v: &matches::MatchView) -> Vec<(EventKind, Role)> {
    v.layers
        .iter()
        .map(|l| (l.event.kind, l.event.actor_role))
        .collect()
}

/// EVENT-029: The match view shows both teams as they were at kick-off, the result, the server's
/// rolls, and each team as it was at the end of its own post-game. Later layers, including the
/// other team's, do not change it.
#[test]
fn req_event_029_the_match_view_never_moves() {
    let l = setup();
    let e = l.played();
    l.act(
        &l.alice,
        Verb::Buy,
        "Reavers.'Sir Gawain'.skills.tackle",
        &[],
    )
    .unwrap();
    l.ready(&l.alice, "Reavers", &[6, 1]).unwrap();
    let spec = format!("e:{}", e.id);
    let v = matches::show(&l.db, &l.cup, &spec).unwrap();
    assert_eq!(v.label, "Reavers 2-1 Dwarfs");
    assert_eq!(v.status, MatchStatus::Complete);
    assert_eq!(
        v.signatures
            .iter()
            .map(|(h, _)| h.as_str())
            .collect::<Vec<_>>(),
        ["alice", "kate"]
    );
    let gawain = |t: &team::TeamView| t.players.iter().find(|p| p.name == "Sir Gawain").cloned();
    let at_kickoff = gawain(&v.kickoff[0]).unwrap();
    assert!(
        at_kickoff.skills.iter().all(|s| s != "tackle"),
        "{:?}",
        at_kickoff.skills
    );
    let (end, reavers) = v.after[0].clone().unwrap();
    assert_eq!(
        end.kind,
        EventKind::TeamRoll,
        "the post-game ends with the server's roll"
    );
    assert!(
        gawain(&reavers)
            .unwrap()
            .skills
            .iter()
            .any(|s| s == "tackle")
    );
    assert!(v.after[1].is_none(), "the Dwarfs' post-game is still open");
    // Later layers, the other team's included, change nothing shown for the Reavers.
    hire(&l.db, &l.kate, &l.cup, "dwarf_lineman", "Oin");
    l.ready(&l.kate, "Dwarfs", &[6]).unwrap();
    hire(&l.db, &l.alice, &l.cup, "bretonnian_squire", "Bors");
    let w = matches::show(&l.db, &l.cup, &format!("@{}", v.id)).unwrap();
    assert_eq!(format!("{:?}", w.kickoff), format!("{:?}", v.kickoff));
    assert_eq!(format!("{:?}", w.after[0]), format!("{:?}", v.after[0]));
    let (_, dwarfs) = w.after[1].clone().unwrap();
    assert!(dwarfs.players.iter().any(|p| p.name == "Oin"));
    assert!(reavers.players.iter().all(|p| p.name != "Bors"));
    assert_eq!(matches::list(&l.db, &l.cup).unwrap().len(), 1);
}

/// EVENT-009: One match's post-game sequence is a fixed series of layers, each with one kind of
/// owner: the result the coaches enter (score, SPP events, casualties, winnings), the server's
/// rolls (dedicated fans, MVP), each coach's own post-game layers (advancements, hiring and
/// firing), and the server's expensive-mistakes roll when the coach declares the team ready. Every
/// change in them can be inspected on its own, and the match lists all of its layers.
#[test]
fn req_event_009_a_match_is_a_fixed_series_of_layers() {
    let l = setup();
    let e = l.played();
    l.act(
        &l.alice,
        Verb::Buy,
        "Reavers.'Sir Gawain'.skills.tackle",
        &[],
    )
    .unwrap();
    l.ready(&l.alice, "Reavers", &[6, 1]).unwrap();
    l.ready(&l.kate, "Dwarfs", &[6]).unwrap();
    let v = matches::show(&l.db, &l.cup, &format!("e:{}", e.id)).unwrap();
    let expected = [
        (EventKind::MatchResult, Role::Coach),
        (EventKind::MatchRolls, Role::Server),
        (EventKind::TeamBuy, Role::Coach),
        (EventKind::TeamReady, Role::Coach),
        (EventKind::TeamRoll, Role::Server),
        (EventKind::TeamReady, Role::Coach),
        (EventKind::TeamRoll, Role::Server),
    ];
    assert_eq!(kinds(&v), expected);
    // Each kind of owner in its own layer: what coaches entered, what rules derived.
    let result = &v.layers[0].event;
    assert!(
        result
            .actions
            .iter()
            .all(|a| matches!(a.owner.kind(), "coach" | "rule"))
    );
    assert!(
        v.layers[1]
            .event
            .actions
            .iter()
            .all(|a| a.owner.kind() == "rule")
    );
    // Every change can be inspected on its own.
    for l2 in &v.layers {
        event::explain(&l.db, &l2.event).unwrap();
    }
    // The same through the log of the match object.
    let logged = team::log(
        &l.db,
        &l.cup,
        &l.bob,
        Some(&format!("@{}", v.id)),
        None,
        &team::LogFilter::default(),
    )
    .unwrap();
    let team::Log::Events(events) = logged else {
        panic!("a match log lists events");
    };
    assert_eq!(events.len(), 7);
}

/// Also checks EVENT-002; the statement is on `req_event_002_positions_are_layer_boundaries`.
#[test]
fn req_event_002_the_post_game_end_is_one_transaction() {
    let l = setup();
    l.played();
    let before = l.events();
    // The server cannot roll (no dice left): the team.ready is not recorded either.
    let err = l.ready(&l.alice, "Reavers", &[]).unwrap_err();
    assert!(err.to_string().contains("no scripted roll"), "{err}");
    assert_eq!(l.events(), before);
    assert_eq!(l.value("Reavers.phase"), "postgame");
    // Every position of the chain is a layer boundary: each one reads as a whole league.
    l.ready(&l.alice, "Reavers", &[6, 1]).unwrap();
    for e in event::chain_events(&l.db, l.cup.chain().unwrap()).unwrap() {
        team::list(&l.db, &l.cup, Some(&e.id)).unwrap();
    }
}

/// EVENT-021: A player plays match 3, buys a skill after match 4 and dies in match 6. Viewing match
/// 3 shows them alive and without that skill, with both teams' TV, CTV, treasury and inducements as
/// they were at kick-off. It also shows the post-game state as of the end of match 3's post-game
/// layer.
#[test]
fn req_event_021_a_match_shows_its_own_time() {
    let l = setup();
    let mut dice = bbgit_core::dice::SeededDice::new("snap");
    let mut results = Vec::new();
    for n in 1..=6 {
        let mut text = RESULT
            .replace("Dwarfs.Bomber casualty Reavers.Lance --roll 13,3\n", "")
            .replace(" Lance Kay", " Kay");
        if n == 6 {
            text.push_str("Dwarfs.Bomber casualty Reavers.'Sir Gawain' --roll 16\n");
        }
        let report = Report::parse("Reavers", "Dwarfs", &text).unwrap();
        let s = matches::submit(&l.db, &l.bob, &l.cup, &report, &mut dice).unwrap();
        results.push(s.result);
        if n == 4 {
            l.act(
                &l.alice,
                Verb::Buy,
                "Reavers.'Sir Gawain'.skills.tackle",
                &[],
            )
            .unwrap();
        }
        team::ready(&l.db, &l.alice, &l.cup, Some("Reavers"), &mut dice).unwrap();
        team::ready(&l.db, &l.kate, &l.cup, Some("Dwarfs"), &mut dice).unwrap();
    }
    let v = matches::show(&l.db, &l.cup, &format!("e:{}", results[2].id)).unwrap();
    let gawain = |t: &team::TeamView| {
        t.players
            .iter()
            .find(|p| p.name == "Sir Gawain")
            .cloned()
            .unwrap()
    };
    for t in [&v.kickoff[0], &v.after[0].as_ref().unwrap().1] {
        let g = gawain(t);
        assert_eq!(g.status, PlayerStatus::Active);
        assert!(g.skills.iter().all(|s| s != "tackle"));
    }
    // Kick-off is the league just before the result.
    let before = event::chain_events(&l.db, l.cup.chain().unwrap())
        .unwrap()
        .into_iter()
        .find(|e| e.seq == results[2].seq - 1)
        .unwrap();
    let then = team::list(&l.db, &l.cup, Some(&before.id)).unwrap();
    let reavers = then.iter().find(|t| t.name == "Reavers").unwrap();
    assert_eq!(
        (v.kickoff[0].tv, v.kickoff[0].treasury),
        (reavers.tv, reavers.treasury)
    );
    // Now: dead, with the skill; and still in the views of matches 4 to 6.
    let now = team::list(&l.db, &l.cup, None).unwrap();
    let g = gawain(now.iter().find(|t| t.name == "Reavers").unwrap());
    assert_eq!(g.status, PlayerStatus::Dead);
    assert!(g.skills.iter().any(|s| s == "tackle"));
    let v6 = matches::show(&l.db, &l.cup, &format!("e:{}", results[5].id)).unwrap();
    assert_eq!(gawain(&v6.kickoff[0]).status, PlayerStatus::Active);
    assert_eq!(
        gawain(&v6.after[0].as_ref().unwrap().1).status,
        PlayerStatus::Dead
    );
}

/// EVENT-030: Correcting a result after the post-game (the commissioner moves a touchdown from
/// Gawain to Lance) gives Lance the SPP from that point on. The MVP and fan rolls stay as rolled:
/// the correction does not roll again.
#[test]
fn req_event_030_a_corrected_result_keeps_the_rolls() {
    let l = setup();
    let e = l.played();
    l.ready(&l.alice, "Reavers", &[6, 1]).unwrap();
    l.ready(&l.kate, "Dwarfs", &[6]).unwrap();
    let (gawain, lance) = (
        l.value("Reavers.'Sir Gawain'.spp"),
        l.value("Reavers.Lance.spp"),
    );
    assert_eq!(
        (gawain.as_str(), lance.as_str()),
        ("10", "0"),
        "2 TDs and the MVP"
    );
    let fans = l.value("Reavers.fans");
    let td = e
        .actions
        .iter()
        .position(|a| a.verb == ActionVerb::Spp && a.typed_path == "Reavers.'Sir Gawain'")
        .unwrap();
    let award = matches::Award {
        player: "Reavers.Lance".into(),
        event: "touchdown".into(),
    };
    let err = matches::correct(
        &l.db,
        &l.alice,
        &l.cup,
        &format!("e:{}/{}", e.id, td + 1),
        "Lance scored it",
        Some(&award),
    )
    .unwrap_err();
    assert!(matches!(err, Error::PermissionDenied(_)), "{err}");
    let rolls_before = l.events();
    let c = matches::correct(
        &l.db,
        &l.bob,
        &l.cup,
        &format!("e:{}/{}", e.id, td + 1),
        "Lance scored it",
        Some(&award),
    )
    .unwrap();
    assert_eq!(
        l.events(),
        rolls_before + 1,
        "the correction alone; nothing rolls again"
    );
    assert_eq!(l.value("Reavers.'Sir Gawain'.spp"), "7");
    assert_eq!(l.value("Reavers.Lance.spp"), "3");
    assert_eq!(l.value("Reavers.fans"), fans);
    assert_eq!(
        c.actions.last().unwrap().changes[0].value,
        json!({ "$rule": "league.json#spp/awards/touchdown/spp" })
    );
    // The match lists the correction among its layers.
    let v = matches::show(&l.db, &l.cup, &format!("e:{}", e.id)).unwrap();
    assert!(v.layers.iter().any(|x| x.event.id == c.id));
    event::verify(&l.db, l.cup.chain().unwrap()).unwrap();
}

#[test]
fn verify_finds_a_signature_added_by_hand() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.db");
    let db = Db::open(&path).unwrap();
    bbgit_core::ruleset::import_dir(&db, &common::rulesets_dir()).unwrap();
    let l = setup_on(db);
    let e = l.submit(&l.alice, RESULT).unwrap().result;
    let kate = l.kate.user.object_id.clone().unwrap();
    // A valid signature of Kate's, slipped in without `match sign`: no rolls record it.
    let sig = user::sign(&l.db, &l.kate.user, e.hash.as_bytes()).unwrap();
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute(
        "INSERT INTO event_signature (event_id, user, signature, role, signed_at) \
         VALUES (?1, ?2, ?3, 'coach', '2026-12-12T00:00:00Z')",
        rusqlite::params![e.id, kate, sig.to_vec()],
    )
    .unwrap();
    let err = event::verify(&l.db, l.cup.chain().unwrap()).unwrap_err();
    assert!(matches!(err, Error::Integrity(_)), "{err}");
    assert!(err.to_string().contains("record its completion"), "{err}");
}

#[test]
fn merging_waits_for_pending_results() {
    let l = setup();
    l.submit(&l.alice, RESULT).unwrap();
    let target = bbgit_core::merge::Target {
        ruleset_version: Some(common::BASE.into()),
        preset: None,
    };
    let err = bbgit_core::merge::merge(
        &l.db,
        &l.bob,
        &l.cup,
        &target,
        bbgit_core::merge::Mode::Retro,
        Some("x"),
    )
    .unwrap_err();
    assert!(err.to_string().contains("pending"), "{err}");
}

/// A season of seeded matches with corrections and merges in it: the chain verifies at every
/// step, merges keep every match's view, and the same seed gives the same league.
#[test]
fn a_seeded_season_survives_corrections_and_merges() {
    fn season(seed: &str) -> Vec<String> {
        let (db, admin) = common::site();
        user::create(&db, &admin, "kate", "Kate").unwrap();
        let cup = league::create(&db, &admin, "cup", "Cup", common::BASE, "bob").unwrap();
        let bob = league::actor(&db, &cup, user::get(&db, "bob").unwrap(), None).unwrap();
        for c in ["alice", "kate"] {
            league::add_member(&db, &bob, &cup, c, Role::Coach).unwrap();
        }
        let alice = league::actor(&db, &cup, user::get(&db, "alice").unwrap(), None).unwrap();
        let kate = league::actor(&db, &cup, user::get(&db, "kate").unwrap(), None).unwrap();
        team::create(&db, &alice, &cup, "Reavers", "bretonnian", None, None).unwrap();
        team::create(&db, &kate, &cup, "Dwarfs", "dwarf", None, None).unwrap();
        hire(&db, &alice, &cup, "grail_knight", "Sir Gawain");
        for n in ["Lance", "Kay", "Percival", "Tristan", "Gareth"] {
            hire(&db, &alice, &cup, "bretonnian_squire", n);
        }
        hire(&db, &kate, &cup, "dwarf_blitzer", "Grimli");
        hire(&db, &kate, &cup, "troll_slayer", "Bomber");
        for n in ["Thorin", "Balin", "Dwalin", "Gloin"] {
            hire(&db, &kate, &cup, "dwarf_lineman", n);
        }
        let mut dice = bbgit_core::dice::SeededDice::new(seed);
        use bbgit_core::dice::Dice;
        team::ready(&db, &alice, &cup, Some("Reavers"), &mut dice).unwrap();
        team::ready(&db, &kate, &cup, Some("Dwarfs"), &mut dice).unwrap();
        let chain = cup.chain().unwrap().to_owned();
        let reavers = ["Sir Gawain", "Kay", "Percival", "Tristan", "Gareth"];
        let dwarfs = ["Grimli", "Bomber", "Thorin", "Balin", "Dwalin", "Gloin"];
        let mut results = Vec::new();
        for n in 0..6 {
            let mut text = String::new();
            let (h, a) = (dice.roll(4).unwrap() - 1, dice.roll(3).unwrap() - 1);
            text.push_str(&format!(
                "score {h} {a}\nfan_factor {} {}\n",
                dice.roll(3).unwrap(),
                dice.roll(3).unwrap()
            ));
            for i in 0..h {
                let p = reavers[dice.roll(5).unwrap() as usize - 1];
                text.push_str(&format!("Reavers.'{p}' touchdown # {i}\n"));
            }
            for _ in 0..a {
                let p = dwarfs[dice.roll(6).unwrap() as usize - 1];
                text.push_str(&format!("Dwarfs.{p} touchdown\n"));
            }
            text.push_str(&format!(
                "mvp Reavers {}\n",
                reavers.map(|r| format!("'{r}'")).join(" ")
            ));
            text.push_str(&format!("mvp Dwarfs {}\n", dwarfs.join(" ")));
            let report = Report::parse("Reavers", "Dwarfs", &text).unwrap();
            let (by, other) = if n % 2 == 0 {
                (&alice, &kate)
            } else {
                (&kate, &alice)
            };
            let e = matches::submit(&db, by, &cup, &report, &mut dice)
                .unwrap()
                .result;
            matches::sign(&db, other, &cup, &format!("e:{}", e.id), &mut dice).unwrap();
            team::ready(&db, &alice, &cup, Some("Reavers"), &mut dice).unwrap();
            team::ready(&db, &kate, &cup, Some("Dwarfs"), &mut dice).unwrap();
            event::verify(&db, &chain).unwrap();
            results.push(e);
            if n == 2 {
                // A whole result corrected after its post-game.
                matches::correct(
                    &db,
                    &bob,
                    &cup,
                    &format!("e:{}", results[1].id),
                    "void",
                    None,
                )
                .unwrap();
                event::verify(&db, &chain).unwrap();
            }
        }
        let views = |db: &Db| -> Vec<String> {
            results
                .iter()
                .map(|e| {
                    let v = matches::show(db, &cup, &format!("e:{}", e.id)).unwrap();
                    format!("{:?}{:?}", v.kickoff, v.after)
                })
                .collect()
        };
        let before = views(&db);
        for (to, mode) in [
            (common::ERRATA, bbgit_core::merge::Mode::Retro),
            (common::BASE, bbgit_core::merge::Mode::Forward),
        ] {
            let target = bbgit_core::merge::Target {
                ruleset_version: Some(to.into()),
                preset: None,
            };
            bbgit_core::merge::merge(&db, &bob, &cup, &target, mode, Some("errata")).unwrap();
            event::verify(&db, &chain).unwrap();
            assert_eq!(views(&db), before, "a merge moves no match view");
        }
        let now = team::list(&db, &cup, None).unwrap();
        let mut out = before;
        out.push(format!("{now:?}").replace(&chain, ""));
        out
    }
    let a = season("season-1");
    assert_eq!(a.len(), 7);
    let b = season("season-2");
    assert_ne!(a[6], b[6]);
}

/// Plays `n` quiet matches (no casualties), each ended by both teams, and returns the results.
fn play(l: &L, n: usize, dice: &mut bbgit_core::dice::SeededDice) -> Vec<Event> {
    let text = RESULT
        .replace("Dwarfs.Bomber casualty Reavers.Lance --roll 13,3\n", "")
        .replace(" Lance Kay", " Kay");
    (0..n)
        .map(|_| {
            let report = Report::parse("Reavers", "Dwarfs", &text).unwrap();
            let s = matches::submit(&l.db, &l.bob, &l.cup, &report, dice).unwrap();
            team::ready(&l.db, &l.alice, &l.cup, Some("Reavers"), dice).unwrap();
            team::ready(&l.db, &l.kate, &l.cup, Some("Dwarfs"), dice).unwrap();
            s.result
        })
        .collect()
}

fn player_in(teams: &[team::TeamView], team: &str, name: &str) -> team::PlayerView {
    teams
        .iter()
        .find(|t| t.name == team)
        .and_then(|t| t.players.iter().find(|p| p.name == name))
        .cloned()
        .unwrap_or_else(|| panic!("{team}.{name}"))
}

fn errata_merge(l: &L) {
    let target = bbgit_core::merge::Target {
        ruleset_version: Some(common::ERRATA.into()),
        preset: None,
    };
    bbgit_core::merge::merge(
        &l.db,
        &l.bob,
        &l.cup,
        &target,
        bbgit_core::merge::Mode::Retro,
        Some("errata"),
    )
    .unwrap();
}

/// MODEL-013: Mid-season errata. In one league, matches 1-3 are played under pre-errata `bb2025`,
/// then the errata version is published and match 4 is played under it. The Grail Knight's hiring
/// fee evaluates as 95k for matches 1-3 and 100k for match 4.
#[test]
fn req_model_013_mid_season_errata() {
    let l = setup_version(common::seeded(), common::BASE, &[]);
    let mut dice = bbgit_core::dice::SeededDice::new("errata");
    let mut results = play(&l, 3, &mut dice);
    errata_merge(&l);
    results.extend(play(&l, 1, &mut dice));
    let fees: Vec<Money> = results
        .iter()
        .map(|r| {
            let v = matches::show(&l.db, &l.cup, &format!("e:{}", r.id)).unwrap();
            player_in(&v.kickoff, "Reavers", "Sir Gawain").fee
        })
        .collect();
    assert_eq!(
        fees,
        [Money::k(95), Money::k(95), Money::k(95), Money::k(100)]
    );
}

/// EVENT-022: A Deathroller fielded in a match played under pre-errata `bb2025` still shows at 170k
/// in that match's view after the league migrates to the errata version, even though its current CV
/// is 120k (MODEL-017).
#[test]
fn req_event_022_a_match_keeps_the_old_price() {
    let l = setup_version(common::seeded(), common::BASE, &[("deathroller", "Rumble")]);
    let mut dice = bbgit_core::dice::SeededDice::new("roller");
    let result = play(&l, 1, &mut dice).remove(0);
    errata_merge(&l);
    let v = matches::show(&l.db, &l.cup, &format!("e:{}", result.id)).unwrap();
    assert_eq!(player_in(&v.kickoff, "Dwarfs", "Rumble").cv, Money::k(170));
    let after = &v
        .after
        .iter()
        .flatten()
        .map(|a| a.1.clone())
        .collect::<Vec<_>>();
    assert_eq!(player_in(after, "Dwarfs", "Rumble").cv, Money::k(170));
    let now = team::list(&l.db, &l.cup, None).unwrap();
    assert_eq!(player_in(&now, "Dwarfs", "Rumble").cv, Money::k(120));
}
