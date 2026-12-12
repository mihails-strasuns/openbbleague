//! Server rolls for advancements (G4): the server rolls in a layer of its own that
//! changes no value, and the coach's next layer settles the whole advancement.

mod common;

use bbgit_core::EventKind;
use bbgit_core::dice::{Scripted, SeededDice};
use bbgit_core::event::{self, Event};
use bbgit_core::team::{self, Args, Shown, Verb};
use bbgit_core::{Actor, Db, Error, Role, league, user};

const GAWAIN: &str = "Reavers.'Sir Gawain'";

struct L {
    db: Db,
    cup: league::League,
    bob: Actor,
    alice: Actor,
}

fn setup() -> L {
    let (db, admin) = common::site();
    let cup = league::create(&db, &admin, "cup", "Cup", common::ERRATA, "bob").unwrap();
    let bob = league::actor(&db, &cup, user::get(&db, "bob").unwrap(), None).unwrap();
    league::add_member(&db, &bob, &cup, "alice", Role::Coach).unwrap();
    let alice = league::actor(&db, &cup, user::get(&db, "alice").unwrap(), None).unwrap();
    team::create(&db, &alice, &cup, "Reavers", "bretonnian", None, None).unwrap();
    let l = L {
        db,
        cup,
        bob,
        alice,
    };
    l.act(
        &l.alice,
        Verb::Buy,
        "hire.grail_knight",
        &["Sir Gawain"],
        None,
    )
    .unwrap();
    l.act(&l.bob, Verb::Add, &format!("{GAWAIN}.spp"), &["40"], None)
        .unwrap();
    l
}

impl L {
    fn act(
        &self,
        who: &Actor,
        verb: Verb,
        path: &str,
        values: &[&str],
        roll: Option<&str>,
    ) -> bbgit_core::Result<Event> {
        let args = Args {
            values: values.iter().map(|s| s.to_string()).collect(),
            roll: roll.map(str::to_owned),
            reason: (who.role == Role::Commissioner).then(|| "test".to_owned()),
            ..Args::default()
        };
        team::act(&self.db, who, &self.cup, verb, path, &args)
    }

    fn buy(&self, field: &str) -> bbgit_core::Result<Event> {
        self.act(
            &self.alice,
            Verb::Buy,
            &format!("{GAWAIN}.{field}"),
            &[],
            None,
        )
    }

    fn roll(&self, kind: &str, category: Option<&str>, dice: &[u32]) -> bbgit_core::Result<Event> {
        team::roll(
            &self.db,
            &self.alice,
            &self.cup,
            GAWAIN,
            kind,
            category,
            &mut Scripted::new(dice),
        )
    }

    fn value(&self, field: &str) -> String {
        match team::show(
            &self.db,
            &self.cup,
            &self.bob,
            &format!("{GAWAIN}.{field}"),
            None,
        )
        .unwrap()
        .0
        {
            Shown::Value(v) => v,
            Shown::Lines(l) => l.join(", "),
            other => panic!("{other:?}"),
        }
    }

    fn gawain(&self) -> serde_json::Value {
        let id = team::list(&self.db, &self.cup, None).unwrap()[0].players[0]
            .id
            .clone();
        event::current_state(&self.db, &id).unwrap()
    }
}

