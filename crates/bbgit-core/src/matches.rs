//! Matches and the post-game sequence.
//!
//! A result is one layer, `match.result`: the facts the coaches enter at the table (score, SPP
//! events, casualties with their dice, each side's fan factor D3, stalling, MVP nominees), with
//! everything else derived as rule references (SPP awards, winnings, injuries). It needs a coach
//! of each team to sign it, and while it is pending every value it changed is locked (G4). The
//! signature that completes it runs the server's rolls (`match.rolls`: dedicated fans and MVP)
//! in the same transaction. Each team's post-game then runs in its own layers, and `team ready`
//! ends it.

use serde_json::{Value, json};

use crate::actor::{Actor, Role};
use crate::dice::Dice;
use crate::event::{self, Event, Status, Workspace, expr, owner_rule, owner_user};
use crate::league::League;
use crate::team::{self, LeagueRules, Node, Path, PlayerField, Snapshot, quote};
use crate::team::{PlayerState, TeamState};
use crate::{ActionVerb, EventKind};
use crate::{Db, Error, EventId, Handle, ObjectId, Result, id, user};
use crate::{PlayerStatus, TeamPhase};

/// SPP events a result can record for a player (the MVP is the server's roll).
pub const SPP_EVENTS: [&str; 6] = [
    "touchdown",
    "completion",
    "interception",
    "casualty",
    "throw_team_mate_superb_throw",
    "thrown_player_lands_safely",
];

/// The facts of a match as entered at the table. Sides are `[home, away]`, in the order the
/// teams are named. Players are paths (`Reavers.'Sir Gawain'`); nominees are names on their
/// side's team, numbered from 1 in the order given.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub home: String,
    pub away: String,
    pub score: [i64; 2],
    /// The D3 each side rolled for its fan factor (fan factor = D3 + Dedicated Fans).
    pub fan_factor: [i64; 2],
    /// Teams that stalled.
    pub stalled: Vec<String>,
    pub spp: Vec<Award>,
    pub casualties: Vec<Casualty>,
    pub nominees: [Vec<String>; 2],
}

/// An SPP event: `player` did `event`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Award {
    pub player: String,
    pub event: String,
}

/// A casualty suffered: the victim, the casualty table dice (D16, plus the D6 for a Lasting
/// Injury), and the player credited with it for SPP, if any.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Casualty {
    pub victim: String,
    pub roll: Vec<i64>,
    pub by: Option<String>,
}

impl Report {
    /// Parse the line format a text client takes:
    ///
    /// ```text
    /// score 2 1
    /// fan_factor 2 2
    /// stalled Dwarfs
    /// Reavers.'Sir Gawain' touchdown
    /// Dwarfs.Bomber casualty Reavers.Lance --roll 13,3
    /// casualty Reavers.Kay --roll 4        # a casualty no player earns SPP for
    /// mvp Reavers 'Sir Gawain' Lance Kay Percival Tristan Gareth
    /// ```
    ///
    /// `#` starts a comment. Errors name the line.
    pub fn parse(home: &str, away: &str, text: &str) -> Result<Report> {
        let mut r = Report {
            home: home.to_owned(),
            away: away.to_owned(),
            ..Report::default()
        };
        let (mut score, mut fans) = (false, false);
        for (n, raw) in text.lines().enumerate() {
            let line = raw.split(" #").next().unwrap_or("").trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let at = |msg: String| Error::Invalid(format!("line {}: {msg}: {line}", n + 1));
            let w = crate::words::split_words(line).map_err(|e| at(e.to_string()))?;
            let pair = |w: &[String]| -> Result<[i64; 2]> {
                match w {
                    [a, b] => Ok([
                        a.parse()
                            .map_err(|_| at(format!("'{a}' is not a number")))?,
                        b.parse()
                            .map_err(|_| at(format!("'{b}' is not a number")))?,
                    ]),
                    _ => Err(at("give two numbers, home then away".into())),
                }
            };
            match w[0].as_str() {
                "score" => {
                    r.score = pair(&w[1..])?;
                    score = true;
                }
                "fan_factor" => {
                    r.fan_factor = pair(&w[1..])?;
                    fans = true;
                }
                "stalled" => r.stalled.extend(w[1..].iter().cloned()),
                "mvp" => {
                    let side = match w.get(1) {
                        Some(t) if t == home => 0,
                        Some(t) if t == away => 1,
                        _ => return Err(at(format!("name the team: {home} or {away}"))),
                    };
                    r.nominees[side] = w[2..].to_vec();
                }
                "casualty" => r.casualties.push(casualty(&w[1..], None).map_err(at)?),
                _ => match w.get(1).map(String::as_str) {
                    Some("casualty") if w.len() > 2 => r
                        .casualties
                        .push(casualty(&w[2..], Some(w[0].clone())).map_err(at)?),
                    Some(e) if w.len() == 2 && SPP_EVENTS.contains(&e) => r.spp.push(Award {
                        player: w[0].clone(),
                        event: e.to_owned(),
                    }),
                    _ => {
                        return Err(at(format!(
                            "expected score, fan_factor, stalled, mvp, casualty or \
                             PLAYER EVENT (one of: {})",
                            SPP_EVENTS.join(", ")
                        )));
                    }
                },
            }
        }
        if !score {
            return Err(Error::Invalid("the result has no `score H A` line".into()));
        }
        if !fans {
            return Err(Error::Invalid(
                "the result has no `fan_factor D3 D3` line (each side's D3 for fan factor)".into(),
            ));
        }
        Ok(r)
    }
}

