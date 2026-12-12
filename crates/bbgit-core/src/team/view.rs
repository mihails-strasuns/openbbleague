//! Derived values: characteristics, skills, CV and TV, and the derivation traces that explain
//! them (EVENT-004, EVENT-005). Nothing here is stored; it is evaluated under whatever rules are
//! passed in, so the same facts can be viewed under other versions (`view_as`).

use std::collections::BTreeMap;

use serde_json::Value;

use super::path::Snapshot;
use super::rules::{LeagueRules, STATS};
use super::state::{PlayerState, TeamState};
use crate::EventKind;
use crate::event::{self, cell_value};
use crate::{
    Db, EventId, Money, ObjectId, PlayerStatus, PositionalId, Result, RosterId, SkillId, Spp,
    TeamPhase,
};

fn int_of(v: &Value) -> i64 {
    v.as_i64().unwrap_or(0)
}

fn str_of(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}

/// The injuries a player still has to recover from by missing a match: Miss Next Game, until
/// the post-game in which they missed one ("Prepare for Next Fixture") records them recovered.
pub fn unrecovered(player: &Value) -> Vec<&Value> {
    PlayerState::of(player)
        .injuries()
        .iter()
        .filter(|i| {
            i["miss_next_game"] == true
                && i["id"]
                    .as_str()
                    .is_none_or(|id| !PlayerState::of(player).recovered(id))
        })
        .collect()
}

/// A player with derived values.
#[derive(Clone, Debug)]
pub struct PlayerView {
    pub id: ObjectId,
    pub name: String,
    pub number: i64,
    pub status: PlayerStatus,
    pub roster: RosterId,
    pub positional: PositionalId,
    pub positional_name: String,
    pub spp: Spp,
    pub fee: Money,
    pub cv: Money,
    /// Display values; `None` for a characteristic the positional lacks (PA -).
    pub stats: Vec<(&'static str, Option<i64>)>,
    /// Effective skill ids: positional, advancements, grants.
    pub skills: Vec<SkillId>,
    /// The skills as shown, in the same order: names with their parameters (`Loner (4+)`).
    pub skill_labels: Vec<String>,
    pub advancements: Vec<Value>,
    pub injuries: Vec<Value>,
    pub missing_next_game: bool,
    /// What the player adds to TV (0 when inactive or missing the next game).
    pub tv: Money,
}

impl PlayerView {
    pub fn stat(&self, stat: &str) -> Option<i64> {
        self.stats
            .iter()
            .find(|(s, _)| *s == stat)
            .and_then(|(_, v)| *v)
    }

