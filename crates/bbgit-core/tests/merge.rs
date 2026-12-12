//! Merging another ruleset or preset version into a league (G1, G8).

mod common;

use std::path::Path;

use bbgit_core::event::{self, Op};
use bbgit_core::merge::{self, Mode, Target};
use bbgit_core::team::{self, Args, History, Shown, Verb};
use bbgit_core::{ActionVerb, EventKind};
use bbgit_core::{Actor, Db, Error, Role, league, ruleset, user};
use common::{BASE, ERRATA};
use serde_json::{Value, json};

struct L {
    db: Db,
    slug: String,
    bob: Actor,
    alice: Actor,
    _dir: Option<tempfile::TempDir>,
}

fn site_with(dir: Option<tempfile::TempDir>) -> (Db, Actor, Option<tempfile::TempDir>) {
    let db = Db::open_in_memory().unwrap();
    let rules = dir
        .as_ref()
        .map(|d| d.path().to_path_buf())
        .unwrap_or_else(common::rulesets_dir);
    ruleset::import_dir(&db, &rules).unwrap();
    let admin = Actor::site_admin(user::bootstrap_admin(&db, "admin", "Admin").unwrap());
    user::create(&db, &admin, "bob", "Bob").unwrap();
    user::create(&db, &admin, "alice", "Alice").unwrap();
    (db, admin, dir)
}

fn league_in(
    db: &Db,
    admin: &Actor,
    slug: &str,
    version: &str,
    preset: Option<&str>,
) -> (Actor, Actor) {
    let cup = league::create_with_preset(db, admin, slug, slug, version, preset, "bob").unwrap();
    let bob = league::actor(db, &cup, user::get(db, "bob").unwrap(), None).unwrap();
    league::add_member(db, &bob, &cup, "alice", Role::Coach).unwrap();
    let alice = league::actor(db, &cup, user::get(db, "alice").unwrap(), None).unwrap();
    (bob, alice)
}

fn on(version: &str) -> L {
    on_with(version, None, None)
}

fn on_with(version: &str, preset: Option<&str>, dir: Option<tempfile::TempDir>) -> L {
    let (db, admin, dir) = site_with(dir);
    let (bob, alice) = league_in(&db, &admin, "cup", version, preset);
    L {
        db,
        slug: "cup".into(),
        bob,
        alice,
        _dir: dir,
    }
}

impl L {
    fn league(&self) -> league::League {
        league::get(&self.db, &self.slug).unwrap()
    }

    fn chain(&self) -> String {
        self.league().chain().unwrap().to_owned()
    }

    fn act(&self, who: &Actor, verb: Verb, path: &str, values: &[&str]) -> event::Event {
        self.act_roll(who, verb, path, values, None)
    }

    fn act_roll(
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
        team::act(&self.db, who, &self.league(), verb, path, &args)
            .unwrap_or_else(|e| panic!("{verb:?} {path}: {e}"))
    }

    fn team(&self, name: &str, roster: &str) {
        team::create(
            &self.db,
            &self.alice,
            &self.league(),
            name,
            roster,
            None,
            None,
        )
        .unwrap();
    }

    fn value(&self, path: &str) -> String {
        self.value_at(path, None)
    }

    fn value_at(&self, path: &str, at: Option<&str>) -> String {
        match team::show(&self.db, &self.league(), &self.bob, path, at)
            .unwrap()
            .0
        {
            Shown::Value(v) => v,
            Shown::Lines(lines) => lines.join(", "),
            other => panic!("{path}: {other:?}"),
        }
    }

    fn merge(&self, to: &str, mode: Mode) -> event::Event {
        self.merge_target(
            Target {
                ruleset_version: Some(to.into()),
                preset: None,
            },
            mode,
        )
    }

    fn merge_target(&self, target: Target, mode: Mode) -> event::Event {
        merge::merge(
            &self.db,
            &self.bob,
            &self.league(),
            &target,
            mode,
            Some("errata"),
        )
        .unwrap_or_else(|e| panic!("merge: {e}"))
    }

    fn head(&self) -> i64 {
        event::head(&self.db, &self.chain()).unwrap().unwrap()
    }

