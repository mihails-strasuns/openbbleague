//! Merging another ruleset or preset version into a league (G1, G8).
//!
//! A merge is one event, `league.merge`: a `merge` action that switches the versions in force,
//! then one `revalue` action per object whose state it reconciles. Each mode is a target state;
//! the layer is the difference between the target and what the switch alone gives:
//!
//! - **Retro-active:** the league's history replayed under the new versions
//!   ([`event::states_retro`]). The layer records the state difference; derived values follow
//!   the new rules by themselves.
//! - **Forward-only:** today's valuations. The layer freezes, on each player and team, the old
//!   rule values its valuation needs ([`LeagueRules::with_frozen`]); accumulated state does not
//!   move.
//!
//! Both modes check their outcome: a retro-active merge whose result differs from the replay is
//! an integrity error, and a forward-only merge lists any value it could not keep as a warning.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value, json};

use crate::Money;
use crate::actor::Actor;
use crate::event::{self, Action, Event, Owner, Workspace, expr, owner_rule, owner_user};
use crate::league::{self, League};
use crate::team::rules::LeagueRules;
use crate::team::{PlayerState, TeamState};
use crate::team::{Snapshot, view};
use crate::{ActionVerb, EventKind};
use crate::{Db, Error, PresetVersionId, Result, RulesetVersionId, preset, ruleset};

/// How a merge treats what the league already has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Values become what the whole history gives under the new rules.
    Retro,
    /// Existing values are kept; the new rules apply from the merge on.
    Forward,
}

impl Mode {
    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "retro" | "retro-active" | "retroactive" => Ok(Mode::Retro),
            "forward" | "forward-only" => Ok(Mode::Forward),
            other => Err(Error::Invalid(format!(
                "unknown merge mode '{other}' (retro or forward)"
            ))),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Retro => "retro",
            Mode::Forward => "forward",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Mode::Retro => "retro-active",
            Mode::Forward => "forward-only",
        }
    }
}

/// What to merge: a ruleset version, a preset (`id` or `id@version`), or both. What is left out
/// stays as the league has it.
#[derive(Clone, Debug, Default)]
pub struct Target {
    pub ruleset_version: Option<String>,
    pub preset: Option<String>,
}

/// Merge `target` into the league as one commissioner event.
pub fn merge(
    db: &Db,
    actor: &Actor,
    league: &League,
    target: &Target,
    mode: Mode,
    reason: Option<&str>,
) -> Result<Event> {
    let mut ws = Workspace::begin(db, league.chain()?)?;
    build(&mut ws, actor, league, target, mode)?;
    let reason = reason.filter(|r| !r.trim().is_empty());
    ws.commit(EventKind::LeagueMerge, actor, reason, json!([]))
}

/// The actions (with their warnings) a merge would record, recording nothing (MODEL-025).
pub fn preview(
    db: &Db,
    actor: &Actor,
    league: &League,
    target: &Target,
    mode: Mode,
) -> Result<Vec<Action>> {
    let mut ws = Workspace::begin(db, league.chain()?)?;
    build(&mut ws, actor, league, target, mode)?;
    Ok(ws.actions().to_vec())
    // Dropping the workspace rolls everything back.
}

/// The (ruleset, preset) versions a merge moves to.
type Versions = (RulesetVersionId, PresetVersionId);

fn resolve_target(db: &Db, from: &Versions, target: &Target) -> Result<Versions> {
    let ruleset_version = target
        .ruleset_version
        .as_deref()
        .map(RulesetVersionId::from)
        .unwrap_or_else(|| from.0.clone());
    let version = ruleset::version(db, ruleset_version.as_str())?;
    let preset = match &target.preset {
        Some(spec) => preset::resolve(db, spec)?,
        None => preset::get(db, from.1.as_str())?,
    };
    if preset.ruleset_id != version.ruleset_id {
        return Err(Error::Invalid(match &target.preset {
            Some(_) => format!(
                "preset {} is made for ruleset '{}', not '{}' ({ruleset_version})",
                preset.id, preset.ruleset_id, version.ruleset_id
            ),
            None => format!(
                "the league's preset {} is made for ruleset '{}'; name a preset for '{}'",
                preset.id, preset.ruleset_id, version.ruleset_id
            ),
        }));
    }
    let to = (ruleset_version, preset.id);
    if &to == from {
        return Err(Error::Invalid(format!(
            "the league is already on {} with preset {}",
            to.0, to.1
        )));
    }
    Ok(to)
}