    pub fn is_active(&self) -> bool {
        self.status == PlayerStatus::Active
    }
}

/// A team with derived values.
#[derive(Clone, Debug)]
pub struct TeamView {
    pub id: ObjectId,
    pub name: String,
    pub roster: RosterId,
    pub roster_name: String,
    pub choice: Option<String>,
    /// The coach's user object.
    pub coach: ObjectId,
    pub phase: TeamPhase,
    pub treasury: Money,
    pub rerolls: i64,
    pub fans: i64,
    /// Sideline staff hired, by staff id: how many of each.
    pub staff: Vec<(String, i64)>,
    /// Active players first, then by number.
    pub players: Vec<PlayerView>,
    pub tv: Money,
}

fn goodness(rules: &LeagueRules, stat: &str, v: i64) -> i64 {
    if rules.lower_is_better(stat) {
        v.saturating_neg()
    } else {
        v
    }
}

/// Advancement and injury deltas to a stat, in goodness (+1 is always better).
fn deltas(state: &Value, stat: &str) -> i64 {
    let player = PlayerState::of(state);
    let adv = player
        .advancements()
        .iter()
        .filter(|a| a["stat"] == stat)
        .count() as i64;
    player
        .injuries()
        .iter()
        .filter(|i| i["stat"] == stat)
        .fold(adv, |sum, i| sum.saturating_add(int_of(&i["change"])))
}

/// The display value of a characteristic.
pub fn stat_value(rules: &LeagueRules, state: &Value, stat: &str) -> Option<i64> {
    stat_value_in(&rules.for_object(state), state, stat)
}

/// [`stat_value`] under rules already overlaid with the object's frozen values; so are the other
/// `_in` functions.
fn stat_value_in(rules: &LeagueRules, state: &Value, stat: &str) -> Option<i64> {
    let base = rules.base_stat(
        PlayerState::of(state).roster(),
        PlayerState::of(state).positional(),
        stat,
    );
    let cell = state.get(stat);
    let pinned = cell.and_then(|c| c.get("set")).is_some();
    let base_g = match base {
        Some(b) => goodness(rules, stat, b),
        None if pinned => 0,
        None => return None,
    };
    let total = cell_value(cell, base_g).saturating_add(deltas(state, stat));
    let shown = goodness(rules, stat, total);
    let (best, worst) = rules.stat_limits(stat);
    Some(shown.clamp(best.min(worst), best.max(worst)))
}

/// The base pin (`cell_set` value) that makes a characteristic show `target` now.
pub fn pin_for(rules: &LeagueRules, state: &Value, stat: &str, target: i64) -> i64 {
    let rules = &*rules.for_object(state);
    goodness(rules, stat, target).saturating_sub(deltas(state, stat))
}

pub fn effective_skills(rules: &LeagueRules, state: &Value) -> Vec<String> {
    effective_skills_in(&rules.for_object(state), state)
}

fn effective_skills_in(rules: &LeagueRules, state: &Value) -> Vec<String> {
    let player = PlayerState::of(state);
    let mut skills = rules.positional_skills(player.roster(), player.positional());
    let elements = player.advancements().iter().chain(player.grants());
    skills.extend(elements.filter_map(|e| e["skill"].as_str().map(str::to_owned)));
    skills
}

/// The value increase of one advancement under these rules.
pub fn advancement_value(rules: &LeagueRules, state: &Value, adv: &Value) -> Money {
    advancement_value_in(&rules.for_object(state), state, adv)
}

fn advancement_value_in(rules: &LeagueRules, state: &Value, adv: &Value) -> Money {
    if adv["type"] == "characteristic" {
        return rules.value_increase(str_of(&adv["stat"]));
    }
    let skill = str_of(&adv["skill"]);
    let access = if adv["kind"] == "random_primary" {
        Some("primary")
    } else {
        rules.access(
            PlayerState::of(state).roster(),
            PlayerState::of(state).positional(),
            skill,
        )
    };
    let base = if access == Some("primary") {
        rules.value_increase("primary_skill")
    } else {
        rules.value_increase("secondary_skill")
    };
    let elite = rules
        .skill(skill)
        .and_then(|s| s["elite"].as_bool())
        .unwrap_or(false);
    base + if elite {
        rules.value_increase("elite_skill_extra")
    } else {
        Money::ZERO
    }
}

fn base_fee(rules: &LeagueRules, state: &Value) -> Money {
    rules
        .hiring_fee(
            PlayerState::of(state).roster(),
            PlayerState::of(state).positional(),
        )
        .map(|f| f.0)
        .unwrap_or(Money::ZERO)
}

fn low_cost_lineman(rules: &LeagueRules, state: &Value) -> bool {
    let roster = PlayerState::of(state).roster();
    rules.has_special_rule(roster, "low_cost_linemen")
        && rules
            .positional(roster, PlayerState::of(state).positional())
            .and_then(|p| p["keywords"].as_array())
            .is_some_and(|k| k.iter().any(|w| w == "lineman"))
}

pub fn player(rules: &LeagueRules, id: &str, state: &Value) -> PlayerView {
    let rules = &*rules.for_object(state);
    let roster = PlayerState::of(state).roster().to_owned();
    let positional = PlayerState::of(state).positional().to_owned();
    let fee = Money::gp(cell_value(state.get("fee"), base_fee(rules, state).as_gp()));
    let advancements = PlayerState::of(state).advancements().to_vec();
    let increases: Money = advancements
        .iter()
        .map(|a| advancement_value_in(rules, state, a))
        .sum();
    let cv = fee + increases;
    let injuries = PlayerState::of(state).injuries().to_vec();
    let missing = !unrecovered(state).is_empty();
    // A player sheet always holds a status; one that somehow does not counts as gone.
    let status = PlayerState::of(state).status();
    let tv = if status == PlayerStatus::Active && !missing {
        if low_cost_lineman(rules, state) {
            increases
        } else {
            cv
        }
    } else {
        Money::ZERO
    };
    let skills = effective_skills_in(rules, state);
    let skill_labels = skills
        .iter()
        .map(|s| rules.skill_label(&roster, &positional, s))
        .collect();
    PlayerView {
        id: ObjectId::from(id),
        name: PlayerState::of(state).name().to_owned(),
        number: PlayerState::of(state).number(),
        status,
        positional_name: rules.positional_name(&roster, &positional).to_owned(),
        roster: roster.into(),
        positional: positional.into(),
        spp: PlayerState::of(state).spp(),
        fee,
        cv,
        stats: STATS
            .iter()
            .map(|s| (*s, stat_value_in(rules, state, s)))
            .collect(),
        skills: skills.into_iter().map(SkillId::from).collect(),
        skill_labels,
        advancements,
        injuries,
        missing_next_game: missing,
        tv,
    }
}

/// What a team's re-rolls add to its TV, as (count, price each, total) groups: at the base price,
/// and those bought after the draft at the mid-league price when the league's rules say they
/// count at it (`draft/rerolls/mid_league_counts_at_base_value_for_tv` false).
fn reroll_tv(rules: &LeagueRules, roster: &str, state: &Value) -> Vec<RerollGroup> {
    let rerolls = TeamState::of(state).rerolls().max(0);
    let base = rules
        .reroll_cost(roster)
        .map(|c| c.0)
        .unwrap_or(Money::ZERO);
    let mid = if rules.rerolls_at_base_for_tv() {
        0
    } else {
        TeamState::of(state).rerolls_mid_league().clamp(0, rerolls)
    };
    let mid_price = base.times(rules.reroll_multiplier().0);
    [(rerolls - mid, base), (mid, mid_price)]
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(count, price)| RerollGroup {
            count,
            price,
            total: price.times(count),
        })
        .collect()
}