    /// Every team by name: treasury, TV, and each player by name with what a coach sees.
    fn picture(&self) -> Value {
        let mut out = serde_json::Map::new();
        for t in team::list(&self.db, &self.league(), None).unwrap() {
            let players: serde_json::Map<String, Value> = t
                .players
                .iter()
                .map(|p| {
                    (
                        p.name.clone(),
                        json!({
                            "status": p.status, "fee": p.fee, "cv": p.cv, "tv": p.tv,
                            "spp": p.spp, "stats": p.stats, "skills": p.skills,
                            "injuries": p.injuries.iter()
                                .map(|i| (i["injury"].clone(), i["change"].clone()))
                                .collect::<Vec<_>>(),
                        }),
                    )
                })
                .collect();
            out.insert(
                t.name.clone(),
                json!({ "treasury": t.treasury, "tv": t.tv, "rerolls": t.rerolls,
                        "staff": t.staff, "players": players }),
            );
        }
        Value::Object(out)
    }

    /// The cache rebuilt from the layers matches (EVENT-001), and every signature holds.
    fn verified(&self) {
        let chain = self.chain();
        event::verify(&self.db, &chain).unwrap();
        league::get(&self.db, &self.slug).unwrap();
    }
}

fn revalue_of<'a>(e: &'a event::Event, id: &str) -> &'a event::Action {
    e.actions
        .iter()
        .find(|a| a.verb == ActionVerb::Revalue && a.target_object.as_deref() == Some(id))
        .unwrap_or_else(|| panic!("no revalue of @{id} in {:#?}", e.actions))
}

fn player_id(l: &L, team_name: &str, player: &str) -> String {
    team::list(&l.db, &l.league(), None)
        .unwrap()
        .into_iter()
        .find(|t| t.name == team_name)
        .unwrap()
        .players
        .into_iter()
        .find(|p| p.name == player)
        .unwrap()
        .id
        .into_string()
}

fn team_id(l: &L, team_name: &str) -> String {
    team::list(&l.db, &l.league(), None)
        .unwrap()
        .into_iter()
        .find(|t| t.name == team_name)
        .unwrap()
        .id
        .into_string()
}

/// A Dwarf team with a Deathroller hired at 170k under pre-errata rules.
fn dwarfs(l: &L) -> event::Event {
    l.team("Dwarfs", "dwarf");
    l.act(&l.alice, Verb::Buy, "hire.deathroller", &["Bomber"])
}

// ---------------------------------------------------------------------------------------------
// MODEL-017, MODEL-018, MODEL-019: the Deathroller

/// MODEL-017: Migration is a merge. A Deathroller hired at 170k under pre-errata `bb2025` has a CV
/// of 120k after the league migrates retro-actively to the errata version, and the team's treasury
/// gets the 50k difference back. The migration layer records both changes (CV 170k → 120k, treasury
/// +50k) explicitly, and every view before it still shows 170k and the old treasury.
#[test]
fn req_model_017_retro_merge_records_the_cv_and_the_refund() {
    let l = on(BASE);
    let hire = dwarfs(&l);
    assert_eq!(l.value("Dwarfs.Bomber.cv"), "170k");
    assert_eq!(l.value("Dwarfs.treasury"), "830k");
    let m = l.merge(ERRATA, Mode::Retro);
    assert_eq!(m.kind, EventKind::LeagueMerge);
    assert_eq!(l.value("Dwarfs.Bomber.cv"), "120k");
    assert_eq!(l.value("Dwarfs.treasury"), "880k");
    // Explicitly recorded: the CV move on the player, the treasury change on the team.
    let bomber = revalue_of(&m, &player_id(&l, "Dwarfs", "Bomber"));
    assert_eq!(bomber.inputs["revalued"]["cv"], json!([170_000, 120_000]));
    let team = revalue_of(&m, &team_id(&l, "Dwarfs"));
    assert!(
        team.changes
            .iter()
            .any(|c| c.op == Op::Add && c.field == "treasury" && c.value == json!(50_000)),
        "{:?}",
        team.changes
    );
    assert_eq!(m.actions[0].owner.kind(), "commissioner");
    // Every view before the merge keeps the old values.
    let at = format!("e:{}", hire.id);
    assert_eq!(l.value_at("Dwarfs.Bomber.cv", Some(&at)), "170k");
    assert_eq!(l.value_at("Dwarfs.treasury", Some(&at)), "830k");
    assert_eq!(l.league().ruleset_version_id, ERRATA);
    l.verified();
}

