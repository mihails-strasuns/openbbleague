//! Command implementations shared by one-shot calls and the shell.

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Result, bail};
use bbgit_core::ruleset::{self, ImportStatus};
use bbgit_core::{Actor, Db, ObjectId, Role, RulesetVersionId, user};
use bbgit_core::{league, merge};
use comfy_table::Color;

use crate::cli::{Command, LeagueCmd, MemberCmd, RulesetCmd, UserCmd};
use crate::render::{Out, target};
use crate::session::Session;

/// `init`: create or upgrade the database, import rulesets, create the site admin.
pub fn init(
    db_path: &Path,
    out: Out,
    rulesets: &Path,
    admin: &str,
    admin_name: Option<&str>,
) -> Result<()> {
    let existed = db_path.exists();
    let db = Db::open(db_path)?;
    println!(
        "{}",
        out.ok(&format!(
            "{} {} (schema v{})",
            if existed { "Opened" } else { "Created" },
            db_path.display(),
            db.schema_version()?
        ))
    );
    print_import(&db, out, rulesets)?;
    match user::site_admin(&db)? {
        Some(existing) => println!(
            "{}",
            out.dim(&format!("Site admin already exists: {}", existing.handle))
        ),
        None => {
            let name = admin_name.unwrap_or("Site Admin");
            let admin = user::bootstrap_admin(&db, admin, name)?;
            println!(
                "{}",
                out.ok(&format!(
                    "Site admin {} created · key {}",
                    out.bold(admin.handle.as_str()),
                    admin.fingerprint()
                ))
            );
        }
    }
    Ok(())
}

fn print_import(db: &Db, out: Out, dir: &Path) -> Result<()> {
    let outcomes = ruleset::import_dir(db, dir)?;
    let mut table = out.table(&["Kind", "Version", "Status", "Errata steps reverted"]);
    for o in &outcomes {
        let kind = match o.kind {
            ruleset::ImportKind::RulesetVersion => "ruleset",
            ruleset::ImportKind::Preset => "preset",
        };
        let (status, color) = match o.status {
            ImportStatus::Created => ("imported", Some(Color::Green)),
            ImportStatus::Unchanged => ("unchanged", Some(Color::DarkGrey)),
        };
        table.add_row(vec![
            out.cell(kind, None),
            out.cell(&o.version, None),
            out.cell(status, color),
            out.cell(o.reverted_steps, None),
        ]);
    }
    out.print(&table);
    Ok(())
}

/// Run one command in a session. Shell-only commands are handled by the shell before this.
pub fn execute(s: &mut Session, command: Command) -> Result<()> {
    match command {
        Command::Init { .. } => {
            bail!("`init` cannot run inside a session; run `bbgit init` directly")
        }
        Command::Ruleset(cmd) => ruleset_cmd(s, cmd),
        Command::User(cmd) => user_cmd(s, cmd),
        Command::League { cmd } => league_cmd(s, cmd.unwrap_or(LeagueCmd::Info)),
        Command::Member { cmd } => member_cmd(s, cmd.unwrap_or(MemberCmd::List)),
        Command::Team(cmd) => crate::teams::team_cmd(s, cmd),
        Command::Match(cmd) => crate::matches::match_cmd(s, cmd),
        Command::Event(cmd) => crate::teams::event_cmd(s, cmd),
        Command::Preset(cmd) => crate::teams::preset_cmd(s, cmd),
        Command::Whoami => whoami(s),
        Command::Open { .. } => bail!("`open` starts the shell; run it as `bbgit open <league>`"),
    }
}