/// Re-rolls valued at one price.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RerollGroup {
    pub count: i64,
    pub price: Money,
    pub total: Money,
}

/// As `[count, price, total]`, the shape merge records store.
impl serde::Serialize for RerollGroup {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        (self.count, self.price, self.total).serialize(s)
    }
}

/// Re-roll groups and staff TV by staff id.
pub type TeamGoods = (Vec<RerollGroup>, BTreeMap<String, Money>);

/// What a team's own goods add to its TV under these rules (overlaid with the team's frozen
/// values): its re-roll groups `(count, price, total)` and its staff, by id.
pub fn team_goods(rules: &LeagueRules, state: &Value) -> TeamGoods {
    let rules = &*rules.for_object(state);
    let roster = TeamState::of(state).roster();
    let staff = TeamState::of(state)
        .staff_all()
        .into_iter()
        .map(|(id, n)| {
            let cost = rules.staff_cost(&id).map(|c| c.0).unwrap_or(Money::ZERO);
            (id, cost.times(n))
        })
        .collect();
    (reroll_tv(rules, roster, state), staff)
}

pub fn team(rules: &LeagueRules, snap: &Snapshot, team: &str) -> TeamView {
    let state = &snap.states[team];
    let roster = TeamState::of(state).roster().to_owned();
    let players: Vec<PlayerView> = snap
        .players_of(team)
        .into_iter()
        .map(|(id, s)| player(rules, id, s))
        .collect();
    let staff = TeamState::of(state).staff_all();
    let rerolls = TeamState::of(state).rerolls();
    let rules = &*rules.for_object(state);
    let staff_tv: Money = staff
        .iter()
        .map(|(id, n)| {
            rules
                .staff_cost(id)
                .map(|c| c.0)
                .unwrap_or(Money::ZERO)
                .times(*n)
        })
        .sum();
    let tv = players.iter().map(|p| p.tv).sum::<Money>()
        + reroll_tv(rules, &roster, state)
            .iter()
            .map(|r| r.total)
            .sum()
        + staff_tv;
    TeamView {
        id: ObjectId::from(team),
        name: TeamState::of(state).name().to_owned(),
        roster_name: rules.roster_name(&roster).to_owned(),
        roster: roster.into(),
        choice: TeamState::of(state).choice().map(str::to_owned),
        coach: TeamState::of(state).coach().into(),
        // A team sheet always holds a phase; it starts in the draft.
        phase: TeamState::of(state).phase(),
        treasury: TeamState::of(state).treasury(),
        rerolls,
        fans: TeamState::of(state).fans(),
        staff,
        players,
        tv,
    }
}