fn casualty(w: &[String], by: Option<String>) -> std::result::Result<Casualty, String> {
    let (victim, roll) = match w {
        [v, flag, roll] if flag == "--roll" => (v, roll),
        _ => return Err("a casualty is `VICTIM --roll D16[,D6]`".into()),
    };
    let roll = crate::dice::parse_rolls(roll)
        .ok_or_else(|| format!("'{roll}' is not a casualty roll (D16, plus a D6 on 13-14)"))?;
    Ok(Casualty {
        victim: victim.clone(),
        roll,
        by,
    })
}

// ---------------------------------------------------------------------------------------------
// Status

/// Where a match result stands (derived from its event, never stored).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MatchStatus {
    /// Waiting for these users (handles) to sign; `contested` names the `match.contest` event
    /// when the other coach contested it.
    Pending {
        missing: Vec<Handle>,
        contested: Option<EventId>,
    },
    Complete,
    /// Inverted by the correction `by`.
    Corrected {
        by: EventId,
    },
}

impl MatchStatus {
    pub fn label(&self) -> String {
        match self {
            MatchStatus::Pending {
                contested: Some(_), ..
            } => "contested".into(),
            MatchStatus::Pending { missing, .. } => {
                format!(
                    "pending: needs {}'s signature",
                    missing
                        .iter()
                        .map(Handle::as_str)
                        .collect::<Vec<_>>()
                        .join(" and ")
                )
            }
            MatchStatus::Complete => "complete".into(),
            MatchStatus::Corrected { by } => format!("corrected by e:{}", by.short()),
        }
    }
}

/// The status of a `match.result` event.
pub fn status(db: &Db, result: &Event) -> Result<MatchStatus> {
    Ok(match event::status(db, result)? {
        Status::Complete => MatchStatus::Complete,
        Status::Corrected { by } => MatchStatus::Corrected { by },
        Status::Pending { missing } => MatchStatus::Pending {
            missing: missing
                .iter()
                .map(|u| team::handle_of(db, u.as_str()))
                .collect(),
            contested: contest_of(db, result)?,
        },
    })
}

/// The `match.contest` event naming a result, if any.
fn contest_of(db: &Db, result: &Event) -> Result<Option<EventId>> {
    let mut stmt = db.conn.prepare(
        "SELECT e.id FROM event e JOIN action a ON a.event_id = e.id \
         WHERE e.chain = ?1 AND e.type = 'match.contest' \
         AND json_extract(a.inputs, '$.result') = ?2 ORDER BY e.seq LIMIT 1",
    )?;
    Ok(stmt
        .query_map([result.chain.as_str(), result.id.as_str()], |r| r.get(0))?
        .next()
        .transpose()?)
}

/// The `match.result` event that created a match object.
pub fn result_of(db: &Db, chain: &str, match_id: &str) -> Result<Event> {
    let created_by: String = db
        .conn
        .query_row(
            "SELECT created_by FROM object WHERE id = ?1 AND kind = 'match'",
            [match_id],
            |r| r.get(0),
        )
        .map_err(|_| Error::NotFound(format!("match @{}", id::short(match_id))))?;
    event::find(db, chain, &created_by)
}

/// `Reavers 2-1 Dwarfs`, from a match state and the snapshot naming its teams.
fn label(snap: &Snapshot, m: &Value) -> String {
    let name = |side: &str| {
        m[side]
            .as_str()
            .and_then(|t| snap.states.get(t))
            .and_then(|s| s["name"].as_str())
            .unwrap_or("?")
            .to_owned()
    };
    format!(
        "{} {}-{} {}",
        quote(&name("home")),
        m["score"]["home"],
        m["score"]["away"],
        quote(&name("away"))
    )
}

// ---------------------------------------------------------------------------------------------
// Submitting a result

/// What [`submit`] recorded: the result, and the server's rolls when it was complete at once
/// (a commissioner's result).
#[derive(Clone, Debug)]
pub struct Submitted {
    pub result: Event,
    pub rolls: Option<Event>,
}

/// Record a match result (`match.result`), signed by its submitter and pending until a coach of
/// the other team signs it; a commissioner's result is complete at once and the server rolls in
/// the same transaction.
pub fn submit(
    db: &Db,
    actor: &Actor,
    league: &League,
    report: &Report,
    dice: &mut dyn Dice,
) -> Result<Submitted> {
    require_writer(actor, league)?;
    let server = user::server(db)?;
    db.transaction(|| {
        let mut ws = Workspace::begin(db, league.chain()?)?;
        result_in(&mut ws, actor, league, report)?;
        let result = ws.commit(EventKind::MatchResult, actor, None, json!([]))?;
        let rolls = match event::status(db, &result)? {
            Status::Complete => Some(rolls(db, league, &server, &result, dice)?),
            _ => None,
        };
        Ok(Submitted { result, rolls })
    })
}

fn require_writer(actor: &Actor, league: &League) -> Result<()> {
    match actor.role {
        Role::Commissioner | Role::Coach if actor.league_id == Some(league.id) => Ok(()),
        _ => Err(Error::PermissionDenied(format!(
            "{} is acting as {} in {}; only coaches and commissioners record matches",
            actor.user.handle, actor.role, league.slug
        ))),
    }
}

/// A team that can play now, or the refusal naming what blocks it (EVENT-027).
fn require_can_play(db: &Db, snap: &Snapshot, team: &str) -> Result<()> {
    let state = TeamState::of(&snap.states[team]);
    let name = quote(state.name());
    match state.phase() {
        TeamPhase::Draft => Err(Error::Conflict(format!(
            "{name} is still drafting; `team ready` ends the draft"
        ))),
        TeamPhase::Postgame => {
            let m = state.postgame_match();
            let result = result_of(db, &snap.chain, m)?;
            let what = label(snap, &snap.states[m]);
            Err(Error::Conflict(match status(db, &result)? {
                s @ MatchStatus::Pending { .. } => format!(
                    "{name}'s previous match {what} (e:{}) is {}",
                    result.short_id(),
                    s.label()
                ),
                _ => format!(
                    "{name}'s post-game of {what} (e:{}) is unfinished; `team ready` ends it",
                    result.short_id()
                ),
            }))
        }
        TeamPhase::Ready => Ok(()),
    }
}

