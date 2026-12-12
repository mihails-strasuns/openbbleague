//! League rule presets (G8).

mod common;

use std::path::Path;

use bbgit_core::team::Verb;
use bbgit_core::{Actor, Db, Error, league, preset, ruleset, user};
use common::world::{World, p, vals};
use common::{ERRATA, copy_rulesets, rulesets_dir};
use serde_json::{Value, json};

fn write_json(path: &Path, value: &Value) {
    std::fs::write(path, serde_json::to_string_pretty(value).unwrap()).unwrap();
}

fn house_rule(version: i64, spp: i64) -> Value {
    json!({
        "id": "house",
        "name": "House rules",
        "ruleset": "bb2025",
        "version": version,
        "parent": { "id": "bb2025-standard", "version": 1 },
        "steps": [{
            "op": "set",
            "path": "advancement_spp_cost",
            "key": { "advancement_number": 2 },
            "attr": "chosen_primary",
            "value": spp,
            "previous": 8
        }]
    })
}

fn admin(db: &Db) -> Actor {
    let admin = Actor::site_admin(user::bootstrap_admin(db, "admin", "Admin").unwrap());
    user::create(db, &admin, "bob", "Bob").unwrap();
    admin
}

fn chosen_primary_2(db: &Db, preset: &str) -> Value {
    let (docs, _) = preset::effective_docs(db, ERRATA, preset).unwrap();
    docs["league.json"]["advancement_spp_cost"][1]["chosen_primary"].clone()
}

#[test]
fn standard_preset_ships_with_the_ruleset() {
    let db = common::seeded();
    let standard = preset::standard(&db, "bb2025").unwrap();
    assert_eq!(standard.id, "bb2025-standard@1");
    assert_eq!(standard.parent_version_id, None);
    let (docs, warnings) = preset::effective_docs(&db, ERRATA, &standard.id).unwrap();
    assert!(warnings.is_empty());
    assert_eq!(
        docs["league.json"]["draft"]["sell_refund_percent"]["drafting"],
        100
    );
    assert_eq!(docs["league.json"]["draft"]["budget"], 1_000_000);
}

/// MODEL-011: Adding a preset is a data file only, with no code change, and it becomes selectable
/// at league creation once imported.
#[test]
fn req_model_011_new_preset_file_becomes_selectable() {
    let tmp = tempfile::tempdir().unwrap();
    copy_rulesets(tmp.path());
    write_json(
        &tmp.path().join("bb2025/presets/house.json"),
        &house_rule(1, 10),
    );
    let db = Db::open_in_memory().unwrap();
    ruleset::import_dir(&db, tmp.path()).unwrap();
    let admin = admin(&db);

    let listed: Vec<String> = preset::list(&db, Some("bb2025"))
        .unwrap()
        .into_iter()
        .map(|p| p.id.into_string())
        .collect();
    assert_eq!(listed, ["bb2025-standard@1", "house@1"]);
    let cup = league::create_with_preset(&db, &admin, "cup", "Cup", ERRATA, Some("house"), "bob")
        .unwrap();
    assert_eq!(cup.preset_version_id.as_deref(), Some("house@1"));
    assert_eq!(
        league::versions_at(&db, &cup, None).unwrap(),
        (ERRATA.into(), "house@1".into())
    );

    // The derived preset stores only its one step (MODEL-007's "only that one value").
    assert_eq!(preset::get(&db, "house@1").unwrap().steps.len(), 1);
    assert_eq!(chosen_primary_2(&db, "house@1"), 10);
    assert_eq!(chosen_primary_2(&db, "bb2025-standard@1"), 8);
}