// ---------------------------------------------------------------------------------------------
// Derivation traces

/// One contribution to a derived value, with the events that introduced it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TraceLine {
    pub what: String,
    pub value: String,
    pub events: Vec<EventId>,
}

fn line(what: impl Into<String>, value: impl Into<String>, events: Vec<EventId>) -> TraceLine {
    TraceLine {
        what: what.into(),
        value: value.into(),
        events,
    }
}

/// The event that pushed a list element (element ids start with their event's id).
fn element_event(db: &Db, chain: &str, element: &Value) -> Vec<EventId> {
    str_of(&element["id"])
        .split('-')
        .next()
        .and_then(|prefix| event::find(db, chain, prefix).ok())
        .map(|e| vec![e.id])
        .unwrap_or_default()
}

/// What each league merge up to the snapshot did to a valued field of an object: the merge event
/// with `[before, after]` (retro-active: the value moved) or `[kept, new rules]` (forward-only:
/// the old value was kept).
struct MergeNote {
    event: EventId,
    retro: bool,
    values: [Value; 2],
}

fn merge_notes(db: &Db, snap: &Snapshot, object: &str, field: &str) -> Result<Vec<MergeNote>> {
    let mut out = Vec::new();
    for e in event::chain_events(db, &snap.chain)? {
        if e.kind != EventKind::LeagueMerge || snap.seq.is_some_and(|s| e.seq > s) {
            continue;
        }
        for a in e.actions.iter().filter(|a| a.targets(object)) {
            for (key, retro) in [("revalued", true), ("kept", false)] {
                if let Some(v) = a.inputs[key].get(field) {
                    out.push(MergeNote {
                        event: e.id.clone(),
                        retro,
                        values: [v[0].clone(), v[1].clone()],
                    });
                }
            }
        }
    }
    Ok(out)
}

/// Credit a line with the merges that moved or kept its value.
fn with_merges(
    mut l: TraceLine,
    notes: &[MergeNote],
    show: &dyn Fn(&Value) -> String,
) -> TraceLine {
    for n in notes {
        l.what.push_str(&if n.retro {
            format!(" · merge: {} → {}", show(&n.values[0]), show(&n.values[1]))
        } else {
            format!(
                " · merge kept {} (the new rules: {})",
                show(&n.values[0]),
                show(&n.values[1])
            )
        });
        l.events.push(n.event.clone());
    }
    l
}

fn overrides(
    db: &Db,
    snap: &Snapshot,
    object: &str,
    field: &str,
    out: &mut Vec<TraceLine>,
    show: &dyn Fn(i64) -> String,
) -> Result<()> {
    let events = event::field_events(db, &snap.chain, object, field, snap.seq)?;
    // A corrected pin or adjustment no longer counts, and neither does the correction undoing it.
    let undone: Vec<(EventId, u64, u64)> = events
        .iter()
        .flat_map(|e| e.actions.iter().flat_map(|a| &a.changes))
        .filter(|c| c.object_id == object && c.field == field)
        .filter_map(|c| c.inverts.as_ref())
        .filter_map(|i| {
            Some((
                EventId::from(i["event"].as_str()?),
                i["action"].as_u64()?,
                i["change"].as_u64()?,
            ))
        })
        .collect();
    for e in &events {
        for a in &e.actions {
            for c in &a.changes {
                if c.object_id != object || c.field != field || c.inverts.is_some() {
                    continue;
                }
                let key = (e.id.clone(), a.idx as u64, c.idx as u64);
                if undone.contains(&key) {
                    continue;
                }
                let n = c.value.as_i64().unwrap_or(0);
                let (what, value) = match c.op {
                    event::Op::CellSet => (
                        format!("{} pins the base", e.actor_role),
                        format!("= {}", show(n)),
                    ),
                    event::Op::CellAdd => (format!("{} adjusts", e.actor_role), format!("{n:+}")),
                    _ => continue,
                };
                out.push(line(what, value, vec![e.id.clone()]));
            }
        }
    }
    Ok(())
}