/// MODEL-018: A commissioner overlay applied with the migration can keep that Deathroller at 170k,
/// while a Deathroller hired after the migration costs 120k.
#[test]
fn req_model_018_an_overlay_with_the_merge_keeps_the_old_price() {
    let l = on(BASE);
    dwarfs(&l);
    l.merge(ERRATA, Mode::Retro);
    l.act(&l.bob, Verb::Set, "Dwarfs.Bomber.fee", &["170k"]);
    assert_eq!(l.value("Dwarfs.Bomber.cv"), "170k");
    l.act(&l.alice, Verb::Sell, "players.Bomber", &[]);
    let before = l.value("Dwarfs.treasury");
    l.act(&l.alice, Verb::Buy, "hire.deathroller", &["Crusher"]);
    assert_eq!(l.value("Dwarfs.Crusher.cv"), "120k");
    let money = |s: &str| {
        s.trim_end_matches('k')
            .replace(',', "")
            .parse::<i64>()
            .unwrap()
    };
    assert_eq!(money(&before) - money(&l.value("Dwarfs.treasury")), 120);
}

fn two_rollers(l: &L) {
    l.team("Dwarfs", "dwarf");
    l.act(&l.alice, Verb::Buy, "hire.deathroller", &["Bomber"]);
    // The roster allows one Deathroller; the second is waved through with a warning.
    l.act(&l.alice, Verb::Buy, "hire.deathroller", &["Crusher"]);
    l.act(&l.bob, Verb::Sub, "Dwarfs.Bomber.fee", &["10k"]);
    l.act(&l.bob, Verb::Set, "Dwarfs.Crusher.fee", &["160k"]);
    assert_eq!(l.value("Dwarfs.Bomber.cv"), "160k");
    assert_eq!(l.value("Dwarfs.Crusher.cv"), "160k");
}

/// MODEL-019: A commissioner override records whether it adjusts a value (add or subtract) or
/// replaces it (set), so the migration layer re-evaluates it deterministically. Under pre-errata
/// `bb2025` the commissioner subtracts 10k from one Deathroller's value (170k → 160k) and sets
/// another's to 160k. After the league migrates retro-actively to the errata version (120k base),
/// the first is worth 110k and the second still 160k. After a forward-only migration instead, both
/// stay worth 160k, and the first still records its -10k adjustment.
#[test]
fn req_model_019_adjust_and_pin_in_both_modes() {
    let l = on(BASE);
    two_rollers(&l);
    l.merge(ERRATA, Mode::Retro);
    assert_eq!(l.value("Dwarfs.Bomber.cv"), "110k");
    assert_eq!(l.value("Dwarfs.Crusher.cv"), "160k");

    let l = on(BASE);
    two_rollers(&l);
    l.merge(ERRATA, Mode::Forward);
    assert_eq!(l.value("Dwarfs.Bomber.cv"), "160k");
    assert_eq!(l.value("Dwarfs.Crusher.cv"), "160k");
    let state = event::current_state(&l.db, &player_id(&l, "Dwarfs", "Bomber")).unwrap();
    assert_eq!(
        state["fee"]["add"], -10_000,
        "the adjustment is still an adjustment"
    );
    l.verified();
}

// ---------------------------------------------------------------------------------------------
// MODEL-020, MODEL-021: the two modes

/// Bretonnians with a Grail Knight (95k, ST 3) and a Knight Catcher (85k, no Hit and Run)
/// hired before the errata.
fn bretonnians(l: &L) {
    l.team("Reavers", "bretonnian");
    l.act(&l.alice, Verb::Buy, "hire.grail_knight", &["Gawain"]);
    l.act(
        &l.alice,
        Verb::Buy,
        "hire.bretonnian_knight_catcher",
        &["Lance"],
    );
    assert_eq!(l.value("Reavers.Gawain.st"), "3");
    assert_eq!(l.value("Reavers.treasury"), "820k");
}

