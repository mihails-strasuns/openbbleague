//! Teams through the library API: derivations, traces, permissions and versions (G3, G4, G5).

mod common;

use bbgit_core::event::{self, CorrectTarget, Op, Workspace};
use bbgit_core::team::{self, Args, Draft, History, Log, LogFilter, Shown, Step, Verb};
use bbgit_core::{Actor, Db, Error, Role, league, user};
use common::{BASE, ERRATA};

struct L {
    db: Db,
    cup: league::League,
    bob: Actor,
    alice: Actor,
}

fn league_on(version: &str, preset: Option<&str>) -> L {
    let (db, admin) = common::site();
    let cup =
        league::create_with_preset(&db, &admin, "cup", "Cup", version, preset, "bob").unwrap();
    let bob = league::actor(&db, &cup, user::get(&db, "bob").unwrap(), None).unwrap();
    league::add_member(&db, &bob, &cup, "alice", Role::Coach).unwrap();
    let alice = league::actor(&db, &cup, user::get(&db, "alice").unwrap(), None).unwrap();
    L {
        db,
        cup,
        bob,
        alice,
    }
}

impl L {
    fn act(&self, who: &Actor, verb: Verb, path: &str, values: &[&str]) -> event::Event {
        self.act_with(who, verb, path, values, None)
    }

    fn act_with(
        &self,
        who: &Actor,
        verb: Verb,
        path: &str,
        values: &[&str],
        roll: Option<&str>,
    ) -> event::Event {
        let args = Args {
            values: values.iter().map(|s| s.to_string()).collect(),
            roll: roll.map(str::to_owned),
            reason: (who.role == Role::Commissioner).then(|| "test".to_owned()),
            ..Args::default()
        };
        team::act(&self.db, who, &self.cup, verb, path, &args)
            .unwrap_or_else(|e| panic!("{verb:?} {path}: {e}"))
    }

    fn value(&self, path: &str) -> String {
        match team::show(&self.db, &self.cup, &self.bob, path, None)
            .unwrap()
            .0
        {
            Shown::Value(v) => v,
            other => panic!("{path}: {other:?}"),
        }
    }

    fn value_at(&self, path: &str, at: &str) -> String {
        match team::show(&self.db, &self.cup, &self.bob, path, Some(at))
            .unwrap()
            .0
        {
            Shown::Value(v) => v,
            other => panic!("{path}: {other:?}"),
        }
    }

    fn trace(&self, path: &str) -> (Vec<team::TraceLine>, String) {
        match team::history(&self.db, &self.cup, &self.bob, Some(path), None).unwrap() {
            History::Trace { lines, total } => (lines, total),
            History::Events(_) => panic!("{path} gave events, not a trace"),
        }
    }

    fn knight(&self) -> event::Event {
        team::create(
            &self.db,
            &self.alice,
            &self.cup,
            "Reavers",
            "bretonnian",
            None,
            None,
        )
        .unwrap();
        self.act(&self.alice, Verb::Buy, "hire.grail_knight", &["Sir Gawain"])
    }

    fn team_id(&self) -> String {
        team::list(&self.db, &self.cup, None).unwrap()[0]
            .id
            .to_string()
    }
}

const GAWAIN: &str = "Reavers.'Sir Gawain'";

fn p(field: &str) -> String {
    format!("{GAWAIN}.{field}")
}

