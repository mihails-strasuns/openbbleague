//! The interactive shell: one league in focus, any identity, every command.

use std::borrow::Cow;
use std::io::IsTerminal;
use std::path::PathBuf;

use anyhow::{Result, bail};
use bbgit_core::league;
use bbgit_core::{Actor, Role, ruleset, team, user};
use clap::Parser;
use clap::error::ErrorKind;
use owo_colors::OwoColorize;
use rustyline::completion::{Completer, Pair};
use rustyline::error::ReadlineError;
use rustyline::highlight::Highlighter;
use rustyline::hint::Hinter;
use rustyline::history::DefaultHistory;
use rustyline::validate::Validator;
use rustyline::{Config, Editor, Helper};

use crate::cli::{Command, ShellCommand, ShellLine};
use crate::commands;
use crate::complete::{self, Names, PathNames};
use crate::session::Session;
use bbgit_core::league::resolve_actor;

/// Line-editor helper: colours the prompt and completes commands and names.
struct ShellHelper {
    color: bool,
    /// The plain prompt last shown, with the parts used to colour it.
    prompt: Option<(String, PromptParts)>,
    names: Names,
}

struct PromptParts {
    place: String,
    who: Option<(String, Role)>,
}

impl Completer for ShellHelper {
    type Candidate = Pair;

    fn complete(
        &self,
        line: &str,
        pos: usize,
        _ctx: &rustyline::Context<'_>,
    ) -> rustyline::Result<(usize, Vec<Pair>)> {
        let (start, pairs) = complete::complete(&line[..pos], &self.names);
        let pairs = pairs
            .into_iter()
            .map(|(display, replacement)| Pair {
                display,
                replacement,
            })
            .collect();
        Ok((start, pairs))
    }
}
impl Hinter for ShellHelper {
    type Hint = String;
}
impl Validator for ShellHelper {}
impl Helper for ShellHelper {}
impl Highlighter for ShellHelper {
    fn highlight_prompt<'b, 's: 'b, 'p: 'b>(
        &'s self,
        prompt: &'p str,
        _default: bool,
    ) -> Cow<'b, str> {
        let parts = match &self.prompt {
            Some((plain, parts)) if self.color && plain == prompt => parts,
            _ => return Cow::Borrowed(prompt),
        };
        let place = parts.place.green().bold().to_string();
        Cow::Owned(match &parts.who {
            None => format!("{place} > "),
            Some((who, role)) => {
                let role_text = role.to_string();
                let role_colored = match role {
                    Role::Commissioner => role_text.yellow().bold().to_string(),
                    Role::Coach => role_text.cyan().bold().to_string(),
                    Role::SiteAdmin => role_text.magenta().bold().to_string(),
                    Role::Observer => role_text.bright_black().to_string(),
                    Role::Server => role_text.green().to_string(),
                };
                format!("{place} · {} ({role_colored}) > ", who.bold())
            }
        })
    }

    fn highlight_char(
        &self,
        _line: &str,
        _pos: usize,
        _kind: rustyline::highlight::CmdKind,
    ) -> bool {
        false
    }
}

/// Refresh what the helper needs before showing the prompt: its colouring and completion names.
fn prepare(s: &Session, ed: &mut Ed) -> String {
    let plain = s.prompt();
    let parts = PromptParts {
        place: s.place(),
        who: s
            .actor
            .as_ref()
            .map(|a| (a.user.handle.to_string(), a.role)),
    };
    let names = names(s);
    if let Some(h) = ed.helper_mut() {
        h.prompt = Some((plain.clone(), parts));
        h.names = names;
    }
    plain
}

/// Completion names from the database; a failed lookup just completes less.
fn names(s: &Session) -> Names {
    let version = s.version(None).ok();
    let with_version = |f: &dyn Fn(&str) -> Option<Vec<String>>| {
        version.as_deref().and_then(f).unwrap_or_default()
    };
    Names {
        users: user::list(&s.db)
            .map(|us| us.into_iter().map(|u| u.handle.into_string()).collect())
            .unwrap_or_default(),
        leagues: league::list(&s.db)
            .map(|ls| {
                ls.into_iter()
                    .map(|l| l.league.slug.into_string())
                    .collect()
            })
            .unwrap_or_default(),
        versions: ruleset::versions(&s.db)
            .map(|vs| vs.into_iter().map(|v| v.id.into_string()).collect())
            .unwrap_or_default(),
        teams: with_version(&|v| {
            ruleset::teams(&s.db, v)
                .ok()
                .map(|ts| ts.into_iter().map(|t| t.id.into_string()).collect())
        }),
        categories: with_version(&|v| {
            ruleset::categories(&s.db, v)
                .ok()
                .map(|cs| cs.into_iter().map(|c| c.id).collect())
        }),
        paths: path_names(s).unwrap_or_default(),
    }
}