fn build(
    ws: &mut Workspace<'_>,
    actor: &Actor,
    league: &League,
    target: &Target,
    mode: Mode,
) -> Result<()> {
    let db = ws.db();
    actor.require_commissioner_of(league.id, "merging rules into a league")?;
    let chain = league.chain()?.to_owned();
    // A merge would rewrite values a pending event has locked.
    if let Some(p) = event::pending(db, &chain)?.first() {
        return Err(Error::Conflict(format!(
            "e:{} ({}) is pending; sign or correct it before merging rules",
            p.short_id(),
            p.kind
        )));
    }
    let from = league::versions_at(db, league, None)?;
    let to = resolve_target(db, &from, target)?;
    let head = event::head(db, &chain)?.unwrap_or(0);
    let current = event::states_at(db, &chain, head)?;
    let old_rules = LeagueRules::load(db, from.0.as_str(), from.1.as_str())?;
    let new_rules = LeagueRules::load(db, to.0.as_str(), to.1.as_str())?;

    // 1. Switch the versions in force.
    let versions = |v: &Versions| json!({ "ruleset": v.0, "preset": v.1 });
    ws.action(
        ActionVerb::Merge,
        Some(&chain),
        "",
        "league",
        json!({ "mode": mode.as_str(), "from": versions(&from), "to": versions(&to) }),
        owner_user(actor)?,
    );
    let mut what = Vec::new();
    if from.0 != to.0 {
        ws.set(&chain, "ruleset_version", json!(to.0))?;
        what.push(format!("ruleset {} → {}", from.0, to.0));
    }
    if from.1 != to.1 {
        ws.set(&chain, "preset_version", json!(to.1))?;
        what.push(format!("preset {} → {}", from.1, to.1));
    }
    // From and to are on the merge action; each revalue names only the mode.
    let owner = owner_rule("ruleset_merge", json!({ "mode": mode.as_str() }));

    // 2. Reconcile.
    let mut reconciled = 0;
    match mode {
        Mode::Retro => {
            let retro = event::states_retro(db, &chain, head, to.0.as_str(), to.1.as_str())
                .map_err(|e| {
                    Error::Invalid(format!(
                        "the league's history cannot be replayed under {} with preset {}: {e}",
                        to.0, to.1
                    ))
                })?;
            let ids: BTreeSet<&String> = current.keys().chain(retro.keys()).collect();
            for id in ids {
                let (Some(cur), Some(target)) = (current.get(id), retro.get(id)) else {
                    return Err(Error::Integrity(format!(
                        "@{} exists in only one of the history and its replay",
                        crate::id::short(id)
                    )));
                };
                let changes = state_diff(cur, target, id == &chain);
                if changes.is_empty() {
                    continue;
                }
                begin_revalue(ws, id, cur, &owner, json!({}));
                for c in &changes {
                    apply(ws, id, c)?;
                }
                reconciled += 1;
            }
            // The layer must give the replay exactly (the versions aside).
            for (id, target) in &retro {
                let got = ws.state(id)?.clone();
                if without_versions(&got, id == &chain) != without_versions(target, id == &chain) {
                    return Err(Error::Integrity(format!(
                        "the merge does not reproduce the replay of @{}",
                        crate::id::short(id)
                    )));
                }
            }
        }
        Mode::Forward => {
            let changed = expr::changed_leaves(&old_rules.docs(), &new_rules.docs());
            for (id, state) in &current {
                let Some(kind) = valued_kind(state) else {
                    continue;
                };
                let before = valuation(&old_rules, kind, state);
                let unfrozen = valuation(&new_rules, kind, state);
                if unfrozen == before {
                    continue;
                }
                let (frozen, left) = freeze(&new_rules, kind, state, &before, &changed);
                let added: Vec<String> = frozen
                    .keys()
                    .filter(|k| !view_frozen(state).contains_key(*k))
                    .cloned()
                    .collect();
                // What it keeps, field by field: [the value kept, what the new rules give].
                let kept: Map<String, Value> = before
                    .iter()
                    .filter(|(k, v)| {
                        **k != "tv" && unfrozen.get(*k) != Some(*v) && !left.iter().any(|l| l == *k)
                    })
                    .map(|(k, v)| ((*k).to_owned(), json!([v, unfrozen.get(k)])))
                    .collect();
                begin_revalue(
                    ws,
                    id,
                    state,
                    &owner,
                    json!({ "frozen": added, "kept": kept }),
                );
                ws.set(id, "frozen", Value::Object(frozen))?;
                if !left.is_empty() {
                    ws.warn(format!(
                        "{} could not keep its {} under the new rules",
                        label(state),
                        left.join(", ")
                    ))?;
                }
                reconciled += 1;
            }
        }
    }

    // 3. What moved, recorded explicitly on each revalue action (MODEL-017), and what the
    //    league now breaks (MODEL-015).
    let after = snapshot_of(ws, &current, &chain)?;
    let before = Snapshot {
        chain: chain.clone(),
        seq: None,
        states: current.clone(),
    };
    let moved = valuations_moved(&old_rules, &before, &new_rules, &after);
    // An object whose valuation moved with no change of its own still gets its record.
    for id in moved.keys() {
        let has_action = ws
            .actions()
            .iter()
            .any(|a| a.verb == ActionVerb::Revalue && a.targets(id.as_str()));
        if !has_action {
            let state = ws.state(id)?.clone();
            begin_revalue(ws, id, &state, &owner, json!({}));
        }
    }
    record_moves(ws, &moved, &old_rules, &new_rules)?;
    for w in constraint_warnings(&new_rules, &after) {
        ws_warn_first(ws, w)?;
    }
    let mut head_text = format!("{} · {}", what.join(" · "), mode.label());
    if reconciled > 0 {
        head_text.push_str(&format!(" · {reconciled} reconciled"));
    }
    set_summary(ws, 0, head_text)?;
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Retro-active: state differences

/// One change of a reconciliation.
#[derive(Clone, Debug, PartialEq)]
enum Diff {
    Set(String, Value),
    Unset(String),
    Add(String, i64),
}

fn apply(ws: &mut Workspace<'_>, id: &str, c: &Diff) -> Result<()> {
    match c {
        Diff::Set(f, v) => ws.set(id, f, v.clone()),
        Diff::Unset(f) => ws.unset(id, f),
        Diff::Add(f, n) => ws.add(id, f, *n),
    }
}

fn without_versions(v: &Value, is_league: bool) -> Value {
    let mut v = v.clone();
    if is_league && let Some(m) = v.as_object_mut() {
        m.remove("ruleset_version");
        m.remove("preset_version");
    }
    v
}

/// The changes that turn `from` into `to`: objects recurse by key, integers differ by an `add`,
/// anything else is a `set` (or an `unset` of a key `to` lacks). A key that cannot be a field
/// path segment makes its parent one `set`.
fn state_diff(from: &Value, to: &Value, is_league: bool) -> Vec<Diff> {
    let mut out = Vec::new();
    diff_into(
        "",
        &without_versions(from, is_league),
        &without_versions(to, is_league),
        &mut out,
    );
    out
}

fn diff_into(prefix: &str, from: &Value, to: &Value, out: &mut Vec<Diff>) {
    if from == to {
        return;
    }
    let field = |k: &str| {
        if prefix.is_empty() {
            k.to_owned()
        } else {
            format!("{prefix}.{k}")
        }
    };
    match (from, to) {
        (Value::Object(a), Value::Object(b))
            if a.keys()
                .chain(b.keys())
                .all(|k| !k.is_empty() && !k.contains('.')) =>
        {
            let keys: BTreeSet<&String> = a.keys().chain(b.keys()).collect();
            for k in keys {
                match (a.get(k), b.get(k)) {
                    (Some(_), None) => out.push(Diff::Unset(field(k))),
                    (None, Some(v)) => out.push(Diff::Set(field(k), v.clone())),
                    (Some(x), Some(y)) => diff_into(&field(k), x, y, out),
                    (None, None) => {}
                }
            }
        }
        (Value::Number(x), Value::Number(y)) if !prefix.is_empty() => {
            match (x.as_i64(), y.as_i64()) {
                (Some(x), Some(y)) if y.checked_sub(x).is_some() => {
                    out.push(Diff::Add(prefix.to_owned(), y - x))
                }
                _ => out.push(Diff::Set(prefix.to_owned(), to.clone())),
            }
        }
        // The whole state of an object cannot be set; its keys always make field paths here
        // because states are built by field paths.
        _ if prefix.is_empty() => {}
        _ => out.push(Diff::Set(prefix.to_owned(), to.clone())),
    }
}

// ---------------------------------------------------------------------------------------------
// Forward-only: frozen rule values

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Player,
    Team,
}