fn ruleset_cmd(s: &mut Session, cmd: RulesetCmd) -> Result<()> {
    let out = s.out;
    match cmd {
        RulesetCmd::Import { dir } => print_import(&s.db, out, &dir),
        RulesetCmd::Export { version, dir } => {
            let written = ruleset::export(&s.db, &version, &dir)?;
            println!(
                "{}",
                out.ok(&format!(
                    "Exported {} documents of {version} to {}",
                    written.len(),
                    dir.display()
                ))
            );
            Ok(())
        }
        RulesetCmd::Versions => {
            let pinned = s.league.as_ref().map(|l| l.ruleset_version_id.clone());
            let mut table = out.table(&[
                "Version",
                "Ruleset",
                "Kind",
                "Parent",
                "Errata",
                "Description",
            ]);
            for v in ruleset::versions(&s.db)? {
                let is_pinned = pinned.as_deref() == Some(v.id.as_str());
                let label = if is_pinned {
                    format!("{} ◆", v.id)
                } else {
                    v.id.to_string()
                };
                table.add_row(vec![
                    out.cell(label, is_pinned.then_some(Color::Green)),
                    out.cell(&v.ruleset_name, None),
                    out.cell(v.kind.as_str(), None),
                    out.cell(v.parent_id.as_deref().unwrap_or("-"), None),
                    out.cell(
                        if v.errata_applied.is_empty() {
                            "-".into()
                        } else {
                            v.errata_applied.join(", ")
                        },
                        None,
                    ),
                    out.cell(&v.description, None),
                ]);
            }
            out.print(&table);
            if pinned.is_some() {
                println!("{}", out.dim("◆ pinned by this league"));
            }
            Ok(())
        }
        RulesetCmd::Teams { version } => {
            let version = s.version(version.as_deref())?;
            let mut table = out.table(&[
                "Team",
                "Id",
                "Tier",
                "Re-roll",
                "Apothecary",
                "Positionals",
                "Special rules",
            ]);
            for t in ruleset::teams(&s.db, &version)? {
                let rules: Vec<String> = t
                    .special_rules
                    .iter()
                    .map(|r| {
                        r.as_str().map(str::to_owned).unwrap_or_else(|| {
                            r.get("id")
                                .and_then(|v| v.as_str())
                                .unwrap_or("?")
                                .to_owned()
                        })
                    })
                    .collect();
                table.add_row(vec![
                    out.cell(&t.name, None),
                    out.cell(&t.id, Some(Color::DarkGrey)),
                    out.cell(
                        t.tier.map(|x| x.to_string()).unwrap_or_else(|| "?".into()),
                        None,
                    ),
                    out.cell(t.reroll_cost.to_string(), None),
                    out.cell(if t.apothecary_allowed { "yes" } else { "no" }, None),
                    out.cell(t.positionals.len(), None),
                    out.cell(rules.join(", "), None),
                ]);
            }
            println!("{}", out.bold(&format!("Teams in {version}")));
            out.print(&table);
            Ok(())
        }
        RulesetCmd::Team { id, version } => team(s, &id, version.as_deref()),
        RulesetCmd::Skills { category, version } => {
            let version = s.version(version.as_deref())?;
            let mut table = out.table(&["Category", "Skill", "Id", "Kind", "Elite"]);
            let mut count = 0;
            for sk in ruleset::skills_in(&s.db, &version, category.as_deref())? {
                count += 1;
                table.add_row(vec![
                    out.cell(&sk.category, None),
                    out.cell(&sk.name, None),
                    out.cell(&sk.id, Some(Color::DarkGrey)),
                    out.cell(&sk.kind, None),
                    out.cell(if sk.elite { "elite" } else { "" }, Some(Color::Yellow)),
                ]);
            }
            out.print(&table);
            println!("{}", out.dim(&format!("{count} skills in {version}")));
            Ok(())
        }
        RulesetCmd::Diff { a, b } => {
            let diffs = ruleset::diff(&s.db, &a, &b)?;
            let mut table = out.table(&["Document", "Path", &a, &b]);
            let show = |v: &Option<serde_json::Value>| {
                v.as_ref()
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "-".into())
            };
            for d in &diffs {
                table.add_row(vec![
                    out.cell(&d.document, Some(Color::DarkGrey)),
                    out.cell(&d.path, None),
                    out.cell(show(&d.left), Some(Color::Red)),
                    out.cell(show(&d.right), Some(Color::Green)),
                ]);
            }
            out.print(&table);
            println!("{}", out.dim(&format!("{} differences", diffs.len())));
            Ok(())
        }
    }
}

