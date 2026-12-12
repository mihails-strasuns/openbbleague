//! A batch: several team steps recorded as one event, all or nothing.

mod common;

use bbgit_core::team::{self, Step, Verb};
use common::world::{World, vals};

fn new(name: &str, roster: &str) -> Step {
    Step::New {
        name: name.into(),
        roster: roster.into(),
        coach: None,
        choice: None,
    }
}

fn buy(path: &str, values: &[&str]) -> Step {
    Step::Verb(Verb::Buy, path.into(), vals(values))
}

#[test]
fn a_batch_records_one_event_with_every_step_as_an_action() {
    let w = World::new();
    let before = w.events().len();
    let steps = [
        new("Reavers", "bretonnian"),
        buy("hire.grail_knight", &["Sir Gawain"]),
        buy("staff.apothecary", &[]),
    ];
    let e = team::batch(
        &w.db,
        &w.actor("alice"),
        &w.league(),
        &steps,
        Some("draft night"),
    )
    .unwrap();
    assert_eq!(e.kind.as_str(), "team.batch");
    assert_eq!(e.actions.len(), 3);
    assert_eq!(e.reason.as_deref(), Some("draft night"));
    assert_eq!(w.events().len(), before + 1);
    // Steps see what earlier steps of the same event made: the team, then its player.
    w.player("Reavers", "Sir Gawain");
    assert_eq!(w.value("Reavers.treasury"), "850k");
}

#[test]
fn a_batch_with_a_failing_step_records_nothing() {
    let w = World::new().with_teams();
    let steps = [
        buy("hire.grail_knight", &["Sir Lancelot"]),
        buy("hire.nonsense", &["X"]),
    ];
    let alice = w.actor("alice");
    let err = w.refused(|w| team::batch(&w.db, &alice, &w.league(), &steps, None));
    assert!(err.to_string().contains("step 2:"), "{err}");
}

#[test]
fn a_batch_reason_covers_commissioner_overrides() {
    let w = World::new().with_teams();
    let steps = [
        Step::Verb(Verb::Add, "Reavers.treasury".into(), vals(&["20k"])),
        Step::Verb(Verb::Add, "Grudgebearers.treasury".into(), vals(&["20k"])),
    ];
    let bob = w.actor("bob");
    // A commissioner override needs a reason; the batch's reason supplies it.
    w.refused(|w| team::batch(&w.db, &bob, &w.league(), &steps, None));
    team::batch(&w.db, &bob, &w.league(), &steps, Some("prize money")).unwrap();
    assert_eq!(w.value("Reavers.treasury"), "920k");
    assert_eq!(w.value("Grudgebearers.treasury"), "920k");
}