fn valued_kind(state: &Value) -> Option<Kind> {
    match state["kind"].as_str() {
        Some("player") => Some(Kind::Player),
        Some("team") if !TeamState::of(state).is_void() => Some(Kind::Team),
        _ => None,
    }
}

fn view_frozen(state: &Value) -> Map<String, Value> {
    crate::team::rules::frozen_of(state)
        .cloned()
        .unwrap_or_default()
}

/// What a merge keeps (forward) or records as moved (retro): a player's fee, CV, TV
/// contribution, characteristics and skills; a team's re-roll and staff TV. Values come from the
/// rules overlaid with the object's frozen values.
fn valuation(rules: &LeagueRules, kind: Kind, state: &Value) -> BTreeMap<&'static str, Value> {
    let mut out = BTreeMap::new();
    match kind {
        Kind::Player => {
            let p = view::player(rules, "", state);
            out.insert("fee", json!(p.fee));
            out.insert("cv", json!(p.cv));
            out.insert("tv", json!(p.tv));
            for (s, v) in &p.stats {
                out.insert(*s, json!(v));
            }
            out.insert("skills", json!(p.skills));
        }
        Kind::Team => {
            let (rerolls, staff) = view::team_goods(rules, state);
            out.insert("rerolls", json!(rerolls));
            out.insert("staff", json!(staff));
        }
    }
    out
}