/// MODEL-020: A retro-active migration gives the state the league's history gives under the new
/// versions. After it, every object's state equals a replay of the league's events under the new
/// versions (leaving out what earlier migrations changed only to reconcile their rules), and so
/// does every derived value: a Grail Knight hired at 95k leaves 5k less in the treasury, has ST 4
/// and CV 100k; a Bretonnian Knight Catcher hired before the errata gains Hit and Run.
#[test]
fn req_model_020_retro_merge_equals_the_replay() {
    let l = on(BASE);
    bretonnians(&l);
    let before = l.head();
    l.merge(ERRATA, Mode::Retro);
    assert_eq!(
        l.value("Reavers.treasury"),
        "810k",
        "5k more for each knight"
    );
    assert_eq!(l.value("Reavers.Gawain.st"), "4");
    assert_eq!(l.value("Reavers.Gawain.cv"), "100k");
    let skills = l.value("Reavers.Lance.skills");
    assert!(skills.contains("Hit and Run"), "{skills}");
    // Every object equals the replay under the new versions.
    let chain = l.chain();
    let replay = event::states_retro(&l.db, &chain, before, ERRATA, "bb2025-standard@1").unwrap();
    let now = event::states_at(&l.db, &chain, l.head()).unwrap();
    for (id, s) in &replay {
        if id == &chain {
            continue;
        }
        assert_eq!(&now[id], s, "@{id}");
    }
    l.verified();
}

/// MODEL-021: A forward-only migration keeps every existing value. After migrating to the errata
/// version, a Grail Knight hired at 95k keeps fee and CV 95k and ST 3, a Knight Catcher keeps its
/// old skills, the treasury does not move, and the team's TV is unchanged. A Grail Knight hired
/// after the migration costs 100k and has ST 4.
#[test]
fn req_model_021_forward_merge_keeps_every_value() {
    let l = on(BASE);
    bretonnians(&l);
    let before = l.picture();
    let m = l.merge(ERRATA, Mode::Forward);
    assert!(
        m.warnings().next().is_none(),
        "{:?}",
        m.warnings().collect::<Vec<_>>()
    );
    assert_eq!(l.picture(), before);
    assert_eq!(l.value("Reavers.Gawain.st"), "3");
    assert_eq!(l.value("Reavers.Gawain.cv"), "95k");
    // New purchases follow the new rules.
    l.act(&l.alice, Verb::Buy, "hire.grail_knight", &["Percival"]);
    assert_eq!(l.value("Reavers.treasury"), "720k");
    assert_eq!(l.value("Reavers.Percival.st"), "4");
    assert_eq!(l.value("Reavers.Percival.cv"), "100k");
    // Selling a kept player refunds what it is worth (100% while drafting).
    l.act(&l.alice, Verb::Sell, "players.Gawain", &[]);
    assert_eq!(l.value("Reavers.treasury"), "815k");
    l.verified();
}

// ---------------------------------------------------------------------------------------------
// MODEL-022: merges compose

fn house_dir() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    common::copy_rulesets(dir.path());
    let house = json!({
        "id": "house", "name": "House rules", "ruleset": "bb2025", "version": 1,
        "parent": { "id": "bb2025-standard", "version": 1 },
        "steps": [{
            "op": "set", "path": "advancement_spp_cost", "key": { "advancement_number": 1 },
            "attr": "chosen_primary", "value": 3, "previous": 6
        }, {
            "op": "set", "path": "draft.sell_refund_percent",
            "value": { "drafting": 50, "ready": 0 }
        }]
    });
    write(&dir.path().join("bb2025/presets/house.json"), &house);
    dir
}

fn write(path: &Path, value: &Value) {
    std::fs::write(path, serde_json::to_string_pretty(value).unwrap()).unwrap();
}

/// The same history in a fresh league: hires, a sale, an advancement, an injury, overrides and
/// a correction.
fn history(l: &L) {
    l.team("Reavers", "bretonnian");
    l.act(&l.alice, Verb::Buy, "hire.grail_knight", &["Gawain"]);
    l.act(
        &l.alice,
        Verb::Buy,
        "hire.bretonnian_knight_catcher",
        &["Lance"],
    );
    l.act(&l.alice, Verb::Buy, "hire.bretonnian_squire", &["Kay"]);
    l.act(&l.alice, Verb::Buy, "rerolls", &[]);
    l.act(&l.alice, Verb::Buy, "staff.apothecary", &[]);
    l.act(&l.alice, Verb::Sell, "players.Kay", &[]);
    l.act(&l.bob, Verb::Add, "Reavers.Gawain.spp", &["8"]);
    l.act(&l.alice, Verb::Buy, "players.Gawain.skills.block", &[]);
    l.act_roll(
        &l.bob,
        Verb::Add,
        "Reavers.Lance.injuries.casualty",
        &[],
        Some("13,3"),
    );
    l.act(&l.bob, Verb::Add, "Reavers.Lance.ma", &["1"]);
    let oops = l.act(&l.alice, Verb::Buy, "hire.bretonnian_squire", &["Oops"]);
    team::correct(
        &l.db,
        &l.bob,
        &l.league(),
        &format!("e:{}", oops.id),
        "misclick",
        None,
    )
    .unwrap();
    l.team("Dwarfs", "dwarf");
    l.act(&l.alice, Verb::Buy, "Dwarfs.hire.deathroller", &["Bomber"]);
    l.act(&l.bob, Verb::Sub, "Dwarfs.Bomber.fee", &["10k"]);
}