fn path_names(s: &Session) -> Option<PathNames> {
    let league = s.league.as_ref()?;
    let view = team::at(&s.db, league, None).ok()?;
    let teams = team::list(&s.db, league, None).ok()?;
    Some(PathNames {
        inferred: s.actor.as_ref().and_then(|a| team::own_team(&teams, a)),
        teams: teams
            .iter()
            .map(|t| {
                let positionals = view.rules.positional_ids(t.roster.as_str());
                let players = t.players.iter().map(|p| p.name.clone()).collect();
                (t.name.clone(), positionals, players)
            })
            .collect(),
        skills: view.rules.skill_ids(),
        staff: view.rules.staff_ids(),
        injuries: view.rules.injury_ids(),
    })
}

type Ed = Editor<ShellHelper, DefaultHistory>;

fn history_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))?;
    let dir = base.join("bbgit");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir.join("history"))
}

/// Run the shell until `exit` or end of input.
pub fn run(mut s: Session, slug: Option<&str>) -> Result<()> {
    s.shell = true;
    if !std::io::stdin().is_terminal() {
        bail!(
            "the shell needs an interactive terminal; run single commands with -L <league> instead"
        );
    }
    let mut ed: Ed = Editor::with_config(
        Config::builder()
            .auto_add_history(true)
            .completion_type(rustyline::CompletionType::List)
            .build(),
    )?;
    ed.set_helper(Some(ShellHelper {
        color: s.out.color,
        prompt: None,
        names: Names::default(),
    }));
    let history = history_path();
    if let Some(h) = &history {
        let _ = ed.load_history(h);
    }
    if let Some(slug) = slug {
        open(&mut s, &mut ed, slug)?;
    }
    println!(
        "{}",
        s.out.dim("Type `help` for commands, `exit` to leave.")
    );
    loop {
        let prompt = prepare(&s, &mut ed);
        match ed.readline(&prompt) {
            Ok(line) => {
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                match handle(&mut s, &mut ed, line) {
                    Ok(true) => break,
                    Ok(false) => {}
                    Err(e) => eprintln!("{}", s.out.error(&format!("{e:#}"))),
                }
            }
            Err(ReadlineError::Interrupted) => continue,
            Err(ReadlineError::Eof) => break,
            Err(e) => return Err(e.into()),
        }
    }
    if let Some(p) = s.pending.take() {
        eprintln!(
            "{}",
            s.out
                .warning(&format!("discarded {} pending step(s)", p.len()))
        );
    }
    if let Some(h) = &history {
        let _ = ed.save_history(h);
    }
    Ok(())
}

/// Handle one line. Returns `true` when the shell should exit.
fn handle(s: &mut Session, ed: &mut Ed, line: &str) -> Result<bool> {
    let words = bbgit_core::words::split_words(line)?;
    let command = match ShellLine::try_parse_from(words) {
        Ok(parsed) => parsed.command,
        Err(e) if matches!(e.kind(), ErrorKind::DisplayHelp | ErrorKind::DisplayVersion) => {
            let _ = e.print();
            return Ok(false);
        }
        Err(e) => {
            let _ = e.print();
            return Ok(false);
        }
    };
    match command {
        ShellCommand::Exit => {
            if let Some(p) = s.pending.take() {
                eprintln!(
                    "{}",
                    s.out
                        .warning(&format!("discarded {} pending step(s)", p.len()))
                );
            }
            return Ok(true);
        }
        ShellCommand::As { .. } | ShellCommand::Role { .. } if s.pending.is_some() => {
            bail!("an event is open: `team commit` or `team abort` before switching identity")
        }
        ShellCommand::Common(Command::Open { .. }) if s.pending.is_some() => {
            bail!("an event is open: `team commit` or `team abort` before switching league")
        }
        ShellCommand::Common(Command::Open { slug }) => open(s, ed, &slug)?,
        ShellCommand::As { handle, as_role } => {
            let role = as_role.as_deref().map(Role::parse).transpose()?;
            s.actor = resolve_actor(&s.db, s.league.as_ref(), Some(&handle), role)?;
            identity_line(s);
        }
        ShellCommand::Role { new_role } => {
            let role = Role::parse(&new_role)?;
            let handle = s.actor()?.user.handle.clone();
            s.actor = resolve_actor(&s.db, s.league.as_ref(), Some(handle.as_str()), Some(role))?;
            identity_line(s);
        }
        ShellCommand::Common(other) => commands::execute(s, other)?,
    }
    Ok(false)
}

fn identity_line(s: &Session) {
    if let Some(a) = &s.actor {
        println!(
            "Now acting as {} ({})",
            s.out.bold(a.user.handle.as_str()),
            s.out.role(a.role)
        );
    }
}

