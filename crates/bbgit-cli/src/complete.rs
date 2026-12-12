//! Tab completion for the shell, driven by the clap grammar plus names from the database.

use clap::{Arg, CommandFactory};

use crate::cli::ShellLine;

/// Names that can complete argument values. Refreshed before each prompt.
#[derive(Default, Debug, Clone)]
pub struct Names {
    pub users: Vec<String>,
    pub leagues: Vec<String>,
    pub versions: Vec<String>,
    pub teams: Vec<String>,
    pub categories: Vec<String>,
    /// The focused league's teams, for path completion.
    pub paths: PathNames,
}

/// What path completion needs to know about the focused league.
#[derive(Default, Debug, Clone)]
pub struct PathNames {
    /// Team name, its positional ids, its player names.
    pub teams: Vec<(String, Vec<String>, Vec<String>)>,
    /// The team the acting coach may leave off, if any.
    pub inferred: Option<usize>,
    pub skills: Vec<String>,
    pub staff: Vec<String>,
    pub injuries: Vec<String>,
}

const TEAM_FIELDS: &[&str] = &[
    "name", "coach", "treasury", "rerolls", "fans", "phase", "tv", "roster", "choice", "staff",
    "hire", "players",
];
const PLAYER_FIELDS: &[&str] = &[
    "name",
    "number",
    "status",
    "spp",
    "cv",
    "fee",
    "positional",
    "ma",
    "st",
    "ag",
    "pa",
    "av",
    "skills",
    "advancements",
    "injuries",
];

fn path_quote(seg: &str) -> String {
    bbgit_core::team::quote(seg)
}

/// Path candidates extending `partial` (as typed, quotes included) by one segment.
pub fn path_candidates(partial: &str, names: &PathNames) -> Vec<String> {
    // Split at the last '.' outside quotes.
    let mut quote: Option<char> = None;
    let mut cut = None;
    for (i, c) in partial.char_indices() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (None, '\'' | '"') => quote = Some(c),
            (None, '.') => cut = Some(i),
            _ => {}
        }
    }
    let (prefix, segs): (String, Vec<String>) = match cut {
        None => (String::new(), vec![]),
        Some(i) => match bbgit_core::team::Path::parse(&partial[..i]) {
            Ok(p) => (
                format!("{}.", &partial[..i]),
                p.segs.into_iter().map(|s| s.text).collect(),
            ),
            Err(_) => return vec![],
        },
    };
    let own = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    let team_level = |t: usize| -> Vec<String> {
        let mut c = own(TEAM_FIELDS);
        c.extend(names.teams[t].2.iter().cloned());
        c
    };
    let after_team = |t: usize, rest: &[String]| -> Vec<String> {
        let (_, positionals, players) = &names.teams[t];
        match rest {
            [] => team_level(t),
            [f] if f == "staff" => names.staff.clone(),
            [f] if f == "hire" => positionals.clone(),
            [f] if f == "players" => players.clone(),
            [f, p] if f == "players" && players.contains(p) => own(PLAYER_FIELDS),
            [p] if players.contains(p) => own(PLAYER_FIELDS),
            [.., p, f] if players.contains(p) && f == "skills" => names.skills.clone(),
            [.., p, f] if players.contains(p) && f == "injuries" => {
                let mut c = names.injuries.clone();
                c.push("casualty".into());
                c
            }
            _ => vec![],
        }
    };
    let team_index = |name: &str| names.teams.iter().position(|t| t.0 == name);
    let candidates: Vec<String> = match segs.split_first() {
        None => {
            let mut c: Vec<String> = names.teams.iter().map(|t| t.0.clone()).collect();
            if let Some(t) = names.inferred {
                c.extend(team_level(t));
            }
            c
        }
        Some((first, rest)) => match team_index(first) {
            Some(t) => after_team(t, rest),
            None => match names.inferred {
                Some(t) => after_team(t, &segs),
                None => vec![],
            },
        },
    };
    candidates
        .into_iter()
        .map(|c| format!("{prefix}{}", path_quote(&c)))
        .filter(|c| c.starts_with(partial))
        .collect()
}

const ALL_ROLES: &[&str] = &["admin", "coach", "commissioner", "observer"];
const MEMBER_ROLES: &[&str] = &["coach", "commissioner"];

