//! Teams and players: verbs applied to paths.
//!
//! Every command builds one event through a [`Workspace`]. Stored changes use object ids and
//! object-relative fields; names live only in state. Rule values an action used are recorded
//! in its inputs; valuations (characteristics, CV, TV) are derived in [`view`] at read time.

pub mod path;
pub mod rules;
pub mod state;
pub mod view;

use serde_json::{Value, json};

use crate::actor::{Actor, Role};
use crate::event::{self, Event, Workspace, expr, owner_rule, owner_user};
use crate::league::{self, League};
use crate::{ActionVerb, EventKind};
use crate::{Db, Error, EventId, Handle, Money, ObjectId, PlayerStatus, Result, TeamPhase, user};

pub use path::{Node, Path, PlayerField, Resolved, Snapshot, TeamField, quote};
pub use rules::LeagueRules;
pub use state::{PlayerState, TeamState};
pub use view::{PlayerView, TeamView, TraceLine};

/// The verbs a path takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verb {
    Buy,
    Sell,
    Set,
    Add,
    Sub,
}

impl From<Verb> for ActionVerb {
    fn from(v: Verb) -> Self {
        match v {
            Verb::Buy => ActionVerb::Buy,
            Verb::Sell => ActionVerb::Sell,
            Verb::Set => ActionVerb::Set,
            Verb::Add => ActionVerb::Add,
            Verb::Sub => ActionVerb::Sub,
        }
    }
}

impl From<Verb> for EventKind {
    fn from(v: Verb) -> Self {
        match v {
            Verb::Buy => EventKind::TeamBuy,
            Verb::Sell => EventKind::TeamSell,
            Verb::Set => EventKind::TeamSet,
            Verb::Add => EventKind::TeamAdd,
            Verb::Sub => EventKind::TeamSub,
        }
    }
}

impl Verb {
    pub fn as_str(self) -> &'static str {
        match self {
            Verb::Buy => "buy",
            Verb::Sell => "sell",
            Verb::Set => "set",
            Verb::Add => "add",
            Verb::Sub => "sub",
        }
    }
}

/// Arguments of a verb besides its path.
#[derive(Clone, Debug, Default)]
pub struct Args {
    /// Positional arguments: a name for `hire`, a count, a value.
    pub values: Vec<String>,
    pub number: Option<i64>,
    pub kind: Option<String>,
    pub roll: Option<String>,
    pub reason: Option<String>,
}

/// Money as `1,000k`, `-100k`, or plain gold when not a whole thousand.
/// Summary template parts (see [`event::render_summary`]): literal text.
fn lit(s: impl Into<String>) -> Value {
    Value::String(s.into())
}

/// A summary part showing a value of the rules, e.g. a positional's name.
fn rule_text(reference: &str, default: &str) -> Value {
    json!({ "$rule": reference, "default": default })
}

/// A template part: the value at `path` of the league's rules (`league.json`), with the code's
/// fallback for a ruleset without it.
fn league_rule(path: &str, default: Value) -> Value {
    json!({ "$rule": format!("league.json#{path}"), "default": default })
}

/// A price for selling something an object owns: the value a forward-only merge froze on it, or
/// else the rule reference.
fn frozen_or_rule(state: &Value, reference: &Value) -> Value {
    let frozen = reference["rule"]
        .as_str()
        .and_then(|r| rules::frozen_of(state)?.get(r))
        .filter(|v| !v.is_null());
    match frozen {
        Some(v) => v.clone(),
        None => rules::expr(reference),
    }
}

/// A summary part showing what change `i` of the action applied.
fn changed(i: usize, fmt: &str) -> Value {
    json!({ "$change": i, "fmt": fmt })
}

fn roster_text(roster: &str) -> Value {
    rule_text(&format!("teams.json#teams/{roster}/name"), roster)
}

fn positional_text(roster: &str, positional: &str) -> Value {
    rule_text(
        &format!("teams.json#teams/{roster}/positionals/{positional}/name"),
        positional,
    )
}

fn skill_text(skill: &str) -> Value {
    rule_text(&format!("skills.json#skills/{skill}/name"), skill)
}

fn parse_count(s: &str) -> Result<i64> {
    match s.parse::<i64>() {
        Ok(n) if n >= 0 && s.chars().all(|c| c.is_ascii_digit()) => Ok(n),
        _ => Err(Error::Invalid(format!("'{s}' is not a whole number"))),
    }
}

fn parse_positive(s: &str) -> Result<i64> {
    match parse_count(s)? {
        0 => Err(Error::Invalid("the count must be at least 1".into())),
        n => Ok(n),
    }
}

fn spaced(kind: &str) -> String {
    kind.replace('_', " ")
}

fn name_check(kind: &str, name: &str) -> Result<()> {
    user::validate_name(kind, name)?;
    if name.starts_with('@') {
        return Err(Error::Invalid(format!(
            "invalid {kind} '{name}': must not start with @ (that marks an id)"
        )));
    }
    Ok(())
}

fn int_of(v: &Value) -> i64 {
    v.as_i64().unwrap_or(0)
}

pub(crate) fn str_of(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}

// ---------------------------------------------------------------------------------------------
// Reading a league