/// EVENT-004: A player takes a +1 ST advancement, then suffers a lasting ST injury. Asking why
/// their ST is what it is lists exactly the positional's base value, the advancement layer and the
/// injury layer. Asking about their CV lists the hiring fee and the advancement's value increase.
#[test]
fn req_event_004_why_st_and_cv() {
    let l = league_on(ERRATA, None);
    let hire = l.knight();
    l.act(&l.bob, Verb::Add, &p("spp"), &["14"]);
    team::roll(
        &l.db,
        &l.alice,
        &l.cup,
        GAWAIN,
        "characteristic",
        None,
        &mut bbgit_core::dice::Scripted::new(&[7]),
    )
    .unwrap();
    let adv = l.act(&l.alice, Verb::Buy, &p("st"), &[]);
    let inj = l.act(&l.bob, Verb::Add, &p("injuries.broken_shoulder"), &[]);

    let (lines, total) = l.trace(&p("st"));
    let events: Vec<&str> = lines.iter().map(|x| x.events[0].as_str()).collect();
    assert_eq!(events, [hire.id.as_str(), adv.id.as_str(), inj.id.as_str()]);
    assert_eq!(lines[0].value, "4");
    assert_eq!(total, "4", "4 + 1 - 1");

    let (lines, total) = l.trace(&p("cv"));
    assert_eq!(lines.len(), 2);
    assert_eq!(
        (lines[0].value.as_str(), lines[0].events[0].as_str()),
        ("100k", hire.id.as_str())
    );
    assert_eq!(
        (lines[1].value.as_str(), lines[1].events[0].as_str()),
        ("+60k", adv.id.as_str())
    );
    assert_eq!(total, "160k");
}

/// EVENT-005: Asking about a team's TV lists every contributing player CV, staff member and
/// re-roll, each with the layer that introduced it.
#[test]
fn req_event_005_tv_contributors() {
    let l = league_on(ERRATA, None);
    let hire = l.knight();
    let rr = l.act(&l.alice, Verb::Buy, "rerolls", &[]);
    let apo = l.act(&l.alice, Verb::Buy, "staff.apothecary", &[]);
    l.act(&l.alice, Verb::Buy, "fans", &[]);
    let (lines, total) = l.trace("Reavers.tv");
    let got: Vec<(&str, &str)> = lines
        .iter()
        .map(|x| (x.value.as_str(), x.events[0].as_str()))
        .collect();
    assert_eq!(
        got,
        [
            ("100k", hire.id.as_str()),
            ("60k", rr.id.as_str()),
            ("50k", apo.id.as_str())
        ]
    );
    assert_eq!(total, "210k");
}

/// EVENT-006: A player who dies in match 6 stays queryable with full history and appears in the
/// views of matches 1-6.
#[test]
fn req_event_006_dead_player_stays_queryable() {
    let l = league_on(ERRATA, None);
    l.knight();
    let before = l.act(&l.bob, Verb::Add, &p("spp"), &["3"]);
    l.act_with(&l.bob, Verb::Add, &p("injuries.casualty"), &[], Some("16"));
    assert_eq!(l.value(&p("status")), "dead");
    assert_eq!(l.value(&p("spp")), "3");
    assert_eq!(l.value_at(&p("status"), &before.id), "active");
    assert_eq!(l.value("Reavers.tv"), "0k");
    assert_eq!(l.value_at("Reavers.tv", &before.id), "100k");
    match team::history(&l.db, &l.cup, &l.bob, Some(GAWAIN), None).unwrap() {
        History::Events(e) => assert_eq!(e.len(), 3, "hire, spp, casualty"),
        History::Trace { .. } => panic!("a player gives events"),
    }
}

/// MODEL-007: Two leagues on post-errata `bb2025`, one on the standard preset and one on a preset
/// derived from it that prices a player's second chosen primary skill at 10 SPP. The same purchase
/// costs 8 SPP in the first league and 10 in the second. The derived preset stores only that one
/// value.
///
/// MODEL-007 (library level): the second chosen primary costs 8 SPP on the standard preset.
#[test]
fn req_model_007_standard_second_chosen_primary_costs_8() {
    let l = league_on(ERRATA, None);
    l.knight();
    l.act(&l.bob, Verb::Add, &p("spp"), &["20"]);
    l.act(&l.alice, Verb::Buy, &p("skills.tackle"), &[]);
    let second = l.act(&l.alice, Verb::Buy, &p("skills.guard"), &[]);
    // The event stores the rule reference; the 8 comes from the rules in force.
    assert_eq!(
        second.actions[0].inputs["cost"]["rule"],
        "league.json#advancement_spp_cost/2/chosen_primary"
    );
    let resolved = event::resolved_values(&l.db, &second).unwrap();
    assert!(
        resolved.values().any(|v| *v == serde_json::json!(-8)),
        "{resolved:?}"
    );
    assert_eq!(l.value(&p("spp")), "6");
}

