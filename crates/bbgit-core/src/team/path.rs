//! The pseudo-object path notation: `Reavers.'Sir Gawain'.skills.dodge`.
//!
//! [`Path::parse`] checks the syntax only. [`Path::resolve`] turns it into object ids against a
//! [`Snapshot`] of the league at some position, before anything is stored (decision H).

use std::collections::BTreeMap;

use serde_json::Value;

use crate::actor::{Actor, Role};
use crate::team::rules::STATS;
use crate::team::{PlayerState, TeamState};
use crate::{Error, Result, id};

/// One segment of a path, as typed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seg {
    pub text: String,
    pub quoted: bool,
}

/// A parsed path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Path {
    pub segs: Vec<Seg>,
    pub text: String,
}

fn bad(text: &str, why: &str) -> Error {
    Error::Invalid(format!("malformed path '{text}': {why}"))
}

impl Path {
    /// Segments are separated by `.`; a segment containing `.` must be quoted with `'` or `"`,
    /// and a quoted segment must be the whole segment.
    pub fn parse(text: &str) -> Result<Path> {
        if text.is_empty() {
            return Err(bad(text, "empty"));
        }
        let mut segs = Vec::new();
        let chars: Vec<char> = text.chars().collect();
        let mut i = 0;
        loop {
            let seg = match chars.get(i) {
                Some(&q @ ('\'' | '"')) => {
                    let close = chars[i + 1..]
                        .iter()
                        .position(|&c| c == q)
                        .ok_or_else(|| bad(text, "unclosed quote"))?;
                    let inner: String = chars[i + 1..i + 1 + close].iter().collect();
                    i += close + 2;
                    if inner.is_empty() {
                        return Err(bad(text, "empty quoted segment"));
                    }
                    Seg {
                        text: inner,
                        quoted: true,
                    }
                }
                _ => {
                    let len = chars[i..]
                        .iter()
                        .position(|&c| c == '.')
                        .unwrap_or(chars.len() - i);
                    let s: String = chars[i..i + len].iter().collect();
                    i += len;
                    if s.is_empty() {
                        return Err(bad(text, "empty segment"));
                    }
                    if s.contains(['\'', '"']) {
                        return Err(bad(text, "a quote must enclose a whole segment"));
                    }
                    if s.starts_with('@') && (!segs.is_empty() || s.len() == 1) {
                        return Err(bad(
                            text,
                            "an @id must be the first segment and name an object",
                        ));
                    }
                    Seg {
                        text: s,
                        quoted: false,
                    }
                }
            };
            segs.push(seg);
            match chars.get(i) {
                None => break,
                Some('.') => {
                    i += 1;
                    if i == chars.len() {
                        return Err(bad(text, "trailing '.'"));
                    }
                }
                Some(_) => return Err(bad(text, "text after a closing quote")),
            }
        }
        Ok(Path {
            segs,
            text: text.to_owned(),
        })
    }
}

/// Quote a name for display in a path when it needs it.
pub fn quote(name: &str) -> String {
    if !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '-')
    {
        name.to_owned()
    } else if name.contains('\'') {
        format!("\"{name}\"")
    } else {
        format!("'{name}'")
    }
}

/// A node of a team.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TeamField {
    Whole,
    Name,
    Coach,
    Treasury,
    Rerolls,
    Fans,
    Phase,
    Tv,
    Roster,
    Choice,
    Staff(Option<String>),
    Hire(Option<String>),
    Players,
}

/// A node of a player.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlayerField {
    Whole,
    Name,
    Number,
    Status,
    Spp,
    Cv,
    Fee,
    Positional,
    Stat(&'static str),
    Skills(Option<String>),
    Advancements(Option<String>),
    Injuries(Option<String>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Node {
    Team(TeamField),
    Player(String, PlayerField),
}

/// A path resolved to object ids.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resolved {
    pub team: String,
    pub node: Node,
    pub typed: String,
}

impl Resolved {
    /// The object the node lives on.
    pub fn object(&self) -> &str {
        match &self.node {
            Node::Team(_) => &self.team,
            Node::Player(p, _) => p,
        }
    }
}

/// Every object of a league at one position, by id.
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub chain: String,
    pub seq: Option<i64>,
    pub states: BTreeMap<String, Value>,
}