/// A player path of the report, resolved to an active player of one of the two teams.
fn player_of(
    snap: &Snapshot,
    actor: &Actor,
    teams: &[String; 2],
    text: &str,
) -> Result<(String, usize)> {
    let r = Path::parse(text)?.resolve(snap, actor, actor.user.object_str())?;
    let Node::Player(p, PlayerField::Whole) = &r.node else {
        return Err(Error::Invalid(format!("'{text}' is not a player")));
    };
    let side = teams
        .iter()
        .position(|t| *t == r.team)
        .ok_or_else(|| Error::Invalid(format!("'{text}' plays for neither team")))?;
    let state = &snap.states[p];
    if !PlayerState::of(state).is_active() {
        return Err(Error::Invalid(format!(
            "'{text}' is {}; only active players play",
            PlayerState::of(state).status()
        )));
    }
    Ok((p.clone(), side))
}

/// Whether a player misses this match: an injury from an earlier match not yet recovered from.
pub fn misses_next_game(player: &Value) -> bool {
    !team::view::unrecovered(player).is_empty()
}

/// The SPP award for an event as a rule reference: a team rule override (Brawlin' Brutes) when
/// the roster has the special rule, else the standard award.
fn award_ref(rules: &LeagueRules, roster: &str, event: &str) -> Result<Value> {
    let overrides = rules
        .value_at("league.json#spp/team_rule_overrides")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let applies = overrides.iter().find(|o| {
        o["event"] == event
            && o["special_rule"]
                .as_str()
                .is_some_and(|r| rules.has_special_rule(roster, r))
    });
    if let Some(o) = applies {
        let reference = format!("league.json#spp/team_rule_overrides/{event}");
        // A reference names the first override for the event; it must be this one.
        if rules.value_at(&reference) == Some(o) {
            return Ok(expr::rule(&format!("{reference}/spp"), None));
        }
        return Err(Error::Invalid(format!(
            "two team rules override the SPP for {event}; the rules data is ambiguous"
        )));
    }
    let reference = format!("league.json#spp/awards/{event}/spp");
    if rules.value_at(&reference).is_none() {
        return Err(Error::Invalid(format!(
            "the rules in force award no SPP for {event}"
        )));
    }
    Ok(expr::rule(&reference, None))
}

/// One SPP event as an action owned by whoever entered it, the award being the rule's.
#[allow(clippy::too_many_arguments)]
fn award_in(
    ws: &mut Workspace<'_>,
    actor: &Actor,
    snap: &Snapshot,
    rules: &LeagueRules,
    teams: &[String; 2],
    m: &str,
    path: &str,
    ev: &str,
) -> Result<()> {
    if !SPP_EVENTS.contains(&ev) {
        return Err(Error::Invalid(format!(
            "'{ev}' is not an SPP event (one of: {})",
            SPP_EVENTS.join(", ")
        )));
    }
    let (p, side) = player_of(snap, actor, teams, path)?;
    let roster = PlayerState::of(&snap.states[&p]).roster().to_owned();
    let award = award_ref(rules, &roster, ev)?;
    ws.action(
        ActionVerb::Spp,
        Some(&p),
        "spp",
        path,
        json!({ "event": ev, "match": m, "award": award.clone() }),
        owner_user(actor)?,
    );
    ws.add_expr(&p, "spp", award)?;
    let changed = ws.last_change()?;
    ws.summarize_parts(vec![
        json!(format!(
            "{}.{} {} · spp ",
            quote(team::str_of(&snap.states[&teams[side]]["name"])),
            quote(PlayerState::of(&snap.states[&p]).name()),
            ev.replace('_', " ")
        )),
        json!({ "$change": changed, "fmt": "signed" }),
    ])
}