/// The Grail Knight's errata: 100k (and ST 4) under the errata version, 95k (ST 3) under base.
#[test]
fn grail_knight_fee_follows_the_ruleset_version() {
    for (version, fee, st, treasury) in [(ERRATA, "100k", "4", "900k"), (BASE, "95k", "3", "905k")]
    {
        let l = league_on(version, None);
        let hire = l.knight();
        assert_eq!(l.value(&p("cv")), fee, "{version}");
        assert_eq!(l.value(&p("st")), st, "{version}");
        assert_eq!(l.value("Reavers.treasury"), treasury, "{version}");
        assert_eq!(
            hire.actions[0].inputs["fee"]["rule"],
            "teams.json#teams/bretonnian/positionals/grail_knight/cost"
        );
    }
}

/// Also checks MODEL-019; the statement is on `req_model_019_adjust_and_pin_in_both_modes`.
///
/// MODEL-019: `sub` stays an adjustment and `set` a pin, so the same facts give 160k/160k under
/// the base version and 110k/160k under the errata version (Deathroller 170k → 120k).
#[test]
fn req_model_019_sub_versus_set_under_both_versions() {
    let (db, admin) = common::site();
    let cup = league::create(&db, &admin, "cup", "Cup", BASE, "bob").unwrap();
    let bob = league::actor(&db, &cup, user::get(&db, "bob").unwrap(), None).unwrap();
    league::add_member(&db, &bob, &cup, "alice", Role::Coach).unwrap();
    let alice = league::actor(&db, &cup, user::get(&db, "alice").unwrap(), None).unwrap();
    team::create(&db, &alice, &cup, "Hammers", "dwarf", None, None).unwrap();
    let args = |v: &[&str], reason: bool| Args {
        values: v.iter().map(|s| s.to_string()).collect(),
        reason: reason.then(|| "house ruling".to_owned()),
        ..Args::default()
    };
    for name in ["Rolly", "Squashy"] {
        team::act(
            &db,
            &alice,
            &cup,
            Verb::Buy,
            "hire.deathroller",
            &args(&[name], false),
        )
        .unwrap();
    }
    team::act(
        &db,
        &bob,
        &cup,
        Verb::Sub,
        "Hammers.Rolly.fee",
        &args(&["10k"], true),
    )
    .unwrap();
    team::act(
        &db,
        &bob,
        &cup,
        Verb::Set,
        "Hammers.Squashy.fee",
        &args(&["160k"], true),
    )
    .unwrap();
    let hammers = team::list(&db, &cup, None).unwrap()[0].id.clone();
    let preset = cup.preset_version_id.clone().unwrap();
    let cv = |version: &str| -> Vec<i64> {
        let v = team::view_as(&db, &cup, &hammers, None, version, &preset).unwrap();
        v.players.iter().map(|p| p.cv.as_gp()).collect()
    };
    assert_eq!(cv(BASE), [160_000, 160_000]);
    assert_eq!(cv(ERRATA), [110_000, 160_000]);
}

/// EVENT-012: A team's history can be filtered by owner kind, e.g. to show only the commissioner's
/// changes.
#[test]
fn req_event_012_filter_by_owner_kind() {
    let l = league_on(ERRATA, None);
    l.knight();
    let grant = l.act(&l.bob, Verb::Add, &p("spp"), &["6"]);
    l.act(&l.alice, Verb::Buy, "staff.apothecary", &[]);
    let roll = l.act_with(&l.bob, Verb::Add, &p("injuries.casualty"), &[], Some("9"));
    let by_kind = |kind: &str| -> Vec<String> {
        let filter = LogFilter {
            owner_kind: Some(kind.to_owned()),
            ..LogFilter::default()
        };
        match team::log(&l.db, &l.cup, &l.bob, Some("Reavers"), None, &filter).unwrap() {
            Log::Events(events) => events
                .into_iter()
                .map(|e| e.event.id.into_string())
                .collect(),
            Log::Trace { .. } => panic!("events"),
        }
    };
    assert_eq!(by_kind("commissioner"), vec![grant.id]);
    assert_eq!(by_kind("rule"), vec![roll.id.clone()]);
    assert_eq!(by_kind("coach").len(), 3, "team, hire, apothecary");
    assert_eq!(roll.actions[0].owner.rule().unwrap(), "casualty_table");
}