fn with_frozen_state(state: &Value, frozen: &Map<String, Value>) -> Value {
    let mut s = state.clone();
    s["frozen"] = Value::Object(frozen.clone());
    s
}

/// Whether a changed leaf can concern this object: another roster's entries cannot.
fn in_scope(reference: &str, state: &Value) -> bool {
    match reference.strip_prefix("teams.json#teams/") {
        Some(rest) => rest.split('/').next() == state["roster"].as_str(),
        None => true,
    }
}

/// The frozen values that keep `before` under `rules`, and the valuation fields still differing.
fn freeze(
    rules: &LeagueRules,
    kind: Kind,
    state: &Value,
    before: &BTreeMap<&'static str, Value>,
    changed: &[(String, Option<Value>, Option<Value>)],
) -> (Map<String, Value>, Vec<String>) {
    let existing = view_frozen(state);
    let candidates: Vec<&(String, Option<Value>, Option<Value>)> = changed
        .iter()
        .filter(|(r, _, _)| !existing.contains_key(r) && in_scope(r, state))
        .collect();
    let after = valuation(rules, kind, state);
    let old = |l: &Option<Value>| l.clone().unwrap_or(Value::Null);
    // Each leaf that moves the valuation on its own.
    let mut frozen = existing.clone();
    for (r, l, _) in &candidates {
        let mut one = existing.clone();
        one.insert(r.clone(), old(l));
        if valuation(rules, kind, &with_frozen_state(state, &one)) != after {
            frozen.insert(r.clone(), old(l));
        }
    }
    let differing = |f: &Map<String, Value>| -> Vec<String> {
        let got = valuation(rules, kind, &with_frozen_state(state, f));
        before
            .iter()
            .filter(|(k, v)| got.get(*k) != Some(*v))
            .map(|(k, _)| (*k).to_owned())
            .collect()
    };
    let left = differing(&frozen);
    if left.is_empty() {
        return (frozen, left);
    }
    // Leaves that only matter together: freeze every candidate.
    let mut all = existing;
    for (r, l, _) in &candidates {
        all.insert(r.clone(), old(l));
    }
    let left_all = differing(&all);
    (all, left_all)
}

// ---------------------------------------------------------------------------------------------
// Records and warnings

fn label(state: &Value) -> String {
    match state["kind"].as_str() {
        Some("player") => format!("'{}'", state["name"].as_str().unwrap_or("?")),
        _ => state["name"]
            .as_str()
            .or_else(|| state["slug"].as_str())
            .unwrap_or("?")
            .to_owned(),
    }
}

fn begin_revalue(ws: &mut Workspace<'_>, id: &str, state: &Value, owner: &Owner, inputs: Value) {
    ws.action(
        ActionVerb::Revalue,
        Some(id),
        "",
        &label(state),
        inputs,
        owner.clone(),
    );
}