fn house() -> Target {
    Target {
        ruleset_version: Some(ERRATA.into()),
        preset: Some("house".into()),
    }
}

/// MODEL-022: Two retro-active migrations in a row (A to B, then B to C) give the same state as one
/// retro-active migration from A to C: the second does not count the first one's changes again. The
/// same holds when the first migration was forward-only.
#[test]
fn req_model_022_merges_compose() {
    // A → C in one retro-active merge.
    let direct = on_with(BASE, None, Some(house_dir()));
    history(&direct);
    direct.merge_target(house(), Mode::Retro);
    let expected = direct.picture();
    for first in [Mode::Retro, Mode::Forward] {
        // A → B (either mode), then B → C retro-actively.
        let l = on_with(BASE, None, Some(house_dir()));
        history(&l);
        l.merge(ERRATA, first);
        l.merge_target(
            Target {
                ruleset_version: None,
                preset: Some("house".into()),
            },
            Mode::Retro,
        );
        assert_eq!(l.picture(), expected, "first merge {first:?}");
        l.verified();
    }
    // And back again: A → B → A retro-actively is where the league started.
    let l = on(BASE);
    history(&l);
    let start = l.picture();
    l.merge(ERRATA, Mode::Retro);
    assert_ne!(l.picture(), start);
    l.merge(BASE, Mode::Retro);
    assert_eq!(l.picture(), start);
}

// ---------------------------------------------------------------------------------------------
// MODEL-023: corrections

/// MODEL-023: Correcting a migration layer restores the versions in force and every value as they
/// were before it, in either mode.
#[test]
fn req_model_023_correcting_a_merge_restores_everything() {
    for mode in [Mode::Retro, Mode::Forward] {
        let l = on(BASE);
        history(&l);
        let chain = l.chain();
        let states = event::states_at(&l.db, &chain, l.head()).unwrap();
        let picture = l.picture();
        let m = l.merge(ERRATA, mode);
        assert_ne!(event::states_at(&l.db, &chain, l.head()).unwrap(), states);
        let fix = team::correct(
            &l.db,
            &l.bob,
            &l.league(),
            &format!("e:{}", m.id),
            "wrong time",
            None,
        )
        .unwrap();
        assert!(
            fix.warnings().next().is_none(),
            "{mode:?}: {:?}",
            fix.warnings().collect::<Vec<_>>()
        );
        assert_eq!(
            event::states_at(&l.db, &chain, l.head()).unwrap(),
            states,
            "{mode:?}"
        );
        assert_eq!(l.picture(), picture);
        assert_eq!(l.league().ruleset_version_id, BASE);
        l.verified();
        // A later retro-active merge does not count the corrected one.
        l.merge(ERRATA, Mode::Retro);
        let direct = on(BASE);
        history(&direct);
        direct.merge(ERRATA, Mode::Retro);
        assert_eq!(l.picture(), direct.picture(), "{mode:?}");
    }
}

// ---------------------------------------------------------------------------------------------
// MODEL-024: what cannot be merged

/// A copy of the rulesets with a second ruleset `bbz` whose Dwarfs have no Deathroller.
fn without_deathroller() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    common::copy_rulesets(dir.path());
    let src = dir.path().join("bb2025");
    let dst = dir.path().join("bbz");
    std::fs::create_dir_all(dst.join("presets")).unwrap();
    for name in std::fs::read_dir(&src).unwrap() {
        let path = name.unwrap().path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let file = path.file_name().unwrap().to_str().unwrap().to_owned();
        let mut v: Value = serde_json::from_str(
            &std::fs::read_to_string(&path)
                .unwrap()
                .replace("bb2025", "bbz"),
        )
        .unwrap();
        if file == "teams.json" {
            for t in v["teams"].as_array_mut().unwrap() {
                if t["id"] == "dwarf" {
                    t["positionals"]
                        .as_array_mut()
                        .unwrap()
                        .retain(|p| p["id"] != "deathroller");
                }
            }
        }
        if file == "errata.json" {
            v["entries"]
                .as_array_mut()
                .unwrap()
                .retain(|e| !e.to_string().contains("deathroller"));
        }
        write(&dst.join(&file), &v);
    }
    let preset: Value = serde_json::from_str(
        &std::fs::read_to_string(src.join("presets/bb2025-standard.json"))
            .unwrap()
            .replace("bb2025", "bbz"),
    )
    .unwrap();
    write(&dst.join("presets/bbz-standard.json"), &preset);
    dir
}