/// EVENT-008: A commissioner's manual correction can express any change a rule procedure can make,
/// using the same change types.
#[test]
fn req_event_008_overrides_express_a_purchase() {
    let l = league_on(ERRATA, None);
    l.knight();
    // Compared as applied: a purchase's rule references resolved, an override's literals.
    let ops = |e: &event::Event| -> Vec<(Op, String, serde_json::Value)> {
        let resolved = event::resolved_values(&l.db, e).unwrap();
        e.actions
            .iter()
            .flat_map(|a| a.changes.iter().map(move |c| (a.idx, c)))
            .map(|(a, c)| {
                let v = resolved
                    .get(&(a, c.idx))
                    .cloned()
                    .unwrap_or(c.value.clone());
                (c.op, c.field.clone(), v)
            })
            .collect()
    };
    let bought = l.act(&l.alice, Verb::Buy, "staff.apothecary", &[]);
    let staff = l.act(&l.bob, Verb::Add, "Reavers.staff.apothecary", &["1"]);
    let money = l.act(&l.bob, Verb::Sub, "Reavers.treasury", &["50k"]);
    let mut overrides = ops(&staff);
    overrides.extend(ops(&money));
    assert_eq!(ops(&bought), overrides);

    l.act(&l.bob, Verb::Add, &p("spp"), &["6"]);
    let adv = l.act(&l.alice, Verb::Buy, &p("skills.tackle"), &[]);
    let grant = l.act(&l.bob, Verb::Add, &p("skills.dodge"), &[]);
    let spp = l.act(&l.bob, Verb::Sub, &p("spp"), &["6"]);
    let kinds = |e: &event::Event| -> Vec<Op> { ops(e).into_iter().map(|c| c.0).collect() };
    assert_eq!(kinds(&adv), [Op::Push, Op::Add]);
    assert_eq!([kinds(&grant), kinds(&spp)].concat(), [Op::Push, Op::Add]);

    // An injury the casualty table gives, and the same injury given by hand.
    let rolled = l.act_with(
        &l.bob,
        Verb::Add,
        &p("injuries.casualty"),
        &[],
        Some("13,3"),
    );
    let by_hand = l.act(&l.bob, Verb::Add, &p("injuries.smashed_knee"), &[]);
    let pushed = |e: &event::Event| -> Vec<(Op, String, serde_json::Value)> {
        ops(e)
            .into_iter()
            .map(|(op, f, mut v)| {
                // Element ids and owners differ by construction; what they say must not.
                if let Some(m) = v.as_object_mut() {
                    m.remove("id");
                    m.remove("event");
                    m.remove("roll");
                }
                (op, f, v)
            })
            .collect()
    };
    assert_eq!(pushed(&rolled), pushed(&by_hand), "{:?}", rolled.actions);

    // Selling a player sets their status; a commissioner can set it the same way.
    let sold = l.act(&l.alice, Verb::Sell, "players.'Sir Gawain'", &[]);
    let status: Vec<_> = ops(&sold).into_iter().filter(|c| c.1 == "status").collect();
    l.act(&l.alice, Verb::Buy, "hire.grail_knight", &["Sir Lancelot"]);
    let set = l.act(
        &l.bob,
        Verb::Set,
        "Reavers.'Sir Lancelot'.status",
        &["fired"],
    );
    assert_eq!(ops(&set), status);

    // Hiring creates a player; an adjustment cell (a pin or an add) is a change type of its own
    // that only overrides use, and rules never need.
    let hired = l.act(&l.alice, Verb::Buy, "hire.bretonnian_squire", &["Kay"]);
    assert_eq!(kinds(&hired)[0], Op::Create);
    let pin = l.act(&l.bob, Verb::Set, "Reavers.Kay.st", &["4"]);
    let adj = l.act(&l.bob, Verb::Add, "Reavers.Kay.st", &["1"]);
    assert_eq!(
        [kinds(&pin), kinds(&adj)].concat(),
        [Op::CellSet, Op::CellAdd]
    );
}