fn snapshot_of(
    ws: &mut Workspace<'_>,
    current: &BTreeMap<String, Value>,
    chain: &str,
) -> Result<Snapshot> {
    let mut states = BTreeMap::new();
    for id in current.keys() {
        states.insert(id.clone(), ws.state(id)?.clone());
    }
    Ok(Snapshot {
        chain: chain.to_owned(),
        seq: None,
        states,
    })
}

/// Per object, the valuation fields that differ before and after, as `{field: [before, after]}`;
/// a team also records its whole TV.
fn valuations_moved(
    old_rules: &LeagueRules,
    before: &Snapshot,
    new_rules: &LeagueRules,
    after: &Snapshot,
) -> BTreeMap<String, Value> {
    let mut out = BTreeMap::new();
    for (id, b_state) in &before.states {
        let Some(a_state) = after.states.get(id) else {
            continue;
        };
        let Some(kind) = valued_kind(b_state) else {
            continue;
        };
        let mut record = Map::new();
        match kind {
            Kind::Player => {
                let b = valuation(old_rules, kind, b_state);
                let a = valuation(new_rules, kind, a_state);
                for (k, v) in &b {
                    if a.get(k) != Some(v) && *k != "tv" {
                        record.insert((*k).to_owned(), json!([v, a.get(k)]));
                    }
                }
            }
            Kind::Team => {
                if after.teams().iter().all(|(t, _)| *t != id) {
                    continue;
                }
                let b = view::team(old_rules, before, id).tv;
                let a = view::team(new_rules, after, id).tv;
                if a != b {
                    record.insert("tv".into(), json!([b, a]));
                }
            }
        }
        if !record.is_empty() {
            out.insert(id.clone(), Value::Object(record));
        }
    }
    out
}

/// Put each record on its object's revalue action, with a summary saying what moved.
fn record_moves(
    ws: &mut Workspace<'_>,
    moved: &BTreeMap<String, Value>,
    old_rules: &LeagueRules,
    new_rules: &LeagueRules,
) -> Result<()> {
    let n = ws.actions().len();
    for i in 1..n {
        let a = ws.actions()[i].clone();
        let Some(id) = a.target_object.clone() else {
            continue;
        };
        let state = ws.state(&id)?.clone();
        let mut parts: Vec<String> = Vec::new();
        if let Some(Value::Object(m)) = moved.get(id.as_str()) {
            set_input(ws, i, "revalued", Value::Object(m.clone()))?;
            for (k, v) in m {
                if k == "skills" {
                    parts.push(skills_moved(&v[0], &v[1], old_rules, new_rules));
                } else {
                    parts.push(format!("{k} {} → {}", shown(k, &v[0]), shown(k, &v[1])));
                }
            }
        }
        for c in &a.changes {
            if c.field == "frozen" {
                match a.inputs["kept"].as_object().filter(|k| !k.is_empty()) {
                    Some(kept) => {
                        for (k, v) in kept {
                            parts.push(if k == "skills" {
                                format!(
                                    "keeps its skills (the new rules: {})",
                                    skills_moved(&v[0], &v[1], old_rules, new_rules)
                                        .trim_start_matches("skills ")
                                )
                            } else {
                                format!(
                                    "keeps {k} {} (the new rules: {})",
                                    shown(k, &v[0]),
                                    shown(k, &v[1])
                                )
                            });
                        }
                    }
                    None => {
                        let n = a.inputs["frozen"].as_array().map_or(0, Vec::len);
                        parts.push(format!("keeps {n} old rule value(s)"));
                    }
                }
            } else if let (event::Op::Add, Some(d)) = (c.op, c.value.as_i64()) {
                parts.push(format!("{} {}", c.field, signed(&c.field, d)));
            } else {
                parts.push(format!("{} changed", c.field));
            }
        }
        set_summary(ws, i, format!("{} · {}", label(&state), parts.join(" · ")))?;
    }
    Ok(())
}

/// `skills +Hit and Run -Catch`, by name under the rules each side was valued with.
fn skills_moved(
    old: &Value,
    new: &Value,
    old_rules: &LeagueRules,
    new_rules: &LeagueRules,
) -> String {
    let ids = |v: &Value| -> BTreeSet<String> {
        v.as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| x.as_str().map(str::to_owned))
            .collect()
    };
    let (a, b) = (ids(old), ids(new));
    let mut parts: Vec<String> = b
        .difference(&a)
        .map(|s| format!("+{}", new_rules.skill_name(s)))
        .collect();
    parts.extend(
        a.difference(&b)
            .map(|s| format!("-{}", old_rules.skill_name(s))),
    );
    format!("skills {}", parts.join(" "))
}

