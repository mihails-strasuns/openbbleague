//! `team`, `event`, `preset` and `user set`: team management, events and presets.

use anyhow::{Result, anyhow, bail};
use bbgit_core::event::{self, Event};
use bbgit_core::team::{self, Args, Draft, Log, LogFilter, LoggedEvent, Shown, Step, Verb};
use bbgit_core::{EventKind, ObjectId, Role, id, preset, user};
use clap::Parser;
use comfy_table::Color;
use serde_json::Value;

use crate::cli::{Command, EventCmd, PresetCmd, ReplacementLine, TeamCmd, TeamLine};
use crate::eventfmt::{self, Fmt};
use crate::render::{self, Out};
use crate::session::Session;

/// Print an event's success line and its warnings.
pub fn report(s: &Session, e: &Event) {
    let out = s.out;
    if e.actions.len() > 1 {
        // A multi-action event: one header line, then each action on its own line.
        println!(
            "{}",
            out.ok(&format!(
                "e:{} {} · {} actions",
                e.short_id(),
                e.kind,
                e.actions.len()
            ))
        );
        let fmt = Fmt::new(&s.db, out);
        for a in &e.actions {
            println!(
                "  {}",
                eventfmt::action_line(&fmt, &e.actor_user, e.actor_role, a)
            );
        }
    } else {
        let summary = e
            .actions
            .iter()
            .map(|a| a.summary().to_owned())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        println!(
            "{}",
            out.ok(&format!("e:{} {} · {summary}", e.short_id(), e.kind))
        );
    }
    for w in e.warnings() {
        eprintln!("{}", out.warning(w));
    }
}

fn verb_of(cmd: &TeamCmd) -> Option<(Verb, String, Args)> {
    let reason = |f: &crate::cli::VerbFlags| f.reason.clone();
    Some(match cmd.clone() {
        TeamCmd::Buy {
            path,
            args,
            number,
            kind,
            roll,
            flags,
        } => (
            Verb::Buy,
            path,
            Args {
                values: args,
                number,
                kind,
                roll,
                reason: reason(&flags),
            },
        ),
        TeamCmd::Sell { path, count, flags } => (
            Verb::Sell,
            path,
            Args {
                values: count.into_iter().collect(),
                reason: reason(&flags),
                ..Args::default()
            },
        ),
        TeamCmd::Set { path, value, flags } => (
            Verb::Set,
            path,
            Args {
                values: vec![value],
                reason: reason(&flags),
                ..Args::default()
            },
        ),
        TeamCmd::Add {
            path,
            n,
            roll,
            flags,
        } => (
            Verb::Add,
            path,
            Args {
                values: n.into_iter().collect(),
                roll,
                reason: reason(&flags),
                ..Args::default()
            },
        ),
        TeamCmd::Sub { path, n, flags } => (
            Verb::Sub,
            path,
            Args {
                values: n.into_iter().collect(),
                reason: reason(&flags),
                ..Args::default()
            },
        ),
        _ => return None,
    })
}

fn step_of(cmd: &TeamCmd) -> Option<Step> {
    if let Some((verb, path, args)) = verb_of(cmd) {
        return Some(Step::Verb(verb, path, args));
    }
    match cmd.clone() {
        TeamCmd::New {
            name,
            roster,
            coach,
            choice,
        } => Some(Step::New {
            name,
            roster,
            coach,
            choice,
        }),
        TeamCmd::Ready { team } => Some(Step::Ready(team)),
        _ => None,
    }
}

/// Parse `team batch` input: one team command per line, `team` prefix optional.
fn read_steps(text: &str) -> Result<Vec<Step>> {
    let mut steps = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut words = bbgit_core::words::split_words(line)?;
        if words.first().is_some_and(|w| w == "team") {
            words.remove(0);
        }
        let parsed = TeamLine::try_parse_from(&words).map_err(|e| {
            let text = e.render().to_string();
            let first = text
                .lines()
                .next()
                .unwrap_or("")
                .trim_start_matches("error: ");
            anyhow!("line {}: {first}", n + 1)
        })?;
        let step = step_of(&parsed.command).ok_or_else(|| {
            anyhow!(
                "line {}: only new, buy, sell, set, add, sub and ready go in a batch",
                n + 1
            )
        })?;
        steps.push(step);
    }
    Ok(steps)
}