/// Completions for `line` up to the cursor: the byte offset where the word being completed
/// starts, and the candidates as `(display, replacement)` pairs. Replacements are quoted when
/// needed; a single candidate gets a trailing space.
pub fn complete(line: &str, names: &Names) -> (usize, Vec<(String, String)>) {
    let (done, start, partial) = tokenize(line);
    let raw = &line[start.min(line.len())..];
    let mut cmd = ShellLine::command();
    let mut path: Vec<String> = Vec::new();
    let mut expect_value: Option<Arg> = None;
    let mut positional = 0;
    for word in &done {
        if expect_value.take().is_some() {
            continue;
        }
        if let Some(long) = word.strip_prefix("--") {
            let arg = cmd.get_arguments().find(|a| a.get_long() == Some(long));
            if let Some(arg) = arg.filter(|a| a.get_action().takes_values()) {
                expect_value = Some(arg.clone());
            }
            continue;
        }
        if let Some(short) = word.strip_prefix('-').filter(|s| s.chars().count() == 1) {
            let c = short.chars().next();
            let arg = cmd.get_arguments().find(|a| a.get_short() == c);
            if let Some(arg) = arg.filter(|a| a.get_action().takes_values()) {
                expect_value = Some(arg.clone());
            }
            continue;
        }
        if let Some(sub) = cmd.find_subcommand(word).cloned() {
            path.push(sub.get_name().to_owned());
            cmd = sub;
            positional = 0;
            continue;
        }
        positional += 1;
    }

    let candidates: Vec<String> = if let Some(arg) = &expect_value {
        values(arg, &path, names)
    } else if partial.starts_with('-') {
        let mut flags: Vec<String> = cmd
            .get_arguments()
            .filter(|a| !a.is_hide_set())
            .filter_map(|a| a.get_long().map(|l| format!("--{l}")))
            .collect();
        flags.push("--help".into());
        flags
    } else if cmd.has_subcommands() {
        let mut subs: Vec<String> = cmd
            .get_subcommands()
            .filter(|c| !c.is_hide_set())
            .map(|c| c.get_name().to_owned())
            .collect();
        if path.is_empty() {
            subs.push("help".into());
        }
        subs
    } else {
        match cmd.get_positionals().nth(positional) {
            Some(arg) if is_path(arg, &path) => {
                let mut c = path_candidates(raw, &names.paths);
                c.sort();
                c.dedup();
                let single = c.len() == 1;
                let pairs = c
                    .into_iter()
                    .map(|c| {
                        let replacement = if single { format!("{c} ") } else { c.clone() };
                        (c, replacement)
                    })
                    .collect();
                return (start, pairs);
            }
            Some(arg) => values(arg, &path, names),
            None => Vec::new(),
        }
    };

    let mut matches: Vec<String> = candidates
        .into_iter()
        .filter(|c| c.starts_with(&partial))
        .collect();
    matches.sort();
    matches.dedup();
    let single = matches.len() == 1;
    let pairs = matches
        .into_iter()
        .map(|c| {
            let mut replacement = quote(&c);
            if single {
                replacement.push(' ');
            }
            (c, replacement)
        })
        .collect();
    (start, pairs)
}

/// Path arguments are completed segment by segment, keeping the quotes as typed.
fn is_path(arg: &Arg, path: &[String]) -> bool {
    let path: Vec<&str> = path.iter().map(String::as_str).collect();
    matches!(
        (arg.get_id().as_str(), path.as_slice()),
        ("path", ["team", _] | ["event", "log"]) | ("team", ["team", "ready"])
    )
}

/// Candidate values for one argument, chosen by its id and the command path.
fn values(arg: &Arg, path: &[String], names: &Names) -> Vec<String> {
    let possible = arg.get_possible_values();
    if !possible.is_empty() {
        return possible.iter().map(|v| v.get_name().to_owned()).collect();
    }
    let path: Vec<&str> = path.iter().map(String::as_str).collect();
    let list: &[String] = match (arg.get_id().as_str(), path.as_slice()) {
        // Naming something new: nothing to offer.
        ("handle", ["user", "new"]) | ("slug", ["league", "new"]) => &[],
        ("handle" | "commissioner", _) => &names.users,
        ("slug", _) => &names.leagues,
        ("version" | "ruleset" | "a" | "b", _) => &names.versions,
        ("id", ["ruleset", "team"]) | ("roster", ["team", "new"]) => &names.teams,
        ("category", _) => &names.categories,
        ("member_role", _) => return MEMBER_ROLES.iter().map(|r| r.to_string()).collect(),
        ("as_role" | "new_role", _) => return ALL_ROLES.iter().map(|r| r.to_string()).collect(),
        _ => &[],
    };
    list.to_vec()
}

fn quote(word: &str) -> String {
    let plain = !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_alphanumeric() || "-_./@:+,=".contains(c));
    if plain {
        word.to_owned()
    } else {
        shlex::try_quote(word)
            .map(|q| q.into_owned())
            .unwrap_or_else(|_| word.to_owned())
    }
}