/// Why a characteristic has its value: the positional's base, each advancement, each injury and
/// any override, each with its event.
pub fn trace_stat(
    db: &Db,
    rules: &LeagueRules,
    snap: &Snapshot,
    player_id: &str,
    stat: &str,
) -> Result<(Vec<TraceLine>, String)> {
    let state = &snap.states[player_id];
    let pv = player(rules, player_id, state);
    let rules = &*rules.for_object(state);
    let mut out = Vec::new();
    let base = rules.base_stat(pv.roster.as_str(), pv.positional.as_str(), stat);
    let notes = merge_notes(db, snap, player_id, stat)?;
    out.push(with_merges(
        line(
            format!("base ({})", pv.positional_name),
            base.map(|b| b.to_string()).unwrap_or_else(|| "-".into()),
            vec![event::created_by(db, player_id)?],
        ),
        &notes,
        &|v| v.to_string(),
    ));
    let low = rules.lower_is_better(stat);
    let shown = |g: i64| if low { (-g).to_string() } else { g.to_string() };
    overrides(db, snap, player_id, stat, &mut out, &shown)?;
    for a in pv.advancements.iter().filter(|a| a["stat"] == stat) {
        out.push(line(
            format!("advancement {}", int_of(&a["number"])),
            if low { "-1 (better)" } else { "+1" },
            element_event(db, &snap.chain, a),
        ));
    }
    for i in pv.injuries.iter().filter(|i| i["stat"] == stat) {
        let c = int_of(&i["change"]);
        out.push(line(
            str_of(&i["name"]).to_owned(),
            if low {
                format!("{:+} (worse)", -c)
            } else {
                format!("{c:+}")
            },
            element_event(db, &snap.chain, i),
        ));
    }
    let total = pv
        .stat(stat)
        .map(|v| v.to_string())
        .unwrap_or_else(|| "-".into());
    Ok((out, total))
}

/// The hiring fee (and overrides) plus each advancement's value increase.
pub fn trace_cv(
    db: &Db,
    rules: &LeagueRules,
    snap: &Snapshot,
    player_id: &str,
) -> Result<(Vec<TraceLine>, String)> {
    let state = &snap.states[player_id];
    let pv = player(rules, player_id, state);
    let rules = &*rules.for_object(state);
    let notes = merge_notes(db, snap, player_id, "fee")?;
    let mut out = vec![with_merges(
        line(
            format!("hiring fee ({})", pv.positional_name),
            base_fee(rules, state).to_string(),
            vec![event::created_by(db, player_id)?],
        ),
        &notes,
        &|v| {
            v.as_i64()
                .map(|gp| Money::gp(gp).to_string())
                .unwrap_or_else(|| v.to_string())
        },
    )];
    overrides(db, snap, player_id, "fee", &mut out, &|n| {
        Money::gp(n).to_string()
    })?;
    for a in &pv.advancements {
        let what = match a["type"].as_str() {
            Some("characteristic") => str_of(&a["stat"]).to_uppercase(),
            _ => rules.skill_name(str_of(&a["skill"])).to_owned(),
        };
        out.push(line(
            format!("advancement {}: {what}", int_of(&a["number"])),
            advancement_value_in(rules, state, a).signed(),
            element_event(db, &snap.chain, a),
        ));
    }
    Ok((out, pv.cv.to_string()))
}