fn team(s: &Session, id: &str, version: Option<&str>) -> Result<()> {
    let out = s.out;
    let version = s.version(version)?;
    let applied = ruleset::version(&s.db, &version)?.errata_applied;
    let team = ruleset::team(&s.db, &version, id)?;
    let names: HashMap<String, String> = ruleset::skills(&s.db, &version)?
        .into_iter()
        .map(|sk| (sk.id.into_string(), sk.name))
        .collect();
    let letters: HashMap<String, String> = ruleset::categories(&s.db, &version)?
        .into_iter()
        .map(|c| (c.id.clone(), c.letter.unwrap_or(c.id)))
        .collect();
    let access = |cats: &[String]| {
        cats.iter()
            .map(|c| letters.get(c).cloned().unwrap_or_else(|| c.clone()))
            .collect::<String>()
    };

    println!(
        "{} {}",
        out.bold(&team.name),
        out.dim(&format!(
            "· {version} · tier {} · re-roll {} · apothecary {}",
            team.tier
                .map(|t| t.to_string())
                .unwrap_or_else(|| "?".into()),
            team.reroll_cost,
            if team.apothecary_allowed { "yes" } else { "no" }
        ))
    );
    let mut table = out.table(&[
        "Qty",
        "Position",
        "Cost",
        "MA",
        "ST",
        "AG",
        "PA",
        "AV",
        "Skills",
        "Primary",
        "Secondary",
    ]);
    let mut any_errata = false;
    for p in &team.positionals {
        let changed = p.errata_fields(&applied);
        any_errata |= !changed.is_empty();
        let mark = |field: &str, text: String| {
            if changed.contains(field) {
                (format!("{text}*"), Some(Color::Magenta))
            } else {
                (text, None)
            }
        };
        let changed_skills = p.errata_skills(&applied);
        let skills = p
            .skills
            .iter()
            .map(|r| {
                let name = names
                    .get(r.skill.as_str())
                    .cloned()
                    .unwrap_or_else(|| r.skill.to_string());
                let name = match &r.param {
                    Some(param) => format!("{name} ({param})"),
                    None => name,
                };
                if changed_skills.contains(r.skill.as_str()) {
                    format!("{name}*")
                } else {
                    name
                }
            })
            .collect::<Vec<_>>()
            .join(", ");
        let cells = [
            mark("qty_max", format!("{}-{}", p.qty_min, p.qty_max)),
            (p.name.clone(), None),
            mark("cost", p.cost.to_string()),
            mark("ma", p.ma.to_string()),
            mark("st", p.st.to_string()),
            mark("ag", target(Some(p.ag))),
            mark("pa", target(p.pa)),
            mark("av", target(Some(p.av))),
            (
                if skills.is_empty() {
                    "-".into()
                } else {
                    skills
                },
                (!changed_skills.is_empty() || changed.contains("skills"))
                    .then_some(Color::Magenta),
            ),
            mark("primary", access(&p.primary)),
            mark("secondary", access(&p.secondary)),
        ];
        table.add_row(
            cells
                .into_iter()
                .map(|(text, color)| out.cell(text, color))
                .collect::<Vec<_>>(),
        );
    }
    out.print(&table);
    if any_errata {
        println!(
            "{}",
            out.highlight(&format!("* changed by errata ({})", applied.join(", ")))
        );
    }
    Ok(())
}