impl Snapshot {
    pub fn kind_of(&self, id: &str) -> Option<&str> {
        self.states.get(id)?.get("kind")?.as_str()
    }

    pub fn of_kind<'a>(&'a self, kind: &'a str) -> impl Iterator<Item = (&'a String, &'a Value)> {
        self.states.iter().filter(move |(_, s)| s["kind"] == kind)
    }

    /// The league's live teams: a team whose creation was corrected away is void and gone.
    pub fn teams(&self) -> Vec<(&String, &Value)> {
        let mut t: Vec<_> = self
            .of_kind("team")
            .filter(|(_, s)| !TeamState::of(s).is_void())
            .collect();
        t.sort_by(|a, b| TeamState::of(a.1).name().cmp(TeamState::of(b.1).name()));
        t
    }

    pub fn players_of<'a>(&'a self, team: &'a str) -> Vec<(&'a String, &'a Value)> {
        let mut p: Vec<_> = self
            .of_kind("player")
            .filter(|(_, s)| PlayerState::of(s).team() == team)
            .collect();
        p.sort_by_key(|(_, s)| {
            let s = PlayerState::of(s);
            (!s.is_active(), s.number_opt().unwrap_or(i64::MAX))
        });
        p
    }

    pub fn team_names(&self) -> Vec<String> {
        self.teams()
            .iter()
            .map(|(_, s)| TeamState::of(s).name().to_owned())
            .collect()
    }

    pub fn team_named(&self, name: &str) -> Option<&String> {
        self.teams()
            .into_iter()
            .find(|(_, s)| TeamState::of(s).name() == name)
            .map(|(id, _)| id)
    }

    /// Teams the actor coaches (in the coach role).
    pub fn coached_by(&self, user_object: &str) -> Vec<&String> {
        self.teams()
            .into_iter()
            .filter(|(_, s)| TeamState::of(s).coach() == user_object)
            .map(|(id, _)| id)
            .collect()
    }
}

fn team_field(name: &str) -> Option<TeamField> {
    Some(match name {
        "name" => TeamField::Name,
        "coach" => TeamField::Coach,
        "treasury" => TeamField::Treasury,
        "rerolls" => TeamField::Rerolls,
        "fans" => TeamField::Fans,
        "phase" => TeamField::Phase,
        "tv" => TeamField::Tv,
        "roster" => TeamField::Roster,
        "choice" => TeamField::Choice,
        "staff" => TeamField::Staff(None),
        "hire" => TeamField::Hire(None),
        "players" => TeamField::Players,
        _ => return None,
    })
}

fn player_field(path: &Path, rest: &[Seg]) -> Result<PlayerField> {
    let names: Vec<&str> = rest.iter().map(|s| s.text.as_str()).collect();
    let unknown = || {
        Error::NotFound(format!(
            "field '{}' in '{}' (a player has name, number, status, spp, cv, fee, positional, \
             ma, st, ag, pa, av, skills, advancements, injuries)",
            names.join("."),
            path.text
        ))
    };
    Ok(match names.as_slice() {
        [] => PlayerField::Whole,
        ["name"] => PlayerField::Name,
        ["number"] => PlayerField::Number,
        ["status"] => PlayerField::Status,
        ["spp"] => PlayerField::Spp,
        ["cv"] => PlayerField::Cv,
        ["fee"] => PlayerField::Fee,
        ["positional"] => PlayerField::Positional,
        [s] if STATS.contains(s) => {
            PlayerField::Stat(STATS.iter().find(|x| *x == s).expect("contained"))
        }
        ["skills"] => PlayerField::Skills(None),
        ["skills", s] => PlayerField::Skills(Some((*s).to_owned())),
        ["advancements"] => PlayerField::Advancements(None),
        ["advancements", n] => PlayerField::Advancements(Some((*n).to_owned())),
        ["injuries"] => PlayerField::Injuries(None),
        ["injuries", i] => PlayerField::Injuries(Some((*i).to_owned())),
        _ => return Err(unknown()),
    })
}