/// MODEL-024: A retro-active migration whose history cannot be replayed under the new versions (a
/// rule it refers to no longer exists) is refused, naming the first event that fails, and records
/// nothing. A forward-only migration that cannot keep a value lists it as a warning on the
/// migration layer.
#[test]
fn req_model_024_an_unreplayable_retro_merge_is_refused() {
    let l = on_with(BASE, None, Some(without_deathroller()));
    let hire = dwarfs(&l);
    let events = l.head();
    let target = Target {
        ruleset_version: Some("bbz_base".into()),
        preset: Some("bbz-standard".into()),
    };
    let err = merge::merge(&l.db, &l.bob, &l.league(), &target, Mode::Retro, None).unwrap_err();
    assert!(matches!(err, Error::Invalid(_)), "{err}");
    assert!(err.to_string().contains(&hire.id[..8]), "{err}");
    assert_eq!(l.head(), events, "nothing recorded");
    assert_eq!(l.league().ruleset_version_id, BASE);
    // Forward-only keeps the Deathroller as it was, by freezing its positional.
    let m = l.merge_target(target, Mode::Forward);
    assert!(
        m.warnings().next().is_none(),
        "{:?}",
        m.warnings().collect::<Vec<_>>()
    );
    assert_eq!(l.value("Dwarfs.Bomber.cv"), "170k");
    assert_eq!(l.value("Dwarfs.Bomber.st"), "7");
    l.verified();
}

// ---------------------------------------------------------------------------------------------
// MODEL-014, MODEL-015, MODEL-016, MODEL-025, MODEL-008

/// MODEL-014: After a newer version is published, a league keeps evaluating under its version until
/// the commissioner appends a migration layer. That layer appears in the history of every team in
/// the league, with the commissioner as owner.
#[test]
fn req_model_014_the_merge_is_in_every_teams_history() {
    let l = on(BASE);
    dwarfs(&l);
    l.team("Untouched", "human");
    let m = l.merge(ERRATA, Mode::Retro);
    for name in ["Dwarfs", "Untouched"] {
        let History::Events(events) =
            team::history(&l.db, &l.league(), &l.bob, Some(name), None).unwrap()
        else {
            panic!("events")
        };
        let merge = events
            .iter()
            .find(|e| e.id == m.id)
            .unwrap_or_else(|| panic!("{name}"));
        assert_eq!(merge.actions[0].owner.kind(), "commissioner");
    }
}

/// MODEL-015: Migrating an Old World Alliance team with 5 Halfling Hopefuls to post-errata `bb2025`
/// (max 3) lists the constraint the team now violates.
#[test]
fn req_model_015_the_merge_lists_broken_constraints() {
    let l = on(BASE);
    team::create(
        &l.db,
        &l.alice,
        &l.league(),
        "Allies",
        "old_world_alliance",
        None,
        None,
    )
    .unwrap();
    for n in ["A", "B", "C", "D", "E"] {
        l.act(&l.alice, Verb::Buy, "hire.halfling_hopeful", &[n]);
    }
    let preview = merge::preview(
        &l.db,
        &l.bob,
        &l.league(),
        &Target {
            ruleset_version: Some(ERRATA.into()),
            preset: None,
        },
        Mode::Forward,
    )
    .unwrap();
    let warnings: Vec<&String> = preview.iter().flat_map(|a| &a.warnings).collect();
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("Allies has 5 Halfling Hopeful") && w.contains("max 3")),
        "{warnings:?}"
    );
    let m = l.merge(ERRATA, Mode::Retro);
    assert!(m.warnings().any(|w| w.contains("5 Halfling Hopeful")));
}