fn user_cmd(s: &mut Session, cmd: UserCmd) -> Result<()> {
    let out = s.out;
    match cmd {
        UserCmd::New { handle, name } => {
            let actor = site_level(s.actor()?);
            let name = name.unwrap_or_else(|| capitalise(&handle));
            let created = user::create(&s.db, &actor, &handle, &name)?;
            println!(
                "{}",
                out.ok(&format!(
                    "Created user {} ({}) · key {}",
                    out.bold(created.handle.as_str()),
                    created.display_name,
                    created.fingerprint()
                ))
            );
        }
        UserCmd::Set { path, value } => return crate::teams::user_set(s, &path, &value),
        UserCmd::List => {
            let mut table = out.table(&["Handle", "Name", "Site", "Leagues", "Key"]);
            for u in user::list(&s.db)? {
                let leagues = league::memberships_of(&s.db, u.id)?
                    .into_iter()
                    .map(|(slug, role)| format!("{slug}: {role}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                table.add_row(vec![
                    out.cell(&u.handle, None),
                    out.cell(&u.display_name, None),
                    if u.is_site_admin {
                        out.role_cell(Role::SiteAdmin)
                    } else {
                        out.cell("", None)
                    },
                    out.cell(
                        if leagues.is_empty() {
                            "-".into()
                        } else {
                            leagues
                        },
                        None,
                    ),
                    out.cell(u.fingerprint(), Some(Color::DarkGrey)),
                ]);
            }
            out.print(&table);
        }
    }
    Ok(())
}

/// Site-level actions (creating users and leagues) use the user's site role, even when a
/// league is focused: being a site admin is not a league role.
fn site_level(actor: &Actor) -> Actor {
    Actor::site_user(actor.user.clone())
}