/// Every TV contributor: player CVs, re-rolls and staff, each with its events.
pub fn trace_tv(
    db: &Db,
    rules: &LeagueRules,
    snap: &Snapshot,
    team_id: &str,
) -> Result<(Vec<TraceLine>, String)> {
    let tv = team(rules, snap, team_id);
    let rules = &*rules.for_object(&snap.states[team_id]);
    let mut out = Vec::new();
    for p in &tv.players {
        if p.tv == Money::ZERO && !p.is_active() {
            continue;
        }
        let note = if !p.is_active() {
            format!(" ({})", p.status)
        } else if p.missing_next_game {
            " (misses the next game)".into()
        } else {
            String::new()
        };
        out.push(line(
            format!("{} CV{note}", p.name),
            p.tv.to_string(),
            vec![event::created_by(db, p.id.as_str())?],
        ));
    }
    let reroll_events: Vec<EventId> =
        event::field_events(db, &snap.chain, team_id, "rerolls", snap.seq)?
            .into_iter()
            .map(|e| e.id)
            .collect();
    for g in reroll_tv(rules, tv.roster.as_str(), &snap.states[team_id]) {
        out.push(line(
            format!("{} re-rolls × {}", g.count, g.price),
            g.total.to_string(),
            reroll_events.clone(),
        ));
    }
    for (id, n) in tv.staff.iter().filter(|(_, n)| *n > 0) {
        let cost = rules.staff_cost(id).map(|c| c.0).unwrap_or(Money::ZERO);
        out.push(line(
            format!("{n} {id} × {cost}"),
            cost.times(*n).to_string(),
            event::field_events(db, &snap.chain, team_id, &format!("staff.{id}"), snap.seq)?
                .into_iter()
                .map(|e| e.id)
                .collect(),
        ));
    }
    Ok((out, tv.tv.to_string()))
}

/// Where each effective skill came from.
pub fn trace_skills(
    db: &Db,
    rules: &LeagueRules,
    snap: &Snapshot,
    player_id: &str,
) -> Result<(Vec<TraceLine>, String)> {
    let state = &snap.states[player_id];
    let pv = player(rules, player_id, state);
    let rules = &*rules.for_object(state);
    let hire = event::created_by(db, player_id)?;
    let notes = merge_notes(db, snap, player_id, "skills")?;
    let has = |v: &Value, s: &str| v.as_array().is_some_and(|a| a.iter().any(|x| x == s));
    let mut out: Vec<TraceLine> = rules
        .positional_skills(pv.roster.as_str(), pv.positional.as_str())
        .iter()
        .map(|s| {
            let mut l = line(
                rules.skill_label(pv.roster.as_str(), pv.positional.as_str(), s),
                format!("positional ({})", pv.positional_name),
                vec![hire.clone()],
            );
            // A merge that brought the skill in (retro) or kept it (forward).
            for n in &notes {
                let note = match n.retro {
                    true if has(&n.values[1], s) && !has(&n.values[0], s) => "added by a merge",
                    false if has(&n.values[0], s) && !has(&n.values[1], s) => {
                        "kept by a merge (the new rules drop it)"
                    }
                    _ => continue,
                };
                l.value.push_str(&format!(" · {note}"));
                l.events.push(n.event.clone());
            }
            l
        })
        .collect();
    // Skills the new rules give but a forward-only merge kept off.
    for n in notes.iter().filter(|n| !n.retro) {
        for s in n.values[1].as_array().into_iter().flatten() {
            let s = str_of(s);
            if !has(&n.values[0], s) {
                out.push(line(
                    format!("{} (not held)", rules.skill_name(s)),
                    "withheld by a merge (the new rules add it)",
                    vec![n.event.clone()],
                ));
            }
        }
    }
    for a in pv.advancements.iter().filter(|a| a["skill"].is_string()) {
        out.push(line(
            rules.skill_name(str_of(&a["skill"])),
            format!("advancement {}", int_of(&a["number"])),
            element_event(db, &snap.chain, a),
        ));
    }
    for g in PlayerState::of(state).grants() {
        out.push(line(
            rules.skill_name(str_of(&g["skill"])),
            if g["overrides"].is_string() {
                "granted outside access"
            } else {
                "granted"
            },
            element_event(db, &snap.chain, g),
        ));
    }
    Ok((out, format!("{} skills", pv.skills.len())))
}
