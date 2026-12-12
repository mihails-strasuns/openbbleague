//! Multi-party events in the event core (G4): required signers, pending status,
//! locks, completion by signature, and corrections of pending events.

mod common;

use bbgit_core::event::{self, Status, Workspace, owner_user};
use bbgit_core::team::{self, Args, Verb};
use bbgit_core::{ActionVerb, EventKind};
use bbgit_core::{Actor, Db, Error, Role, league, user};
use serde_json::json;

struct L {
    db: Db,
    bob: Actor,
    alice: Actor,
    kate: Actor,
}

fn setup() -> L {
    let (db, admin) = common::site();
    user::create(&db, &admin, "kate", "Kate").unwrap();
    let cup = league::create(&db, &admin, "cup", "Cup", common::ERRATA, "bob").unwrap();
    let bob = league::actor(&db, &cup, user::get(&db, "bob").unwrap(), None).unwrap();
    for c in ["alice", "kate"] {
        league::add_member(&db, &bob, &cup, c, Role::Coach).unwrap();
    }
    let alice = league::actor(&db, &cup, user::get(&db, "alice").unwrap(), None).unwrap();
    let kate = league::actor(&db, &cup, user::get(&db, "kate").unwrap(), None).unwrap();
    team::create(&db, &alice, &cup, "Reavers", "bretonnian", None, None).unwrap();
    team::create(&db, &kate, &cup, "Dwarfs", "dwarf", None, None).unwrap();
    L {
        db,
        bob,
        alice,
        kate,
    }
}

impl L {
    fn league(&self) -> league::League {
        league::get(&self.db, "cup").unwrap()
    }
    fn chain(&self) -> String {
        self.league().chain().unwrap().to_owned()
    }
    fn team(&self, name: &str) -> String {
        team::list(&self.db, &self.league(), None)
            .unwrap()
            .into_iter()
            .find(|t| t.name == name)
            .unwrap()
            .id
            .into_string()
    }
    fn act(
        &self,
        who: &Actor,
        verb: Verb,
        path: &str,
        values: &[&str],
    ) -> bbgit_core::Result<event::Event> {
        let args = Args {
            values: values.iter().map(|s| s.to_string()).collect(),
            reason: (who.role == Role::Commissioner).then(|| "test".to_owned()),
            ..Args::default()
        };
        team::act(&self.db, who, &self.league(), verb, path, &args)
    }
    /// A two-party event by alice: +50k to both treasuries, to be signed by kate too.
    fn shared(&self) -> event::Event {
        let reavers = self.team("Reavers");
        let dwarfs = self.team("Dwarfs");
        let mut ws = Workspace::begin(&self.db, &self.chain()).unwrap();
        let signers = [&self.alice, &self.kate]
            .iter()
            .map(|a| a.user.object_id.clone().unwrap())
            .collect();
        ws.require_signers(signers);
        ws.action(
            ActionVerb::Add,
            Some(&reavers),
            "treasury",
            "prize",
            json!({}),
            owner_user(&self.alice).unwrap(),
        );
        ws.add(&reavers, "treasury", 50_000).unwrap();
        ws.add(&dwarfs, "treasury", 50_000).unwrap();
        ws.commit(EventKind::TeamBatch, &self.alice, None, json!([]))
            .unwrap()
    }
}

fn locked(r: bbgit_core::Result<event::Event>, e: &event::Event) {
    match r {
        Err(Error::Conflict(m)) => assert!(m.contains(&e.id[..8]) && m.contains("locked"), "{m}"),
        other => panic!("expected a lock refusal, got {other:?}"),
    }
}

#[test]
fn a_two_party_event_is_pending_and_locks_what_it_changed() {
    let l = setup();
    let e = l.shared();
    let Status::Pending { missing } = event::status(&l.db, &e).unwrap() else {
        panic!("pending")
    };
    assert_eq!(missing, vec![l.kate.user.object_id.clone().unwrap()]);
    assert_eq!(event::locks(&l.db, &l.chain()).unwrap().len(), 2);
    // Both treasuries are locked, for coaches and the commissioner alike.
    locked(
        l.act(&l.alice, Verb::Buy, "hire.grail_knight", &["Gawain"]),
        &e,
    );
    locked(l.act(&l.kate, Verb::Buy, "rerolls", &[]), &e);
    locked(l.act(&l.bob, Verb::Add, "Reavers.treasury", &["10k"]), &e);
    // What it did not change stays open.
    l.act(&l.alice, Verb::Set, "Reavers.name", &["Knights"])
        .unwrap();
    // Signing appends no event and completes it.
    let head = event::head(&l.db, &l.chain()).unwrap();
    let signed = event::sign(&l.db, &l.kate, &l.chain(), &e.id).unwrap();
    assert!(signed.completed);
    assert_eq!(event::head(&l.db, &l.chain()).unwrap(), head);
    // Until a layer records the completion, the chain does not cover it.
    let err = event::verify(&l.db, &l.chain()).unwrap_err();
    assert!(err.to_string().contains("record its completion"), "{err}");
    let mut ws = Workspace::begin(&l.db, &l.chain()).unwrap();
    ws.action(
        ActionVerb::Set,
        None,
        "",
        "prize",
        json!({ "completes": event::completion(&l.db, &e).unwrap() }),
        owner_user(&l.bob).unwrap(),
    );
    ws.commit(EventKind::TeamBatch, &l.bob, None, json!([]))
        .unwrap();
    assert_eq!(event::status(&l.db, &e).unwrap(), Status::Complete);
    assert!(event::locks(&l.db, &l.chain()).unwrap().is_empty());
    l.act(
        &l.alice,
        Verb::Buy,
        "Knights.hire.grail_knight",
        &["Gawain"],
    )
    .unwrap();
    let sigs = event::signatures(&l.db, &e.id).unwrap();
    assert_eq!(sigs.len(), 2);
    assert!(sigs.iter().all(|s| s.valid));
    event::verify(&l.db, &l.chain()).unwrap();
}