/// MODEL-016: A coach cannot migrate their team or league to another ruleset version. Only the
/// league's commissioner can.
#[test]
fn req_model_016_only_the_commissioner_merges() {
    let l = on(BASE);
    dwarfs(&l);
    let err = merge::merge(
        &l.db,
        &l.alice,
        &l.league(),
        &Target {
            ruleset_version: Some(ERRATA.into()),
            preset: None,
        },
        Mode::Retro,
        None,
    )
    .unwrap_err();
    assert!(matches!(err, Error::PermissionDenied(_)), "{err}");
    assert_eq!(l.league().ruleset_version_id, BASE);
}

/// MODEL-025: A migration can be previewed: the preview lists every change and warning the
/// migration layer would record, and records nothing.
#[test]
fn req_model_025_preview_records_nothing() {
    for mode in [Mode::Retro, Mode::Forward] {
        let l = on(BASE);
        history(&l);
        let (head, picture) = (l.head(), l.picture());
        let target = Target {
            ruleset_version: Some(ERRATA.into()),
            preset: None,
        };
        let actions = merge::preview(&l.db, &l.bob, &l.league(), &target, mode).unwrap();
        assert_eq!((l.head(), l.picture()), (head, picture.clone()));
        let m = l.merge(ERRATA, mode);
        let strip = |a: &event::Action| (a.verb, a.target_object.clone(), a.changes.len());
        assert_eq!(
            actions.iter().map(strip).collect::<Vec<_>>(),
            m.actions.iter().map(strip).collect::<Vec<_>>(),
            "{mode:?}"
        );
    }
}

/// MODEL-008: Publishing a new version of a preset changes nothing for leagues on the old version,
/// until a commissioner moves their league. The move appears in the league's history with the
/// commissioner as owner, and events before it still show the costs they were made under.
#[test]
fn req_model_008_moving_to_another_preset_is_a_merge() {
    let l = on_with(ERRATA, None, Some(house_dir()));
    l.team("Reavers", "bretonnian");
    l.act(&l.alice, Verb::Buy, "hire.grail_knight", &["Gawain"]);
    l.act(&l.bob, Verb::Add, "Reavers.Gawain.spp", &["6"]);
    let adv = l.act(&l.alice, Verb::Buy, "players.Gawain.skills.block", &[]);
    assert_eq!(l.value("Reavers.Gawain.spp"), "0");
    let m = l.merge_target(
        Target {
            ruleset_version: None,
            preset: Some("house".into()),
        },
        Mode::Retro,
    );
    assert_eq!(m.actions[0].owner.kind(), "commissioner");
    assert_eq!(l.league().preset_version_id.as_deref(), Some("house@1"));
    // Retro-actively the advancement cost 3, so 3 SPP come back; the event keeps its cost.
    assert_eq!(l.value("Reavers.Gawain.spp"), "3");
    assert_eq!(
        l.value_at("Reavers.Gawain.spp", Some(&format!("e:{}", adv.id))),
        "0"
    );
}

// ---------------------------------------------------------------------------------------------
// Refusals and invariants

#[test]
fn a_merge_to_the_versions_in_force_is_refused() {
    let l = on(ERRATA);
    let err = merge::merge(
        &l.db,
        &l.bob,
        &l.league(),
        &Target {
            ruleset_version: Some(ERRATA.into()),
            preset: None,
        },
        Mode::Retro,
        None,
    )
    .unwrap_err();
    assert!(err.to_string().contains("already"), "{err}");
}

#[test]
fn a_preset_for_another_ruleset_is_refused() {
    let l = on_with(BASE, None, Some(without_deathroller()));
    let err = merge::merge(
        &l.db,
        &l.bob,
        &l.league(),
        &Target {
            ruleset_version: Some("bbz_base".into()),
            preset: None,
        },
        Mode::Forward,
        None,
    )
    .unwrap_err();
    assert!(err.to_string().contains("name a preset"), "{err}");
}