#[test]
fn coach_cannot_touch_another_team_or_override() {
    let l = league_on(ERRATA, None);
    l.knight();
    let kate_user = user::create(
        &l.db,
        &Actor::site_admin(user::get(&l.db, "admin").unwrap()),
        "kate",
        "Kate",
    )
    .unwrap();
    league::add_member(&l.db, &l.bob, &l.cup, "kate", Role::Coach).unwrap();
    let kate = league::actor(&l.db, &l.cup, kate_user, None).unwrap();
    let err = team::act(
        &l.db,
        &kate,
        &l.cup,
        Verb::Buy,
        "Reavers.rerolls",
        &Args::default(),
    )
    .unwrap_err();
    assert!(matches!(err, Error::PermissionDenied(_)) && err.to_string().contains("not your team"));
    let err = team::act(
        &l.db,
        &l.alice,
        &l.cup,
        Verb::Add,
        &p("spp"),
        &Args {
            values: vec!["1".into()],
            reason: Some("x".into()),
            ..Args::default()
        },
    )
    .unwrap_err();
    assert!(matches!(err, Error::PermissionDenied(_)), "{err}");
}

#[test]
fn correcting_a_purchase_restores_treasury_and_staff() {
    let l = league_on(ERRATA, None);
    l.knight();
    let apo = l.act(&l.alice, Verb::Buy, "staff.apothecary", &[]);
    event::correct(
        Workspace::begin(&l.db, l.cup.chain().unwrap()).unwrap(),
        &l.bob,
        &CorrectTarget::parse(&apo.id).unwrap(),
        "misclick",
        None,
    )
    .unwrap();
    assert_eq!(l.value("Reavers.treasury"), "900k");
    assert_eq!(l.value("Reavers.staff.apothecary"), "0");
    event::verify(&l.db, l.cup.chain().unwrap()).unwrap();
    let _ = l.team_id();
}

/// EVENT-007: A coach's purchase stores references to the rule values it uses, not the values. From
/// a 1,000k budget under post-errata `bb2025`, a coach hires a Grail Knight (100k) and an
/// apothecary (50k), and the commissioner awards a 20k prize: 870k. Evaluating the same events
/// under pre-errata `bb2025` gives 875k (a 95k knight), with no stored number changed; the prize
/// stays 20k under both. Correcting the hire refunds exactly what it cost under either version.
#[test]
fn req_event_007_purchases_store_rule_references() {
    let l = league_on(ERRATA, None);
    let hire = l.knight();
    let staff = l.act(&l.alice, Verb::Buy, "staff.apothecary", &[]);
    let prize = l.act(&l.bob, Verb::Add, "Reavers.treasury", &["20k"]);
    let chain = l.cup.chain().unwrap().to_owned();
    let league_state = event::current_state(&l.db, &chain).unwrap();
    let preset = league_state["preset_version"].as_str().unwrap().to_owned();

    // No treasury change of a purchase holds a number; the override's does.
    let treasury = |e: &event::Event| -> serde_json::Value {
        e.actions[0]
            .changes
            .iter()
            .find(|c| c.field == "treasury")
            .unwrap()
            .value
            .clone()
    };
    assert!(
        event::expr::has_expr(&treasury(&hire)),
        "{}",
        treasury(&hire)
    );
    assert!(event::expr::has_expr(&treasury(&staff)));
    assert_eq!(treasury(&prize), serde_json::json!(20_000));

    // 1,000k - 100k (errata Grail Knight) - 50k + 20k; under base the knight is 95k.
    let team = l.team_id();
    let head = event::head(&l.db, &chain).unwrap().unwrap();
    let now = event::states_at(&l.db, &chain, head).unwrap();
    assert_eq!(now[&team]["treasury"], 870_000);
    let base = event::states_under(&l.db, &chain, head, BASE, &preset).unwrap();
    assert_eq!(base[&team]["treasury"], 875_000);

    // Correcting the hire refunds what it cost, under whichever rules it is evaluated.
    let ws = event::Workspace::begin(&l.db, &chain).unwrap();
    let target = event::CorrectTarget::parse(&format!("e:{}", hire.short_id())).unwrap();
    event::correct(ws, &l.bob, &target, "wrong player", None).unwrap();
    let head = event::head(&l.db, &chain).unwrap().unwrap();
    let now = event::states_at(&l.db, &chain, head).unwrap();
    assert_eq!(now[&team]["treasury"], 970_000);
    let base = event::states_under(&l.db, &chain, head, BASE, &preset).unwrap();
    assert_eq!(base[&team]["treasury"], 970_000);
    event::verify(&l.db, &chain).unwrap();
}