#[test]
fn only_a_missing_signer_or_a_commissioner_signs() {
    let l = setup();
    let e = l.shared();
    let err = event::sign(&l.db, &l.alice, &l.chain(), &e.id).unwrap_err();
    assert!(matches!(err, Error::Conflict(_)), "{err}");
    // A commissioner's signature completes it as recorded.
    assert!(
        event::sign(&l.db, &l.bob, &l.chain(), &e.id)
            .unwrap()
            .completed
    );
    let err = event::sign(&l.db, &l.kate, &l.chain(), &e.id).unwrap_err();
    assert!(err.to_string().contains("complete already"), "{err}");
}

#[test]
fn a_pending_event_is_corrected_whole_and_releases_its_locks() {
    let l = setup();
    let e = l.shared();
    let err = team::correct(
        &l.db,
        &l.bob,
        &l.league(),
        &format!("e:{}/1", e.id),
        "no",
        None,
    )
    .unwrap_err();
    assert!(err.to_string().contains("correct the whole event"), "{err}");
    team::correct(
        &l.db,
        &l.bob,
        &l.league(),
        &format!("e:{}", e.id),
        "no prize",
        None,
    )
    .unwrap();
    assert!(matches!(
        event::status(&l.db, &e).unwrap(),
        Status::Corrected { .. }
    ));
    assert!(event::locks(&l.db, &l.chain()).unwrap().is_empty());
    let err = event::sign(&l.db, &l.kate, &l.chain(), &e.id).unwrap_err();
    assert!(err.to_string().contains("corrected"), "{err}");
    l.act(&l.kate, Verb::Buy, "rerolls", &[]).unwrap();
    event::verify(&l.db, &l.chain()).unwrap();
}

#[test]
fn the_server_account_is_nobodys_to_act_as() {
    let l = setup();
    let server = user::server(&l.db).unwrap();
    assert!(server.is_system);
    assert_eq!(user::server(&l.db).unwrap().id, server.id, "created once");
    assert!(!user::list(&l.db).unwrap().iter().any(|u| u.is_system));
    let err = league::actor(&l.db, &l.league(), server.clone(), None).unwrap_err();
    assert!(matches!(err, Error::PermissionDenied(_)), "{err}");
    let err = league::resolve_actor(&l.db, None, Some(user::SERVER_HANDLE), None).unwrap_err();
    assert!(matches!(err, Error::PermissionDenied(_)), "{err}");
}

#[test]
fn a_merge_waits_for_pending_events() {
    let l = setup();
    l.shared();
    let err = bbgit_core::merge::merge(
        &l.db,
        &l.bob,
        &l.league(),
        &bbgit_core::merge::Target {
            ruleset_version: Some(common::BASE.into()),
            preset: None,
        },
        bbgit_core::merge::Mode::Retro,
        None,
    )
    .unwrap_err();
    assert!(err.to_string().contains("pending"), "{err}");
}

#[test]
fn events_committed_in_one_transaction_land_together() {
    let l = setup();
    let chain = l.chain();
    let reavers = l.team("Reavers");
    let head = event::head(&l.db, &chain).unwrap();
    let r: bbgit_core::Result<()> = l.db.transaction(|| {
        let mut ws = Workspace::begin(&l.db, &chain)?;
        ws.action(
            ActionVerb::Add,
            Some(&reavers),
            "treasury",
            "x",
            json!({}),
            owner_user(&l.bob)?,
        );
        ws.add(&reavers, "treasury", 1)?;
        ws.commit(EventKind::TeamBatch, &l.bob, Some("t"), json!([]))?;
        Err(Error::Invalid("the second layer fails".into()))
    });
    assert!(r.is_err());
    assert_eq!(
        event::head(&l.db, &chain).unwrap(),
        head,
        "the first was rolled back"
    );
    l.db.transaction(|| {
        for _ in 0..2 {
            let mut ws = Workspace::begin(&l.db, &chain)?;
            ws.action(
                ActionVerb::Add,
                Some(&reavers),
                "treasury",
                "x",
                json!({}),
                owner_user(&l.bob)?,
            );
            ws.add(&reavers, "treasury", 1)?;
            ws.commit(EventKind::TeamBatch, &l.bob, Some("t"), json!([]))?;
        }
        Ok(())
    })
    .unwrap();
    assert_eq!(event::head(&l.db, &chain).unwrap(), head.map(|h| h + 2));
    event::verify(&l.db, &chain).unwrap();
}