/// Both modes over a varied history: retro-active gives the replay everywhere, forward-only
/// keeps every valuation and every accumulated value; history views do not move; the cache
/// rebuilds; and actions after the merge work on the merged league.
#[test]
fn merge_invariants_over_a_varied_history() {
    for mode in [Mode::Retro, Mode::Forward] {
        let l = on(BASE);
        history(&l);
        let head = l.head();
        let chain = l.chain();
        let picture = l.picture();
        let past: Vec<Value> = (1..=head)
            .map(|s| json!(event::states_at(&l.db, &chain, s).unwrap()))
            .collect();
        l.merge(ERRATA, mode);
        match mode {
            Mode::Retro => {
                let replay =
                    event::states_retro(&l.db, &chain, l.head(), ERRATA, "bb2025-standard@1")
                        .unwrap();
                let now = event::states_at(&l.db, &chain, l.head()).unwrap();
                for (id, s) in &replay {
                    if id != &chain {
                        assert_eq!(&now[id], s, "@{id}");
                    }
                }
            }
            Mode::Forward => assert_eq!(l.picture(), picture),
        }
        for (i, s) in past.iter().enumerate() {
            let seq = i as i64 + 1;
            assert_eq!(&json!(event::states_at(&l.db, &chain, seq).unwrap()), s);
        }
        l.verified();
        // Life goes on after the merge.
        l.act(&l.bob, Verb::Add, "Reavers.Lance.spp", &["6"]);
        l.act(
            &l.alice,
            Verb::Buy,
            "Reavers.players.Lance.skills.dodge",
            &[],
        );
        l.act(&l.alice, Verb::Sell, "Dwarfs.players.Bomber", &[]);
        l.verified();
    }
}

// ---------------------------------------------------------------------------------------------
// What a merge did, as the reading views tell it

impl L {
    fn trace(&self, path: &str) -> Vec<team::TraceLine> {
        match team::history(&self.db, &self.league(), &self.bob, Some(path), None).unwrap() {
            History::Trace { lines, .. } => lines,
            History::Events(_) => panic!("{path} is not derived"),
        }
    }
}

#[test]
fn a_trace_credits_the_merge_that_moved_or_kept_a_value() {
    let l = on(BASE);
    bretonnians(&l);
    let m = l.merge(ERRATA, Mode::Retro);
    let st = l.trace("Reavers.Gawain.st");
    assert!(st[0].what.contains("merge: 3 → 4"), "{:?}", st[0]);
    assert!(st[0].events.contains(&m.id));
    let cv = l.trace("Reavers.Gawain.cv");
    assert!(cv[0].what.contains("merge: 95k → 100k"), "{:?}", cv[0]);
    let skills = l.trace("Reavers.Lance.skills");
    let hr = skills.iter().find(|s| s.what == "Hit and Run").unwrap();
    assert!(hr.value.contains("added by a merge") && hr.events.contains(&m.id));

    let l = on(BASE);
    bretonnians(&l);
    let m = l.merge(ERRATA, Mode::Forward);
    let st = l.trace("Reavers.Gawain.st");
    assert!(
        st[0].what.contains("merge kept 3 (the new rules: 4)"),
        "{:?}",
        st[0]
    );
    assert!(st[0].events.contains(&m.id));
    let skills = l.trace("Reavers.Lance.skills");
    let hr = skills
        .iter()
        .find(|s| s.what.starts_with("Hit and Run"))
        .unwrap();
    assert!(hr.value.contains("withheld by a merge"), "{hr:?}");
    // The summary names what it keeps.
    let gawain = m
        .actions
        .iter()
        .find(|a| a.typed_path == "'Gawain'")
        .unwrap();
    assert!(
        gawain.summary().contains("keeps st 3 (the new rules: 4)"),
        "{}",
        gawain.summary()
    );
    assert!(
        gawain
            .summary()
            .contains("keeps fee 95k (the new rules: 100k)")
    );
    let lance = m
        .actions
        .iter()
        .find(|a| a.typed_path == "'Lance'")
        .unwrap();
    assert!(
        lance
            .summary()
            .contains("keeps its skills (the new rules: +Hit and Run)"),
        "{}",
        lance.summary()
    );
}

#[test]
fn a_team_log_shows_the_merge_on_its_players() {
    let l = on(BASE);
    bretonnians(&l);
    let m = l.merge(ERRATA, Mode::Retro);
    let team::Log::Events(events) = team::log(
        &l.db,
        &l.league(),
        &l.bob,
        Some("Reavers"),
        None,
        &team::LogFilter::default(),
    )
    .unwrap() else {
        panic!("a team log lists events");
    };
    let merge = events.iter().find(|e| e.event.id == m.id).unwrap();
    assert_eq!(
        merge.actions.len(),
        m.actions.len(),
        "league, team and both knights"
    );
}

#[test]
fn skills_show_their_roster_parameter() {
    let l = on(ERRATA);
    l.team("Rockers", "dwarf");
    l.act(&l.alice, Verb::Buy, "hire.deathroller", &["Rolly"]);
    let skills = l.value("Rockers.Rolly.skills");
    assert!(skills.contains("Loner (4+)"), "{skills}");
}