/// An injury stores which injury it is; its effects come from the injury tables.
#[test]
fn injuries_refer_to_the_injury_tables() {
    let l = league_on(ERRATA, None);
    l.knight();
    let hurt = l.act_with(
        &l.bob,
        Verb::Add,
        &p("injuries.casualty"),
        &[],
        Some("13,6"),
    );
    let pushed = &hurt.actions[0].changes[0].value;
    assert!(event::expr::has_expr(&pushed["name"]), "{pushed}");
    assert_eq!(pushed["injury"], "broken_shoulder");
    assert_eq!(l.value(&p("st")), "3");
}

/// Summaries store a template: rule values (prices, names from the rules) are references,
/// filled in when the event is built or read.
#[test]
fn summaries_store_no_rule_values() {
    let l = league_on(ERRATA, None);
    let hire = l.knight();
    let stored = hire.actions[0].inputs["summary"].clone();
    let text = stored.to_string();
    assert!(stored.is_array(), "{stored}");
    for literal in ["100k", "100000", "Grail Knight"] {
        assert!(!text.contains(literal), "{literal} stored in {text}");
    }
    let shown = "Reavers.'Sir Gawain' (Grail Knight) · treasury -100k";
    assert_eq!(hire.actions[0].summary(), shown);
    let chain = l.cup.chain().unwrap().to_owned();
    let loaded = event::find(&l.db, &chain, &hire.id).unwrap();
    assert_eq!(loaded.actions[0].summary(), shown);
}

// ---------------------------------------------------------------------------------------------
// The library API a client builds on (the CLI is only one such client)

/// `last` names the newest event; `last/N` one of its actions.
#[test]
fn find_and_correct_take_last() {
    let l = league_on(ERRATA, None);
    l.knight();
    let buy = l.act(&l.alice, Verb::Buy, "rerolls", &[]);
    let chain = l.cup.chain().unwrap().to_owned();
    assert_eq!(event::find(&l.db, &chain, "last").unwrap().id, buy.id);
    assert_eq!(event::find(&l.db, &chain, "e:last").unwrap().id, buy.id);
    assert!(
        team::correct(&l.db, &l.bob, &l.cup, "last", "  ", None).is_err(),
        "a correction needs a reason"
    );
    let fix = team::correct(&l.db, &l.bob, &l.cup, "last/1", "misclick", None).unwrap();
    assert_eq!(fix.corrects[0]["event"], buy.id.as_str());
    assert_eq!(l.value("Reavers.rerolls"), "0");
}

/// A correction can carry its replacement as a team step, with the correction's reason.
#[test]
fn correct_with_a_replacement_step() {
    let l = league_on(ERRATA, None);
    l.knight();
    l.act(&l.alice, Verb::Buy, "rerolls", &[]);
    let step = Step::Verb(
        Verb::Buy,
        "Reavers.staff.apothecary".into(),
        Args::default(),
    );
    let fix = team::correct(
        &l.db,
        &l.bob,
        &l.cup,
        "last",
        "meant the apothecary",
        Some(&step),
    )
    .unwrap();
    assert_eq!(l.value("Reavers.rerolls"), "0");
    assert_eq!(l.value("Reavers.staff.apothecary"), "1");
    assert!(fix.actions.len() >= 2);
    let ready = Step::Ready(None);
    assert!(team::correct(&l.db, &l.bob, &l.cup, "last", "x", Some(&ready)).is_err());
}