/// Every object of the league at a position (`at`: an event id or prefix; default: now).
pub fn snapshot(db: &Db, league: &League, at: Option<&str>) -> Result<Snapshot> {
    let chain = league.chain()?.to_owned();
    match at {
        None => {
            let mut stmt = db.conn.prepare(
                "SELECT o.id, s.state FROM object o JOIN object_state s ON s.object_id = o.id \
                 WHERE o.chain = ?1",
            )?;
            let rows = stmt
                .query_map([&chain], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let states = rows
                .into_iter()
                .map(|(id, s)| Ok((id, serde_json::from_str(&s)?)))
                .collect::<Result<_>>()?;
            Ok(Snapshot {
                chain,
                seq: None,
                states,
            })
        }
        Some(spec) => {
            let e = event::find(db, &chain, spec)?;
            Ok(Snapshot {
                states: event::states_at(db, &chain, e.seq)?,
                chain,
                seq: Some(e.seq),
            })
        }
    }
}

/// The league now, as an open event sees it: stored states overlaid with the event's own
/// changes so far, so a later action can name what an earlier one created.
pub fn snapshot_in(ws: &Workspace<'_>, league: &League) -> Result<Snapshot> {
    let mut snap = snapshot(ws.db(), league, None)?;
    for (id, state) in ws.working_states() {
        snap.states.insert(id.clone(), state.clone());
    }
    Ok(snap)
}

/// The rules in force at a snapshot's position.
pub fn rules_at(db: &Db, league: &League, snap: &Snapshot) -> Result<LeagueRules> {
    let state = snap
        .states
        .get(&snap.chain)
        .ok_or_else(|| Error::Invalid(format!("league '{}' did not exist yet", league.slug)))?;
    LeagueRules::load(
        db,
        str_of(&state["ruleset_version"]),
        str_of(&state["preset_version"]),
    )
}

/// The handle of the user whose object is `object`; `@` and a short id for an unknown one.
pub fn handle_of(db: &Db, object: &str) -> Handle {
    db.conn
        .query_row(
            "SELECT handle FROM app_user WHERE object_id = ?1",
            [object],
            |r| r.get(0),
        )
        .unwrap_or_else(|_| Handle::from(format!("@{}", crate::id::short(object))))
}

fn require_coach_member(db: &Db, league: &League, handle: &str) -> Result<ObjectId> {
    let u = user::get(db, handle)?;
    if !league::roles_of(db, league.id, u.id)?.contains(&Role::Coach) {
        return Err(Error::Invalid(format!(
            "{handle} is not a coach in {} (add them with `member add {handle} coach`)",
            league.slug
        )));
    }
    u.object_id
        .ok_or_else(|| Error::Invalid(format!("user '{handle}' has no object yet")))
}

/// Teams in the league that a removed coach still coaches: warn-worthy after `member remove`.
pub fn orphaned_teams(db: &Db, league: &League, handle: &str) -> Result<Vec<String>> {
    let u = user::get(db, handle)?;
    if league::roles_of(db, league.id, u.id)?.contains(&Role::Coach) {
        return Ok(vec![]);
    }
    let Some(me) = u.object_id else {
        return Ok(vec![]);
    };
    let snap = snapshot(db, league, None)?;
    Ok(snap
        .coached_by(me.as_str())
        .into_iter()
        .map(|t| TeamState::of(&snap.states[t]).name().to_owned())
        .collect())
}

// ---------------------------------------------------------------------------------------------
// Permissions

fn require_writer(actor: &Actor, league: &League) -> Result<()> {
    match actor.role {
        Role::Commissioner | Role::Coach if actor.league_id == Some(league.id) => Ok(()),
        _ => Err(Error::PermissionDenied(format!(
            "{} is acting as {} in {}; only coaches and commissioners change teams",
            actor.user.handle, actor.role, league.slug
        ))),
    }
}

fn require_own_team(db: &Db, actor: &Actor, snap: &Snapshot, team: &str) -> Result<()> {
    if actor.role != Role::Coach {
        return Ok(());
    }
    let state = &snap.states[team];
    if actor.user.object_str() == Some(TeamState::of(state).coach()) {
        return Ok(());
    }
    Err(Error::PermissionDenied(format!(
        "not your team: {} is coached by {}",
        TeamState::of(state).name(),
        handle_of(db, TeamState::of(state).coach())
    )))
}

fn require_reason(actor: &Actor, verb: Verb, args: &Args) -> Result<()> {
    if actor.role == Role::Commissioner
        && matches!(verb, Verb::Set | Verb::Add | Verb::Sub)
        && args.reason.as_deref().is_none_or(|r| r.trim().is_empty())
    {
        return Err(Error::Invalid(format!(
            "a commissioner `{}` is an override: give --reason",
            verb.as_str()
        )));
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Team creation and readiness

/// `team new NAME ROSTER [--coach H] [--choice X]`.
pub fn create(
    db: &Db,
    actor: &Actor,
    league: &League,
    name: &str,
    roster: &str,
    coach: Option<&str>,
    choice: Option<&str>,
) -> Result<Event> {
    let mut ws = Workspace::begin(db, league.chain()?)?;
    create_in(&mut ws, actor, league, name, roster, coach, choice)?;
    ws.commit(EventKind::TeamNew, actor, None, json!([]))
}

/// `team new` as one action of an open event.
pub fn create_in(
    ws: &mut Workspace<'_>,
    actor: &Actor,
    league: &League,
    name: &str,
    roster: &str,
    coach: Option<&str>,
    choice: Option<&str>,
) -> Result<()> {
    let db = ws.db();
    require_writer(actor, league)?;
    let coach_object = match actor.role {
        Role::Coach => match coach {
            Some(h) if h != actor.user.handle => {
                return Err(Error::PermissionDenied(
                    "a coach creates teams only for themselves".into(),
                ));
            }
            _ => require_coach_member(db, league, actor.user.handle.as_str())?,
        },
        _ => match coach {
            Some(h) => require_coach_member(db, league, h)?,
            None => {
                return Err(Error::Invalid(
                    "name the team's coach with --coach (a coach member of the league)".into(),
                ));
            }
        },
    };
    name_check("team name", name)?;
    let snap = snapshot_in(ws, league)?;
    if snap.team_named(name).is_some() {
        return Err(Error::Conflict(format!(
            "a team named '{name}' already exists in {}",
            league.slug
        )));
    }
    let rules = rules_at(db, league, &snap)?;
    if rules.roster(roster).is_none() {
        return Err(rules::unknown("roster", roster, &rules.roster_ids()));
    }
    let choices = rules.choices(roster);
    let mut warnings = Vec::new();
    match (choice, choices.is_empty()) {
        (Some(c), true) => {
            return Err(Error::Invalid(format!(
                "the {} roster has no league or favoured-of choice; drop --choice {c}",
                rules.roster_name(roster)
            )));
        }
        (Some(c), false) if !choices.iter().any(|x| x == c) => {
            return Err(rules::unknown("choice", c, &choices));
        }
        (None, false) => warnings.push(vec![
            lit("the "),
            roster_text(roster),
            lit(format!(
                " roster has a choice to make (--choice one of: {})",
                choices.join(", ")
            )),
        ]),
        _ => {}
    }
    let (_, budget_ref) = rules.draft_budget();
    let staff: serde_json::Map<String, Value> = rules
        .staff_ids()
        .into_iter()
        .map(|s| (s, json!(0)))
        .collect();
    ws.action(
        ActionVerb::New,
        None,
        "",
        name,
        json!({ "budget": budget_ref.clone() }),
        owner_user(actor)?,
    );
    let team = ws.create(
        "team",
        json!({
            "name": name,
            "roster": roster,
            "choice": choice,
            "coach": coach_object,
            "phase": TeamPhase::Draft,
            "treasury": rules::expr(&budget_ref),
            "rerolls": 0,
            "fans": expr::rule("league.json#draft/dedicated_fans/start", Some(json!(0))),
            "staff": staff,
        }),
    )?;
    for w in warnings {
        ws.warn_parts(w)?;
    }
    let created = ws.last_change()?;
    ws.summarize_parts(vec![
        lit(format!("{} (", quote(name))),
        roster_text(roster),
        lit(") · treasury "),
        json!({ "$change": created, "field": "treasury", "fmt": "money" }),
    ])?;
    let _ = team;
    Ok(())
}

/// What [`ready`] recorded: the team's `team.ready`, and after a post-game the server's
/// expensive-mistakes roll when the treasury was at the threshold or more (EVENT-028).
#[derive(Clone, Debug)]
pub struct Ready {
    pub ready: Event,
    pub mistakes: Option<Event>,
}

/// `team ready [TEAM]`: the draft, or the post-game of the team's last match, is over. Ending a
/// post-game clears Miss Next Game for injuries from before that match ("Prepare for Next
/// Fixture"), and the server then rolls expensive mistakes in a layer of its own, in the same
/// transaction.
pub fn ready(
    db: &Db,
    actor: &Actor,
    league: &League,
    team: Option<&str>,
    dice: &mut dyn crate::dice::Dice,
) -> Result<Ready> {
    require_writer(actor, league)?;
    let server = user::server(db)?;
    db.transaction(|| {
        let mut ws = Workspace::begin(db, league.chain()?)?;
        let (team_id, postgame) = ready_phase_in(&mut ws, actor, league, team)?;
        let ready = ws.commit(EventKind::TeamReady, actor, None, json!([]))?;
        let mistakes = if postgame {
            expensive_mistakes(db, league, &server, &team_id, dice)?
        } else {
            None
        };
        Ok(Ready { ready, mistakes })
    })
}

/// `team ready` as one action of an open event: ending the draft only. A post-game ends with
/// [`ready`] on its own, since the server's roll follows it.
pub fn ready_in(
    ws: &mut Workspace<'_>,
    actor: &Actor,
    league: &League,
    team: Option<&str>,
) -> Result<()> {
    let snap = snapshot_in(ws, league)?;
    let resolved = resolve_team(&snap, actor, team)?;
    if TeamState::of(&snap.states[&resolved]).phase() == TeamPhase::Postgame {
        return Err(Error::Invalid(format!(
            "{} ends its post-game with `team ready` on its own: the server rolls expensive \
             mistakes after it",
            TeamState::of(&snap.states[&resolved]).name()
        )));
    }
    ready_phase_in(ws, actor, league, team).map(drop)
}

/// The actions of `team.ready`; returns the team and whether a post-game ended.
fn ready_phase_in(
    ws: &mut Workspace<'_>,
    actor: &Actor,
    league: &League,
    team: Option<&str>,
) -> Result<(String, bool)> {
    let db = ws.db();
    require_writer(actor, league)?;
    let snap = snapshot_in(ws, league)?;
    let resolved = resolve_team(&snap, actor, team)?;
    require_own_team(db, actor, &snap, &resolved)?;
    let rules = rules_at(db, league, &snap)?;
    let state = &snap.states[&resolved];
    if TeamState::of(state).phase() == TeamPhase::Ready {
        return Err(Error::Conflict(format!(
            "{} is already ready",
            TeamState::of(state).name()
        )));
    }
    let postgame = TeamState::of(state).phase() == TeamPhase::Postgame;
    // An unused roll would leave its advancement undefined (G4).
    if let Some((_, p)) = snap
        .players_of(&resolved)
        .into_iter()
        .find(|(_, p)| unused_roll(p).is_some())
    {
        return Err(Error::Conflict(format!(
            "{} has an unused advancement roll; take that advancement first",
            quote(PlayerState::of(p).name())
        )));
    }
    ws.action(
        ActionVerb::Ready,
        Some(&resolved),
        "phase",
        team.unwrap_or(TeamState::of(state).name()),
        json!({}),
        owner_user(actor)?,
    );
    let active = snap
        .players_of(&resolved)
        .iter()
        .filter(|(_, p)| PlayerState::of(p).is_active())
        .count() as i64;
    if !postgame && active < rules.min_players() {
        ws.warn_parts(vec![
            lit(format!(
                "{} has {active} players; a drafted team needs at least ",
                TeamState::of(state).name()
            )),
            league_rule("draft/min_players", json!(11)),
        ])?;
    }
    ws.set(&resolved, "phase", json!(TeamPhase::Ready))?;
    let team_name = quote(TeamState::of(state).name());
    ws.summarize(if postgame {
        format!("{team_name} · post-game done")
    } else {
        format!("{team_name} · phase ready")
    })?;
    if postgame {
        // Prepare for Next Fixture: players who missed this match have recovered. Injuries
        // from this match itself make their players miss the next one.
        let this_match = TeamState::of(state).postgame_match().to_owned();
        for (p, player) in snap.players_of(&resolved) {
            if !PlayerState::of(player).is_active() {
                continue;
            }
            let recovered: Vec<&Value> = view::unrecovered(player)
                .into_iter()
                .filter(|i| i["match"] != this_match.as_str())
                .collect();
            if recovered.is_empty() {
                continue;
            }
            ws.action(
                ActionVerb::Recover,
                Some(p),
                "recovered",
                &format!("{team_name}.{}", quote(PlayerState::of(player).name())),
                json!({ "match": this_match }),
                owner_rule("prepare_for_next_fixture", json!({ "match": this_match })),
            );
            let mut names = Vec::new();
            for i in recovered {
                ws.set(
                    p,
                    &format!("recovered.{}", str_of(&i["id"])),
                    json!(this_match),
                )?;
                names.push(str_of(&i["name"]).to_owned());
            }
            ws.summarize(format!(
                "{team_name}.{} missed the match ({}); fit for the next",
                quote(PlayerState::of(player).name()),
                names.join(", ")
            ))?;
        }
    }
    Ok((resolved, postgame))
}

/// The server's expensive-mistakes roll at the end of a post-game (EVENT-028): looked up with
/// the treasury now; the change is literal, with the table row and dice as inputs (decision H).
fn expensive_mistakes(
    db: &Db,
    league: &League,
    server: &user::User,
    team: &str,
    dice: &mut dyn crate::dice::Dice,
) -> Result<Option<Event>> {
    let server = Actor::server(server.clone(), Some(league.id));
    let mut ws = Workspace::begin(db, league.chain()?)?;
    let snap = snapshot_in(&ws, league)?;
    let rules = rules_at(db, league, &snap)?;
    let state = &snap.states[team];
    let treasury = TeamState::of(state).treasury().as_gp();
    let em = rules
        .value_at("league.json#expensive_mistakes")
        .cloned()
        .unwrap_or(Value::Null);
    let threshold = em["threshold"].as_i64().unwrap_or(100_000);
    if em.is_null() || treasury < threshold {
        return Ok(None);
    }
    let band = em["bands"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|b| {
            treasury >= int_of(&b["treasury_min"])
                && b["treasury_max"].as_i64().is_none_or(|m| treasury <= m)
        })
        .cloned()
        .ok_or_else(|| {
            Error::Invalid(format!(
                "no expensive-mistakes band covers a treasury of {}",
                Money::gp(treasury)
            ))
        })?;
    let d6 = i64::from(dice.roll(6)?);
    let outcome = str_of(&band["results"][d6.to_string()]).to_owned();
    let effect = em["outcomes"][&outcome]["effect"].clone();
    let outcome_name = em["outcomes"][&outcome]["name"]
        .as_str()
        .unwrap_or(&outcome)
        .to_owned();
    let mult = effect["multiplier"].as_i64().unwrap_or(10_000);
    let (extra, change, detail) = match str_of(&effect["type"]) {
        "lose" => {
            let d3 = i64::from(dice.roll(3)?);
            (
                json!({ "dice": "D3", "roll": d3 }),
                -(d3 * mult).min(treasury),
                format!(", D3 {d3}"),
            )
        }
        "halve" => {
            let step = effect["round_down_to"].as_i64().unwrap_or(5_000).max(1);
            let kept = treasury / 2 / step * step;
            (json!({}), kept - treasury, String::new())
        }
        "keep_only" => {
            let (a, b) = (i64::from(dice.roll(6)?), i64::from(dice.roll(6)?));
            let kept = (a + b) * mult;
            (
                json!({ "dice": "2D6", "roll": [a, b] }),
                (kept - treasury).min(0),
                format!(", 2D6 {a}+{b}"),
            )
        }
        _ => (json!({}), 0, String::new()),
    };
    let name = quote(TeamState::of(state).name());
    ws.action(
        ActionVerb::ExpensiveMistakes,
        Some(team),
        "treasury",
        &name,
        json!({ "treasury": treasury, "match": TeamState::of(state).postgame_match() }),
        owner_rule(
            "expensive_mistakes",
            json!({
                "dice": "D6", "roll": d6, "band": band["treasury_min"], "outcome": outcome,
                "effect": extra,
            }),
        ),
    );
    if change != 0 {
        ws.add(team, "treasury", change)?;
    }
    ws.summarize(format!(
        "{name} expensive mistakes D6 {d6}: {outcome_name}{detail}{}",
        if change == 0 {
            String::new()
        } else {
            format!(" · treasury {}", Money::gp(change).signed())
        }
    ))?;
    ws.commit(EventKind::TeamRoll, &server, None, json!([]))
        .map(Some)
}

fn resolve_team(snap: &Snapshot, actor: &Actor, team: Option<&str>) -> Result<String> {
    let text = match team {
        Some(t) => t.to_owned(),
        None => {
            let me = actor.user.object_str().unwrap_or("");
            let mine = snap.coached_by(me);
            return match (actor.role, mine.as_slice()) {
                (Role::Coach, [one]) => Ok((*one).clone()),
                _ => Err(Error::Invalid(format!(
                    "name the team: {}",
                    snap.team_names().join(", ")
                ))),
            };
        }
    };
    let r = Path::parse(&text)?.resolve(snap, actor, actor.user.object_str())?;
    match r.node {
        Node::Team(TeamField::Whole) => Ok(r.team),
        _ => Err(Error::Invalid(format!("'{text}' is not a team"))),
    }
}

// ---------------------------------------------------------------------------------------------
// Server rolls for advancements (EVENT-017 to 003)

/// The roll a player's next advancement must use, if the server has made one.
pub fn unused_roll(player: &Value) -> Option<&Value> {
    player["rolls"].as_array().and_then(|r| r.first())
}

/// What a roll for an advancement allows: the characteristics a D8 allows, or the skills the two
/// random-skill rolls give.
pub fn roll_options(rules: &LeagueRules, roll: &Value) -> Vec<String> {
    let values = roll["values"].as_array().cloned().unwrap_or_default();
    match roll["kind"].as_str() {
        Some("characteristic") => values
            .first()
            .and_then(Value::as_i64)
            .map(|d| rules.characteristic_options(d))
            .unwrap_or_default(),
        Some("random_primary") => {
            let category = str_of(&roll["category"]);
            values
                .iter()
                .filter_map(|pair| rules.random_skill(category, int_of(&pair[0]), int_of(&pair[1])))
                .collect()
        }
        _ => Vec::new(),
    }
}

fn roll_text(rules: &LeagueRules, roll: &Value) -> String {
    let options = roll_options(rules, roll);
    let shown: Vec<String> = match roll["kind"].as_str() {
        Some("characteristic") => options.iter().map(|o| o.to_uppercase()).collect(),
        _ => options
            .iter()
            .map(|o| rules.skill_name(o).to_owned())
            .collect(),
    };
    let values = roll["values"]
        .as_array()
        .map(|v| {
            v.iter()
                .map(|x| match x {
                    Value::Array(p) => p
                        .iter()
                        .map(|d| d.to_string())
                        .collect::<Vec<_>>()
                        .join(","),
                    other => other.to_string(),
                })
                .collect::<Vec<_>>()
                .join(" and ")
        })
        .unwrap_or_default();
    format!(
        "{} {values}: {}",
        str_of(&roll["dice"]),
        if shown.is_empty() {
            "nothing".to_owned()
        } else {
            shown.join(" or ")
        }
    )
}

/// `team roll PLAYER KIND [--category C]`: the server rolls for a player's next advancement, in
/// a layer of its own that changes no value (EVENT-017). The coach then takes the advancement with
/// `team buy`, which spends the SPP and settles everything in one layer. A player has at most
/// one unused roll (EVENT-018).
pub fn roll(
    db: &Db,
    actor: &Actor,
    league: &League,
    path: &str,
    kind: &str,
    category: Option<&str>,
    dice: &mut dyn crate::dice::Dice,
) -> Result<Event> {
    require_writer(actor, league)?;
    let server = Actor::server(crate::user::server(db)?, Some(league.id));
    let requested_by = event::user_object(&actor.user)?;
    let mut ws = Workspace::begin(db, league.chain()?)?;
    let snap = snapshot_in(&ws, league)?;
    let r = Path::parse(path)?.resolve(&snap, actor, actor.user.object_str())?;
    require_own_team(db, actor, &snap, &r.team)?;
    let Node::Player(p, PlayerField::Whole) = &r.node else {
        return Err(Error::Invalid(format!(
            "'{path}' is not a player; rolls are for a player's advancement"
        )));
    };
    let player = snap.states[p].clone();
    let name = quote(PlayerState::of(&player).name());
    if !PlayerState::of(&player).is_active() {
        return Err(Error::Invalid(format!(
            "{name} is {}; only active players advance",
            PlayerState::of(&player).status()
        )));
    }
    if let Some(r) = unused_roll(&player) {
        return Err(Error::Conflict(format!(
            "the server has rolled for {name}'s next advancement already ({}); take it first",
            spaced(str_of(&r["kind"]))
        )));
    }
    let rules = rules_at(db, league, &snap)?;
    let roster = PlayerState::of(&player).roster().to_owned();
    let positional = PlayerState::of(&player).positional().to_owned();
    let (rule, die, values) = match (kind, category) {
        ("characteristic", None) => ("characteristic_improvement", "D8", json!([dice.roll(8)?])),
        ("characteristic", Some(_)) => {
            return Err(Error::Invalid(
                "a characteristic roll takes no category".into(),
            ));
        }
        ("random_primary", Some(c)) => {
            if !rules.is_primary(&roster, &positional, c) {
                return Err(Error::Invalid(format!(
                    "{c} is not a primary skill category of {name}"
                )));
            }
            let mut pairs = Vec::new();
            for _ in 0..2 {
                pairs.push(json!([dice.roll(6)?, dice.roll(6)?]));
            }
            ("random_skill", "D6,D6", Value::Array(pairs))
        }
        ("random_primary", None) => {
            return Err(Error::Invalid(
                "a random primary skill needs its category: --category C".into(),
            ));
        }
        (other, _) => {
            return Err(Error::Invalid(format!(
                "the server rolls for characteristic and random_primary advancements, not {}",
                spaced(other)
            )));
        }
    };
    let number = PlayerState::of(&player).advancements().len() + 1;
    let mut element = json!({
        "kind": kind, "dice": die, "values": values, "requested_by": requested_by,
        "advancement": number,
    });
    if let Some(c) = category {
        element["category"] = json!(c);
    }
    ws.action(
        ActionVerb::Roll,
        Some(p),
        "rolls",
        &r.typed,
        json!({ "kind": kind, "category": category, "requested_by": requested_by }),
        event::owner_rule(rule, json!({ "dice": die, "roll": values })),
    );
    ws.push(p, "rolls", element.clone())?;
    let team = quote(TeamState::of(&snap.states[&r.team]).name());
    ws.summarize(format!(
        "{team}.{name} · advancement {number}: {}, {}",
        spaced(kind),
        roll_text(&rules, &element)
    ))?;
    ws.commit(EventKind::TeamRoll, &server, None, json!([]))
}

// ---------------------------------------------------------------------------------------------
// Verbs

/// Apply a verb to a path as one event of type `team.<verb>`.
pub fn act(
    db: &Db,
    actor: &Actor,
    league: &League,
    verb: Verb,
    path: &str,
    args: &Args,
) -> Result<Event> {
    let mut ws = Workspace::begin(db, league.chain()?)?;
    act_in(&mut ws, actor, league, verb, path, args)?;
    let reason = args.reason.as_deref().filter(|r| !r.trim().is_empty());
    ws.commit(verb.into(), actor, reason, json!([]))
}

/// Apply a verb as one action of an open event (also used for correction replacements).
pub fn act_in(
    ws: &mut Workspace<'_>,
    actor: &Actor,
    league: &League,
    verb: Verb,
    path: &str,
    args: &Args,
) -> Result<()> {
    let db = ws.db();
    require_writer(actor, league)?;
    let snap = snapshot_in(ws, league)?;
    let resolved = Path::parse(path)?.resolve(&snap, actor, actor.user.object_str())?;
    require_own_team(db, actor, &snap, &resolved.team)?;
    if actor.role == Role::Coach {
        match (verb, &resolved.node) {
            (Verb::Add | Verb::Sub, _) => {
                return Err(Error::PermissionDenied(format!(
                    "`{}` is a commissioner override; coaches buy and sell",
                    verb.as_str()
                )));
            }
            (
                Verb::Set,
                Node::Team(TeamField::Name)
                | Node::Player(_, PlayerField::Name | PlayerField::Number),
            ) => {}
            (Verb::Set, _) => {
                return Err(Error::PermissionDenied(format!(
                    "coaches may set only names and numbers; setting '{}' is a commissioner \
                     override",
                    resolved.typed
                )));
            }
            _ => {}
        }
    }
    require_reason(actor, verb, args)?;
    let rules = rules_at(db, league, &snap)?;
    let mut cx = Cx {
        ws,
        actor,
        snap: &snap,
        rules: &rules,
        r: &resolved,
        args,
        league,
    };
    cx.run(verb)
}

struct Cx<'c, 'w> {
    ws: &'c mut Workspace<'w>,
    actor: &'c Actor,
    snap: &'c Snapshot,
    rules: &'c LeagueRules,
    r: &'c Resolved,
    args: &'c Args,
    league: &'c League,
}

impl Cx<'_, '_> {
    fn team(&mut self) -> Result<Value> {
        let t = self.r.team.clone();
        Ok(self.ws.state(&t)?.clone())
    }

    fn player(&mut self) -> Result<(String, Value)> {
        let Node::Player(p, _) = &self.r.node else {
            return Err(Error::Invalid("not a player".into()));
        };
        let p = p.clone();
        let s = self.ws.state(&p)?.clone();
        Ok((p, s))
    }

    fn team_label(&self) -> String {
        quote(TeamState::of(&self.snap.states[&self.r.team]).name())
    }

    fn player_label(&self, state: &Value) -> String {
        format!(
            "{}.{}",
            self.team_label(),
            quote(PlayerState::of(state).name())
        )
    }

    fn begin(&mut self, verb: Verb, field: &str, owner: Option<event::Owner>) -> Result<()> {
        let owner = match owner {
            Some(o) => o,
            None => owner_user(self.actor)?,
        };
        let object = self.r.object().to_owned();
        self.ws.action(
            verb.into(),
            Some(&object),
            field,
            &self.r.typed,
            json!({}),
            owner,
        );
        Ok(())
    }

    fn refuse_flags(&self, number: bool, kind: bool, roll: bool) -> Result<()> {
        let a = self.args;
        for (given, ok, flag) in [
            (a.number.is_some(), number, "--number"),
            (a.kind.is_some(), kind, "--kind"),
            (a.roll.is_some(), roll, "--roll"),
        ] {
            if given && !ok {
                return Err(Error::Invalid(format!(
                    "{flag} does not apply to '{}'",
                    self.r.typed
                )));
            }
        }
        Ok(())
    }

    fn at_most(&self, n: usize) -> Result<()> {
        if self.args.values.len() > n {
            return Err(Error::Invalid(format!(
                "unexpected argument '{}'",
                self.args.values[n]
            )));
        }
        Ok(())
    }

    fn count_arg(&self, idx: usize) -> Result<i64> {
        self.at_most(idx + 1)?;
        self.args
            .values
            .get(idx)
            .map(|s| parse_positive(s))
            .unwrap_or(Ok(1))
    }

    fn value_arg(&self) -> Result<&str> {
        self.at_most(1)?;
        self.args
            .values
            .first()
            .map(String::as_str)
            .ok_or_else(|| Error::Invalid(format!("give a value for '{}'", self.r.typed)))
    }

    /// Warn when the treasury cannot pay `cost` (its amount now, and its expression over rule
    /// values, which the warning shows).
    fn treasury_warning(&mut self, cost: Money, cost_expr: Value, what: Vec<Value>) -> Result<()> {
        let t = TeamState::of(&self.team()?).treasury();
        if t < cost {
            let mut price = cost_expr;
            price["fmt"] = json!("money");
            let mut parts = vec![lit(format!(
                "{} has {} in the treasury; ",
                TeamState::of(&self.snap.states[&self.r.team]).name(),
                t,
            ))];
            parts.extend(what);
            parts.extend([lit(" costs "), price]);
            self.ws.warn_parts(parts)?;
        }
        Ok(())
    }

    fn run(&mut self, verb: Verb) -> Result<()> {
        let node = self.r.node.clone();
        match verb {
            Verb::Buy => self.buy(&node),
            Verb::Sell => self.sell(&node),
            Verb::Set => self.set(&node),
            Verb::Add | Verb::Sub => self.adjust(verb, &node),
        }
    }

    // ---- buy ---------------------------------------------------------------------------

    fn buy(&mut self, node: &Node) -> Result<()> {
        match node {
            Node::Team(TeamField::Hire(Some(pos))) => self.hire(pos),
            Node::Team(TeamField::Hire(None)) => Err(Error::Invalid(
                "name a positional to hire: hire.<positional> NAME".into(),
            )),
            Node::Team(TeamField::Rerolls) => self.buy_rerolls(),
            Node::Team(TeamField::Staff(Some(id))) => self.buy_staff(id),
            Node::Team(TeamField::Fans) => self.buy_fans(),
            Node::Player(_, PlayerField::Skills(Some(skill))) => self.advance_skill(skill),
            Node::Player(_, PlayerField::Stat(stat)) => self.advance_stat(stat),
            _ => Err(Error::Invalid(format!(
                "nothing can be bought at '{}'",
                self.r.typed
            ))),
        }
    }

    fn hire(&mut self, pos: &str) -> Result<()> {
        self.refuse_flags(true, false, false)?;
        self.at_most(1)?;
        let team = self.team()?;
        let roster = TeamState::of(&team).roster().to_owned();
        let Some(p) = self.rules.positional(&roster, pos) else {
            let ids: Vec<String> = self
                .rules
                .roster(&roster)
                .and_then(|r| r["positionals"].as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|p| p["id"].as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            return Err(Error::NotFound(format!(
                "positional '{pos}' on the {} roster (one of: {})",
                self.rules.roster_name(&roster),
                ids.join(", ")
            )));
        };
        let pos_name = str_of(&p["name"]).to_owned();
        let qty_max = int_of(&p["qty_max"]);
        let name = self
            .args
            .values
            .first()
            .ok_or_else(|| Error::Invalid(format!("name the new {pos_name}: buy hire.{pos} NAME")))?
            .clone();
        name_check("player name", &name)?;
        let players = self.snap.players_of(&self.r.team);
        let active: Vec<&Value> = players
            .iter()
            .map(|(_, s)| *s)
            .filter(|s| PlayerState::of(s).is_active())
            .collect();
        let taken: Vec<i64> = active.iter().map(|s| PlayerState::of(s).number()).collect();
        let number = match self.args.number {
            Some(n) if !(1..=99).contains(&n) => {
                return Err(Error::Invalid(format!(
                    "player numbers run from 1 to 99, not {n}"
                )));
            }
            Some(n) if taken.contains(&n) => {
                return Err(Error::Conflict(format!(
                    "number {n} is taken by an active player of {}",
                    self.team_label()
                )));
            }
            Some(n) => n,
            None => (1..).find(|n| !taken.contains(n)).expect("a free number"),
        };
        let (fee, fee_ref) = self
            .rules
            .hiring_fee(&roster, pos)
            .ok_or_else(|| Error::Invalid(format!("{pos_name} has no hiring fee")))?;
        let object_team = self.r.team.clone();
        self.ws.action(
            ActionVerb::Buy,
            Some(&object_team),
            &format!("hire.{pos}"),
            &self.r.typed,
            json!({ "fee": fee_ref.clone(), "number": number }),
            owner_user(self.actor)?,
        );
        let same = active.iter().filter(|s| s["positional"] == pos).count() as i64;
        if same >= qty_max {
            self.ws.warn_parts(vec![
                lit(format!("{} already has {same} ", self.team_label())),
                positional_text(&roster, pos),
                lit(" (max "),
                json!({ "$rule": format!("teams.json#teams/{roster}/positionals/{pos}/qty_max") }),
                lit(")"),
            ])?;
        }
        if active.len() as i64 >= self.rules.max_players() {
            self.ws.warn_parts(vec![
                lit(format!(
                    "{} already has {} players (max ",
                    self.team_label(),
                    active.len()
                )),
                league_rule("draft/max_players", json!(16)),
                lit(")"),
            ])?;
        }
        let what = vec![lit("a "), positional_text(&roster, pos)];
        self.treasury_warning(fee, rules::expr(&fee_ref), what)?;
        let mut state = json!({
            "name": name,
            "team": object_team,
            "roster": roster,
            "positional": pos,
            "number": number,
            "status": PlayerStatus::Active,
            "spp": 0,
            "advancements": [],
            "grants": [],
            "injuries": [],
            "fee": { "add": 0 },
        });
        for s in rules::STATS {
            state[s] = json!({ "add": 0 });
        }
        self.ws.create("player", state)?;
        self.ws
            .add_expr(&object_team, "treasury", expr::neg(rules::expr(&fee_ref)))?;
        let paid = self.ws.last_change()?;
        self.ws.summarize_parts(vec![
            lit(format!("{}.{} (", self.team_label(), quote(&name))),
            positional_text(&roster, pos),
            lit(") · treasury "),
            changed(paid, "money"),
        ])
    }

    fn buy_rerolls(&mut self) -> Result<()> {
        self.refuse_flags(false, false, false)?;
        let n = self.count_arg(0)?;
        let team = self.team()?;
        let roster = TeamState::of(&team).roster().to_owned();
        let (base, base_ref) = self
            .rules
            .reroll_cost(&roster)
            .ok_or_else(|| Error::Invalid("the roster has no re-roll price".into()))?;
        let ready = TeamState::of(&team).phase() != TeamPhase::Draft;
        let (mult, mult_ref) = self.rules.reroll_multiplier();
        let price = if ready { base.times(mult) } else { base };
        let total = price.times(n);
        self.begin(Verb::Buy, "rerolls", None)?;
        self.ws.input("price", base_ref.clone())?;
        let mut factors = vec![json!(-n), rules::expr(&base_ref)];
        if ready {
            self.ws.input("multiplier", mult_ref.clone())?;
            factors.push(rules::expr(&mult_ref));
        }
        let have = TeamState::of(&team).rerolls();
        if have + n > self.rules.reroll_max() {
            self.ws.warn_parts(vec![
                lit(format!(
                    "{} would have {} re-rolls (max ",
                    self.team_label(),
                    have + n
                )),
                league_rule("draft/rerolls/max", json!(8)),
                lit(")"),
            ])?;
        }
        let mut cost = factors.clone();
        cost[0] = json!(n);
        self.treasury_warning(total, expr::mul(cost), vec![lit(format!("{n} re-roll(s)"))])?;
        let t = self.r.team.clone();
        self.ws.add(&t, "rerolls", n)?;
        if ready {
            // Bought at the mid-league price: TV may count them at it (preset flag).
            self.ws.add(&t, "rerolls_mid_league", n)?;
        }
        self.ws.add_expr(&t, "treasury", expr::mul(factors))?;
        let paid = self.ws.last_change()?;
        self.ws.summarize_parts(vec![
            lit(format!("{}.rerolls +{n} · treasury ", self.team_label())),
            changed(paid, "money"),
        ])
    }

    fn staff_known(&self, id: &str) -> Result<()> {
        if self.rules.staff(id).is_none() {
            return Err(rules::unknown("staff", id, &self.rules.staff_ids()));
        }
        Ok(())
    }

    fn buy_staff(&mut self, id: &str) -> Result<()> {
        self.refuse_flags(false, false, false)?;
        self.staff_known(id)?;
        let n = self.count_arg(0)?;
        let team = self.team()?;
        let (cost, cost_ref) = self
            .rules
            .staff_cost(id)
            .ok_or_else(|| Error::Invalid(format!("staff '{id}' has no price")))?;
        let total = cost.times(n);
        let field = format!("staff.{id}");
        self.begin(Verb::Buy, &field, None)?;
        self.ws.input("price", cost_ref.clone())?;
        let have = TeamState::of(&team).staff(id);
        let max = int_of(&self.rules.staff(id).expect("known")["max"]);
        if max > 0 && have + n > max {
            self.ws.warn_parts(vec![
                lit(format!(
                    "{} would have {} {id} (max ",
                    self.team_label(),
                    have + n
                )),
                league_rule(&format!("draft/sideline_staff/{id}/max"), json!(max)),
                lit(")"),
            ])?;
        }
        if self.rules.staff(id).expect("known")["requires_team_flag"] == "apothecary_allowed"
            && !self.rules.apothecary_allowed(TeamState::of(&team).roster())
        {
            self.ws.warn_parts(vec![
                lit("the "),
                roster_text(TeamState::of(&team).roster()),
                lit(" roster may not have an apothecary"),
            ])?;
        }
        let price = expr::mul(vec![json!(n), rules::expr(&cost_ref)]);
        self.treasury_warning(total, price, vec![lit(format!("{n} {id}"))])?;
        let t = self.r.team.clone();
        self.ws.add(&t, &field, n)?;
        self.ws.add_expr(
            &t,
            "treasury",
            expr::mul(vec![json!(-n), rules::expr(&cost_ref)]),
        )?;
        let paid = self.ws.last_change()?;
        self.ws.summarize_parts(vec![
            lit(format!("{}.{field} +{n} · treasury ", self.team_label())),
            changed(paid, "money"),
        ])
    }

    fn buy_fans(&mut self) -> Result<()> {
        self.refuse_flags(false, false, false)?;
        let n = self.count_arg(0)?;
        let team = self.team()?;
        let (cost, cost_ref) = self.rules.fan_cost();
        let total = cost.times(n);
        self.begin(Verb::Buy, "fans", None)?;
        self.ws.input("price", cost_ref.clone())?;
        let have = TeamState::of(&team).fans();
        let max = int_of(&self.rules.fans()["max_at_draft"]);
        if TeamState::of(&team).phase() != TeamPhase::Draft {
            self.ws
                .warn("dedicated fans can be bought only during the draft".to_owned())?;
        } else if max > 0 && have + n > max {
            self.ws.warn_parts(vec![
                lit(format!(
                    "{} would have {} dedicated fans (at most ",
                    self.team_label(),
                    have + n
                )),
                league_rule("draft/dedicated_fans/max_at_draft", json!(max)),
                lit(" at the draft)"),
            ])?;
        }
        let price = expr::mul(vec![json!(n), rules::expr(&cost_ref)]);
        self.treasury_warning(total, price, vec![lit(format!("{n} dedicated fan(s)"))])?;
        let t = self.r.team.clone();
        self.ws.add(&t, "fans", n)?;
        self.ws.add_expr(
            &t,
            "treasury",
            expr::mul(vec![json!(-n), rules::expr(&cost_ref)]),
        )?;
        let paid = self.ws.last_change()?;
        self.ws.summarize_parts(vec![
            lit(format!("{}.fans +{n} · treasury ", self.team_label())),
            changed(paid, "money"),
        ])
    }

    fn parse_d6_pair(&self) -> Result<[i64; 2]> {
        let roll = self.args.roll.as_deref().ok_or_else(|| {
            Error::Invalid("a random primary skill needs the two D6: --roll D6,D6".into())
        })?;
        let d = crate::dice::parse_exact(roll, 2, 6).ok_or_else(|| {
            Error::Invalid(format!("'{roll}' is not two D6 rolls (e.g. --roll 4,4)"))
        })?;
        Ok([d[0], d[1]])
    }

    fn parse_d8(&self) -> Result<i64> {
        let roll = self.args.roll.as_deref().ok_or_else(|| {
            Error::Invalid("a characteristic advancement needs the D8: --roll D8".into())
        })?;
        crate::dice::parse_exact(roll, 1, 8)
            .map(|d| d[0])
            .ok_or_else(|| Error::Invalid(format!("'{roll}' is not a D8 roll (1 to 8)")))
    }

    /// The advancement's number and its SPP cost as a rule expression.
    fn advancement_cost(&mut self, player: &Value, kind: &str) -> Result<(i64, Value)> {
        let n = PlayerState::of(player).advancements().len() as i64 + 1;
        if n > self.rules.max_advancements() {
            self.ws.warn(format!(
                "{} already has {} advancements (max {})",
                quote(PlayerState::of(player).name()),
                n - 1,
                self.rules.max_advancements()
            ))?;
        }
        let (cost, cost_ref) = self.rules.advancement_cost(n, kind).ok_or_else(|| {
            Error::Invalid(format!("no SPP cost for a {} advancement", spaced(kind)))
        })?;
        self.ws.input("cost", cost_ref.clone())?;
        self.ws.input("kind", json!(kind))?;
        let cost_expr = rules::expr(&cost_ref);
        let spp = PlayerState::of(player).spp();
        if spp < cost {
            self.ws.warn_parts(vec![
                lit(format!(
                    "{} has {spp} SPP; {} costs ",
                    quote(PlayerState::of(player).name()),
                    spaced(kind)
                )),
                cost_expr.clone(),
            ])?;
        }
        if !PlayerState::of(player).is_active() {
            self.ws.warn(format!(
                "{} is {}",
                quote(PlayerState::of(player).name()),
                PlayerState::of(player).status()
            ))?;
        }
        Ok((n, cost_expr))
    }

    /// Dice entered by hand for a rolled advancement: only a commissioner's override, with a
    /// reason (EVENT-019). Without dice, the server rolls with `team roll`.
    fn entered_roll(&self, player: &Value, kind: &str) -> Result<Value> {
        let name = quote(PlayerState::of(player).name());
        let hint = format!(
            "ask the server to roll: team roll {}.{name} {kind}{}",
            self.team_label(),
            if kind == "random_primary" {
                " --category C"
            } else {
                ""
            }
        );
        if self.actor.role != Role::Commissioner {
            return Err(if self.args.roll.is_some() {
                Error::PermissionDenied(format!(
                    "the server rolls the dice for a {} advancement; a coach cannot enter \
                     them ({hint})",
                    spaced(kind)
                ))
            } else {
                Error::Invalid(format!(
                    "{name} has no roll for a {} advancement; {hint}",
                    spaced(kind)
                ))
            });
        }
        if self.args.roll.is_none() {
            return Err(Error::Invalid(format!(
                "{name} has no roll for a {} advancement; {hint}, or enter the dice as an \
                 override with --roll and --reason",
                spaced(kind)
            )));
        }
        if self
            .args
            .reason
            .as_deref()
            .is_none_or(|r| r.trim().is_empty())
        {
            return Err(Error::Invalid(
                "dice entered by a commissioner are an override: give --reason".into(),
            ));
        }
        Ok(match kind {
            "random_primary" => json!(self.parse_d6_pair()?),
            _ => json!(self.parse_d8()?),
        })
    }

    /// Refuse dice when the server has rolled already.
    fn no_dice_over(&self, roll: &Value) -> Result<()> {
        if self.args.roll.is_some() {
            return Err(Error::Conflict(format!(
                "the server has rolled for this advancement already ({}); take it without --roll",
                roll_text(self.rules, roll)
            )));
        }
        Ok(())
    }

    fn advance_skill(&mut self, skill: &str) -> Result<()> {
        self.refuse_flags(false, true, true)?;
        self.at_most(0)?;
        let Some(sk) = self.rules.skill(skill).cloned() else {
            return Err(Error::NotFound(format!("skill '{skill}'")));
        };
        let (p, player) = self.player()?;
        let roster = PlayerState::of(&player).roster().to_owned();
        let positional = PlayerState::of(&player).positional().to_owned();
        let access = self.rules.access(&roster, &positional, skill);
        let rolled = unused_roll(&player).cloned();
        let kind = match (self.args.kind.as_deref(), &rolled) {
            (Some(k), _) if !rules::KINDS.contains(&k) => {
                return Err(Error::Invalid(format!(
                    "unknown advancement kind '{k}' (one of: {})",
                    rules::KINDS.join(", ")
                )));
            }
            (Some(k), Some(r)) if k != str_of(&r["kind"]) => {
                return Err(Error::Conflict(format!(
                    "{}'s next advancement is the {} the server rolled for, not {}",
                    quote(PlayerState::of(&player).name()),
                    spaced(str_of(&r["kind"])),
                    spaced(k)
                )));
            }
            (_, Some(r)) => str_of(&r["kind"]).to_owned(),
            (Some(k), None) => k.to_owned(),
            (None, None) if access == Some("primary") => "chosen_primary".to_owned(),
            (None, None) => "chosen_secondary".to_owned(),
        };
        let roll = match (&rolled, kind.as_str()) {
            (Some(r), _) => {
                self.no_dice_over(r)?;
                Some(match kind.as_str() {
                    "characteristic" => r["values"][0].clone(),
                    _ => r["values"].clone(),
                })
            }
            (None, "random_primary" | "characteristic") => Some(self.entered_roll(&player, &kind)?),
            (None, _) if self.args.roll.is_some() => {
                return Err(Error::Invalid(format!(
                    "--roll applies to random_primary and characteristic advancements, not {}",
                    spaced(&kind)
                )));
            }
            (None, _) => None,
        };
        self.begin(Verb::Buy, &format!("skills.{skill}"), None)?;
        if let Some(r) = &roll {
            self.ws.input("roll", r.clone())?;
        }
        let (n, cost_expr) = self.advancement_cost(&player, &kind)?;
        let category = str_of(&sk["category"]).to_owned();
        match (kind.as_str(), access) {
            (_, None) => self.ws.warn_parts(vec![
                skill_text(skill),
                lit(format!(" ({category}) is outside a ")),
                positional_text(&roster, &positional),
                lit("'s skill access"),
            ])?,
            ("chosen_primary" | "random_primary", Some("secondary")) => {
                self.ws.warn_parts(vec![
                    skill_text(skill),
                    lit(format!(" ({category}) is a secondary skill for a ")),
                    positional_text(&roster, &positional),
                ])?
            }
            _ => {}
        }
        if category == "trait" {
            self.ws.warn_parts(vec![
                skill_text(skill),
                lit(" is a trait and cannot be learned"),
            ])?;
        }
        match (kind.as_str(), roll.as_ref(), &rolled) {
            ("random_primary", _, Some(r)) => {
                if !roll_options(self.rules, r).iter().any(|o| o == skill) {
                    self.ws.warn_parts(vec![
                        lit(format!(
                            "the server's {} does not give ",
                            roll_text(self.rules, r)
                        )),
                        skill_text(skill),
                    ])?;
                }
            }
            ("random_primary", Some(d), None) => {
                let (a, b) = (int_of(&d[0]), int_of(&d[1]));
                if !self.rules.random_roll_matches(skill, a, b) {
                    self.ws.warn_parts(vec![
                        lit(format!("a roll of {a},{b} does not give ")),
                        skill_text(skill),
                    ])?;
                }
            }
            _ => {}
        }
        let have = view::effective_skills(self.rules, &player);
        if have.iter().any(|s| s == skill) {
            self.ws.warn_parts(vec![
                lit(format!(
                    "{} already has ",
                    quote(PlayerState::of(&player).name())
                )),
                skill_text(skill),
            ])?;
        }
        let mut element = json!({
            "type": "skill", "skill": skill, "kind": kind, "number": n, "spp": cost_expr.clone(),
        });
        if let Some(r) = roll {
            element["roll"] = r;
        }
        if let Some(r) = &rolled {
            element["rolled"] = r["id"].clone();
            self.ws.pull(&p, "rolls", str_of(&r["id"]))?;
        }
        self.ws.push(&p, "advancements", element)?;
        self.ws.add_expr(&p, "spp", expr::neg(cost_expr))?;
        let spent = self.ws.last_change()?;
        self.ws.summarize_parts(vec![
            lit(format!(
                "{} · advancement {n}: ",
                self.player_label(&player)
            )),
            skill_text(skill),
            lit(format!(" ({}) · spp ", spaced(&kind))),
            changed(spent, "signed"),
        ])
    }

    fn advance_stat(&mut self, stat: &str) -> Result<()> {
        self.refuse_flags(false, true, true)?;
        self.at_most(0)?;
        if let Some(k) = self.args.kind.as_deref().filter(|k| *k != "characteristic") {
            return Err(Error::Invalid(format!(
                "a characteristic is bought as a characteristic advancement, not {k}"
            )));
        }
        let (p, player) = self.player()?;
        let rolled = unused_roll(&player).cloned();
        let roll = match &rolled {
            Some(r) if r["kind"] != "characteristic" => {
                return Err(Error::Conflict(format!(
                    "{}'s next advancement is the {} the server rolled for",
                    quote(PlayerState::of(&player).name()),
                    spaced(str_of(&r["kind"]))
                )));
            }
            Some(r) => {
                self.no_dice_over(r)?;
                int_of(&r["values"][0])
            }
            None => int_of(&self.entered_roll(&player, "characteristic")?),
        };
        self.begin(Verb::Buy, stat, None)?;
        self.ws.input("roll", json!(roll))?;
        let options = self.rules.characteristic_options(roll);
        if !options.iter().any(|o| o == stat) {
            self.ws.warn(format!(
                "a D8 roll of {roll} allows {}, not {}",
                options.join("/").to_uppercase(),
                stat.to_uppercase()
            ))?;
        }
        let before = PlayerState::of(&player)
            .advancements()
            .iter()
            .filter(|x| x["stat"] == stat)
            .count() as i64;
        if before >= self.rules.max_improvements_per_stat() {
            self.ws.warn_parts(vec![
                lit(format!(
                    "{} has already been improved {before} times (max ",
                    stat.to_uppercase()
                )),
                league_rule(
                    "characteristic_caps/max_improvements_per_characteristic",
                    json!(2),
                ),
                lit(")"),
            ])?;
        }
        let pv = view::player(self.rules, &p, &player);
        if let Some(v) = pv.stat(stat) {
            let (best, _) = self.rules.stat_limits(stat);
            if v == best {
                self.ws.warn_parts(vec![
                    lit(format!("{} is already at its best (", stat.to_uppercase())),
                    league_rule(
                        &format!("characteristic_caps/limits/{stat}/maximum"),
                        json!(best),
                    ),
                    lit(")"),
                ])?;
            }
        }
        let (n, cost_expr) = self.advancement_cost(&player, "characteristic")?;
        let mut element = json!({ "type": "characteristic", "stat": stat, "kind": "characteristic",
                                  "number": n, "spp": cost_expr.clone(), "roll": roll });
        if let Some(r) = &rolled {
            element["rolled"] = r["id"].clone();
            self.ws.pull(&p, "rolls", str_of(&r["id"]))?;
        }
        self.ws.push(&p, "advancements", element)?;
        self.ws.add_expr(&p, "spp", expr::neg(cost_expr))?;
        let spent = self.ws.last_change()?;
        self.ws.summarize_parts(vec![
            lit(format!(
                "{} · advancement {n}: {} (characteristic) · spp ",
                self.player_label(&player),
                stat.to_uppercase()
            )),
            changed(spent, "signed"),
        ])
    }

    // ---- sell --------------------------------------------------------------------------

    /// The refund for `n` of something priced `price` (a rule expression), as an expression.
    fn refund(&mut self, price: Value, n: i64) -> Result<Value> {
        let phase = TeamState::of(&self.team()?).phase();
        let (_, pct_ref) = self.rules.refund_percent(phase)?;
        self.ws.input("refund", pct_ref.clone())?;
        Ok(expr::mul_div(
            vec![json!(n), price, rules::expr(&pct_ref)],
            100,
        ))
    }

    /// Credit a refund; returns the summary parts that show it.
    fn credit(&mut self, refund: Value) -> Result<Vec<Value>> {
        let t = self.r.team.clone();
        self.ws.add_expr(&t, "treasury", refund)?;
        let c = self.ws.last_change()?;
        Ok(vec![lit("treasury "), changed(c, "signed_money")])
    }

    fn summarize_with(&mut self, head: String, tail: Vec<Value>) -> Result<()> {
        let mut parts = vec![lit(head)];
        parts.extend(tail);
        self.ws.summarize_parts(parts)
    }

    fn sell(&mut self, node: &Node) -> Result<()> {
        self.refuse_flags(false, false, false)?;
        match node {
            Node::Player(_, PlayerField::Whole) => {
                self.at_most(0)?;
                let (p, player) = self.player()?;
                if !PlayerState::of(&player).is_active() {
                    return Err(Error::Conflict(format!(
                        "{} is already {}",
                        quote(PlayerState::of(&player).name()),
                        PlayerState::of(&player).status()
                    )));
                }
                self.begin(Verb::Sell, "status", None)?;
                // The player's price: the hiring fee, unless a commissioner pinned or adjusted it.
                let cell = player.get("fee");
                let base = match cell.and_then(|c| c.get("set")).and_then(Value::as_i64) {
                    Some(pinned) => json!(pinned),
                    None => self
                        .rules
                        .hiring_fee(
                            PlayerState::of(&player).roster(),
                            PlayerState::of(&player).positional(),
                        )
                        .map(|f| frozen_or_rule(&player, &f.1))
                        .unwrap_or(json!(0)),
                };
                let add = cell
                    .and_then(|c| c.get("add"))
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                let price = if add == 0 {
                    base
                } else {
                    expr::sum(vec![base, json!(add)])
                };
                let refund = self.refund(price, 1)?;
                self.ws.set(&p, "status", json!(PlayerStatus::Fired))?;
                let t = self.credit(refund)?;
                self.summarize_with(format!("{} fired · ", self.player_label(&player)), t)
            }
            Node::Team(TeamField::Staff(Some(id))) => {
                self.staff_known(id)?;
                let n = self.count_arg(0)?;
                let have = TeamState::of(&self.team()?).staff(id);
                if have < n {
                    return Err(Error::Invalid(format!(
                        "{} has {have} {id}, cannot sell {n}",
                        self.team_label()
                    )));
                }
                let field = format!("staff.{id}");
                self.begin(Verb::Sell, &field, None)?;
                let team = self.team()?.clone();
                let cost = self
                    .rules
                    .staff_cost(id)
                    .map(|c| frozen_or_rule(&team, &c.1))
                    .unwrap_or(json!(0));
                let refund = self.refund(cost, n)?;
                let tid = self.r.team.clone();
                self.ws.add(&tid, &field, -n)?;
                let t = self.credit(refund)?;
                self.summarize_with(format!("{}.{field} -{n} · ", self.team_label()), t)
            }
            Node::Team(TeamField::Rerolls) => {
                let n = self.count_arg(0)?;
                let team = self.team()?;
                let have = TeamState::of(&team).rerolls();
                if have < n {
                    return Err(Error::Invalid(format!(
                        "{} has {have} re-rolls, cannot sell {n}",
                        self.team_label()
                    )));
                }
                self.begin(Verb::Sell, "rerolls", None)?;
                if TeamState::of(&team).phase() != TeamPhase::Draft {
                    self.ws.warn(
                        "re-rolls cannot be removed after the draft (rerolls_cannot_be_removed)"
                            .to_owned(),
                    )?;
                }
                let base = self
                    .rules
                    .reroll_cost(TeamState::of(&team).roster())
                    .map(|c| frozen_or_rule(&team, &c.1))
                    .unwrap_or(json!(0));
                let refund = self.refund(base, n)?;
                let tid = self.r.team.clone();
                self.ws.add(&tid, "rerolls", -n)?;
                let mid = TeamState::of(&team).rerolls_mid_league().min(n);
                if mid > 0 {
                    self.ws.add(&tid, "rerolls_mid_league", -mid)?;
                }
                let t = self.credit(refund)?;
                self.summarize_with(format!("{}.rerolls -{n} · ", self.team_label()), t)
            }
            Node::Team(TeamField::Fans) => {
                let n = self.count_arg(0)?;
                let have = TeamState::of(&self.team()?).fans();
                if have < n {
                    return Err(Error::Invalid(format!(
                        "{} has {have} dedicated fans, cannot sell {n}",
                        self.team_label()
                    )));
                }
                self.begin(Verb::Sell, "fans", None)?;
                let min = int_of(&self.rules.fans()["league_min"]);
                if have - n < min {
                    self.ws
                        .warn(format!("dedicated fans cannot go below {min}"))?;
                }
                let refund = self.refund(rules::expr(&self.rules.fan_cost().1), n)?;
                let tid = self.r.team.clone();
                self.ws.add(&tid, "fans", -n)?;
                let t = self.credit(refund)?;
                self.summarize_with(format!("{}.fans -{n} · ", self.team_label()), t)
            }
            Node::Team(TeamField::Hire(_)) => Err(Error::Invalid(
                "the hiring catalogue cannot be sold; sell a player instead".into(),
            )),
            _ => Err(Error::Invalid(format!(
                "nothing can be sold at '{}'",
                self.r.typed
            ))),
        }
    }

    // ---- set ---------------------------------------------------------------------------

    fn derived(&self) -> Error {
        Error::Invalid(format!(
            "'{}' is derived from its inputs and cannot be changed directly",
            self.r.typed
        ))
    }

    fn not_settable(&self) -> Error {
        Error::Invalid(format!("'{}' cannot be set", self.r.typed))
    }

    fn set(&mut self, node: &Node) -> Result<()> {
        self.refuse_flags(false, false, false)?;
        let value = self.value_arg()?.to_owned();
        let db = self.ws.db();
        let tid = self.r.team.clone();
        let (field, json_value, shown): (String, Value, String) = match node {
            Node::Team(TeamField::Name) => {
                name_check("team name", &value)?;
                if self
                    .snap
                    .team_named(&value)
                    .is_some_and(|t| *t != self.r.team)
                {
                    return Err(Error::Conflict(format!(
                        "a team named '{value}' already exists"
                    )));
                }
                ("name".into(), json!(value), quote(&value))
            }
            Node::Team(TeamField::Coach) => {
                let oid = require_coach_member(db, self.league, &value)?;
                ("coach".into(), json!(oid), value.clone())
            }
            Node::Team(TeamField::Phase) => {
                let phase = match TeamPhase::parse(&value) {
                    Some(p @ (TeamPhase::Draft | TeamPhase::Ready)) => p,
                    _ => {
                        return Err(Error::Invalid(format!(
                            "phase is draft or ready, not '{value}'"
                        )));
                    }
                };
                ("phase".into(), json!(phase), phase.to_string())
            }
            Node::Team(TeamField::Treasury) => {
                let m = Money::parse(&value)?;
                ("treasury".into(), json!(m), m.to_string())
            }
            Node::Team(f @ (TeamField::Rerolls | TeamField::Fans)) => {
                let n = parse_count(&value)?;
                let f = if *f == TeamField::Rerolls {
                    "rerolls"
                } else {
                    "fans"
                };
                (f.into(), json!(n), n.to_string())
            }
            Node::Team(TeamField::Staff(Some(id))) => {
                self.staff_known(id)?;
                let n = parse_count(&value)?;
                (format!("staff.{id}"), json!(n), n.to_string())
            }
            Node::Team(TeamField::Tv) => return Err(self.derived()),
            Node::Team(_) => return Err(self.not_settable()),
            Node::Player(p, f) => return self.set_player(p, f, &value),
        };
        self.begin(Verb::Set, &field, None)?;
        self.ws.set(&tid, &field, json_value)?;
        self.ws
            .summarize(format!("{}.{field} = {shown}", self.team_label()))
    }

    fn set_player(&mut self, p: &str, f: &PlayerField, value: &str) -> Result<()> {
        let (_, player) = self.player()?;
        let label = self.player_label(&player);
        let (field, shown) = match f {
            PlayerField::Name => {
                name_check("player name", value)?;
                self.begin(Verb::Set, "name", None)?;
                self.ws.set(p, "name", json!(value))?;
                ("name", quote(value))
            }
            PlayerField::Number => {
                let n = value
                    .parse::<i64>()
                    .ok()
                    .filter(|n| (1..=99).contains(n))
                    .ok_or_else(|| {
                        Error::Invalid(format!("'{value}' is not a player number (1-99)"))
                    })?;
                let clash = self.snap.players_of(&self.r.team).iter().any(|(id, s)| {
                    *id != p && PlayerState::of(s).is_active() && PlayerState::of(s).number() == n
                });
                if clash {
                    return Err(Error::Conflict(format!(
                        "number {n} is taken by an active player of {}",
                        self.team_label()
                    )));
                }
                self.begin(Verb::Set, "number", None)?;
                self.ws.set(p, "number", json!(n))?;
                ("number", n.to_string())
            }
            PlayerField::Status => {
                let status = PlayerStatus::parse(value).ok_or_else(|| {
                    let all: Vec<_> = PlayerStatus::ALL.iter().map(|s| s.as_str()).collect();
                    Error::Invalid(format!(
                        "status is one of {}, not '{value}'",
                        all.join(", ")
                    ))
                })?;
                self.begin(Verb::Set, "status", None)?;
                self.ws.set(p, "status", json!(status))?;
                ("status", status.to_string())
            }
            PlayerField::Spp => {
                let n = value
                    .parse::<i64>()
                    .map_err(|_| Error::Invalid(format!("'{value}' is not a whole number")))?;
                self.begin(Verb::Set, "spp", None)?;
                self.ws.set(p, "spp", json!(n))?;
                ("spp", n.to_string())
            }
            PlayerField::Fee => {
                let m = Money::parse(value)?;
                self.begin(Verb::Set, "fee", None)?;
                self.ws.cell_set(p, "fee", m.as_gp())?;
                ("fee", m.to_string())
            }
            PlayerField::Stat(stat) => {
                let target = value.trim_end_matches('+').parse::<i64>().map_err(|_| {
                    Error::Invalid(format!("'{value}' is not a characteristic value"))
                })?;
                let pin = view::pin_for(self.rules, &player, stat, target);
                self.begin(Verb::Set, stat, None)?;
                self.ws.input("value", json!(target))?;
                self.ws.input("pin", json!(pin))?;
                self.ws.cell_set(p, stat, pin)?;
                (*stat, target.to_string())
            }
            PlayerField::Cv | PlayerField::Skills(None) | PlayerField::Advancements(None) => {
                return Err(self.derived());
            }
            _ => return Err(self.not_settable()),
        };
        self.ws.summarize(format!("{label}.{field} = {shown}"))
    }

    // ---- add / sub ---------------------------------------------------------------------

    fn adjust(&mut self, verb: Verb, node: &Node) -> Result<()> {
        let sign = if verb == Verb::Add { 1 } else { -1 };
        let tid = self.r.team.clone();
        let amount = |cx: &Self, money_field: bool| -> Result<i64> {
            cx.at_most(1)?;
            match cx.args.values.first() {
                None => Ok(1),
                Some(v) if money_field => Money::parse(v).map(Money::as_gp),
                Some(v) => parse_count(v),
            }
        };
        match node {
            Node::Player(_, PlayerField::Skills(Some(skill))) => {
                self.refuse_flags(false, false, false)?;
                self.at_most(0)?;
                return self.adjust_skill(verb, skill);
            }
            Node::Player(_, PlayerField::Injuries(Some(id))) => {
                self.refuse_flags(false, false, true)?;
                self.at_most(0)?;
                return self.adjust_injury(verb, id);
            }
            _ => self.refuse_flags(false, false, false)?,
        }
        let (object, field, n, is_money, cell) = match node {
            Node::Team(TeamField::Treasury) => (
                tid.clone(),
                "treasury".to_owned(),
                amount(self, true)?,
                true,
                false,
            ),
            Node::Team(TeamField::Rerolls) => (
                tid.clone(),
                "rerolls".into(),
                amount(self, false)?,
                false,
                false,
            ),
            Node::Team(TeamField::Fans) => (
                tid.clone(),
                "fans".into(),
                amount(self, false)?,
                false,
                false,
            ),
            Node::Team(TeamField::Staff(Some(id))) => {
                self.staff_known(id)?;
                (
                    tid.clone(),
                    format!("staff.{id}"),
                    amount(self, false)?,
                    false,
                    false,
                )
            }
            Node::Team(TeamField::Tv) | Node::Player(_, PlayerField::Cv) => {
                return Err(self.derived());
            }
            Node::Player(p, PlayerField::Spp) => {
                (p.clone(), "spp".into(), amount(self, false)?, false, false)
            }
            Node::Player(p, PlayerField::Fee) => {
                (p.clone(), "fee".into(), amount(self, true)?, true, true)
            }
            Node::Player(p, PlayerField::Stat(s)) => (
                p.clone(),
                (*s).to_owned(),
                amount(self, false)?,
                false,
                true,
            ),
            _ => {
                return Err(Error::Invalid(format!(
                    "'{}' is not a number to {}",
                    self.r.typed,
                    verb.as_str()
                )));
            }
        };
        let current = {
            let s = self.ws.state(&object)?;
            event::ops_get(s, &field).cloned().unwrap_or(Value::Null)
        };
        if !cell && !is_money && sign < 0 && int_of(&current) - n < 0 && field != "spp" {
            return Err(Error::Invalid(format!(
                "'{}' is {}, cannot subtract {n}",
                self.r.typed,
                int_of(&current)
            )));
        }
        self.begin(verb, &field, None)?;
        if cell {
            self.ws.cell_add(&object, &field, sign * n)?;
        } else {
            self.ws.add(&object, &field, sign * n)?;
        }
        let label = match &self.r.node {
            Node::Player(_, _) => {
                let (_, player) = self.player()?;
                self.player_label(&player)
            }
            Node::Team(_) => self.team_label(),
        };
        let delta = if is_money {
            Money::gp(sign * n).signed()
        } else if sign > 0 {
            format!("+{n}")
        } else {
            format!("-{n}")
        };
        self.ws.summarize(format!("{label}.{field} {delta}"))
    }

    fn adjust_skill(&mut self, verb: Verb, skill: &str) -> Result<()> {
        let Some(sk) = self.rules.skill(skill).cloned() else {
            return Err(Error::NotFound(format!("skill '{skill}'")));
        };
        let name = str_of(&sk["name"]).to_owned();
        let (p, player) = self.player()?;
        let label = self.player_label(&player);
        let field = format!("skills.{skill}");
        if verb == Verb::Add {
            self.begin(verb, &field, None)?;
            if view::effective_skills(self.rules, &player)
                .iter()
                .any(|s| s == skill)
            {
                self.ws.warn_parts(vec![
                    lit(format!(
                        "{} already has ",
                        quote(PlayerState::of(&player).name())
                    )),
                    skill_text(skill),
                ])?;
            }
            // A grant outside the positional's access names the access rule it overrides
            // (EVENT-011); the commissioner owns it and the event carries the reason.
            let (roster, pos) = (
                PlayerState::of(&player).roster(),
                PlayerState::of(&player).positional(),
            );
            let mut grant = json!({ "skill": skill });
            let outside = self.rules.access(roster, pos, skill).is_none();
            if outside {
                grant["overrides"] = json!(format!(
                    "teams.json#teams/{roster}/positionals/{pos}/secondary"
                ));
            }
            self.ws.push(&p, "grants", grant)?;
            return self.ws.summarize_parts(vec![
                lit(format!("{label}.skills +")),
                skill_text(skill),
                lit(if outside {
                    " (granted outside the positional's access)"
                } else {
                    " (granted)"
                }),
            ]);
        }
        let find = |list: &str| {
            player[list]
                .as_array()
                .and_then(|a| a.iter().rev().find(|e| e["skill"] == skill))
                .and_then(|e| e["id"].as_str().map(str::to_owned))
        };
        if let Some(id) = find("grants") {
            self.begin(verb, &field, None)?;
            self.ws.pull(&p, "grants", &id)?;
            return self.ws.summarize_parts(vec![
                lit(format!("{label}.skills -")),
                skill_text(skill),
                lit(" (grant revoked)"),
            ]);
        }
        if let Some(id) = find("advancements") {
            self.begin(verb, &field, None)?;
            self.ws.warn_parts(vec![
                lit("this removes the advancement that gave "),
                skill_text(skill),
                lit("; its SPP are not refunded"),
            ])?;
            self.ws.pull(&p, "advancements", &id)?;
            return self.ws.summarize_parts(vec![
                lit(format!("{label}.skills -")),
                skill_text(skill),
                lit(" (advancement removed)"),
            ]);
        }
        let positional = self.rules.positional_skills(
            PlayerState::of(&player).roster(),
            PlayerState::of(&player).positional(),
        );
        Err(Error::Invalid(if positional.iter().any(|s| s == skill) {
            format!("{name} comes with the positional and cannot be removed")
        } else {
            format!(
                "{} does not have {name}",
                quote(PlayerState::of(&player).name())
            )
        }))
    }

    fn adjust_injury(&mut self, verb: Verb, id: &str) -> Result<()> {
        let (p, player) = self.player()?;
        let label = self.player_label(&player);
        if verb == Verb::Sub {
            if self.args.roll.is_some() {
                return Err(Error::Invalid("--roll applies to adding a casualty".into()));
            }
            let found = PlayerState::of(&player)
                .injuries()
                .iter()
                .rev()
                .find(|e| e["injury"] == id || e["id"] == id)
                .cloned()
                .ok_or_else(|| {
                    Error::Invalid(format!(
                        "{} has no injury '{id}'",
                        quote(PlayerState::of(&player).name())
                    ))
                })?;
            self.begin(verb, &format!("injuries.{id}"), None)?;
            self.ws.pull(&p, "injuries", str_of(&found["id"]))?;
            let still_dead = PlayerState::of(&player)
                .injuries()
                .iter()
                .any(|e| e["dead"] == true && e["id"] != found["id"]);
            if found["dead"] == true
                && !still_dead
                && PlayerState::of(&player).status() == PlayerStatus::Dead
            {
                self.ws.set(&p, "status", json!(PlayerStatus::Active))?;
            }
            let name = self
                .rules
                .injury_expr(str_of(&found["injury"]))
                .map(|e| e["name"].clone())
                .unwrap_or_else(|| found["name"].clone());
            return self
                .ws
                .summarize_parts(vec![lit(format!("{label}.injuries -")), name]);
        }
        let (element, owner) = if id == "casualty" {
            let roll = self.args.roll.as_deref().ok_or_else(|| {
                Error::Invalid("a casualty needs its roll: --roll D16[,D6]".into())
            })?;
            let parts = crate::dice::parse_rolls(roll).ok_or_else(|| {
                Error::Invalid(format!(
                    "'{roll}' is not a casualty roll (D16, plus a D6 on 13-14)"
                ))
            })?;
            let element = casualty_element(self.rules, &parts)?;
            (
                element,
                Some(owner_rule("casualty_table", json!({ "roll": parts }))),
            )
        } else {
            if self.args.roll.is_some() {
                return Err(Error::Invalid(format!(
                    "--roll applies to injuries.casualty; '{id}' is a chosen injury"
                )));
            }
            if id == "lasting_injury" {
                return Err(Error::Invalid(
                    "name the lasting injury (e.g. broken_shoulder) or roll injuries.casualty"
                        .into(),
                ));
            }
            let e = self
                .rules
                .injury_expr(id)
                .ok_or_else(|| rules::unknown("injury", id, &self.rules.injury_ids()))?;
            (e, None)
        };
        self.begin(verb, "injuries", owner)?;
        if let Some(r) = element.get("roll") {
            self.ws.input("roll", r.clone())?;
        }
        // What the referenced rules say here, for the status and the summary.
        let here = self.ws.eval(&element)?;
        let dead = here["dead"] == true;
        self.ws.push(&p, "injuries", element)?;
        let pushed = self.ws.last_change()?;
        if dead && PlayerState::of(&player).is_active() {
            self.ws.set(&p, "status", json!(PlayerStatus::Dead))?;
        }
        self.ws.summarize_parts(vec![
            lit(format!("{label}.injuries +")),
            json!({ "$change": pushed, "field": "name" }),
        ])
    }
}

/// The injury element the casualty table gives for its dice: the D16, plus the D6 on a Lasting
/// Injury. Values the tables supply are rule references; the dice are kept as `roll`.
pub(crate) fn casualty_element(rules: &LeagueRules, parts: &[i64]) -> Result<Value> {
    let shown = parts
        .iter()
        .map(i64::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let bad = || {
        Error::Invalid(format!(
            "'{shown}' is not a casualty roll (D16, plus a D6 on 13-14)"
        ))
    };
    let d16 = *parts.first().ok_or_else(bad)?;
    if !(1..=16).contains(&d16) || parts.len() > 2 {
        return Err(bad());
    }
    let row = rules.casualty(d16).ok_or_else(bad)?.clone();
    let result = str_of(&row["result"]).to_owned();
    let id = if result == "lasting_injury" {
        let d6 = *parts.get(1).ok_or_else(|| {
            Error::Invalid(format!(
                "a casualty roll of {d16} is a Lasting Injury: add its D6 ({d16},D6)"
            ))
        })?;
        if !(1..=6).contains(&d6) {
            return Err(bad());
        }
        str_of(&rules.lasting(d6).ok_or_else(bad)?["id"]).to_owned()
    } else {
        if parts.len() > 1 {
            return Err(Error::Invalid(format!(
                "a casualty roll of {d16} ({}) takes no D6",
                str_of(&row["name"])
            )));
        }
        result
    };
    let mut element = rules.injury_expr(&id).ok_or_else(bad)?;
    element["roll"] = json!(parts);
    Ok(element)
}

// ---------------------------------------------------------------------------------------------
// Reading teams

/// What `team show PATH` found.
#[derive(Clone, Debug)]
pub enum Shown {
    Team(TeamView),
    Player {
        team: String,
        player: PlayerView,
    },
    /// A single value, formatted.
    Value(String),
    /// A list node, one formatted line per element.
    Lines(Vec<String>),
}

/// The views of a league at one position, with the rules in force there.
pub struct LeagueView {
    pub snap: Snapshot,
    pub rules: LeagueRules,
}

/// Snapshot and rules at a position.
pub fn at(db: &Db, league: &League, at: Option<&str>) -> Result<LeagueView> {
    let snap = snapshot(db, league, at)?;
    let rules = rules_at(db, league, &snap)?;
    Ok(LeagueView { snap, rules })
}

/// Every team of the league at a position.
/// The team a coach would mean by leaving the team out of a path: the one team they coach, when
/// they act as a coach and coach exactly one. Its index in [`list`].
pub fn own_team(teams: &[TeamView], actor: &Actor) -> Option<usize> {
    if actor.role != Role::Coach {
        return None;
    }
    let me = actor.user.object_str()?;
    let mine: Vec<usize> = teams
        .iter()
        .enumerate()
        .filter(|(_, t)| t.coach == me)
        .map(|(i, _)| i)
        .collect();
    match mine.as_slice() {
        [one] => Some(*one),
        _ => None,
    }
}

pub fn list(db: &Db, league: &League, at_event: Option<&str>) -> Result<Vec<TeamView>> {
    let v = at(db, league, at_event)?;
    Ok(v.snap
        .teams()
        .into_iter()
        .map(|(id, _)| view::team(&v.rules, &v.snap, id))
        .collect())
}

/// One team under other rule versions: the same facts, other valuations (MODEL-019, and the
/// MODEL-015 migration preview later).
pub fn view_as(
    db: &Db,
    league: &League,
    team: &str,
    at_event: Option<&str>,
    ruleset_version: &str,
    preset_version: &str,
) -> Result<TeamView> {
    let snap = snapshot(db, league, at_event)?;
    if snap.kind_of(team) != Some("team") {
        return Err(Error::NotFound(format!("team @{}", crate::id::short(team))));
    }
    let rules = LeagueRules::load(db, ruleset_version, preset_version)?;
    Ok(view::team(&rules, &snap, team))
}

fn resolve_read(v: &LeagueView, actor: &Actor, path: &str) -> Result<Resolved> {
    Path::parse(path)?.resolve(&v.snap, actor, actor.user.object_str())
}

fn show_stat(rules: &LeagueRules, stat: &str, value: Option<i64>) -> String {
    match value {
        None => "-".into(),
        Some(v) if rules.lower_is_better(stat) || stat == "av" => format!("{v}+"),
        Some(v) => v.to_string(),
    }
}

/// Describe an advancement element.
pub fn advancement_text(rules: &LeagueRules, a: &Value) -> String {
    let what = match a["type"].as_str() {
        Some("characteristic") => str_of(&a["stat"]).to_uppercase(),
        _ => rules.skill_name(str_of(&a["skill"])).to_owned(),
    };
    format!(
        "{}: {what} ({}, {} SPP)",
        int_of(&a["number"]),
        spaced(str_of(&a["kind"])),
        int_of(&a["spp"])
    )
}

/// Describe an injury element.
pub fn injury_text(i: &Value) -> String {
    let mut s = str_of(&i["name"]).to_owned();
    if let Some(stat) = i["stat"].as_str() {
        s.push_str(&format!(
            " ({} {:+})",
            stat.to_uppercase(),
            int_of(&i["change"])
        ));
    }
    if i["miss_next_game"] == true {
        s.push_str(", misses the next game");
    }
    s
}

/// `team show PATH [--at e:ID]`: anyone in the league may read.
pub fn show(
    db: &Db,
    league: &League,
    actor: &Actor,
    path: &str,
    at_event: Option<&str>,
) -> Result<(Shown, LeagueView)> {
    let v = at(db, league, at_event)?;
    let r = resolve_read(&v, actor, path)?;
    let rules = &v.rules;
    let team = view::team(rules, &v.snap, &r.team);
    let shown = match &r.node {
        Node::Team(f) => match f {
            TeamField::Whole => Shown::Team(team.clone()),
            TeamField::Name => Shown::Value(team.name.clone()),
            TeamField::Coach => Shown::Value(handle_of(db, team.coach.as_str()).into_string()),
            TeamField::Treasury => Shown::Value(team.treasury.to_string()),
            TeamField::Rerolls => Shown::Value(team.rerolls.to_string()),
            TeamField::Fans => Shown::Value(team.fans.to_string()),
            TeamField::Phase => Shown::Value(team.phase.to_string()),
            TeamField::Tv => Shown::Value(team.tv.to_string()),
            TeamField::Roster => Shown::Value(team.roster_name.clone()),
            TeamField::Choice => Shown::Value(team.choice.clone().unwrap_or_else(|| "-".into())),
            TeamField::Staff(None) => Shown::Lines(
                team.staff
                    .iter()
                    .map(|(id, n)| format!("{id} {n}"))
                    .collect(),
            ),
            TeamField::Staff(Some(id)) => {
                if rules.staff(id).is_none() {
                    return Err(rules::unknown("staff", id, &rules.staff_ids()));
                }
                Shown::Value(
                    team.staff
                        .iter()
                        .find(|(s, _)| s == id)
                        .map(|(_, n)| *n)
                        .unwrap_or(0)
                        .to_string(),
                )
            }
            TeamField::Hire(None) => Shown::Lines(
                rules
                    .roster(team.roster.as_str())
                    .and_then(|r| r["positionals"].as_array())
                    .map(|a| {
                        a.iter()
                            .map(|p| {
                                format!(
                                    "{} ({}) {}",
                                    str_of(&p["id"]),
                                    str_of(&p["name"]),
                                    Money::gp(int_of(&p["cost"]))
                                )
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
            ),
            TeamField::Hire(Some(pos)) => Shown::Value(
                rules
                    .hiring_fee(team.roster.as_str(), pos)
                    .map(|f| f.0.to_string())
                    .ok_or_else(|| {
                        Error::NotFound(format!(
                            "positional '{pos}' on the {} roster",
                            team.roster_name
                        ))
                    })?,
            ),
            TeamField::Players => Shown::Lines(
                team.players
                    .iter()
                    .map(|p| {
                        format!(
                            "#{} {} ({}, {})",
                            p.number, p.name, p.positional_name, p.status
                        )
                    })
                    .collect(),
            ),
        },
        Node::Player(pid, f) => {
            let p = team
                .players
                .iter()
                .find(|p| p.id == *pid)
                .cloned()
                .ok_or_else(|| Error::NotFound(format!("player @{}", crate::id::short(pid))))?;
            match f {
                PlayerField::Whole => Shown::Player {
                    team: team.name.clone(),
                    player: p,
                },
                PlayerField::Name => Shown::Value(p.name),
                PlayerField::Number => Shown::Value(p.number.to_string()),
                PlayerField::Status => Shown::Value(p.status.to_string()),
                PlayerField::Spp => Shown::Value(p.spp.to_string()),
                PlayerField::Cv => Shown::Value(p.cv.to_string()),
                PlayerField::Fee => Shown::Value(p.fee.to_string()),
                PlayerField::Positional => Shown::Value(p.positional_name),
                PlayerField::Stat(s) => Shown::Value(show_stat(rules, s, p.stat(s))),
                PlayerField::Skills(None) => Shown::Lines(p.skill_labels.clone()),
                PlayerField::Skills(Some(s)) => {
                    if rules.skill(s).is_none() {
                        return Err(Error::NotFound(format!("skill '{s}'")));
                    }
                    let held = p.skills.iter().any(|h| h == s.as_str());
                    Shown::Value(if held { "yes" } else { "no" }.into())
                }
                PlayerField::Advancements(n) => Shown::Lines(
                    p.advancements
                        .iter()
                        .filter(|a| {
                            n.as_ref()
                                .is_none_or(|n| n.parse::<i64>().ok() == a["number"].as_i64())
                        })
                        .map(|a| advancement_text(rules, a))
                        .collect(),
                ),
                PlayerField::Injuries(id) => Shown::Lines(
                    p.injuries
                        .iter()
                        .filter(|i| id.as_ref().is_none_or(|id| i["injury"] == id.as_str()))
                        .map(injury_text)
                        .collect(),
                ),
            }
        }
    };
    Ok((shown, v))
}

/// What `event log [PATH]` found.
#[derive(Clone, Debug)]
pub enum History {
    Events(Vec<Event>),
    /// A derived node: its contributions and its value.
    Trace {
        lines: Vec<TraceLine>,
        total: String,
    },
}

/// `event log [PATH] [--at e:ID]`: the events that touched a node, oldest first, or the
/// derivation trace of a derived node (EVENT-004, EVENT-005).
pub fn history(
    db: &Db,
    league: &League,
    actor: &Actor,
    path: Option<&str>,
    at_event: Option<&str>,
) -> Result<History> {
    let v = at(db, league, at_event)?;
    let chain = v.snap.chain.clone();
    let upto = |events: Vec<Event>| -> Vec<Event> {
        events
            .into_iter()
            .filter(|e| v.snap.seq.is_none_or(|s| e.seq <= s))
            .collect()
    };
    let Some(path) = path else {
        return Ok(History::Events(upto(event::chain_events(db, &chain)?)));
    };
    let r = resolve_read(&v, actor, path)?;
    let trace = |(lines, total): (Vec<TraceLine>, String)| History::Trace { lines, total };
    Ok(match &r.node {
        Node::Team(TeamField::Tv) => trace(view::trace_tv(db, &v.rules, &v.snap, &r.team)?),
        Node::Team(TeamField::Whole) => {
            let mut objects = vec![r.team.clone()];
            objects.extend(
                v.snap
                    .players_of(&r.team)
                    .iter()
                    .map(|(id, _)| (*id).clone()),
            );
            // A merge changes the rules every team is valued under, so it belongs to every team's
            // history (MODEL-014), even when it changed nothing on the team itself.
            objects.push(chain.clone());
            let events = event::touching(db, &chain, &objects)?
                .into_iter()
                .filter(|e| {
                    e.kind == EventKind::LeagueMerge
                        || e.objects().iter().any(|o| *o != chain.as_str())
                })
                .collect();
            History::Events(upto(events))
        }
        Node::Team(f) => {
            let field = match f {
                TeamField::Name => "name".to_owned(),
                TeamField::Coach => "coach".into(),
                TeamField::Treasury => "treasury".into(),
                TeamField::Rerolls => "rerolls".into(),
                TeamField::Fans => "fans".into(),
                TeamField::Phase => "phase".into(),
                TeamField::Roster => "roster".into(),
                TeamField::Choice => "choice".into(),
                TeamField::Staff(None) => "staff".into(),
                TeamField::Staff(Some(id)) => format!("staff.{id}"),
                TeamField::Hire(_) | TeamField::Players => {
                    let objects: Vec<String> = v
                        .snap
                        .players_of(&r.team)
                        .iter()
                        .map(|(id, _)| (*id).clone())
                        .collect();
                    return Ok(History::Events(upto(event::touching(
                        db, &chain, &objects,
                    )?)));
                }
                TeamField::Whole | TeamField::Tv => unreachable!("handled above"),
            };
            History::Events(event::field_events(
                db, &chain, &r.team, &field, v.snap.seq,
            )?)
        }
        Node::Player(p, f) => match f {
            PlayerField::Whole => {
                History::Events(upto(event::touching(db, &chain, std::slice::from_ref(p))?))
            }
            PlayerField::Stat(s) => trace(view::trace_stat(db, &v.rules, &v.snap, p, s)?),
            PlayerField::Cv => trace(view::trace_cv(db, &v.rules, &v.snap, p)?),
            PlayerField::Skills(_) => trace(view::trace_skills(db, &v.rules, &v.snap, p)?),
            other => {
                let field = match other {
                    PlayerField::Name => "name",
                    PlayerField::Number => "number",
                    PlayerField::Status => "status",
                    PlayerField::Spp => "spp",
                    PlayerField::Fee => "fee",
                    PlayerField::Positional => "positional",
                    PlayerField::Advancements(_) => "advancements",
                    PlayerField::Injuries(_) => "injuries",
                    _ => "",
                };
                History::Events(event::field_events(db, &chain, p, field, v.snap.seq)?)
            }
        },
    })
}

// ---------------------------------------------------------------------------------------------
// Several actions in one event

/// One team command inside a multi-action event.
#[derive(Clone, Debug)]
pub enum Step {
    Verb(Verb, String, Args),
    New {
        name: String,
        roster: String,
        coach: Option<String>,
        choice: Option<String>,
    },
    Ready(Option<String>),
}

fn run_step(
    ws: &mut Workspace<'_>,
    actor: &Actor,
    league: &League,
    step: &Step,
    reason: Option<&str>,
) -> Result<()> {
    match step {
        Step::Verb(verb, path, args) => {
            let mut args = args.clone();
            let own = args
                .reason
                .clone()
                .filter(|r| !r.trim().is_empty() && Some(r.as_str()) != reason);
            if args.reason.as_deref().is_none_or(|r| r.trim().is_empty()) {
                args.reason = reason.map(str::to_owned);
            }
            act_in(ws, actor, league, *verb, path, &args)?;
            // A step's own reason differs from the event's: it belongs to its action.
            if let Some(r) = own {
                ws.input("reason", json!(r))?;
            }
            Ok(())
        }
        Step::New {
            name,
            roster,
            coach,
            choice,
        } => create_in(
            ws,
            actor,
            league,
            name,
            roster,
            coach.as_deref(),
            choice.as_deref(),
        ),
        Step::Ready(team) => ready_in(ws, actor, league, team.as_deref()),
    }
}

fn build(
    ws: &mut Workspace<'_>,
    actor: &Actor,
    league: &League,
    steps: &[Step],
    reason: Option<&str>,
) -> Result<()> {
    if steps.is_empty() {
        return Err(Error::Invalid("an event needs at least one step".into()));
    }
    for (i, step) in steps.iter().enumerate() {
        run_step(ws, actor, league, step, reason).map_err(|e| prefix_step(e, i + 1))?;
    }
    Ok(())
}

fn prefix_step(e: Error, n: usize) -> Error {
    match e {
        Error::NotFound(m) => Error::NotFound(format!("step {n}: {m}")),
        Error::PermissionDenied(m) => Error::PermissionDenied(format!("step {n}: {m}")),
        Error::Conflict(m) => Error::Conflict(format!("step {n}: {m}")),
        Error::Invalid(m) => Error::Invalid(format!("step {n}: {m}")),
        other => other,
    }
}

/// Several team commands as ONE event (one layer, one action per step), e.g. a whole draft or
/// the purchases after a match. Later steps see what earlier ones did. Type `team.batch`.
pub fn batch(
    db: &Db,
    actor: &Actor,
    league: &League,
    steps: &[Step],
    reason: Option<&str>,
) -> Result<Event> {
    let reason = reason.filter(|r| !r.trim().is_empty());
    let mut ws = Workspace::begin(db, league.chain()?)?;
    build(&mut ws, actor, league, steps, reason)?;
    ws.commit(EventKind::TeamBatch, actor, reason, json!([]))
}

/// What [`batch`] would record, without recording it: the actions with their summaries and
/// warnings. Used to check each step as it is queued.
pub fn preview(
    db: &Db,
    actor: &Actor,
    league: &League,
    steps: &[Step],
    reason: Option<&str>,
) -> Result<Vec<event::Action>> {
    let reason = reason.filter(|r| !r.trim().is_empty());
    let mut ws = Workspace::begin(db, league.chain()?)?;
    build(&mut ws, actor, league, steps, reason)?;
    Ok(ws.actions().to_vec())
}

// ---------------------------------------------------------------------------------------------
// Logs, corrections and drafts: what a client needs beyond single commands

/// Which events `log` keeps.
#[derive(Clone, Debug, Default)]
pub struct LogFilter {
    /// Only events this user (a handle) made.
    pub by: Option<String>,
    /// Only events made in this role.
    pub actor_role: Option<Role>,
    /// Only events with an action of this owner kind (`coach`, `commissioner`, `rule`, ...).
    pub owner_kind: Option<String>,
}

/// One event of a log, with the actions that are about the logged path.
#[derive(Clone, Debug)]
pub struct LoggedEvent {
    pub event: Event,
    /// Indices of the actions about the path: all of them for a whole-league or field log.
    pub actions: Vec<usize>,
}

/// Why a contribution to a derived value is there: a reason given with its event or action, and
/// who gave it when that was not a coach (a commissioner's or admin's call).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reason {
    pub text: String,
    pub by: Option<Handle>,
}

/// What `log` found.
#[derive(Clone, Debug)]
pub enum Log {
    Events(Vec<LoggedEvent>),
    /// A derived node: its contributions, the reasons behind each, and its value.
    Trace {
        lines: Vec<TraceLine>,
        reasons: Vec<Vec<Reason>>,
        total: String,
    },
}

/// `event log`: [`history`] filtered, with each event's actions about the path, and the reasons
/// behind each line of a derivation trace.
pub fn log(
    db: &Db,
    league: &League,
    actor: &Actor,
    path: Option<&str>,
    at_event: Option<&str>,
    filter: &LogFilter,
) -> Result<Log> {
    if let Some(p) = path.filter(|p| crate::matches::is_match(db, league, p)) {
        let by = match &filter.by {
            Some(h) => Some(event::user_object(&user::get(db, h)?)?),
            None => None,
        };
        let layers = crate::matches::show(db, league, p)?.layers;
        return Ok(Log::Events(
            layers
                .into_iter()
                .filter(|l| {
                    let e = &l.event;
                    by.as_ref().is_none_or(|b| &e.actor_user == b)
                        && filter.actor_role.is_none_or(|r| e.actor_role == r)
                        && filter
                            .owner_kind
                            .as_ref()
                            .is_none_or(|k| e.actions.iter().any(|a| a.owner.kind() == k.as_str()))
                })
                .collect(),
        ));
    }
    match history(db, league, actor, path, at_event)? {
        History::Events(events) => {
            let by = match &filter.by {
                Some(h) => Some(event::user_object(&user::get(db, h)?)?),
                None => None,
            };
            let focus: Option<Vec<ObjectId>> = match path {
                Some(p) => match show(db, league, actor, p, at_event)?.0 {
                    Shown::Team(t) => {
                        let mut ids = vec![ObjectId::from(t.id.as_str())];
                        ids.extend(t.players.iter().map(|p| ObjectId::from(p.id.as_str())));
                        // The rules switch of a merge is about every team.
                        ids.push(ObjectId::from(league.chain()?));
                        Some(ids)
                    }
                    Shown::Player { player, .. } => Some(vec![player.id]),
                    _ => None,
                },
                None => None,
            };
            let kept = events
                .into_iter()
                .filter(|e| {
                    by.as_ref().is_none_or(|b| &e.actor_user == b)
                        && filter.actor_role.is_none_or(|r| e.actor_role == r)
                        && filter
                            .owner_kind
                            .as_ref()
                            .is_none_or(|k| e.actions.iter().any(|a| a.owner.kind() == k.as_str()))
                })
                .map(|e| {
                    let actions = e
                        .actions
                        .iter()
                        .filter(|a| {
                            // An action is about the path when it changes or targets one of
                            // its objects: a merge's revaluation records its moves as inputs.
                            focus.as_ref().is_none_or(|f| {
                                a.changes.iter().any(|c| f.contains(&c.object_id))
                                    || a.target_object.as_ref().is_some_and(|t| f.contains(t))
                            })
                        })
                        .map(|a| a.idx)
                        .collect();
                    LoggedEvent { event: e, actions }
                })
                .collect();
            Ok(Log::Events(kept))
        }
        History::Trace { lines, total } => {
            let events: std::collections::HashMap<EventId, Event> =
                event::chain_events(db, league.chain()?)?
                    .into_iter()
                    .map(|e| (e.id.clone(), e))
                    .collect();
            let reasons = lines
                .iter()
                .map(|l| {
                    let mut out: Vec<Reason> = Vec::new();
                    for e in l.events.iter().filter_map(|id| events.get(id)) {
                        let by = (e.actor_role != Role::Coach)
                            .then(|| handle_of(db, e.actor_user.as_str()));
                        let texts = e.reason.iter().cloned().chain(
                            e.actions
                                .iter()
                                .filter_map(|a| a.inputs["reason"].as_str().map(str::to_owned)),
                        );
                        for text in texts.filter(|t| !t.trim().is_empty()) {
                            let r = Reason {
                                text,
                                by: by.clone(),
                            };
                            if !out.contains(&r) {
                                out.push(r);
                            }
                        }
                    }
                    out
                })
                .collect();
            Ok(Log::Trace {
                lines,
                reasons,
                total,
            })
        }
    }
}

/// Correct an event, or one of its actions (`e:ID`, `e:ID/N`, `last`, `last/N`), optionally
/// replacing it with a team command in the same event (EVENT-003). Commissioner only.
pub fn correct(
    db: &Db,
    actor: &Actor,
    league: &League,
    target: &str,
    reason: &str,
    replacement: Option<&Step>,
) -> Result<Event> {
    let chain = league.chain()?.to_owned();
    let target = event::CorrectTarget::resolve(db, &chain, target)?;
    let ws = Workspace::begin(db, &chain)?;
    match replacement {
        None => event::correct(ws, actor, &target, reason, None),
        Some(Step::Verb(verb, path, args)) => {
            let mut args = args.clone();
            args.reason.get_or_insert_with(|| reason.to_owned());
            let verb = *verb;
            let mut build = |ws: &mut Workspace<'_>| act_in(ws, actor, league, verb, path, &args);
            event::correct(ws, actor, &target, reason, Some(&mut build))
        }
        Some(_) => Err(Error::Invalid(
            "a replacement must be a buy, sell, set, add or sub".into(),
        )),
    }
}

/// A multi-action event assembled step by step, e.g. in an interactive client. Each step is
/// checked together with the steps before it when it is added; nothing is stored until
/// [`Draft::commit`]. Who acts, in which league and why are fixed when the draft is opened, so
/// switching identity in the client cannot change them.
#[derive(Clone, Debug)]
pub struct Draft {
    actor: Actor,
    league: League,
    reason: Option<String>,
    steps: Vec<Step>,
    actions: usize,
}

impl Draft {
    pub fn open(actor: &Actor, league: &League, reason: Option<&str>) -> Self {
        Draft {
            actor: actor.clone(),
            league: league.clone(),
            reason: reason.map(str::to_owned),
            steps: Vec::new(),
            actions: 0,
        }
    }

    /// The actor as the league sees them now: a role lost since the draft was opened is refused.
    fn current_actor(&self, db: &Db) -> Result<Actor> {
        if self.actor.role == Role::SiteAdmin || self.actor.role == Role::Observer {
            return Ok(self.actor.clone());
        }
        league::actor(
            db,
            &self.league,
            user::get(db, self.actor.user.handle.as_str())?,
            Some(self.actor.role),
        )
    }

    /// Add a step if it checks out with the steps before it; returns the actions it adds.
    pub fn push(&mut self, db: &Db, step: Step) -> Result<Vec<event::Action>> {
        let actor = self.current_actor(db)?;
        let mut steps = self.steps.clone();
        steps.push(step);
        let all = preview(db, &actor, &self.league, &steps, self.reason.as_deref())?;
        let added = all[self.actions.min(all.len())..].to_vec();
        self.steps = steps;
        self.actions = all.len();
        Ok(added)
    }

    /// The actions the queued steps make, as they would be recorded now.
    pub fn actions(&self, db: &Db) -> Result<Vec<event::Action>> {
        if self.steps.is_empty() {
            return Ok(Vec::new());
        }
        preview(
            db,
            &self.actor,
            &self.league,
            &self.steps,
            self.reason.as_deref(),
        )
    }

    /// Record the queued steps as one event.
    pub fn commit(&self, db: &Db) -> Result<Event> {
        let actor = self.current_actor(db)?;
        batch(
            db,
            &actor,
            &self.league,
            &self.steps,
            self.reason.as_deref(),
        )
    }

    pub fn len(&self) -> usize {
        self.steps.len()
    }

    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    pub fn reason(&self) -> Option<&str> {
        self.reason.as_deref()
    }

    pub fn actor(&self) -> &Actor {
        &self.actor
    }

    pub fn league(&self) -> &League {
        &self.league
    }
}

#[cfg(test)]
mod tests {
    use super::{parse_count, parse_positive};

    #[test]
    fn counts_are_plain_non_negative_whole_numbers() {
        assert_eq!(parse_count("0").unwrap(), 0);
        assert_eq!(parse_count("12").unwrap(), 12);
        for bad in ["", "-1", "+1", "1.5", "two", " 1", "1k"] {
            assert!(parse_count(bad).is_err(), "{bad:?}");
        }
        assert!(parse_positive("0").is_err());
        assert_eq!(parse_positive("3").unwrap(), 3);
    }
}