/// Actions of an event being built (dry run, shell), with their warnings on stderr.
fn print_actions(s: &Session, actor: &bbgit_core::Actor, actions: &[event::Action], from: usize) {
    let fmt = Fmt::new(&s.db, s.out);
    let user = actor
        .user
        .object_id
        .clone()
        .unwrap_or_else(|| ObjectId::from(""));
    for a in actions.iter().skip(from) {
        println!("  {}", eventfmt::action_line(&fmt, &user, actor.role, a));
        for w in &a.warnings {
            eprintln!("{}", s.out.warning(w));
        }
    }
}

pub fn team_cmd(s: &mut Session, cmd: TeamCmd) -> Result<()> {
    let out = s.out;
    let league = s.league()?.clone();
    let actor = s.actor()?.clone();
    // An open event (shell): queue the step after checking it with the steps before it.
    if let (Some(step), Some(draft)) = (step_of(&cmd), s.pending.as_mut()) {
        let added = draft.push(&s.db, step)?;
        let (draft_actor, n) = (draft.actor().clone(), draft.len());
        print_actions(s, &draft_actor, &added, 0);
        println!("{}", out.dim(&format!("{} pending", plural(n, "step"))));
        return Ok(());
    }
    if let Some((verb, path, args)) = verb_of(&cmd) {
        let e = team::act(&s.db, &actor, &league, verb, &path, &args)?;
        report(s, &e);
        return Ok(());
    }
    match cmd {
        TeamCmd::New {
            name,
            roster,
            coach,
            choice,
        } => {
            let e = team::create(
                &s.db,
                &actor,
                &league,
                &name,
                &roster,
                coach.as_deref(),
                choice.as_deref(),
            )?;
            report(s, &e);
        }
        TeamCmd::Roll {
            path,
            kind,
            category,
        } => {
            let mut dice = bbgit_core::dice::default();
            let e = team::roll(
                &s.db,
                &actor,
                &league,
                &path,
                &kind,
                category.as_deref(),
                &mut *dice,
            )?;
            report(s, &e);
        }
        TeamCmd::Ready { team } => {
            let mut dice = bbgit_core::dice::default();
            let r = team::ready(&s.db, &actor, &league, team.as_deref(), &mut *dice)?;
            report(s, &r.ready);
            if let Some(m) = &r.mistakes {
                report(s, m);
            }
        }
        TeamCmd::List { at } => {
            let teams = team::list(&s.db, &league, at.as_deref())?;
            if teams.is_empty() {
                println!("{}", out.dim("no teams yet"));
                return Ok(());
            }
            let mut table = out.table(&[
                "Id", "Team", "Roster", "Coach", "Phase", "Players", "Treasury", "TV",
            ]);
            for t in &teams {
                table.add_row(vec![
                    out.cell(
                        format!("@{}", id::short(t.id.as_str())),
                        Some(Color::DarkGrey),
                    ),
                    out.cell(&t.name, None),
                    out.cell(&t.roster_name, None),
                    out.cell(team::handle_of(&s.db, t.coach.as_str()), None),
                    out.cell(t.phase, None),
                    out.cell(t.players.iter().filter(|p| p.is_active()).count(), None),
                    out.cell(t.treasury.to_string(), None),
                    out.cell(t.tv.to_string(), None),
                ]);
            }
            Out::align_right(&mut table, &[5, 6, 7]);
            out.print(&table);
        }
        TeamCmd::Show { path, at } => {
            let path = match path {
                Some(p) => p,
                None => {
                    let teams = team::list(&s.db, &league, at.as_deref())?;
                    match team::own_team(&teams, &actor) {
                        Some(i) => format!("@{}", teams[i].id),
                        None => return team_cmd(s, TeamCmd::List { at }),
                    }
                }
            };
            let (shown, v) = team::show(&s.db, &league, &actor, &path, at.as_deref())?;
            print_shown(s, &shown, &v.rules);
        }
        TeamCmd::Batch { reason, dry_run } => {
            if s.pending.is_some() {
                bail!("an event is open: `team commit` or `team abort` it before `team batch`");
            }
            let mut text = String::new();
            std::io::Read::read_to_string(&mut std::io::stdin(), &mut text)?;
            let steps = read_steps(&text)?;
            if dry_run {
                let actions = team::preview(&s.db, &actor, &league, &steps, reason.as_deref())?;
                println!(
                    "{}",
                    out.dim(&format!(
                        "dry run · {} · nothing recorded",
                        plural(actions.len(), "action")
                    ))
                );
                print_actions(s, &actor, &actions, 0);
            } else {
                let e = team::batch(&s.db, &actor, &league, &steps, reason.as_deref())?;
                report(s, &e);
            }
        }
        TeamCmd::Begin { reason } => {
            if !s.shell {
                bail!(
                    "`team begin` is for the shell; one-shot, pipe the commands into `team batch`"
                );
            }
            if s.pending.is_some() {
                bail!("an event is already open (`team pending` lists it)");
            }
            s.pending = Some(Draft::open(&actor, &league, reason.as_deref()));
            println!(
                "{}",
                out.dim(
                    "event open: team commands now queue; `team commit` records them as one event"
                )
            );
        }
        TeamCmd::Commit => {
            let p = s
                .pending
                .take()
                .ok_or_else(|| anyhow!("no open event (`team begin` opens one)"))?;
            match p.commit(&s.db) {
                Ok(e) => report(s, &e),
                Err(e) => {
                    s.pending = Some(p);
                    return Err(e.into());
                }
            }
        }
        TeamCmd::Abort => {
            let p = s.pending.take().ok_or_else(|| anyhow!("no open event"))?;
            println!(
                "{}",
                out.dim(&format!("dropped {} pending step(s)", p.len()))
            );
        }
        TeamCmd::Pending => {
            let p = s.pending.as_ref().ok_or_else(|| anyhow!("no open event"))?;
            if p.is_empty() {
                println!("{}", out.dim("the open event has no steps yet"));
            } else {
                let actions = p.actions(&s.db)?;
                let mut head = format!("open event · {}", plural(actions.len(), "action"));
                if let Some(r) = p.reason() {
                    head.push_str(&format!(" · reason: {r}"));
                }
                println!("{}", out.dim(&head));
                print_actions(s, p.actor(), &actions, 0);
            }
        }
        _ => unreachable!("verbs handled above"),
    }
    Ok(())
}