/// A draft checks each step as it is added, returns only that step's actions, and records the
/// steps as one event; a per-step reason that differs from the draft's is kept on its action.
#[test]
fn draft_builds_one_event() {
    let l = league_on(ERRATA, None);
    l.knight();
    let mut draft = Draft::open(&l.bob, &l.cup, Some("prize night"));
    let a = draft
        .push(&l.db, Step::Verb(Verb::Add, p("spp"), vals(&["6"])))
        .unwrap();
    assert_eq!(a.len(), 1);
    let own = Args {
        reason: Some("tie-break".into()),
        ..vals(&["2"])
    };
    let b = draft
        .push(&l.db, Step::Verb(Verb::Add, "Reavers.fans".into(), own))
        .unwrap();
    assert_eq!(b.len(), 1, "only the new step's actions");
    assert!(
        draft
            .push(
                &l.db,
                Step::Verb(Verb::Sub, p("skills.dodge"), Args::default())
            )
            .is_err(),
        "a step that cannot apply is refused and not queued"
    );
    assert_eq!(draft.len(), 2);
    assert_eq!(l.value("Reavers.fans"), "1", "nothing recorded yet");
    let e = draft.commit(&l.db).unwrap();
    assert_eq!(e.actions.len(), 2);
    assert_eq!(e.reason.as_deref(), Some("prize night"));
    assert!(e.actions[0].inputs.get("reason").is_none());
    assert_eq!(e.actions[1].inputs["reason"], "tie-break");
}

/// A draft acts as who opened it, as the league sees them when it is used: a coach who lost
/// their role meanwhile cannot commit.
#[test]
fn draft_refuses_an_actor_who_lost_their_role() {
    let l = league_on(ERRATA, None);
    l.knight();
    let mut draft = Draft::open(&l.alice, &l.cup, None);
    draft
        .push(
            &l.db,
            Step::Verb(Verb::Buy, "rerolls".into(), Args::default()),
        )
        .unwrap();
    league::remove_member(&l.db, &l.bob, &l.cup, "alice", None).unwrap();
    assert!(draft.commit(&l.db).is_err());
}

/// `explain` gives what an event's rule references resolved to, for changes and inputs.
#[test]
fn explain_resolves_references() {
    let l = league_on(ERRATA, Some("bb2025-standard"));
    l.knight();
    let buy = l.act(&l.alice, Verb::Buy, "rerolls", &[]);
    let x = event::explain(&l.db, &buy).unwrap();
    assert_eq!(x.inputs[&(0, "price".to_owned())], 60_000);
    assert!(x.changes.values().any(|v| *v == -60_000), "{:?}", x.changes);
}

/// Who acts by default: the commissioner inside a league, the site admin outside one; and a
/// role a user does not hold is refused.
#[test]
fn resolve_actor_defaults() {
    let l = league_on(ERRATA, None);
    let a = league::resolve_actor(&l.db, Some(&l.cup), None, None)
        .unwrap()
        .unwrap();
    assert_eq!(
        (a.user.handle.as_str(), a.role),
        ("bob", Role::Commissioner)
    );
    let a = league::resolve_actor(&l.db, None, None, None)
        .unwrap()
        .unwrap();
    assert_eq!(a.role, Role::SiteAdmin);
    assert!(
        league::resolve_actor(&l.db, Some(&l.cup), Some("alice"), Some(Role::Commissioner))
            .is_err()
    );
    assert!(league::resolve_actor(&l.db, None, Some("alice"), Some(Role::Coach)).is_err());
}

/// After a membership change the acting user keeps their role if they still hold it, and loses
/// it when they do not.
#[test]
fn refresh_actor_follows_membership() {
    let l = league_on(ERRATA, None);
    league::remove_member(&l.db, &l.bob, &l.cup, "alice", None).unwrap();
    let alice = league::refresh_actor(&l.db, &l.cup, &l.alice).unwrap();
    assert!(
        alice.as_ref().is_none_or(|a| a.role != Role::Coach),
        "{alice:?}"
    );
    let m = league::refresh_actor(&l.db, &l.cup, &l.bob)
        .unwrap()
        .unwrap();
    assert_eq!(m.role, Role::Commissioner);
}

/// The coach's own team: the one they coach, when exactly one.
#[test]
fn own_team_is_the_coachs_only_team() {
    let l = league_on(ERRATA, None);
    l.knight();
    let teams = team::list(&l.db, &l.cup, None).unwrap();
    assert_eq!(team::own_team(&teams, &l.alice), Some(0));
    assert_eq!(team::own_team(&teams, &l.bob), None);
}