fn capitalise(s: &str) -> String {
    let mut chars = s.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

fn league_cmd(s: &mut Session, cmd: LeagueCmd) -> Result<()> {
    let out = s.out;
    match cmd {
        LeagueCmd::New {
            slug,
            ruleset,
            commissioner,
            preset,
            name,
        } => {
            let actor = site_level(s.actor()?);
            let version = match ruleset {
                Some(v) => RulesetVersionId::from(v),
                None => s.version(None)?,
            };
            let name = name.unwrap_or_else(|| slug.clone());
            let created = league::create_with_preset(
                &s.db,
                &actor,
                &slug,
                &name,
                &version,
                preset.as_deref(),
                &commissioner,
            )?;
            for w in league::creation_warnings(&s.db, &created)? {
                eprintln!("{}", out.warning(&w));
            }
            println!(
                "{}",
                out.ok(&format!(
                    "Created league {} on {} ({}) with commissioner {}",
                    out.bold(created.slug.as_str()),
                    created.ruleset_version_id,
                    created.preset_version_id.as_deref().unwrap_or("-"),
                    commissioner
                ))
            );
        }
        LeagueCmd::List => {
            let mut table = out.table(&[
                "League",
                "Name",
                "Ruleset",
                "Preset",
                "Commissioners",
                "Members",
            ]);
            for l in league::list(&s.db)? {
                table.add_row(vec![
                    out.cell(&l.league.slug, None),
                    out.cell(&l.league.name, None),
                    out.cell(&l.league.ruleset_version_id, None),
                    out.cell(l.league.preset_version_id.as_deref().unwrap_or("-"), None),
                    out.cell(
                        l.commissioners.join(", "),
                        Some(Out::role_color(Role::Commissioner)),
                    ),
                    out.cell(l.member_count, None),
                ]);
            }
            Out::align_right(&mut table, &[5]);
            out.print(&table);
        }
        LeagueCmd::Merge {
            version,
            preset,
            mode,
            dry_run,
            reason,
        } => {
            let mode = merge::Mode::parse(&mode)?;
            let target = merge::Target {
                ruleset_version: version,
                preset,
            };
            let league = s.league()?.clone();
            let actor = s.actor()?.clone();
            if dry_run {
                let actions = merge::preview(&s.db, &actor, &league, &target, mode)?;
                println!(
                    "{}",
                    out.dim(&format!(
                        "dry run · {} actions · nothing recorded",
                        actions.len()
                    ))
                );
                let fmt = crate::eventfmt::Fmt::new(&s.db, out);
                let by = actions
                    .first()
                    .and_then(|a| a.owner.user().cloned())
                    .unwrap_or_else(|| ObjectId::from(""));
                for a in &actions {
                    println!(
                        "  {}",
                        crate::eventfmt::action_line(&fmt, &by, actor.role, a)
                    );
                    for w in &a.warnings {
                        eprintln!("{}", out.warning(w));
                    }
                }
            } else {
                let e = merge::merge(&s.db, &actor, &league, &target, mode, reason.as_deref())?;
                crate::teams::report(s, &e);
                s.league = Some(league::get(&s.db, league.slug.as_str())?);
            }
        }
        LeagueCmd::Info => {
            let l = s.league()?;
            if l.name == l.slug {
                println!("{}", out.bold(l.slug.as_str()));
            } else {
                println!(
                    "{} {}",
                    out.bold(&l.name),
                    out.dim(&format!("({})", l.slug))
                );
            }
            println!("  ruleset  {}", l.ruleset_version_id);
            println!(
                "  preset   {}",
                l.preset_version_id.as_deref().unwrap_or("-")
            );
            println!("  created  {}", crate::render::date(&l.created_at));
            members(s)?;
        }
    }
    Ok(())
}

fn members(s: &Session) -> Result<()> {
    let out = s.out;
    let l = s.league()?;
    let mut table = out.table(&["Handle", "Name", "Role", "Since"]);
    for m in league::members(&s.db, l.id)? {
        table.add_row(vec![
            out.cell(&m.user.handle, None),
            out.cell(&m.user.display_name, None),
            out.role_cell(m.role),
            out.cell(crate::render::date(&m.added_at), Some(Color::DarkGrey)),
        ]);
    }
    out.print(&table);
    Ok(())
}

fn member_cmd(s: &mut Session, cmd: MemberCmd) -> Result<()> {
    let out = s.out;
    let l = s.league()?.clone();
    let actor = s.actor()?.clone();
    match cmd {
        MemberCmd::List => return members(s),
        MemberCmd::Add {
            handle,
            member_role,
        } => {
            let role = Role::parse(member_role.as_deref().unwrap_or("coach"))?;
            let m = league::add_member(&s.db, &actor, &l, &handle, role)?;
            println!(
                "{}",
                out.ok(&format!(
                    "Added {} to {} as {}",
                    out.bold(m.user.handle.as_str()),
                    l.slug,
                    out.role(m.role)
                ))
            );
        }
        MemberCmd::Remove {
            handle,
            member_role,
        } => {
            let role = member_role.as_deref().map(Role::parse).transpose()?;
            let removed = league::remove_member(&s.db, &actor, &l, &handle, role)?;
            for t in bbgit_core::team::orphaned_teams(&s.db, &l, &handle)? {
                eprintln!(
                    "{}",
                    out.warning(&format!("{t} is left without its coach ({handle}); reassign it with `team set {t}.coach HANDLE`"))
                );
            }
            let roles: Vec<String> = removed.iter().map(|r| out.role(*r)).collect();
            println!(
                "{}",
                out.ok(&format!(
                    "Removed {handle} from {} ({})",
                    l.slug,
                    roles.join(", ")
                ))
            );
        }
    }
    // The acting user may have changed their own roles.
    if let Some(a) = &s.actor {
        s.actor = league::refresh_actor(&s.db, &l, a)?;
    }
    Ok(())
}

fn whoami(s: &Session) -> Result<()> {
    let out = s.out;
    let a = s.actor()?;
    let place = match &s.league {
        Some(l) => format!(" in {}", out.bold(l.slug.as_str())),
        None => String::new(),
    };
    println!(
        "{} ({}) acting as {}{place}",
        out.bold(a.user.handle.as_str()),
        a.user.display_name,
        out.role(a.role)
    );
    if let Some(l) = &s.league {
        let others: Vec<String> = league::roles_of(&s.db, l.id, a.user.id)?
            .into_iter()
            .filter(|r| *r != a.role)
            .map(|r| out.role(r))
            .collect();
        if !others.is_empty() {
            println!("  also holds: {}", others.join(", "));
        }
    }
    if a.user.is_site_admin && a.role != Role::SiteAdmin {
        println!("  also: {}", out.role(Role::SiteAdmin));
    }
    println!("  key {}", out.dim(&a.user.fingerprint()));
    Ok(())
}