impl Path {
    /// Resolve against a league snapshot, as `actor` (whose coached team may be inferred).
    pub fn resolve(
        &self,
        snap: &Snapshot,
        actor: &Actor,
        actor_object: Option<&str>,
    ) -> Result<Resolved> {
        let first = &self.segs[0];
        let typed = self.text.clone();
        // @id
        if !first.quoted && first.text.starts_with('@') {
            let object = find_object(snap, &first.text[1..])?;
            let rest = &self.segs[1..];
            return match snap.kind_of(&object) {
                Some("player") => {
                    let team = PlayerState::of(&snap.states[&object]).team().to_owned();
                    Ok(Resolved {
                        team,
                        node: Node::Player(object, player_field(self, rest)?),
                        typed,
                    })
                }
                _ => self.in_team(snap, object, rest, typed),
            };
        }
        if let Some(team) = snap.team_named(&first.text) {
            return self.in_team(snap, team.clone(), &self.segs[1..], typed);
        }
        // No team prefix: infer the actor's team.
        let team = infer_team(snap, actor, actor_object, &first.text)?;
        self.in_team(snap, team, &self.segs, typed)
    }

    fn in_team(
        &self,
        snap: &Snapshot,
        team: String,
        rest: &[Seg],
        typed: String,
    ) -> Result<Resolved> {
        let team_node = |f| Resolved {
            team: team.clone(),
            node: Node::Team(f),
            typed: typed.clone(),
        };
        let Some(head) = rest.first() else {
            return Ok(team_node(TeamField::Whole));
        };
        let field = team_field(&head.text);
        match (field, rest.len()) {
            (Some(TeamField::Players), 1) => return Ok(team_node(TeamField::Players)),
            (Some(TeamField::Players), _) => return self.player(snap, &team, &rest[1..], typed),
            (Some(TeamField::Staff(_)), 2) => {
                return Ok(team_node(TeamField::Staff(Some(rest[1].text.clone()))));
            }
            (Some(TeamField::Hire(_)), 2) => {
                return Ok(team_node(TeamField::Hire(Some(rest[1].text.clone()))));
            }
            (Some(f), 1) => return Ok(team_node(f)),
            (Some(_), _) => {
                return Err(Error::NotFound(format!(
                    "field '{}' in '{}'",
                    rest.iter()
                        .map(|s| s.text.as_str())
                        .collect::<Vec<_>>()
                        .join("."),
                    self.text
                )));
            }
            (None, _) => {}
        }
        self.player(snap, &team, rest, typed)
    }

    fn player(&self, snap: &Snapshot, team: &str, rest: &[Seg], typed: String) -> Result<Resolved> {
        let team_name = TeamState::of(&snap.states[team]).name();
        let Some(name) = rest.first() else {
            return Err(Error::Invalid(format!("'{}' names no player", self.text)));
        };
        let matches: Vec<(&String, &Value)> = snap
            .players_of(team)
            .into_iter()
            .filter(|(_, s)| PlayerState::of(s).name() == name.text)
            .collect();
        let active: Vec<_> = matches
            .iter()
            .filter(|(_, s)| PlayerState::of(s).is_active())
            .collect();
        let pick = match (active.len(), matches.len()) {
            (1, _) => active[0].0.clone(),
            (0, 1) => matches[0].0.clone(),
            (0, 0) => {
                if team_field(&name.text).is_none() && rest.len() == 1 && !name.quoted {
                    return Err(Error::NotFound(format!(
                        "'{}' in {team_name} (no such field or player)",
                        name.text
                    )));
                }
                return Err(Error::NotFound(format!(
                    "player '{}' in {team_name}",
                    name.text
                )));
            }
            _ => {
                let list: Vec<(&String, &Value)> = if active.len() > 1 {
                    active.iter().map(|x| **x).collect()
                } else {
                    matches.clone()
                };
                return Err(Error::Invalid(format!(
                    "player name '{}' is ambiguous in {team_name}; use an id: {}",
                    name.text,
                    list.iter()
                        .map(|(id, s)| format!(
                            "@{} (#{}, {})",
                            id::short(id),
                            PlayerState::of(s).number(),
                            PlayerState::of(s).status()
                        ))
                        .collect::<Vec<_>>()
                        .join(", ")
                )));
            }
        };
        Ok(Resolved {
            team: team.to_owned(),
            node: Node::Player(pick, player_field(self, &rest[1..])?),
            typed,
        })
    }
}