/// MODEL-010: Creating a league offers only the presets made for the chosen ruleset, and refuses a
/// preset made for another ruleset.
#[test]
fn req_model_010_preset_for_another_ruleset_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    copy_rulesets(tmp.path());
    // A second ruleset: a copy of bb2025 under another id.
    let other = tmp.path().join("oldworld");
    copy_dir(&tmp.path().join("bb2025"), &other);
    let manifest_path = other.join("ruleset.json");
    let mut manifest: Value =
        serde_json::from_str(&std::fs::read_to_string(&manifest_path).unwrap()).unwrap();
    manifest["ruleset"] = json!("oldworld");
    for v in manifest["versions"].as_array_mut().unwrap() {
        let id = v["id"].as_str().unwrap().replace("bb2025", "oldworld");
        v["id"] = json!(id);
    }
    write_json(&manifest_path, &manifest);
    let preset_path = other.join("presets/bb2025-standard.json");
    let mut standard: Value =
        serde_json::from_str(&std::fs::read_to_string(&preset_path).unwrap()).unwrap();
    std::fs::remove_file(&preset_path).unwrap();
    standard["id"] = json!("oldworld-standard");
    standard["ruleset"] = json!("oldworld");
    write_json(&other.join("presets/oldworld-standard.json"), &standard);

    let db = Db::open_in_memory().unwrap();
    ruleset::import_dir(&db, tmp.path()).unwrap();
    let admin = admin(&db);
    let ids: Vec<String> = preset::list(&db, Some("bb2025"))
        .unwrap()
        .into_iter()
        .map(|p| p.id.into_string())
        .collect();
    assert_eq!(
        ids,
        ["bb2025-standard@1"],
        "only bb2025's presets are offered"
    );

    let err = league::create_with_preset(
        &db,
        &admin,
        "cup",
        "Cup",
        ERRATA,
        Some("oldworld-standard"),
        "bob",
    )
    .unwrap_err();
    assert!(matches!(err, Error::Invalid(_)), "{err}");
    assert!(
        err.to_string().contains("made for ruleset 'oldworld'"),
        "{err}"
    );
    assert!(league::find(&db, "cup").unwrap().is_none());
}

#[test]
fn parent_is_pinned_to_its_version() {
    let tmp = tempfile::tempdir().unwrap();
    copy_rulesets(tmp.path());
    write_json(
        &tmp.path().join("bb2025/presets/house.json"),
        &house_rule(1, 10),
    );
    let db = Db::open_in_memory().unwrap();
    ruleset::import_dir(&db, tmp.path()).unwrap();
    let before = preset::effective_docs(&db, ERRATA, "house@1").unwrap();

    // Publish standard v2 with a different budget: house@1 still derives from v1.
    let path = tmp.path().join("bb2025/presets/bb2025-standard.json");
    let mut v2: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    v2["version"] = json!(2);
    v2["steps"]
        .as_array_mut()
        .unwrap()
        .push(json!({"op": "set", "path": "draft.budget", "value": 1_100_000}));
    write_json(&tmp.path().join("bb2025/presets/standard-v2.json"), &v2);
    ruleset::import_dir(&db, tmp.path()).unwrap();

    assert_eq!(
        preset::effective_docs(&db, ERRATA, "house@1").unwrap(),
        before
    );
    let (v2_docs, _) = preset::effective_docs(&db, ERRATA, "bb2025-standard@2").unwrap();
    assert_eq!(v2_docs["league.json"]["draft"]["budget"], 1_100_000);
    assert_eq!(
        preset::standard(&db, "bb2025").unwrap().id,
        "bb2025-standard@2"
    );
}

#[test]
fn changed_preset_content_needs_a_new_version() {
    let tmp = tempfile::tempdir().unwrap();
    copy_rulesets(tmp.path());
    let path = tmp.path().join("bb2025/presets/house.json");
    write_json(&path, &house_rule(1, 10));
    let db = Db::open_in_memory().unwrap();
    ruleset::import_dir(&db, tmp.path()).unwrap();
    write_json(&path, &house_rule(1, 12));
    let err = ruleset::import_dir(&db, tmp.path()).unwrap_err();
    assert!(matches!(err, Error::Conflict(_)), "{err}");
}

#[test]
fn a_step_that_matches_nothing_is_an_import_error() {
    let tmp = tempfile::tempdir().unwrap();
    copy_rulesets(tmp.path());
    let mut bad = house_rule(1, 10);
    bad["steps"][0]["key"] = json!({ "advancement_number": 9 });
    write_json(&tmp.path().join("bb2025/presets/house.json"), &bad);
    let err = ruleset::import_dir(&Db::open_in_memory().unwrap(), tmp.path()).unwrap_err();
    assert!(err.to_string().contains("matches 0 elements"), "{err}");
}

#[test]
fn shipped_rulesets_import_with_presets() {
    let db = Db::open_in_memory().unwrap();
    let outcomes = ruleset::import_dir(&db, &rulesets_dir()).unwrap();
    assert!(
        outcomes
            .iter()
            .any(|o| o.kind == ruleset::ImportKind::Preset && o.version == "bb2025-standard@1")
    );
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let path = entry.unwrap().path();
        let target = to.join(path.file_name().unwrap());
        if path.is_dir() {
            copy_dir(&path, &target);
        } else {
            std::fs::copy(&path, &target).unwrap();
        }
    }
}

