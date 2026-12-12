mod common;

use bbgit_core::league;
use bbgit_core::user;
use bbgit_core::{Actor, Error, Role};
use common::*;

#[test]
fn league_needs_an_existing_commissioner_and_ruleset() {
    let (db, admin) = site();
    let err = league::create(&db, &admin, "cup", "Cup", ERRATA, "nobody").unwrap_err();
    assert!(matches!(err, Error::NotFound(_)), "{err}");
    let err = league::create(&db, &admin, "cup", "Cup", "bb1987", "bob").unwrap_err();
    assert!(matches!(err, Error::NotFound(_)), "{err}");
    let cup = league::create(&db, &admin, "cup", "Cup", ERRATA, "bob").unwrap();
    let members = league::members(&db, cup.id).unwrap();
    assert_eq!(members.len(), 1);
    assert_eq!(
        (members[0].user.handle.as_str(), members[0].role),
        ("bob", Role::Commissioner)
    );
    // Creating a league does not create accounts.
    assert_eq!(user::list(&db).unwrap().len(), 3);
}

#[test]
fn only_site_admin_creates_leagues() {
    let (db, _) = site();
    let bob = Actor::site_user(user::get(&db, "bob").unwrap());
    let err = league::create(&db, &bob, "cup", "Cup", ERRATA, "bob").unwrap_err();
    assert!(matches!(err, Error::PermissionDenied(_)), "{err}");
}

#[test]
fn coach_cannot_add_members() {
    let (db, admin) = site();
    let cup = league::create(&db, &admin, "cup", "Cup", ERRATA, "bob").unwrap();
    let bob = league::actor(&db, &cup, user::get(&db, "bob").unwrap(), None).unwrap();
    league::add_member(&db, &bob, &cup, "alice", Role::Coach).unwrap();
    let alice = league::actor(&db, &cup, user::get(&db, "alice").unwrap(), None).unwrap();
    assert_eq!(alice.role, Role::Coach);
    let err = league::add_member(&db, &alice, &cup, "admin", Role::Coach).unwrap_err();
    assert!(matches!(err, Error::PermissionDenied(_)), "{err}");
}

#[test]
fn one_user_holds_different_roles_in_two_leagues() {
    let (db, admin) = site();
    let cup = league::create(&db, &admin, "cup", "Cup", ERRATA, "bob").unwrap();
    let ladder = league::create(&db, &admin, "ladder", "Ladder", BASE, "alice").unwrap();
    let alice_in_ladder =
        league::actor(&db, &ladder, user::get(&db, "alice").unwrap(), None).unwrap();
    league::add_member(&db, &alice_in_ladder, &ladder, "bob", Role::Coach).unwrap();
    let bob = user::get(&db, "bob").unwrap();
    assert_eq!(
        league::roles_of(&db, cup.id, bob.id).unwrap(),
        [Role::Commissioner]
    );
    assert_eq!(
        league::roles_of(&db, ladder.id, bob.id).unwrap(),
        [Role::Coach]
    );
    assert_eq!(
        league::memberships_of(&db, bob.id).unwrap(),
        [
            ("cup".into(), Role::Commissioner),
            ("ladder".into(), Role::Coach)
        ]
    );
}

#[test]
fn last_commissioner_cannot_be_removed() {
    let (db, admin) = site();
    let cup = league::create(&db, &admin, "cup", "Cup", ERRATA, "bob").unwrap();
    let bob = league::actor(&db, &cup, user::get(&db, "bob").unwrap(), None).unwrap();
    let err = league::remove_member(&db, &bob, &cup, "bob", None).unwrap_err();
    assert!(matches!(err, Error::Conflict(_)), "{err}");
    league::add_member(&db, &bob, &cup, "alice", Role::Commissioner).unwrap();
    assert_eq!(
        league::remove_member(&db, &bob, &cup, "bob", None).unwrap(),
        [Role::Commissioner]
    );
}