/// Split a partial shell line into finished words and the word under the cursor (its byte start
/// and unquoted text so far). Follows shell quoting: '...', "..." and backslash escapes.
fn tokenize(line: &str) -> (Vec<String>, usize, String) {
    let mut done = Vec::new();
    let mut current = String::new();
    let mut start = line.len();
    let mut in_word = false;
    let mut quote: Option<char> = None;
    let mut chars = line.char_indices();
    while let Some((i, c)) = chars.next() {
        if !in_word && !c.is_whitespace() {
            in_word = true;
            start = i;
        }
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some('"'), '\\') | (None, '\\') => {
                if let Some((_, next)) = chars.next() {
                    current.push(next);
                }
            }
            (Some(_), c) => current.push(c),
            (None, '\'' | '"') => quote = Some(c),
            (None, c) if c.is_whitespace() => {
                if in_word {
                    done.push(std::mem::take(&mut current));
                    in_word = false;
                }
            }
            (None, c) => current.push(c),
        }
    }
    if !in_word {
        start = line.len();
    }
    (done, start, current)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> Names {
        Names {
            users: vec!["alice".into(), "bob".into(), "Big Mike".into()],
            leagues: vec!["nuffle-cup".into(), "Old World Cup".into()],
            versions: vec!["bb2025_base".into(), "bb2025_e1_2026_12_09".into()],
            teams: vec!["bretonnian".into(), "amazon".into()],
            categories: vec!["agility".into(), "general".into()],
            paths: PathNames {
                teams: vec![
                    (
                        "Reavers".into(),
                        vec!["grail_knight".into()],
                        vec!["Sir Gawain".into(), "Bors".into()],
                    ),
                    ("St. Elmo".into(), vec![], vec![]),
                ],
                inferred: Some(0),
                skills: vec!["dodge".into(), "tackle".into()],
                staff: vec!["apothecary".into()],
                injuries: vec!["broken_shoulder".into()],
            },
        }
    }

    fn shown(line: &str) -> Vec<String> {
        complete(line, &names())
            .1
            .into_iter()
            .map(|p| p.0)
            .collect()
    }

    fn replaced(line: &str) -> Vec<String> {
        complete(line, &names())
            .1
            .into_iter()
            .map(|p| p.1)
            .collect()
    }

    #[test]
    fn top_level_includes_shell_only_commands() {
        let all = shown("");
        for c in ["as", "role", "exit", "member", "league", "ruleset", "help"] {
            assert!(all.contains(&c.to_string()), "{c} missing from {all:?}");
        }
        assert_eq!(shown("ru"), ["ruleset"]);
        assert_eq!(replaced("ru"), ["ruleset "]);
    }

    #[test]
    fn subcommands_and_flags() {
        assert_eq!(shown("member "), ["add", "list", "remove"]);
        assert_eq!(shown("league new x --c"), ["--commissioner"]);
        assert_eq!(shown("ruleset skills --category a"), ["agility"]);
        assert_eq!(shown("ruleset team b"), ["bretonnian"]);
        assert_eq!(shown("ruleset team -r bb2025_b"), ["bb2025_base"]);
    }

    #[test]
    fn values_from_the_database() {
        assert_eq!(shown("as a"), ["alice"]);
        assert_eq!(shown("as alice "), ALL_ROLES);
        assert_eq!(shown("member add bob "), MEMBER_ROLES);
        assert_eq!(shown("open n"), ["nuffle-cup"]);
        assert!(shown("user new ").is_empty());
        assert!(shown("league new ").is_empty());
    }

    #[test]
    fn names_with_spaces_are_quoted() {
        assert_eq!(replaced("as B"), ["'Big Mike' "]);
        assert_eq!(replaced("open 'Old"), ["'Old World Cup' "]);
        let (start, _) = complete("open 'Old", &names());
        assert_eq!(start, 5);
        assert_eq!(shown("member add \"Big M"), ["Big Mike"]);
    }

    #[test]
    fn paths_complete_segment_by_segment() {
        assert_eq!(shown("team buy hire.g"), ["hire.grail_knight"]);
        assert_eq!(shown("team show 'St"), ["'St. Elmo'"]);
        assert_eq!(
            shown("team show Reavers.'Sir Gawain'.sk"),
            ["Reavers.'Sir Gawain'.skills"]
        );
        assert_eq!(
            shown("team buy Reavers.'Sir Gawain'.skills."),
            [
                "Reavers.'Sir Gawain'.skills.dodge",
                "Reavers.'Sir Gawain'.skills.tackle"
            ]
        );
        assert_eq!(
            shown("team add 'Sir Gawain'.injuries.b"),
            ["'Sir Gawain'.injuries.broken_shoulder"]
        );
        assert_eq!(shown("event log Reavers.B"), ["Reavers.Bors"]);
        assert_eq!(replaced("team sell staff.a"), ["staff.apothecary "]);
    }
}