fn is_money(field: &str) -> bool {
    ["fee", "cv", "tv", "treasury"].contains(&field.rsplit('.').next().unwrap_or(field))
}

fn shown(field: &str, v: &Value) -> String {
    match v.as_i64() {
        Some(n) if is_money(field) => Money::gp(n).to_string(),
        _ => match v {
            Value::Array(a) => a
                .iter()
                .map(|x| {
                    x.as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| x.to_string())
                })
                .collect::<Vec<_>>()
                .join(", "),
            Value::Null => "-".into(),
            other => other.to_string(),
        },
    }
}

fn signed(field: &str, n: i64) -> String {
    let text = if is_money(field) {
        Money::gp(n).abs().to_string()
    } else {
        n.abs().to_string()
    };
    format!("{}{text}", if n < 0 { "-" } else { "+" })
}

fn set_input(ws: &mut Workspace<'_>, action: usize, key: &str, value: Value) -> Result<()> {
    ws.input_at(action, key, value)
}

fn set_summary(ws: &mut Workspace<'_>, action: usize, text: String) -> Result<()> {
    ws.summarize_at(action, text)
}

fn ws_warn_first(ws: &mut Workspace<'_>, w: String) -> Result<()> {
    ws.warn_at(0, w)
}

/// What the league breaks under the new rules: a positional over its maximum, too many
/// players, re-rolls or staff over their maximum (MODEL-015). Literal text: it describes the
/// rules being merged in, not the rules in force where the event is shown.
fn constraint_warnings(rules: &LeagueRules, snap: &Snapshot) -> Vec<String> {
    let mut out = Vec::new();
    for (id, team) in snap.teams() {
        let name = TeamState::of(team).name();
        let roster = TeamState::of(team).roster();
        let active: Vec<&Value> = snap
            .players_of(id)
            .into_iter()
            .map(|(_, p)| p)
            .filter(|p| PlayerState::of(p).is_active())
            .collect();
        let mut per: BTreeMap<&str, i64> = BTreeMap::new();
        for p in &active {
            *per.entry(PlayerState::of(p).positional()).or_default() += 1;
        }
        for (pos, n) in per {
            let max = rules
                .positional(roster, pos)
                .and_then(|p| p["qty_max"].as_i64());
            if let Some(max) = max
                && n > max
            {
                out.push(format!(
                    "{name} has {n} {} (max {max} under the new rules)",
                    rules.positional_name(roster, pos)
                ));
            }
        }
        if active.len() as i64 > rules.max_players() {
            out.push(format!(
                "{name} has {} players (max {} under the new rules)",
                active.len(),
                rules.max_players()
            ));
        }
        let rerolls = TeamState::of(team).rerolls();
        if rerolls > rules.reroll_max() {
            out.push(format!(
                "{name} has {rerolls} re-rolls (max {} under the new rules)",
                rules.reroll_max()
            ));
        }
        for (s, n) in TeamState::of(team).staff_all() {
            let max = rules.staff(&s).and_then(|x| x["max"].as_i64()).unwrap_or(0);
            if max > 0 && n > max {
                out.push(format!(
                    "{name} has {n} {s} (max {max} under the new rules)"
                ));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::team::{self, Args, Verb};
    use crate::{Role, user};

    #[test]
    fn merge_modes_take_their_spellings() {
        for (typed, mode) in [
            ("retro", Mode::Retro),
            ("retro-active", Mode::Retro),
            ("retroactive", Mode::Retro),
            ("forward", Mode::Forward),
            ("forward-only", Mode::Forward),
        ] {
            assert_eq!(Mode::parse(typed).unwrap(), mode, "{typed}");
            assert_eq!(Mode::parse(mode.as_str()).unwrap(), mode);
        }
        assert!(Mode::parse("Retro").is_err());
        assert!(Mode::parse("").is_err());
    }

    #[test]
    fn diffs_add_integers_set_the_rest_and_unset_missing_keys() {
        let from = json!({ "kind": "player", "spp": 4, "name": "A", "gone": 1,
                           "fee": { "add": -10 }, "skills": ["block"] });
        let to = json!({ "kind": "player", "spp": 9, "name": "B", "new": true,
                         "fee": { "add": -10 }, "skills": ["block", "dodge"] });
        assert_eq!(
            state_diff(&from, &to, false),
            vec![
                Diff::Unset("gone".into()),
                Diff::Set("name".into(), json!("B")),
                Diff::Set("new".into(), json!(true)),
                Diff::Set("skills".into(), json!(["block", "dodge"])),
                Diff::Add("spp".into(), 5),
            ]
        );
    }

    #[test]
    fn a_key_that_is_no_field_segment_sets_its_parent_whole() {
        let from = json!({ "frozen": { "teams.json#teams/dwarf/x": 1 } });
        let to = json!({ "frozen": { "teams.json#teams/dwarf/x": 2 } });
        assert_eq!(
            state_diff(&from, &to, false),
            vec![Diff::Set("frozen".into(), to["frozen"].clone())]
        );
    }

    #[test]
    fn the_league_versions_are_not_part_of_the_diff() {
        let from = json!({ "ruleset_version": "a", "preset_version": "p", "name": "Cup" });
        let to = json!({ "ruleset_version": "b", "preset_version": "q", "name": "Cup" });
        assert!(state_diff(&from, &to, true).is_empty());
        assert_eq!(state_diff(&from, &to, false).len(), 2);
    }

    /// A Grail Knight hired before the errata, with the rules on either side.
    fn knight() -> (Value, LeagueRules, LeagueRules) {
        let db = Db::open_in_memory().unwrap();
        ruleset::import_dir(
            &db,
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/rulesets"),
        )
        .unwrap();
        let admin = Actor::site_admin(user::bootstrap_admin(&db, "admin", "Admin").unwrap());
        user::create(&db, &admin, "alice", "Alice").unwrap();
        let cup =
            league::create_with_preset(&db, &admin, "cup", "Cup", "bb2025_base", None, "admin")
                .unwrap();
        let bob = league::actor(&db, &cup, user::get(&db, "admin").unwrap(), None).unwrap();
        league::add_member(&db, &bob, &cup, "alice", Role::Coach).unwrap();
        let alice = league::actor(&db, &cup, user::get(&db, "alice").unwrap(), None).unwrap();
        team::create(&db, &alice, &cup, "Reavers", "bretonnian", None, None).unwrap();
        let args = Args {
            values: vec!["Gawain".into()],
            ..Args::default()
        };
        let e = team::act(&db, &alice, &cup, Verb::Buy, "hire.grail_knight", &args).unwrap();
        let state = e
            .actions
            .iter()
            .flat_map(|a| &a.changes)
            .map(|c| event::current_state(&db, c.object_id.as_str()).unwrap())
            .find(|s| s["kind"] == "player")
            .unwrap();
        let preset = "bb2025-standard@1";
        (
            state,
            LeagueRules::load(&db, "bb2025_base", preset).unwrap(),
            LeagueRules::load(&db, "bb2025_e1_2026_12_09", preset).unwrap(),
        )
    }

    #[test]
    fn freezing_keeps_exactly_the_leaves_that_matter() {
        let (state, old, new) = knight();
        let before = valuation(&old, Kind::Player, &state);
        assert_ne!(valuation(&new, Kind::Player, &state), before);
        let changed = expr::changed_leaves(&old.docs(), &new.docs());
        let (frozen, left) = freeze(&new, Kind::Player, &state, &before, &changed);
        assert!(left.is_empty(), "{left:?}");
        // Only the knight's own entries, not every change the errata makes.
        assert!(!frozen.is_empty());
        assert!(
            frozen.keys().all(|k| k.contains("grail_knight")),
            "{frozen:?}"
        );
        let kept = valuation(&new, Kind::Player, &with_frozen_state(&state, &frozen));
        assert_eq!(kept, before);
    }

    #[test]
    fn what_cannot_be_frozen_is_left_over() {
        let (state, old, new) = knight();
        let before = valuation(&old, Kind::Player, &state);
        let (frozen, left) = freeze(&new, Kind::Player, &state, &before, &[]);
        assert!(frozen.is_empty());
        for f in ["fee", "cv", "st"] {
            assert!(left.iter().any(|l| l == f), "{f} in {left:?}");
        }
    }
}