#[test]
fn both_roles_default_to_coach_and_coach_cannot_add_members() {
    let (db, admin) = site();
    let cup = league::create(&db, &admin, "cup", "Cup", ERRATA, "bob").unwrap();
    let as_commissioner = league::actor(&db, &cup, user::get(&db, "bob").unwrap(), None).unwrap();
    league::add_member(&db, &as_commissioner, &cup, "bob", Role::Coach).unwrap();

    let bob = user::get(&db, "bob").unwrap();
    let default = league::actor(&db, &cup, bob.clone(), None).unwrap();
    assert_eq!(default.role, Role::Coach);
    let err = league::add_member(&db, &default, &cup, "alice", Role::Coach).unwrap_err();
    assert!(err.to_string().contains("role commissioner"), "{err}");

    let explicit = league::actor(&db, &cup, bob, Some(Role::Commissioner)).unwrap();
    league::add_member(&db, &explicit, &cup, "alice", Role::Coach).unwrap();
}

#[test]
fn roles_must_be_held_to_be_assumed() {
    let (db, admin) = site();
    let cup = league::create(&db, &admin, "cup", "Cup", ERRATA, "bob").unwrap();
    let alice = user::get(&db, "alice").unwrap();
    assert_eq!(
        league::actor(&db, &cup, alice.clone(), None).unwrap().role,
        Role::Observer
    );
    let err = league::actor(&db, &cup, alice, Some(Role::Commissioner)).unwrap_err();
    assert!(matches!(err, Error::PermissionDenied(_)), "{err}");
}

#[test]
fn a_user_renames_themselves_through_an_event() {
    let w = world::World::new();
    let alice = Actor::site_user(user::get(&w.db, "alice").unwrap());
    let e = user::set(&w.db, &alice, "alice.name", "Alice K.").unwrap();
    assert_eq!(e.kind.as_str(), "user.set");
    assert_eq!(user::get(&w.db, "alice").unwrap().display_name, "Alice K.");
    user::set(&w.db, &w.admin, "kate.name", "Kate by admin").unwrap();
    assert_eq!(
        user::get(&w.db, "kate").unwrap().display_name,
        "Kate by admin"
    );
}

#[test]
fn user_set_refusals() {
    let w = world::World::new();
    let as_user = |h: &str| Actor::site_user(user::get(&w.db, h).unwrap());
    let (kate, bob, alice) = (as_user("kate"), as_user("bob"), as_user("alice"));
    let refused = |actor: &Actor, path: &str, value: &str| {
        w.refused(|w| user::set(&w.db, actor, path, value));
    };
    refused(&kate, "alice.name", "Hacked");
    // A commissioner is not the site admin.
    refused(&bob, "alice.name", "Hacked");
    refused(&w.admin, "nobody.name", "X");
    refused(&alice, "alice.colour", "blue");
    refused(&alice, "alice..name", "X");
}

#[test]
fn names_may_be_any_text_but_not_padded() {
    let w = world::World::new();
    user::create(&w.db, &w.admin, "Big Mike", "Mike").unwrap();
    league::create(
        &w.db,
        &w.admin,
        "Old World Cup",
        "Old World Cup",
        ERRATA,
        "Big Mike",
    )
    .unwrap();
    let cup = league::get(&w.db, "Old World Cup").unwrap();
    let members = league::members(&w.db, cup.id).unwrap();
    assert_eq!(members[0].user.handle.to_string(), "Big Mike");
    let err = w
        .refused(|w| user::create(&w.db, &w.admin, " padded", "x"))
        .to_string();
    assert!(err.contains("whitespace"), "{err}");
}

#[test]
fn a_league_never_creates_accounts() {
    let w = world::World::new();
    let err = w
        .refused(|w| league::add_member(&w.db, &w.actor("bob"), &w.league(), "nobody", Role::Coach))
        .to_string();
    assert!(err.contains("user 'nobody' not found"), "{err}");
    let err = w
        .refused(|w| league::create(&w.db, &w.admin, "x", "x", ERRATA, "nobody"))
        .to_string();
    assert!(err.contains("not found"), "{err}");
}