/// EVENT-017: Alice asks for a characteristic advancement for Gawain. The server rolls the D8 in a
/// layer of its own, signed by the server, that changes no value; the roll is a 5, which allows MA
/// or PA. Alice then takes PA in one layer: 14 SPP spent, PA improved and CV +20k together. Until
/// that layer, Gawain's next advancement can only be the one rolled for.
#[test]
fn req_event_017_the_server_rolls_and_the_coach_settles_in_one_layer() {
    let l = setup();
    let (spp, cv, pa) = (l.value("spp"), l.value("cv"), l.value("pa"));
    let rolled = l.roll("characteristic", None, &[5]).unwrap();
    // The server's own layer, signed by the server, owned by the rule, changing no value.
    assert_eq!(rolled.kind, EventKind::TeamRoll);
    assert_eq!(rolled.actor_role, Role::Server);
    let server = user::server(&l.db).unwrap();
    assert_eq!(rolled.actor_user, server.object_id.clone().unwrap());
    let sigs = event::signatures(&l.db, &rolled.id).unwrap();
    assert_eq!(sigs.len(), 1);
    assert!(sigs[0].valid && sigs[0].user == rolled.actor_user);
    let a = &rolled.actions[0];
    assert_eq!(a.owner.rule().unwrap(), "characteristic_improvement");
    assert_eq!(a.owner.inputs()["roll"], serde_json::json!([5]));
    assert_eq!(
        a.inputs["requested_by"],
        l.alice.user.object_id.as_deref().unwrap()
    );
    assert!(
        rolled.actions[0].summary().contains("D8 5: MA or PA"),
        "{}",
        rolled.actions[0].summary()
    );
    assert!(a.changes.iter().all(|c| c.field == "rolls"));
    assert_eq!(
        (l.value("spp"), l.value("cv"), l.value("pa")),
        (spp, cv.clone(), pa.clone())
    );
    // Until it is taken, the next advancement can only be the one rolled for.
    let other_kind = Args {
        kind: Some("chosen_primary".into()),
        ..Args::default()
    };
    let err = team::act(
        &l.db,
        &l.alice,
        &l.cup,
        Verb::Buy,
        &format!("{GAWAIN}.skills.dodge"),
        &other_kind,
    )
    .unwrap_err();
    assert!(matches!(err, Error::Conflict(_)), "{err}");
    assert!(err.to_string().contains("characteristic"), "{err}");
    // One layer by Alice settles everything.
    let took = l.buy("pa").unwrap();
    assert_eq!(took.actor_role, Role::Coach);
    assert_eq!(l.value("spp"), "26", "40 - 14");
    assert_eq!(l.value("cv"), "120k", "100k + 20k");
    assert_ne!(l.value("pa"), pa);
    let g = l.gawain();
    assert!(team::unused_roll(&g).is_none());
    let adv = &g["advancements"][0];
    assert_eq!(adv["roll"], 5);
    assert_eq!(adv["stat"], "pa");
    event::verify(&l.db, l.cup.chain().unwrap()).unwrap();
}

#[test]
fn a_roll_allowing_something_else_warns_when_taken() {
    let l = setup();
    l.roll("characteristic", None, &[5]).unwrap();
    let took = l.buy("st").unwrap();
    assert!(
        took.warnings().any(|w| w.contains("allows MA/PA, not ST")),
        "{:?}",
        took.warnings().collect::<Vec<_>>()
    );
}

#[test]
fn a_random_primary_roll_gives_two_skills_to_pick_from() {
    let l = setup();
    // Grail Knights have General as a primary category: 4,4 is Tackle, 1,1 is Block.
    let err = l.roll("random_primary", None, &[]).unwrap_err();
    assert!(err.to_string().contains("--category"), "{err}");
    let err = l.roll("random_primary", Some("passing"), &[]).unwrap_err();
    assert!(err.to_string().contains("not a primary"), "{err}");
    let rolled = l
        .roll("random_primary", Some("general"), &[4, 4, 1, 1])
        .unwrap();
    let text = rolled.actions[0].summary().to_owned();
    assert!(text.contains("Tackle or Block"), "{text}");
    let took = l.buy("skills.tackle").unwrap();
    assert!(
        took.warnings().next().is_none(),
        "{:?}",
        took.warnings().collect::<Vec<_>>()
    );
    assert!(l.value("skills").contains("Tackle"));
    assert_eq!(l.value("spp"), "37", "random primary costs 3");
}

/// Also checks EVENT-018; the statement is on `req_event_018_a_result_is_signed_and_submitted_once`.
#[test]
fn req_event_018_a_roll_is_made_once() {
    let l = setup();
    let first = l.roll("characteristic", None, &[5]).unwrap();
    let err = l.roll("characteristic", None, &[8]).unwrap_err();
    assert!(
        matches!(err, Error::Conflict(_)) && err.to_string().contains("already"),
        "{err}"
    );
    // Dice cannot be given over the server's roll either.
    let err = l
        .act(&l.bob, Verb::Buy, &format!("{GAWAIN}.st"), &[], Some("8"))
        .unwrap_err();
    assert!(
        err.to_string()
            .contains("rolled for this advancement already"),
        "{err}"
    );
    // Only the commissioner undoes it, by correcting the server's layer.
    let err = team::correct(
        &l.db,
        &l.alice,
        &l.cup,
        &format!("e:{}", first.id),
        "bad",
        None,
    )
    .unwrap_err();
    assert!(matches!(err, Error::PermissionDenied(_)), "{err}");
    team::correct(
        &l.db,
        &l.bob,
        &l.cup,
        &format!("e:{}", first.id),
        "wrong player",
        None,
    )
    .unwrap();
    assert!(team::unused_roll(&l.gawain()).is_none());
    l.roll("characteristic", None, &[8]).unwrap();
    l.buy("st").unwrap();
    // Once taken, the next advancement may be rolled for again.
    l.roll("characteristic", None, &[7]).unwrap();
}