fn stat_text(rules: &team::LeagueRules, stat: &str, v: Option<i64>) -> String {
    match v {
        None => "-".into(),
        Some(v) if rules.lower_is_better(stat) || stat == "av" => format!("{v}+"),
        Some(v) => v.to_string(),
    }
}

fn print_shown(s: &Session, shown: &Shown, rules: &team::LeagueRules) {
    let out = s.out;
    match shown {
        Shown::Value(v) => println!("{v}"),
        Shown::Lines(lines) => {
            for l in lines {
                println!("{l}");
            }
        }
        Shown::Team(t) => {
            println!(
                "{} {}",
                out.bold(&t.name),
                out.dim(&format!(
                    "@{} · {}{} · coach {} · phase {}",
                    id::short(t.id.as_str()),
                    t.roster_name,
                    t.choice
                        .as_ref()
                        .map(|c| format!(" ({c})"))
                        .unwrap_or_default(),
                    team::handle_of(&s.db, t.coach.as_str()),
                    t.phase
                ))
            );
            let staff = t
                .staff
                .iter()
                .map(|(id, n)| format!("{id} {n}"))
                .collect::<Vec<_>>()
                .join(" · ");
            println!(
                "  treasury {} · TV {} · re-rolls {} · fans {}",
                t.treasury, t.tv, t.rerolls, t.fans,
            );
            println!("  staff: {staff}");
            if t.players.is_empty() {
                println!("  {}", out.dim("no players yet"));
                return;
            }
            let injured = t.players.iter().any(|p| !p.injuries.is_empty());
            let mut headers = vec![
                "Id", "#", "Name", "Position", "Status", "MA", "ST", "AG", "PA", "AV", "SPP", "CV",
                "Skills",
            ];
            if injured {
                headers.push("Injuries");
            }
            let mut table = out.table(&headers);
            for p in &t.players {
                let color = (!p.is_active()).then_some(Color::DarkGrey);
                let status = if p.is_active() && p.missing_next_game {
                    format!("{} (MNG)", p.status)
                } else {
                    p.status.to_string()
                };
                let mut row = vec![
                    out.cell(
                        format!("@{}", id::short(p.id.as_str())),
                        Some(Color::DarkGrey),
                    ),
                    out.cell(p.number, color),
                    out.cell(&p.name, color),
                    out.cell(&p.positional_name, color),
                    out.cell(status, color),
                ];
                for (stat, v) in &p.stats {
                    row.push(out.cell(stat_text(rules, stat, *v), color));
                }
                row.push(out.cell(p.spp, color));
                row.push(out.cell(p.cv.to_string(), color));
                row.push(out.cell(p.skill_labels.join(", "), color));
                if injured {
                    let list = p
                        .injuries
                        .iter()
                        .map(injury_short)
                        .collect::<Vec<_>>()
                        .join(", ");
                    row.push(out.cell(list, color));
                }
                table.add_row(row);
            }
            Out::align_right(&mut table, &[1, 10, 11]);
            out.print(&table);
            let active = t.players.iter().filter(|p| p.is_active()).count();
            let mng = t
                .players
                .iter()
                .filter(|p| p.is_active() && p.missing_next_game)
                .count();
            let mut foot = format!("{} · {active} active", plural(t.players.len(), "player"));
            if mng > 0 {
                foot.push_str(&format!(" · {mng} MNG (misses the next game)"));
            }
            println!("  {}", out.dim(&foot));
        }
        Shown::Player {
            team: tname,
            player: p,
        } => {
            let mut status = p.status.to_string();
            if p.is_active() && p.missing_next_game {
                status.push_str(" · misses the next game");
            }
            println!(
                "{} {}",
                out.bold(&p.name),
                out.dim(&format!(
                    "@{} · #{} {} · {} · {status}",
                    id::short(p.id.as_str()),
                    p.number,
                    p.positional_name,
                    tname,
                ))
            );
            let stats = p
                .stats
                .iter()
                .map(|(s, v)| format!("{} {}", s.to_uppercase(), stat_text(rules, s, *v)))
                .collect::<Vec<_>>()
                .join("  ");
            println!("  {stats}");
            println!("  SPP {} · CV {} · fee {}", p.spp, p.cv, p.fee);
            let skills = p.skill_labels.join(", ");
            println!(
                "  skills: {}",
                if skills.is_empty() { "-" } else { &skills }
            );
            if !p.advancements.is_empty() {
                println!("  advancements:");
                for a in &p.advancements {
                    println!("    {}", team::advancement_text(rules, a));
                }
            }
            if !p.injuries.is_empty() {
                println!("  injuries:");
                for i in &p.injuries {
                    println!("    {}", team::injury_text(i));
                }
            }
        }
    }
}