/// RULES integrity: a ruleset document edited in the data file is caught when its league loads.
#[test]
fn tampered_ruleset_is_caught_when_a_league_loads() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.db");
    {
        let db = Db::open(&path).unwrap();
        bbgit_core::ruleset::import_dir(&db, &common::rulesets_dir()).unwrap();
        let admin = Actor::site_admin(user::bootstrap_admin(&db, "admin", "Admin").unwrap());
        user::create(&db, &admin, "bob", "Bob").unwrap();
        league::create(&db, &admin, "cup", "Cup", ERRATA, "bob").unwrap();
        league::get(&db, "cup").unwrap();
    }
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute_batch("DROP TRIGGER blob_no_update").unwrap();
    let n = conn
        .execute(
            "UPDATE blob SET json = replace(json, '\"reroll_cost\":60000', '\"reroll_cost\":1') \
             WHERE hash IN (SELECT hash FROM ruleset_doc WHERE version_id = ?1 AND name = 'teams.json')",
            [ERRATA],
        )
        .unwrap();
    assert_eq!(n, 1);
    drop(conn);
    let db = Db::open(&path).unwrap();
    let err = league::get(&db, "cup").unwrap_err();
    assert!(matches!(err, Error::Integrity(_)), "{err}");
    assert!(err.to_string().contains("teams.json"), "{err}");
}

fn vals(values: &[&str]) -> Args {
    Args {
        values: values.iter().map(|s| s.to_string()).collect(),
        ..Args::default()
    }
}

/// Warnings, like summaries, store references to the rule values they mention and render them
/// the same when the event is built and when it is loaded.
#[test]
fn warnings_refer_to_rule_values() {
    let l = league_on(ERRATA, None);
    l.knight();
    let e = l.act(&l.alice, Verb::Buy, "rerolls", &["20"]);
    let a = &e.actions[0];
    let stored = serde_json::to_string(&a.warning_parts).unwrap();
    assert!(stored.contains("league.json#draft/rerolls/max"), "{stored}");
    assert!(
        stored.contains("teams.json#teams/bretonnian/reroll_cost"),
        "{stored}"
    );
    assert!(
        !stored.contains("(max 8)"),
        "the value is not stored: {stored}"
    );
    let built = a.warnings.clone();
    assert!(
        built.iter().any(|w| w.ends_with("re-rolls (max 8)")),
        "{built:?}"
    );
    assert!(
        built
            .iter()
            .any(|w| w.ends_with("20 re-roll(s) costs 1,200k")),
        "{built:?}"
    );
    let chain = l.cup.chain().unwrap().to_owned();
    let loaded = event::find(&l.db, &chain, &e.id).unwrap();
    assert_eq!(loaded.actions[0].warnings, built);
    assert_eq!(loaded.warnings().count(), 2);
}

/// EVENT-011: A commissioner granting a skill outside a player's access categories is recorded with
/// the commissioner as owner, the rule it overrides and a reason.
#[test]
fn req_event_011_out_of_access_grant_names_owner_rule_and_reason() {
    let l = league_on(ERRATA, None);
    l.knight();
    let claws = l.act(&l.bob, Verb::Add, &p("skills.claws"), &[]);
    assert_eq!(claws.reason.as_deref(), Some("test"));
    let action = &claws.actions[0];
    assert_eq!(action.owner.kind(), "commissioner");
    let grant = &action.changes[0].value;
    assert_eq!(grant["skill"], "claws");
    assert_eq!(
        grant["overrides"],
        "teams.json#teams/bretonnian/positionals/grail_knight/secondary"
    );
    let text = action.summary();
    assert!(text.contains("outside the positional's access"), "{text}");

    // A grant inside the access lists overrides no access rule.
    let tackle = l.act(&l.bob, Verb::Add, &p("skills.tackle"), &[]);
    assert!(
        tackle.actions[0].changes[0]
            .value
            .get("overrides")
            .is_none()
    );

    // Without a reason the override is refused.
    let args = Args::default();
    let err = team::act(&l.db, &l.bob, &l.cup, Verb::Add, &p("skills.horns"), &args);
    assert!(matches!(err, Err(Error::Invalid(_))), "{err:?}");
}