/// The actions of a `match.result` in an open event.
pub fn result_in(
    ws: &mut Workspace<'_>,
    actor: &Actor,
    league: &League,
    report: &Report,
) -> Result<()> {
    let db = ws.db();
    let snap = team::snapshot_in(ws, league)?;
    let rules = team::rules_at(db, league, &snap)?;
    let find_team = |name: &str| {
        snap.team_named(name)
            .cloned()
            .ok_or_else(|| Error::NotFound(format!("team '{name}' in {}", league.slug)))
    };
    let teams = [find_team(&report.home)?, find_team(&report.away)?];
    if teams[0] == teams[1] {
        return Err(Error::Invalid("a team cannot play itself".into()));
    }
    let me = event::user_object(&actor.user)?;
    let coaches: Vec<ObjectId> = teams
        .iter()
        .map(|t| ObjectId::from(TeamState::of(&snap.states[t]).coach()))
        .collect();
    if actor.role == Role::Coach && !coaches.contains(&me) {
        return Err(Error::PermissionDenied(format!(
            "{} coaches neither {} nor {}",
            actor.user.handle, report.home, report.away
        )));
    }
    for t in &teams {
        require_can_play(db, &snap, t)?;
    }
    for (i, d) in report.fan_factor.iter().enumerate() {
        if !(1..=3).contains(d) {
            return Err(Error::Invalid(format!(
                "{}'s fan factor D3 of {d} is not a D3 roll",
                [&report.home, &report.away][i]
            )));
        }
    }
    if report.score.iter().any(|s| *s < 0) {
        return Err(Error::Invalid("a score cannot be negative".into()));
    }
    let mut stalled = [false; 2];
    for s in &report.stalled {
        let i = teams
            .iter()
            .position(|t| TeamState::of(&snap.states[t]).name() == s)
            .ok_or_else(|| Error::Invalid(format!("'{s}' stalled, but it did not play")))?;
        stalled[i] = true;
    }
    let names = [
        team::str_of(&snap.states[&teams[0]]["name"]).to_owned(),
        team::str_of(&snap.states[&teams[1]]["name"]).to_owned(),
    ];
    // Nominees: players of their own side, distinct, active and not missing this match.
    let mut nominees: [Vec<String>; 2] = [Vec::new(), Vec::new()];
    let mut nominee_warnings = Vec::new();
    for side in 0..2 {
        let list = &report.nominees[side];
        if list.len() > 6 {
            return Err(Error::Invalid(format!(
                "{} nominates {} players for MVP; at most 6",
                names[side],
                list.len()
            )));
        }
        for n in list {
            let path = format!("{}.{}", quote(&names[side]), quote(n));
            let (p, s) = player_of(&snap, actor, &teams, &path)?;
            if s != side {
                return Err(Error::Invalid(format!(
                    "{n} does not play for {}",
                    names[side]
                )));
            }
            if misses_next_game(&snap.states[&p]) {
                return Err(Error::Invalid(format!(
                    "{} misses this match (injured earlier) and cannot be MVP",
                    quote(n)
                )));
            }
            if nominees[side].contains(&p) {
                return Err(Error::Invalid(format!("{n} is nominated twice")));
            }
            nominees[side].push(p);
        }
        let eligible = snap
            .players_of(&teams[side])
            .iter()
            .filter(|(_, p)| PlayerState::of(p).is_active() && !misses_next_game(p))
            .count();
        if list.len() < 6 && list.len() < eligible {
            nominee_warnings.push(format!(
                "{} nominates {} players for MVP; the rules ask for 6 who played",
                names[side],
                list.len()
            ));
        }
    }

    // The match, and both teams into their post-game.
    let result_label = format!(
        "{} {}-{} {}",
        quote(&names[0]),
        report.score[0],
        report.score[1],
        quote(&names[1])
    );
    ws.action(
        ActionVerb::Result,
        None,
        "",
        &result_label,
        json!({ "home": teams[0], "away": teams[1] }),
        owner_user(actor)?,
    );
    let stalled_ids: Vec<&String> = (0..2).filter(|i| stalled[*i]).map(|i| &teams[i]).collect();
    let m = ws.create(
        "match",
        json!({
            "home": teams[0],
            "away": teams[1],
            "score": { "home": report.score[0], "away": report.score[1] },
            "fan_factor": { "home": report.fan_factor[0], "away": report.fan_factor[1] },
            "stalled": stalled_ids,
            "nominees": { "home": nominees[0], "away": nominees[1] },
            "mvp": {},
        }),
    )?;
    for t in &teams {
        ws.set(t, "phase", json!(TeamPhase::Postgame))?;
        ws.set(t, "match", json!(m))?;
    }
    for w in nominee_warnings {
        ws.warn(w)?;
    }
    let touchdowns = |side: usize| {
        report
            .spp
            .iter()
            .filter(|a| a.event == "touchdown")
            .filter(|a| player_of(&snap, actor, &teams, &a.player).is_ok_and(|(_, s)| s == side))
            .count() as i64
    };
    for side in 0..2 {
        let tds = touchdowns(side);
        if tds != report.score[side] {
            ws.warn(format!(
                "{} scored {} but {tds} touchdowns are recorded for its players",
                names[side], report.score[side]
            ))?;
        }
    }
    ws.summarize(result_label)?;

    // SPP events, one action each, owned by the submitter; the award is the rule's.
    let mut awards: Vec<(String, String)> = report
        .spp
        .iter()
        .map(|a| (a.player.clone(), a.event.clone()))
        .collect();
    awards.extend(
        report
            .casualties
            .iter()
            .filter_map(|c| c.by.clone().map(|b| (b, "casualty".to_owned()))),
    );
    for (path, ev) in &awards {
        award_in(ws, actor, &snap, &rules, &teams, m.as_str(), path, ev)?;
    }

    // Casualties: the table's result for the dice rolled at the table.
    for c in &report.casualties {
        let (p, side) = player_of(&snap, actor, &teams, &c.victim)?;
        let by =
            c.by.as_ref()
                .map(|b| player_of(&snap, actor, &teams, b).map(|(id, _)| id))
                .transpose()?;
        let mut element = team::casualty_element(&rules, &c.roll)?;
        element["match"] = json!(m);
        ws.action(
            ActionVerb::Casualty,
            Some(&p),
            "injuries",
            &c.victim,
            json!({ "roll": c.roll, "by": by, "match": m }),
            owner_rule("casualty_table", json!({ "roll": c.roll })),
        );
        let here = ws.eval(&element)?;
        ws.push(&p, "injuries", element)?;
        let pushed = ws.last_change()?;
        if here["dead"] == true {
            ws.set(&p, "status", json!(PlayerStatus::Dead))?;
        }
        ws.summarize_parts(vec![
            json!(format!(
                "{}.{} injuries +",
                quote(&names[side]),
                quote(PlayerState::of(&snap.states[&p]).name())
            )),
            json!({ "$change": pushed, "field": "name" }),
            json!(format!(
                " ({})",
                c.roll
                    .iter()
                    .map(i64::to_string)
                    .collect::<Vec<_>>()
                    .join(",")
            )),
        ])?;
    }

    // Winnings: (fan attendance / 2 + touchdowns + 1 if nobody stalled) × 10k, exactly.
    let mut fans = [0i64; 2];
    for side in 0..2 {
        let f = ws.eval(&snap.states[&teams[side]]["fans"])?;
        fans[side] = f.as_i64().unwrap_or(0);
    }
    let attendance = report.fan_factor[0] + fans[0] + report.fan_factor[1] + fans[1];
    let mult = expr::rule("league.json#winnings/multiplier", Some(json!(10000)));
    let divisor = expr::rule(
        "league.json#winnings/fan_attendance_divisor",
        Some(json!(2)),
    );
    let bonus = expr::rule("league.json#winnings/no_stalling_bonus", Some(json!(1)));
    for side in 0..2 {
        let no_stall = i64::from(!stalled[side]);
        let winnings = expr::sum(vec![
            expr::div(
                expr::mul(vec![json!(attendance), mult.clone()]),
                divisor.clone(),
            ),
            expr::mul(vec![json!(report.score[side]), mult.clone()]),
            expr::mul(vec![json!(no_stall), bonus.clone(), mult.clone()]),
        ]);
        ws.action(
            ActionVerb::Winnings,
            Some(&teams[side]),
            "treasury",
            &quote(&names[side]),
            json!({
                "fan_factor": report.fan_factor,
                "dedicated_fans": fans,
                "touchdowns": report.score[side],
                "stalled": stalled[side],
                "match": m,
            }),
            owner_rule(
                "winnings",
                json!({ "fan_attendance": attendance, "touchdowns": report.score[side],
                        "stalled": stalled[side] }),
            ),
        );
        ws.add_expr(&teams[side], "treasury", winnings)?;
        let changed = ws.last_change()?;
        ws.summarize_parts(vec![
            json!(format!("{} winnings · treasury ", quote(&names[side]))),
            json!({ "$change": changed, "fmt": "signed_money" }),
        ])?;
    }

    // A coach of each team signs; a commissioner's signature completes it at once.
    let mut signers = coaches;
    signers.dedup();
    ws.require_signers(signers);
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Signing and contesting

/// What [`sign`] did: the signed result, whether this signature completed it, and the server's
/// rolls that completion triggered.
#[derive(Clone, Debug)]
pub struct SignedResult {
    pub result: Event,
    pub completed: bool,
    pub rolls: Option<Event>,
}

/// The `match.result` event named by `spec` (`e:ID`, `last` or `@match`).
pub fn find_result(db: &Db, league: &League, spec: &str) -> Result<Event> {
    let chain = league.chain()?;
    let e = match spec.strip_prefix('@') {
        Some(m) => {
            let full = match_by_prefix(db, chain, m)?;
            result_of(db, chain, &full)?
        }
        None if spec == "last" => last_result(db, chain)?,
        None => event::find(db, chain, spec)?,
    };
    if e.kind != EventKind::MatchResult {
        return Err(Error::Invalid(format!(
            "e:{} is a {} event, not a match result",
            e.short_id(),
            e.kind
        )));
    }
    Ok(e)
}

/// A match object of the chain by id prefix.
fn match_by_prefix(db: &Db, chain: &str, prefix: &str) -> Result<String> {
    let p = id::check_prefix(prefix)?;
    let mut stmt = db.conn.prepare(
        "SELECT id FROM object WHERE chain = ?1 AND kind = 'match' AND id LIKE ?2 || '%'",
    )?;
    let found = stmt
        .query_map([chain, &p], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    match found.as_slice() {
        [one] => Ok(one.clone()),
        [] => Err(Error::NotFound(format!("match @{p} in this league"))),
        _ => Err(Error::Invalid(format!("@{p} names more than one match"))),
    }
}

fn last_result(db: &Db, chain: &str) -> Result<Event> {
    let id: String = db
        .conn
        .query_row(
            "SELECT id FROM event WHERE chain = ?1 AND type = 'match.result' \
             ORDER BY seq DESC LIMIT 1",
            [chain],
            |r| r.get(0),
        )
        .map_err(|_| Error::NotFound("the league has no match results yet".into()))?;
    event::find(db, chain, &id)
}

/// Sign a pending result. The signature that completes it (the other coach's, or any
/// commissioner's) runs the server's rolls in the same transaction; signing records no event.
pub fn sign(
    db: &Db,
    actor: &Actor,
    league: &League,
    spec: &str,
    dice: &mut dyn Dice,
) -> Result<SignedResult> {
    require_writer(actor, league)?;
    let result = find_result(db, league, spec)?;
    let server = user::server(db)?;
    db.transaction(|| {
        let signed = event::sign(db, actor, league.chain()?, result.id.as_str())?;
        let rolls = if signed.completed {
            Some(rolls(db, league, &server, &signed.event, dice)?)
        } else {
            None
        };
        Ok(SignedResult {
            result: signed.event,
            completed: signed.completed,
            rolls,
        })
    })
}

/// The other coach contests a pending result, with a reason, in a layer that changes no value
/// (EVENT-032). The commissioner resolves it: signing completes it as entered, a correction
/// inverts it.
pub fn contest(db: &Db, actor: &Actor, league: &League, spec: &str, reason: &str) -> Result<Event> {
    require_writer(actor, league)?;
    let result = find_result(db, league, spec)?;
    if reason.trim().is_empty() {
        return Err(Error::Invalid("a contest needs a --reason".into()));
    }
    let me = event::user_object(&actor.user)?;
    match status(db, &result)? {
        MatchStatus::Pending {
            contested: Some(c), ..
        } => {
            return Err(Error::Conflict(format!(
                "e:{} is contested already (e:{})",
                result.short_id(),
                id::short(c.as_str())
            )));
        }
        MatchStatus::Pending { .. } => {
            let Status::Pending { missing } = event::status(db, &result)? else {
                unreachable!("pending above");
            };
            if !missing.contains(&me) {
                return Err(Error::PermissionDenied(format!(
                    "only a coach asked to sign e:{} can contest it",
                    result.short_id()
                )));
            }
        }
        s => {
            return Err(Error::Conflict(format!(
                "e:{} is {}; only a pending result can be contested",
                result.short_id(),
                s.label()
            )));
        }
    }
    let m = result.actions[0]
        .changes
        .first()
        .map(|c| c.object_id.clone())
        .ok_or_else(|| Error::Integrity(format!("e:{} creates no match", result.short_id())))?;
    let mut ws = Workspace::begin(db, league.chain()?)?;
    ws.action(
        ActionVerb::Contest,
        Some(m.as_str()),
        "",
        &format!("e:{}", result.short_id()),
        json!({ "result": result.id }),
        owner_user(actor)?,
    );
    ws.summarize(format!(
        "contests e:{} {}",
        result.short_id(),
        result.actions[0].summary()
    ))?;
    ws.commit(EventKind::MatchContest, actor, Some(reason), json!([]))
}

/// Correct a match result, whole or one of its facts (`e:ID/N`), optionally replacing it with
/// another SPP event in the same correction (EVENT-030). Commissioner only. The server's rolls
/// stay as rolled: a correction never rolls again.
pub fn correct(
    db: &Db,
    actor: &Actor,
    league: &League,
    target: &str,
    reason: &str,
    replacement: Option<&Award>,
) -> Result<Event> {
    let chain = league.chain()?.to_owned();
    let target = event::CorrectTarget::resolve(db, &chain, target)?;
    let original = event::find(db, &chain, &target.event)?;
    if original.kind != EventKind::MatchResult {
        return Err(Error::Invalid(format!(
            "e:{} is a {} event; `match correct` takes a match result",
            original.short_id(),
            original.kind
        )));
    }
    let m = match_of(&original)?;
    let ws = Workspace::begin(db, &chain)?;
    match replacement {
        None => event::correct(ws, actor, &target, reason, None),
        Some(a) => {
            let mut build = |ws: &mut Workspace<'_>| {
                let snap = team::snapshot_in(ws, league)?;
                let rules = team::rules_at(ws.db(), league, &snap)?;
                let state = &snap.states[m.as_str()];
                let teams = [
                    team::str_of(&state["home"]).to_owned(),
                    team::str_of(&state["away"]).to_owned(),
                ];
                award_in(
                    ws,
                    actor,
                    &snap,
                    &rules,
                    &teams,
                    m.as_str(),
                    &a.player,
                    &a.event,
                )
            };
            event::correct(ws, actor, &target, reason, Some(&mut build))
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The server's rolls

/// The match a result created.
pub fn match_of(result: &Event) -> Result<ObjectId> {
    result
        .actions
        .first()
        .and_then(|a| a.changes.iter().find(|c| c.op == event::Op::Create))
        .map(|c| c.object_id.clone())
        .ok_or_else(|| Error::Integrity(format!("e:{} creates no match", result.short_id())))
}

/// `match.rolls`: the server rolls each team's dedicated fans and MVP once the result is
/// complete (EVENT-026). Its first action names the signatures that completed the result, so
/// the chain's hashes cover the completion. Table outcomes are literal (decision H); the MVP's
/// SPP is the rule's.
fn rolls(
    db: &Db,
    league: &League,
    server: &user::User,
    result: &Event,
    dice: &mut dyn Dice,
) -> Result<Event> {
    let server = Actor::server(server.clone(), Some(league.id));
    let m = match_of(result)?;
    let mut ws = Workspace::begin(db, league.chain()?)?;
    let snap = team::snapshot_in(&ws, league)?;
    let rules = team::rules_at(db, league, &snap)?;
    let state = snap.states[m.as_str()].clone();
    let sides = ["home", "away"];
    let score = [
        state["score"]["home"].as_i64().unwrap_or(0),
        state["score"]["away"].as_i64().unwrap_or(0),
    ];
    let completes = event::completion(db, result)?;
    let mut first = true;
    let rule_int = |r: &str, d: i64| {
        rules
            .value_at(&format!("league.json#dedicated_fans_update/{r}"))
            .and_then(Value::as_i64)
            .unwrap_or(d)
    };
    for (i, side) in sides.iter().enumerate() {
        let t = team::str_of(&state[side]).to_owned();
        let name = quote(TeamState::of(&snap.states[&t]).name());
        let fans = ws.eval(&snap.states[&t]["fans"])?.as_i64().unwrap_or(0);
        let outcome = match score[i].cmp(&score[1 - i]) {
            std::cmp::Ordering::Greater => "win",
            std::cmp::Ordering::Less => "loss",
            std::cmp::Ordering::Equal => "draw",
        };
        let (roll, change) = match outcome {
            "win" => {
                let r = dice.roll(6)? as i64;
                let up = r >= fans && fans < rule_int("win/max", 7);
                (Some(r), i64::from(up))
            }
            "loss" => {
                let r = dice.roll(6)? as i64;
                let down = r < fans && fans > rule_int("loss/min", 1);
                (Some(r), -i64::from(down))
            }
            _ => (None, 0),
        };
        let mut inputs = json!({ "outcome": outcome, "dedicated_fans": fans, "match": m });
        if first {
            inputs["completes"] = completes.clone();
            first = false;
        }
        ws.action(
            ActionVerb::Fans,
            Some(&t),
            "fans",
            &name,
            inputs,
            owner_rule(
                "dedicated_fans_update",
                json!({ "dice": "D6", "roll": roll, "outcome": outcome }),
            ),
        );
        if change != 0 {
            ws.add(&t, "fans", change)?;
        }
        ws.summarize(match roll {
            Some(r) => format!(
                "{name} fans D6 {r}: {}",
                match change {
                    0 => "no change".to_owned(),
                    c => format!("{c:+}"),
                }
            ),
            None => format!("{name} fans: draw, no change"),
        })?;
    }
    for side in sides {
        let t = team::str_of(&state[side]).to_owned();
        let name = quote(TeamState::of(&snap.states[&t]).name());
        let nominees: Vec<String> = state["nominees"][side]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        if nominees.is_empty() {
            continue;
        }
        // Decision J: a D6 that names no nominee is rolled again.
        let mut rolled = Vec::new();
        let pick = loop {
            let r = dice.roll(6)? as usize;
            rolled.push(r);
            if r <= nominees.len() {
                break nominees[r - 1].clone();
            }
        };
        let player = PlayerState::of(&snap.states[&pick]).name().to_owned();
        ws.action(
            ActionVerb::Mvp,
            Some(&pick),
            "spp",
            &format!("{name}.{}", quote(&player)),
            json!({ "match": m, "nominees": nominees }),
            owner_rule(
                "mvp",
                json!({ "nominees": nominees, "dice": "D6", "roll": rolled }),
            ),
        );
        ws.add_expr(
            &pick,
            "spp",
            expr::rule("league.json#spp/awards/mvp/spp", None),
        )?;
        let changed = ws.last_change()?;
        ws.set(&m, &format!("mvp.{side}"), json!(pick))?;
        ws.summarize_parts(vec![
            json!(format!(
                "MVP {name} {} (D6 {}) · spp ",
                quote(&player),
                rolled
                    .iter()
                    .map(usize::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
            json!({ "$change": changed, "fmt": "signed" }),
        ])?;
    }
    ws.commit(EventKind::MatchRolls, &server, None, json!([]))
}

// ---------------------------------------------------------------------------------------------
// Reading matches (EVENT-029, EVENT-009)

/// A match as `match show` gives it. Everything but `status` is read at fixed positions of the
/// chain, so later layers, the other team's included, never change it.
#[derive(Clone, Debug)]
pub struct MatchView {
    /// The match object.
    pub id: ObjectId,
    /// `Reavers 2-1 Dwarfs`, as the result recorded it.
    pub label: String,
    pub result: Event,
    /// The status now.
    pub status: MatchStatus,
    /// Who signed the result: handle and signature.
    pub signatures: Vec<(Handle, event::Signature)>,
    /// Both teams as they were at kick-off: the states just before the result.
    pub kickoff: Vec<team::TeamView>,
    /// Each team at the end of its own post-game (its `team.ready`, or the server's
    /// expensive-mistakes roll after it); `None` while it lasts.
    pub after: Vec<Option<(Event, team::TeamView)>>,
    /// Every layer of the match: result, contest, rolls, corrections of the result, and each
    /// team's post-game layers, with the actions about the match or that team.
    pub layers: Vec<team::LoggedEvent>,
}

/// One row of `match list`.
#[derive(Clone, Debug)]
pub struct MatchSummary {
    pub id: ObjectId,
    pub label: String,
    pub result: Event,
    pub status: MatchStatus,
}

/// Every match result of the league, oldest first.
pub fn list(db: &Db, league: &League) -> Result<Vec<MatchSummary>> {
    event::chain_events(db, league.chain()?)?
        .into_iter()
        .filter(|e| e.kind == EventKind::MatchResult)
        .map(|e| {
            Ok(MatchSummary {
                id: match_of(&e)?,
                label: e.actions[0].summary().to_owned(),
                status: status(db, &e)?,
                result: e,
            })
        })
        .collect()
}

/// Whether `spec` names a match (`@ID`), for logs that take any object.
pub fn is_match(db: &Db, league: &League, spec: &str) -> bool {
    spec.strip_prefix('@')
        .is_some_and(|p| match_by_prefix(db, league.chain().unwrap_or(""), p).is_ok())
}

/// `match show @ID|e:ID|last`.
pub fn show(db: &Db, league: &League, spec: &str) -> Result<MatchView> {
    let chain = league.chain()?;
    let result = find_result(db, league, spec)?;
    let m = match_of(&result)?;
    let events = event::chain_events(db, chain)?;
    let at_seq = |seq: i64| events.iter().find(|e| e.seq == seq);
    let teams: Vec<String> = ["home", "away"]
        .iter()
        .map(|s| team::str_of(&result.actions[0].inputs[*s]).to_owned())
        .collect();
    let view_at = |e: &Event, t: &str| -> Result<team::TeamView> {
        team::list(db, league, Some(e.id.as_str()))?
            .into_iter()
            .find(|v| v.id == t)
            .ok_or_else(|| Error::Integrity(format!("team @{} missing", id::short(t))))
    };
    let before = at_seq(result.seq - 1)
        .ok_or_else(|| Error::Integrity("a result cannot be the first event".into()))?;
    let kickoff = teams
        .iter()
        .map(|t| view_at(before, t))
        .collect::<Result<Vec<_>>>()?;

    let now = team::snapshot(db, league, None)?;
    let mut layers: Vec<team::LoggedEvent> = Vec::new();
    let mut keep = |e: &Event, actions: Vec<usize>| {
        if !actions.is_empty() && !layers.iter().any(|l| l.event.id == e.id) {
            layers.push(team::LoggedEvent {
                event: e.clone(),
                actions,
            });
        }
    };
    let all = |e: &Event| e.actions.iter().map(|a| a.idx).collect::<Vec<_>>();
    let names_result = |e: &Event| {
        e.actions.iter().any(|a| {
            a.inputs["result"] == result.id.as_str()
                || a.inputs["completes"]["result"] == result.id.as_str()
        }) || e
            .corrects
            .as_array()
            .is_some_and(|c| c.iter().any(|x| x["event"] == result.id.as_str()))
    };
    keep(&result, all(&result));
    let mut after = Vec::new();
    for t in &teams {
        let mut objects: Vec<ObjectId> = vec![ObjectId::from(t.as_str())];
        objects.extend(
            now.players_of(t)
                .into_iter()
                .map(|(p, _)| ObjectId::from(p.as_str())),
        );
        let mut end: Option<&Event> = None;
        for e in events.iter().filter(|e| e.seq > result.seq) {
            if names_result(e) {
                keep(e, all(e));
                continue;
            }
            let about: Vec<usize> = e
                .actions
                .iter()
                .filter(|a| a.changes.iter().any(|c| objects.contains(&c.object_id)))
                .map(|a| a.idx)
                .collect();
            let ends = e.kind == EventKind::TeamReady
                && e.actions
                    .iter()
                    .any(|a| a.verb == ActionVerb::Ready && a.targets(t));
            let mistakes = end.is_some_and(|r| r.seq + 1 == e.seq)
                && e.actions
                    .iter()
                    .any(|a| a.verb == ActionVerb::ExpensiveMistakes && a.targets(t));
            if end.is_some() && !mistakes {
                break;
            }
            // A roll with no effect (Crisis Averted) is still a layer of the post-game.
            keep(e, if mistakes { all(e) } else { about });
            if ends || mistakes {
                end = Some(e);
            }
        }
        after.push(match end {
            Some(e) => Some((e.clone(), view_at(e, t)?)),
            None => None,
        });
    }
    // Contests and corrections can come after both post-games.
    for e in events
        .iter()
        .filter(|e| e.seq > result.seq && names_result(e))
    {
        keep(e, all(e));
    }
    layers.sort_by_key(|l| l.event.seq);
    let signatures = event::signed_by(db, result.id.as_str())?
        .into_iter()
        .map(|s| (team::handle_of(db, s.user.as_str()), s))
        .collect();
    Ok(MatchView {
        id: m,
        label: result.actions[0].summary().to_owned(),
        status: status(db, &result)?,
        signatures,
        kickoff,
        after,
        layers,
        result,
    })
}

#[cfg(test)]
mod tests {
    use super::{Casualty, Report};

    const RESULT: &str = "
        score 2 1
        fan_factor 2 3
        stalled Dwarfs
        Reavers.'Sir Gawain' touchdown
        Reavers.'Sir Gawain' completion   # a pass to himself, apparently
        Dwarfs.Bomber casualty Reavers.Lance --roll 13,3
        casualty Reavers.Kay --roll 4
        mvp Reavers 'Sir Gawain' Lance
        mvp Dwarfs Bomber
    ";

    fn parse(text: &str) -> crate::Result<Report> {
        Report::parse("Reavers", "Dwarfs", text)
    }

    fn refusal(text: &str) -> String {
        parse(text).unwrap_err().to_string()
    }

    #[test]
    fn every_line_kind_parses() {
        let r = parse(RESULT).unwrap();
        assert_eq!((r.home.as_str(), r.away.as_str()), ("Reavers", "Dwarfs"));
        assert_eq!(r.score, [2, 1]);
        assert_eq!(r.fan_factor, [2, 3]);
        assert_eq!(r.stalled, ["Dwarfs"]);
        let spp: Vec<_> = r
            .spp
            .iter()
            .map(|a| (a.player.as_str(), a.event.as_str()))
            .collect();
        assert_eq!(
            spp,
            [
                ("Reavers.'Sir Gawain'", "touchdown"),
                ("Reavers.'Sir Gawain'", "completion")
            ]
        );
        assert_eq!(
            r.casualties,
            [
                Casualty {
                    victim: "Reavers.Lance".into(),
                    roll: vec![13, 3],
                    by: Some("Dwarfs.Bomber".into()),
                },
                Casualty {
                    victim: "Reavers.Kay".into(),
                    roll: vec![4],
                    by: None
                },
            ]
        );
        assert_eq!(r.nominees, [vec!["Sir Gawain", "Lance"], vec!["Bomber"]]);
    }

    #[test]
    fn comments_and_blank_lines_are_skipped() {
        let r = parse("# the final\n\nscore 1 0  # close\nfan_factor 1 1\n").unwrap();
        assert_eq!(r.score, [1, 0]);
        assert!(r.spp.is_empty() && r.casualties.is_empty());
    }

    #[test]
    fn score_and_fan_factor_are_required() {
        assert!(refusal("fan_factor 1 1").contains("score"));
        assert!(refusal("score 1 0").contains("fan_factor"));
    }

    #[test]
    fn errors_name_the_line() {
        for (text, line) in [
            ("score 1", "line 1"),
            ("score 1 x", "line 1"),
            ("score 1 0 2", "line 1"),
            ("score 1 0\nfan_factor 1 1\nKay sacked", "line 3"),
            ("score 1 0\nReavers.Kay", "line 2"),
            ("score 1 0\nmvp Orcs Grob", "line 2"),
            ("score 1 0\nmvp", "line 2"),
            ("score 1 0\ncasualty Reavers.Kay", "line 2"),
            ("score 1 0\ncasualty Reavers.Kay --roll x", "line 2"),
            ("score 1 0\nDwarfs.Bomber casualty Reavers.Kay 13", "line 2"),
            ("score 1 0\nstalled 'Dwarfs", "line 2"),
        ] {
            let err = refusal(text);
            assert!(err.contains(line), "{text:?}: {err}");
        }
    }

    #[test]
    fn an_unknown_spp_event_lists_the_known_ones() {
        let err = refusal("score 1 0\nReavers.Kay blitz");
        assert!(
            err.contains("touchdown") && err.contains("completion"),
            "{err}"
        );
    }
}
