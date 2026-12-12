//! `match`: results, signatures, contests and the match view. Parsing and every
//! decision live in `bbgit_core::matches`; this formats what it returns.

use std::io::Read;

use anyhow::{Context, Result, bail};
use bbgit_core::matches::{self, Award, MatchStatus, Report};
use bbgit_core::team::TeamView;
use bbgit_core::{Spp, dice, id};
use comfy_table::Color;

use crate::cli::MatchCmd;
use crate::render::Out;
use crate::session::Session;
use crate::teams::{plural, print_log_event, report};

fn status_text(out: Out, s: &MatchStatus) -> String {
    match s {
        MatchStatus::Complete => out.ok_word("complete"),
        MatchStatus::Pending {
            contested: Some(_), ..
        } => out.warning_word("contested"),
        other => out.warning_word(&other.label()),
    }
}

pub fn match_cmd(s: &mut Session, cmd: MatchCmd) -> Result<()> {
    let out = s.out;
    let league = s.league()?.clone();
    let actor = s.actor()?.clone();
    match cmd {
        MatchCmd::Submit { home, away } => {
            let mut text = String::new();
            std::io::stdin()
                .read_to_string(&mut text)
                .context("reading the result from stdin")?;
            let report_in = Report::parse(&home, &away, &text)?;
            let mut d = dice::default();
            let done = matches::submit(&s.db, &actor, &league, &report_in, &mut *d)?;
            report(s, &done.result);
            println!(
                "  {}",
                status_text(out, &matches::status(&s.db, &done.result)?)
            );
            if let Some(r) = &done.rolls {
                report(s, r);
            }
        }
        MatchCmd::Sign { result } => {
            let mut d = dice::default();
            let signed = matches::sign(&s.db, &actor, &league, &result, &mut *d)?;
            let label = signed.result.actions[0].summary().to_owned();
            println!(
                "{}",
                out.ok(&format!(
                    "signed e:{} · {label} · {}",
                    signed.result.short_id(),
                    matches::status(&s.db, &signed.result)?.label()
                ))
            );
            if let Some(r) = &signed.rolls {
                report(s, r);
            }
        }
        MatchCmd::Contest { result, reason } => {
            let e = matches::contest(
                &s.db,
                &actor,
                &league,
                &result,
                reason.as_deref().unwrap_or(""),
            )?;
            report(s, &e);
        }
        MatchCmd::Correct {
            target,
            reason,
            replacement,
        } => {
            let award = match replacement.as_slice() {
                [] => None,
                [player, event] => Some(Award {
                    player: player.clone(),
                    event: event.clone(),
                }),
                _ => bail!("a replacement is `-- PLAYER EVENT`, e.g. `-- Reavers.Lance touchdown`"),
            };
            let e = matches::correct(
                &s.db,
                &actor,
                &league,
                &target,
                reason.as_deref().unwrap_or(""),
                award.as_ref(),
            )?;
            report(s, &e);
        }
        MatchCmd::List => {
            let list = matches::list(&s.db, &league)?;
            if list.is_empty() {
                println!("{}", out.dim("no matches yet"));
                return Ok(());
            }
            let mut table = out.table(&["Match", "Result", "Status", "Recorded"]);
            for m in &list {
                table.add_row(vec![
                    out.cell(
                        format!("@{}", id::short(m.id.as_str())),
                        Some(Color::DarkGrey),
                    ),
                    out.cell(&m.label, None),
                    out.cell(m.status.label(), None),
                    out.cell(format!("e:{}", m.result.short_id()), Some(Color::DarkGrey)),
                ]);
            }
            out.print(&table);
        }
        MatchCmd::Show { result } => show(s, &result)?,
    }
    Ok(())
}

fn show(s: &Session, spec: &str) -> Result<()> {
    let out = s.out;
    let league = s.league()?.clone();
    let v = matches::show(&s.db, &league, spec)?;
    println!(
        "{} {} · {}",
        out.bold(&v.label),
        out.dim(&format!("@{}", id::short(v.id.as_str()))),
        status_text(out, &v.status)
    );
    for (handle, sig) in &v.signatures {
        println!(
            "  signed by {handle} ({}) · {}",
            sig.role.map_or("?", |r| r.as_str()),
            sig.signed_at.as_deref().unwrap_or("?")
        );
    }
    println!();
    println!("{}", out.bold("Kick-off"));
    teams_table(out, &v.kickoff);
    let ended: Vec<TeamView> = v.after.iter().flatten().map(|(_, t)| t.clone()).collect();
    if !ended.is_empty() {
        println!();
        println!("{}", out.bold("After the post-game"));
        teams_table(out, &ended);
    }
    for (k, t) in v.kickoff.iter().zip(&v.after) {
        if t.is_none() {
            println!(
                "  {}",
                out.dim(&format!("{}: post-game in progress", k.name))
            );
        }
    }
    println!();
    println!(
        "{} ({})",
        out.bold("Layers"),
        plural(v.layers.len(), "layer")
    );
    for l in &v.layers {
        print_log_event(s, l);
    }
    Ok(())
}

fn teams_table(out: Out, teams: &[TeamView]) {
    let mut table = out.table(&["Team", "TV", "Treasury", "Fans", "Players", "SPP"]);
    for t in teams {
        let active: Vec<_> = t.players.iter().filter(|p| p.is_active()).collect();
        let spp: Spp = active.iter().map(|p| p.spp).sum();
        table.add_row(vec![
            out.cell(&t.name, None),
            out.cell(t.tv.to_string(), None),
            out.cell(t.treasury.to_string(), None),
            out.cell(t.fans.to_string(), None),
            out.cell(active.len().to_string(), None),
            out.cell(spp.to_string(), None),
        ]);
    }
    Out::align_right(&mut table, &[1, 2, 3, 4, 5]);
    out.print(&table);
}