/// EVENT-019: A coach cannot enter dice the server rolls. Giving a roll for a random advancement is
/// refused for a coach and accepted from the commissioner as an override with a reason.
#[test]
fn req_event_019_coaches_never_enter_server_dice() {
    let l = setup();
    let st = format!("{GAWAIN}.st");
    let err = l.act(&l.alice, Verb::Buy, &st, &[], Some("7")).unwrap_err();
    assert!(matches!(err, Error::PermissionDenied(_)), "{err}");
    assert!(err.to_string().contains("team roll"), "{err}");
    let err = l.act(&l.alice, Verb::Buy, &st, &[], None).unwrap_err();
    assert!(err.to_string().contains("ask the server to roll"), "{err}");
    let skill = format!("{GAWAIN}.skills.tackle");
    let args = Args {
        kind: Some("random_primary".into()),
        roll: Some("4,4".into()),
        ..Args::default()
    };
    let err = team::act(&l.db, &l.alice, &l.cup, Verb::Buy, &skill, &args).unwrap_err();
    assert!(matches!(err, Error::PermissionDenied(_)), "{err}");
    // A commissioner may, as an override with a reason.
    let no_reason = Args {
        roll: Some("7".into()),
        ..Args::default()
    };
    let err = team::act(&l.db, &l.bob, &l.cup, Verb::Buy, &st, &no_reason).unwrap_err();
    assert!(err.to_string().contains("--reason"), "{err}");
    let e = l.act(&l.bob, Verb::Buy, &st, &[], Some("7")).unwrap();
    assert_eq!(e.actions[0].owner.kind(), "commissioner");
    assert_eq!(e.reason.as_deref(), Some("test"));
    assert_eq!(l.value("cv"), "160k");
}

/// EVENT-020: The server's dice come from a source the library is given. With a fixed seed the same
/// commands give the same rolls, so every procedure is testable without chance.
#[test]
fn req_event_020_seeded_dice_repeat() {
    let rolls = |seed: &str| {
        let l = setup();
        let mut out = Vec::new();
        let mut dice = SeededDice::new(seed);
        for _ in 0..3 {
            let e = team::roll(
                &l.db,
                &l.alice,
                &l.cup,
                GAWAIN,
                "characteristic",
                None,
                &mut dice,
            )
            .unwrap();
            out.push(e.actions[0].owner.inputs()["roll"].clone());
            let options = team::roll_options(
                &team::rules_at(&l.db, &l.cup, &team::snapshot(&l.db, &l.cup, None).unwrap())
                    .unwrap(),
                team::unused_roll(&l.gawain()).unwrap(),
            );
            l.buy(&options[0]).unwrap();
        }
        out
    };
    assert_eq!(rolls("season-1"), rolls("season-1"));
    assert_ne!(rolls("season-1"), rolls("season-2"));
}

#[test]
fn an_unused_roll_blocks_ready() {
    let l = setup();
    l.roll("characteristic", None, &[5]).unwrap();
    let err = team::ready(
        &l.db,
        &l.alice,
        &l.cup,
        Some("Reavers"),
        &mut bbgit_core::dice::Scripted::new(&[]),
    )
    .unwrap_err();
    assert!(err.to_string().contains("unused advancement roll"), "{err}");
    l.buy("ma").unwrap();
    team::ready(
        &l.db,
        &l.alice,
        &l.cup,
        Some("Reavers"),
        &mut bbgit_core::dice::Scripted::new(&[]),
    )
    .unwrap();
}