fn find_object(snap: &Snapshot, prefix: &str) -> Result<String> {
    let p = id::check_prefix(prefix)?;
    let found: Vec<&String> = snap
        .states
        .iter()
        .filter(|(id, s)| id.starts_with(&p) && (s["kind"] == "team" || s["kind"] == "player"))
        .map(|(id, _)| id)
        .collect();
    match found.as_slice() {
        [one] => Ok((*one).clone()),
        [] => Err(Error::NotFound(format!("object @{p} in this league"))),
        many => Err(Error::Invalid(format!(
            "@{p} is ambiguous: {}",
            many.iter()
                .map(|id| format!("@{}", &id[..12]))
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

fn infer_team(
    snap: &Snapshot,
    actor: &Actor,
    actor_object: Option<&str>,
    first: &str,
) -> Result<String> {
    let names = snap.team_names();
    if actor.role == Role::Coach
        && let Some(me) = actor_object
    {
        let mine = snap.coached_by(me);
        return match mine.as_slice() {
            [one] => Ok((*one).clone()),
            [] => Err(Error::Invalid(format!(
                "'{first}' is not a team, and {} coaches no team here to infer",
                actor.user.handle
            ))),
            many => Err(Error::Invalid(format!(
                "'{first}' is not a team; {} coaches several, so give one: {}",
                actor.user.handle,
                many.iter()
                    .map(|t| TeamState::of(&snap.states[*t]).name().to_owned())
                    .collect::<Vec<_>>()
                    .join(", ")
            ))),
        };
    }
    Err(Error::Invalid(if names.is_empty() {
        format!("'{first}' is not a team, and the league has no teams yet")
    } else {
        format!(
            "'{first}' is not a team here; start the path with one of: {}",
            names.join(", ")
        )
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn segs(t: &str) -> Vec<(String, bool)> {
        Path::parse(t)
            .unwrap()
            .segs
            .into_iter()
            .map(|s| (s.text, s.quoted))
            .collect()
    }

    #[test]
    fn parses_quoted_and_bare_segments() {
        assert_eq!(
            segs("Reavers.'Dr. Gore'.spp"),
            [
                ("Reavers".into(), false),
                ("Dr. Gore".into(), true),
                ("spp".into(), false)
            ]
        );
        assert_eq!(
            segs("Reavers.Sir Gawain.spp")[1],
            ("Sir Gawain".into(), false)
        );
        assert_eq!(segs("\"it's\".x")[0], ("it's".into(), true));
        assert_eq!(segs("@3e9b.spp")[0], ("@3e9b".into(), false));
    }

    #[test]
    fn refuses_malformed_paths() {
        for t in [
            "", ".", "a..b", "a.", ".a", "a.'b", "a.\"b'", "a.'b'x", "a.''", "@", "@.spp", "a.@.b",
            "a.b'c",
        ] {
            assert!(Path::parse(t).is_err(), "{t:?}");
        }
    }

    #[test]
    fn quote_only_when_needed() {
        assert_eq!(quote("Reavers"), "Reavers");
        assert_eq!(quote("Sir Gawain"), "'Sir Gawain'");
        assert_eq!(quote("it's"), "\"it's\"");
    }
}