/// Focus the shell on a league, offering to create it when it does not exist.
fn open(s: &mut Session, ed: &mut Ed, slug: &str) -> Result<()> {
    if league::find(&s.db, slug)?.is_none() {
        let answer = ask(
            ed,
            &format!("League '{slug}' does not exist. Create it? [y/N] "),
            "n",
        )?;
        if !answer.eq_ignore_ascii_case("y") && !answer.eq_ignore_ascii_case("yes") {
            bail!("league '{slug}' not opened");
        }
        // Creating leagues is a site-admin action; use the current user's site role.
        let creator = match &s.actor {
            Some(a) => Actor::site_user(a.user.clone()),
            None => match user::site_admin(&s.db)? {
                Some(admin) => Actor::site_user(admin),
                None => bail!("no site admin yet: run `bbgit init` first"),
            },
        };
        creator.require(Role::SiteAdmin, "creating leagues")?;
        let newest = ruleset::in_scope(&s.db, None, None)?;
        let version = ask(
            ed,
            &format!("Ruleset version [{newest}]: "),
            newest.as_str(),
        )?;
        let default_commissioner = s
            .actor
            .as_ref()
            .map(|a| a.user.handle.clone())
            .unwrap_or_else(|| creator.user.handle.clone());
        let commissioner = ask(
            ed,
            &format!("Commissioner (existing user) [{default_commissioner}]: "),
            default_commissioner.as_str(),
        )?;
        let name = ask(ed, &format!("Display name [{slug}]: "), slug)?;
        league::create(&s.db, &creator, slug, &name, &version, &commissioner)?;
        println!("{}", s.out.ok(&format!("Created league {slug}")));
    }
    s.focus(Some(slug), None, None)?;
    identity_line(s);
    Ok(())
}

fn ask(ed: &mut Ed, question: &str, default: &str) -> Result<String> {
    let answer = ed.readline(question)?;
    let answer = answer.trim();
    Ok(if answer.is_empty() {
        default.to_owned()
    } else {
        answer.to_owned()
    })
}

#[cfg(test)]
mod tests {
    use super::{Config, Editor, Session};

    /// A shell session in a fresh league with coach alice, driven through `handle`.
    fn shell() -> (tempfile::TempDir, Session, super::Ed) {
        use crate::render::Out;
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("t.db");
        let rules = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/rulesets");
        let out = Out { color: false };
        crate::commands::init(&db, out, &rules, "admin", None).unwrap();
        let mut s = Session::open(&db, out).unwrap();
        s.focus(None, None, None).unwrap();
        s.shell = true;
        let mut ed: super::Ed = Editor::with_config(Config::default()).unwrap();
        for line in [
            "user new bob",
            "user new alice",
            "league new nc --commissioner bob --ruleset bb2025_e1_2026_12_09",
        ] {
            super::handle(&mut s, &mut ed, line).unwrap();
        }
        s.focus(Some("nc"), Some("bob"), None).unwrap();
        super::handle(&mut s, &mut ed, "member add alice coach").unwrap();
        s.focus(Some("nc"), Some("alice"), None).unwrap();
        (dir, s, ed)
    }

    fn events(s: &Session) -> usize {
        let chain = s.league.as_ref().unwrap().chain().unwrap().to_owned();
        bbgit_core::event::chain_events(&s.db, &chain)
            .unwrap()
            .len()
    }

    #[test]
    fn begin_queues_steps_and_commit_records_one_event() {
        let (_dir, mut s, mut ed) = shell();
        let before = events(&s);
        let mut run = |s: &mut Session, line: &str| super::handle(s, &mut ed, line);
        run(&mut s, "team begin --reason 'draft night'").unwrap();
        run(&mut s, "team new Reavers bretonnian").unwrap();
        run(&mut s, "team buy hire.grail_knight 'Sir Gawain'").unwrap();
        // A step that fails its check is not queued; the open event is unchanged.
        assert!(run(&mut s, "team buy hire.nonsense X").is_err());
        assert_eq!(s.pending.as_ref().unwrap().len(), 2);
        assert!(s.place().contains("[2 pending]"), "{}", s.place());
        // Nothing is recorded until commit; identity and league stay put meanwhile.
        assert_eq!(events(&s), before);
        assert!(run(&mut s, "as bob").is_err());
        assert!(run(&mut s, "role commissioner").is_err());
        assert!(run(&mut s, "team begin").is_err());
        run(&mut s, "team commit").unwrap();
        assert!(s.pending.is_none());
        assert_eq!(events(&s), before + 1);
    }

    #[test]
    fn abort_drops_the_open_event() {
        let (_dir, mut s, mut ed) = shell();
        let before = events(&s);
        let mut run = |s: &mut Session, line: &str| super::handle(s, &mut ed, line);
        run(&mut s, "team begin").unwrap();
        run(&mut s, "team new Reavers bretonnian").unwrap();
        run(&mut s, "team abort").unwrap();
        assert!(s.pending.is_none());
        assert_eq!(events(&s), before);
        assert!(run(&mut s, "team commit").is_err());
    }
}