/// A populated site (see [`World`]) whose rulesets also ship `house@1` (second chosen primary
/// 10 SPP), `house@2` (12), `kid@1` on `house@1` (third chosen primary 14) and `stale`, a step
/// whose `previous` value no longer matches.
fn house_world() -> World {
    let tmp = tempfile::tempdir().unwrap();
    copy_rulesets(tmp.path());
    let dir = tmp.path().join("bb2025/presets");
    write_json(&dir.join("house.json"), &house_rule(1, 10));
    write_json(&dir.join("house-v2.json"), &house_rule(2, 12));
    let mut kid = house_rule(1, 14);
    kid["id"] = json!("kid");
    kid["parent"] = json!({ "id": "house", "version": 1 });
    kid["steps"][0]["key"] = json!({ "advancement_number": 3 });
    kid["steps"][0]["previous"] = json!(10);
    write_json(&dir.join("kid.json"), &kid);
    let mut stale = house_rule(1, 10);
    stale["id"] = json!("stale");
    stale["steps"][0]["previous"] = json!(999);
    write_json(&dir.join("stale.json"), &stale);
    let db = Db::open_in_memory().unwrap();
    ruleset::import_dir(&db, tmp.path()).unwrap();
    World::on(db)
}

/// In the current league: alice coaches Reavers with Grail Knight 'Sir Gawain' holding `spp` SPP.
fn knight_with(w: &World, spp: &str) {
    if w.league().slug != common::world::L {
        league::add_member(
            &w.db,
            &w.actor("bob"),
            &w.league(),
            "alice",
            bbgit_core::Role::Coach,
        )
        .unwrap();
    }
    w.new_team("alice", "Reavers", "bretonnian");
    w.act(
        "alice",
        Verb::Buy,
        "hire.grail_knight",
        vals(&["Sir Gawain"]),
    );
    w.grant(&p("spp"), spp);
}

fn buy_skills(w: &World, skills: &[&str]) {
    for skill in skills {
        w.act(
            "alice",
            Verb::Buy,
            &p(&format!("skills.{skill}")),
            vals(&[]),
        );
    }
}

#[test]
fn a_bare_preset_id_means_its_latest_version() {
    let w = house_world();
    assert_eq!(preset::resolve(&w.db, "house").unwrap().id, "house@2");
    assert_eq!(chosen_primary_2(&w.db, "house@1"), 10);
    assert_eq!(chosen_primary_2(&w.db, "house@2"), 12);
}

#[test]
fn unknown_presets_are_refused() {
    let w = World::new();
    for spec in ["no-such-preset", "bb2025-standard@99"] {
        assert!(preset::resolve(&w.db, spec).is_err(), "{spec}");
        let err = w.refused(|w| w.new_league("x-cup", Some(spec)));
        assert!(
            err.to_string().contains(spec.split('@').next().unwrap()),
            "{err}"
        );
    }
}

#[test]
fn a_stale_preset_step_warns_at_league_creation() {
    let w = house_world();
    let cup = w.new_league("stale-cup", Some("stale")).unwrap();
    assert!(!league::creation_warnings(&w.db, &cup).unwrap().is_empty());
}

/// Also checks MODEL-007 (statement on `req_model_007_standard_second_chosen_primary_costs_8`):
/// a league on a derived preset pays its price, a standard league in the same site the standard
/// one.
#[test]
fn req_model_007_second_chosen_primary_cost_follows_the_preset() {
    let w = house_world();
    w.new_league("house-cup", Some("house@1")).unwrap();
    w.switch("house-cup");
    knight_with(&w, "20");
    buy_skills(&w, &["tackle", "guard"]);
    assert_eq!(w.value(&p("spp")), "4", "20 - 6 - 10");

    w.switch(common::world::L);
    knight_with(&w, "20");
    buy_skills(&w, &["tackle", "guard"]);
    assert_eq!(w.value(&p("spp")), "6", "20 - 6 - 8");
}

#[test]
fn a_derived_preset_pinned_to_its_parents_v1_ignores_v2() {
    let w = house_world();
    w.new_league("kid-cup", Some("kid")).unwrap();
    w.switch("kid-cup");
    knight_with(&w, "40");
    buy_skills(&w, &["tackle", "guard", "mighty_blow"]);
    assert_eq!(
        w.value(&p("spp")),
        "10",
        "40 - 6 - 10 (house@1, not 12) - 14 (kid)"
    );
}