/// An injury for a roster cell: `Broken Shoulder (ST -1)`.
fn injury_short(i: &Value) -> String {
    let name = i["name"].as_str().unwrap_or("?");
    match (i["stat"].as_str(), i["change"].as_i64()) {
        (Some(stat), Some(n)) => format!("{name} ({} {n:+})", stat.to_uppercase()),
        _ => name.to_owned(),
    }
}

// ---------------------------------------------------------------------------------------------
// event

/// JSON flattened for reading: `roll=13, 6 · kind=chosen_primary`.
fn flat(v: &Value) -> String {
    match v {
        Value::Object(m) => m
            .iter()
            .filter(|(k, _)| *k != "summary")
            .map(|(k, v)| format!("{k}={}", flat(v)))
            .collect::<Vec<_>>()
            .join(" · "),
        Value::Array(a) => a.iter().map(flat).collect::<Vec<_>>().join(", "),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// One event of `event log`: a header line starting `e:`, then, for a multi-action event, its
/// actions indented below; warnings under the action that raised them.
pub fn print_log_event(s: &Session, logged: &LoggedEvent) {
    let e = &logged.event;
    let out = s.out;
    let fmt = Fmt::new(&s.db, out);
    let mut who = out.dim(&format!(
        "— {} ({})",
        team::handle_of(&s.db, e.actor_user.as_str()),
        e.actor_role
    ));
    if let Some(r) = &e.reason {
        who.push_str(&format!(" · reason: {r}"));
    }
    let id = out.bold(&format!("e:{}", e.short_id()));
    let warning = |w: &String| out.dim(&format!("warning: {w}"));
    if let [a] = e.actions.as_slice() {
        let mut line = format!("{id} {} · {}", e.kind, a.summary());
        if let Some(owner) = fmt.other_owner(&e.actor_user, e.actor_role, a) {
            line.push_str(&format!(" · owner {owner}"));
        }
        println!("{line} {who}");
        for w in &a.warnings {
            println!("    {}", warning(w));
        }
        return;
    }
    println!(
        "{id} {} · {} {who}",
        e.kind,
        plural(e.actions.len(), "action")
    );
    let mut hidden = 0;
    for a in &e.actions {
        if !logged.actions.contains(&a.idx) {
            hidden += 1;
            continue;
        }
        println!(
            "    {}",
            eventfmt::action_line(&fmt, &e.actor_user, e.actor_role, a)
        );
        for w in &a.warnings {
            println!("       {}", warning(w));
        }
    }
    if hidden > 0 {
        println!(
            "    {}",
            out.dim(&format!(
                "… {} not about this path (`event show e:{}`)",
                plural(hidden, "other action"),
                e.short_id()
            ))
        );
    }
}

/// `event show`: header, signatures, then each action with owner, inputs, warnings and changes.
fn print_event(s: &Session, league: &bbgit_core::league::League, e: &Event) -> Result<()> {
    let out = s.out;
    let fmt = Fmt::for_event(&s.db, out, e);
    let what = if e.actions.len() == 1 {
        e.actions[0].summary().to_owned()
    } else {
        plural(e.actions.len(), "action")
    };
    println!(
        "{} {}",
        out.bold(&format!("e:{} {}", e.short_id(), e.kind)),
        format_args!("· {what}")
    );
    println!(
        "  by {} acting as {} · {} · #{} in {}",
        team::handle_of(&s.db, e.actor_user.as_str()),
        e.actor_role,
        eventfmt::time(e),
        e.seq,
        league.slug
    );
    if let Some(r) = &e.reason {
        println!("  reason: {r}");
    }
    if let Some(list) = e.corrects.as_array().filter(|l| !l.is_empty()) {
        for c in list {
            let target = c["event"].as_str().unwrap_or("");
            let action = c["action"]
                .as_u64()
                .map(|n| format!("/{}", n + 1))
                .unwrap_or_default();
            println!("  corrects e:{}{action}", id::short(target));
        }
    }
    let sigs = event::signatures(&s.db, e.id.as_str())?;
    if sigs.is_empty() {
        println!("  signed: {}", out.dim("no signature"));
    }
    let signed = event::signed_by(&s.db, e.id.as_str())?;
    for sig in &sigs {
        let status = if sig.valid { "valid" } else { "INVALID" };
        let when = signed
            .iter()
            .find(|x| x.user == sig.user)
            .map(|x| {
                format!(
                    " · as {} · {}",
                    x.role.map_or("?", |r| r.as_str()),
                    x.signed_at.as_deref().unwrap_or("?")
                )
            })
            .unwrap_or_default();
        println!(
            "  signed by {} · {status}{when}",
            team::handle_of(&s.db, &sig.user)
        );
    }
    if !e.signers.is_empty() {
        let status = if e.kind == EventKind::MatchResult {
            bbgit_core::matches::status(&s.db, e)?.label()
        } else {
            match event::status(&s.db, e)? {
                event::Status::Complete => "complete".to_owned(),
                event::Status::Corrected { by } => {
                    format!("corrected by e:{}", id::short(by.as_str()))
                }
                event::Status::Pending { missing } => format!(
                    "pending: needs {}",
                    missing
                        .iter()
                        .map(|u| team::handle_of(&s.db, u))
                        .collect::<Vec<_>>()
                        .join(" and ")
                ),
            }
        };
        println!("  status: {status}");
    }
    println!("  {}", out.dim(&format!("id {}", e.id)));
    println!("  {}", out.dim(&format!("hash {}", e.hash)));
    for a in &e.actions {
        println!();
        println!(
            "  {} {} {} · owner {}",
            out.bold(&format!("action {}:", a.idx + 1)),
            a.verb,
            a.typed_path,
            fmt.owner(&a.owner)
        );
        if !a.summary().is_empty() && e.actions.len() > 1 {
            println!("    {}", a.summary());
        }
        let inputs = fmt.inputs(a);
        if !inputs.is_empty() {
            println!("    inputs: {inputs}");
        }
        for w in &a.warnings {
            println!("    warning: {w}");
        }
        for c in &a.changes {
            for line in fmt.change(a.idx, c) {
                println!("    {line}");
            }
        }
    }
    Ok(())
}

pub fn event_cmd(s: &mut Session, cmd: EventCmd) -> Result<()> {
    let out = s.out;
    let league = s.league()?.clone();
    let actor = s.actor()?.clone();
    let chain = league.chain()?.to_owned();
    match cmd {
        EventCmd::Log {
            path,
            at,
            by,
            actor_role,
            owner_kind,
        } => {
            let filter = LogFilter {
                by,
                actor_role: actor_role.map(|r| Role::parse(&r)).transpose()?,
                owner_kind,
            };
            match team::log(
                &s.db,
                &league,
                &actor,
                path.as_deref(),
                at.as_deref(),
                &filter,
            )? {
                Log::Events(events) => {
                    let mut day = "";
                    for logged in &events {
                        let date = render::date(&logged.event.created_at);
                        if date != day {
                            println!("{}", out.dim(&format!("── {date}")));
                            day = date;
                        }
                        print_log_event(s, logged);
                    }
                    if events.is_empty() {
                        println!("{}", out.dim("no events"));
                    }
                }
                Log::Trace {
                    lines,
                    reasons,
                    total,
                } => {
                    // Why each contribution is there, with who gave the reason when that was
                    // the commissioner's (or admin's) call.
                    let reasons: Vec<String> = reasons
                        .iter()
                        .map(|rs| {
                            rs.iter()
                                .map(|r| match &r.by {
                                    Some(by) => format!("{} ({by})", r.text),
                                    None => r.text.clone(),
                                })
                                .collect::<Vec<_>>()
                                .join("; ")
                        })
                        .collect();
                    let with_reasons = reasons.iter().any(|r| !r.is_empty());
                    let mut headers = vec!["Contribution", "Value", "Event"];
                    if with_reasons {
                        headers.push("Reason");
                    }
                    let mut table = out.table(&headers);
                    for (l, reason) in lines.iter().zip(&reasons) {
                        let mut row = vec![
                            out.cell(&l.what, None),
                            out.cell(&l.value, None),
                            out.cell(
                                l.events
                                    .iter()
                                    .map(|e| format!("e:{}", id::short(e)))
                                    .collect::<Vec<_>>()
                                    .join(", "),
                                Some(Color::DarkGrey),
                            ),
                        ];
                        if with_reasons {
                            row.push(out.cell(reason, None));
                        }
                        table.add_row(row);
                    }
                    // Right-align numbers only; text values (a skill's source) read left.
                    let numeric = lines.iter().all(|l| {
                        l.value
                            .trim_start_matches(['+', '-'])
                            .starts_with(|c: char| c.is_ascii_digit())
                    });
                    if numeric {
                        Out::align_right(&mut table, &[1]);
                    }
                    out.print(&table);
                    println!("{}", out.bold(&format!("= {total}")));
                }
            }
        }
        EventCmd::Show { event: spec } => {
            let e = event::find(&s.db, &chain, &spec)?;
            print_event(s, &league, &e)?;
        }
        EventCmd::Correct {
            target,
            reason,
            replacement,
        } => {
            let step = if replacement.is_empty() {
                None
            } else {
                let parsed = ReplacementLine::try_parse_from(&replacement)
                    .map_err(|e| anyhow!("the replacement command: {}", e.render()))?;
                let Command::Team(tc) = parsed.command else {
                    bail!("a replacement must be `team buy|sell|set|add|sub ...`");
                };
                Some(step_of(&tc).ok_or_else(|| {
                    anyhow!("a replacement must be `team buy|sell|set|add|sub ...`")
                })?)
            };
            let e = team::correct(
                &s.db,
                &actor,
                &league,
                &target,
                reason.as_deref().unwrap_or(""),
                step.as_ref(),
            )?;
            report(s, &e);
        }
        EventCmd::Verify => {
            let site = event::verify(&s.db, event::SITE_CHAIN)?;
            let v = event::verify(&s.db, &chain)?;
            println!(
                "{}",
                out.ok(&format!(
                    "{}: {} events, {} signatures, {} objects rebuilt and match the cache · site: {} events",
                    league.slug, v.events, v.signatures, v.objects, site.events
                ))
            );
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// preset, user set

pub fn preset_cmd(s: &mut Session, cmd: PresetCmd) -> Result<()> {
    let out = s.out;
    match cmd {
        PresetCmd::List { ruleset } => {
            let mut table = out.table(&["Preset", "Name", "Ruleset", "Parent", "Steps"]);
            for p in preset::list(&s.db, ruleset.as_deref())? {
                table.add_row(vec![
                    out.cell(&p.id, None),
                    out.cell(&p.name, None),
                    out.cell(&p.ruleset_id, None),
                    out.cell(p.parent_version_id.as_deref().unwrap_or("-"), None),
                    out.cell(p.steps.len(), None),
                ]);
            }
            Out::align_right(&mut table, &[4]);
            out.print(&table);
        }
        PresetCmd::Show { preset: spec } => {
            let p = preset::resolve(&s.db, &spec)?;
            println!(
                "{} {}",
                out.bold(p.id.as_str()),
                out.dim(&format!(
                    "· {} · ruleset {}{}",
                    p.name,
                    p.ruleset_id,
                    p.parent_version_id
                        .as_deref()
                        .map(|v| format!(" · on top of {v}"))
                        .unwrap_or_default()
                ))
            );
            let fmt = Fmt::new(&s.db, out);
            if p.steps.is_empty() {
                println!("  {}", out.dim("no steps: the parent's rules unchanged"));
            }
            for (i, step) in p.steps.iter().enumerate() {
                let key = match &step["key"] {
                    Value::Null => String::new(),
                    Value::Object(m) => format!(
                        "[{}]",
                        m.iter()
                            .map(|(k, v)| format!("{k}={}", flat(v)))
                            .collect::<Vec<_>>()
                            .join(",")
                    ),
                    other => format!("[{}]", flat(other)),
                };
                let attr = step["attr"]
                    .as_str()
                    .map(|a| format!(".{a}"))
                    .unwrap_or_default();
                let path = step["path"].as_str().unwrap_or("?");
                let last = step["attr"].as_str().unwrap_or(path);
                println!(
                    "  {}. {} {} {path}{key}{attr} = {}",
                    i + 1,
                    step["op"].as_str().unwrap_or("?"),
                    step["doc"].as_str().unwrap_or("league.json"),
                    match &step["value"] {
                        v @ Value::Object(_) => fmt.joined(v, &[], ", "),
                        v => fmt.value(last, v).unwrap_or_else(|| "-".into()),
                    }
                );
                if let Some(note) = step["note"].as_str() {
                    println!("     {}", out.dim(note));
                }
            }
        }
    }
    Ok(())
}

pub fn user_set(s: &mut Session, path: &str, value: &str) -> Result<()> {
    let actor = bbgit_core::Actor::site_user(s.actor()?.user.clone());
    let e = user::set(&s.db, &actor, path, value)?;
    report(s, &e);
    Ok(())
}

/// `1 step`, `3 steps`.
pub fn plural(n: usize, what: &str) -> String {
    if n == 1 {
        format!("1 {what}")
    } else {
        format!("{n} {what}s")
    }
}
