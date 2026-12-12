//! A populated site for scenario tests through the public API.
//!
//! Users bob, alice, kate and zed; league `nuffle-cup` (commissioner bob, errata version) with
//! alice and kate as coaches; zed is a site user but no member. [`World::with_teams`] adds
//! Reavers (alice, Bretonnian) with Grail Knight 'Sir Gawain' and Grudgebearers (kate, Dwarf) with
//! Dwarf Blitzer 'Thorin'; both treasuries end at 900k.

use std::cell::RefCell;
use std::fmt::Debug;

use bbgit_core::event::{self, Event};
use bbgit_core::team::{self, Args, Shown, Verb};
use bbgit_core::{Actor, Db, Error, Result, Role, league, user};

use super::{ERRATA, seeded};

pub const L: &str = "nuffle-cup";
pub const GAWAIN: &str = "Reavers.'Sir Gawain'";

/// A path under Sir Gawain: `p("spp")` is `Reavers.'Sir Gawain'.spp`.
pub fn p(field: &str) -> String {
    format!("{GAWAIN}.{field}")
}

/// Positional values for a verb.
pub fn vals(values: &[&str]) -> Args {
    Args {
        values: values.iter().map(|s| s.to_string()).collect(),
        ..Args::default()
    }
}

/// Values plus a reason, as a commissioner's override needs.
/// An event's action summaries, joined with ` · `.
pub fn summary(e: &Event) -> String {
    e.actions
        .iter()
        .map(|a| a.summary().to_owned())
        .collect::<Vec<_>>()
        .join(" · ")
}

/// [`because`] plus a dice override.
pub fn rolled(values: &[&str], roll: &str, reason: &str) -> Args {
    Args {
        roll: Some(roll.to_owned()),
        ..because(values, reason)
    }
}

pub fn because(values: &[&str], reason: &str) -> Args {
    Args {
        reason: Some(reason.to_owned()),
        ..vals(values)
    }
}

pub struct World {
    pub db: Db,
    pub admin: Actor,
    /// The league the helpers act in: [`L`] unless [`World::switch`] moved them.
    slug: RefCell<String>,
}

impl World {
    pub fn new() -> Self {
        Self::on(seeded())
    }

    /// The populated site on the shipped rulesets plus extra preset files (`name.json`, text).
    pub fn with_presets(presets: &[(&str, &str)]) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        super::copy_rulesets(tmp.path());
        for (name, text) in presets {
            std::fs::write(tmp.path().join("bb2025/presets").join(name), text).unwrap();
        }
        let db = Db::open_in_memory().unwrap();
        bbgit_core::ruleset::import_dir(&db, tmp.path()).unwrap();
        Self::on(db)
    }

    /// The populated site on a database of the caller's (custom rulesets, a file).
    pub fn on(db: Db) -> Self {
        let admin = Actor::site_admin(user::bootstrap_admin(&db, "admin", "Admin").unwrap());
        for handle in ["bob", "alice", "kate", "zed"] {
            user::create(&db, &admin, handle, handle).unwrap();
        }
        league::create(&db, &admin, L, L, ERRATA, "bob").unwrap();
        let w = World {
            db,
            admin,
            slug: RefCell::new(L.to_owned()),
        };
        for coach in ["alice", "kate"] {
            league::add_member(&w.db, &w.actor("bob"), &w.league(), coach, Role::Coach).unwrap();
        }
        w
    }

    pub fn with_teams(self) -> Self {
        self.new_team("alice", "Reavers", "bretonnian");
        self.new_team("kate", "Grudgebearers", "dwarf");
        self.act(
            "alice",
            Verb::Buy,
            "hire.grail_knight",
            vals(&["Sir Gawain"]),
        );
        self.act("kate", Verb::Buy, "hire.dwarf_blitzer", vals(&["Thorin"]));
        self
    }

    pub fn league(&self) -> league::League {
        league::get(&self.db, &self.slug.borrow()).unwrap()
    }

    /// Act and look in another league from now on.
    pub fn switch(&self, slug: &str) {
        *self.slug.borrow_mut() = slug.to_owned();
    }

    /// A new league with bob as commissioner, under the errata version and the given preset.
    pub fn new_league(&self, slug: &str, preset: Option<&str>) -> Result<league::League> {
        league::create_with_preset(&self.db, &self.admin, slug, slug, ERRATA, preset, "bob")
    }

    /// `"bob"` (the user's default role in the league) or `"bob:commissioner"`.
    pub fn try_actor(&self, who: &str) -> Result<Actor> {
        let (handle, role) = match who.split_once(':') {
            Some((h, r)) => (h, Some(r)),
            None => (who, None),
        };
        let role = role.map(|r| Role::from_stored(&r.replace('_', " ")).expect("a role"));
        let league = self.league();
        Ok(league::resolve_actor(&self.db, Some(&league), Some(handle), role)?.expect("users"))
    }

    pub fn actor(&self, who: &str) -> Actor {
        self.try_actor(who)
            .unwrap_or_else(|e| panic!("acting as {who}: {e}"))
    }

    pub fn new_team(&self, who: &str, name: &str, roster: &str) -> Event {
        team::create(
            &self.db,
            &self.actor(who),
            &self.league(),
            name,
            roster,
            None,
            None,
        )
        .unwrap_or_else(|e| panic!("team new {name}: {e}"))
    }

    pub fn try_act(&self, who: &str, verb: Verb, path: &str, args: Args) -> Result<Event> {
        team::act(
            &self.db,
            &self.try_actor(who)?,
            &self.league(),
            verb,
            path,
            &args,
        )
    }

    pub fn act(&self, who: &str, verb: Verb, path: &str, args: Args) -> Event {
        self.try_act(who, verb, path, args)
            .unwrap_or_else(|e| panic!("{who}: {verb:?} {path}: {e}"))
    }

    /// `team ready`: the draft or the post-game is over. The dice only roll after a post-game.
    pub fn try_ready(&self, who: &str, team_name: Option<&str>) -> Result<team::Ready> {
        team::ready(
            &self.db,
            &self.try_actor(who)?,
            &self.league(),
            team_name,
            &mut bbgit_core::dice::SeededDice::new("world"),
        )
    }

    pub fn ready(&self, who: &str, team_name: Option<&str>) -> team::Ready {
        self.try_ready(who, team_name)
            .unwrap_or_else(|e| panic!("{who}: team ready: {e}"))
    }

    /// Add a coach to the current league (bob acting).
    pub fn add_coach(&self, handle: &str) {
        league::add_member(
            &self.db,
            &self.actor("bob"),
            &self.league(),
            handle,
            Role::Coach,
        )
        .unwrap();
    }

    /// The commissioner adds `n` to a path, with a reason.
    pub fn grant(&self, path: &str, n: &str) -> Event {
        self.act("bob", Verb::Add, path, because(&[n], "test grant"))
    }

    pub fn shown(&self, path: &str, at: Option<&str>) -> Shown {
        team::show(&self.db, &self.league(), &self.actor("bob"), path, at)
            .unwrap_or_else(|e| panic!("show {path}: {e}"))
            .0
    }

    /// A value node as the commissioner sees it; a list node's lines joined with `, `.
    pub fn value(&self, path: &str) -> String {
        self.value_at(path, None)
    }

    pub fn value_at(&self, path: &str, at: Option<&str>) -> String {
        match self.shown(path, at) {
            Shown::Value(v) => v,
            Shown::Lines(l) => l.join(", "),
            other => panic!("{path} is not a value: {other:?}"),
        }
    }

    pub fn team(&self, name: &str) -> team::TeamView {
        team::list(&self.db, &self.league(), None)
            .unwrap()
            .into_iter()
            .find(|t| t.name == name)
            .unwrap_or_else(|| panic!("no team {name}"))
    }

    pub fn player(&self, team_name: &str, name: &str) -> team::PlayerView {
        self.team(team_name)
            .players
            .into_iter()
            .find(|p| p.name == name)
            .unwrap_or_else(|| panic!("no player {name} in {team_name}"))
    }

    /// The league's events, oldest first.
    pub fn events(&self) -> Vec<Event> {
        event::chain_events(&self.db, self.league().chain().unwrap()).unwrap()
    }

    pub fn last(&self) -> Event {
        self.events().pop().expect("an event")
    }

    /// Everything a refused call must leave alone.
    pub fn fingerprint(&self) -> String {
        // The server account is made on first need, so it is no state a refusal must keep.
        let users: Vec<String> = user::list(&self.db)
            .unwrap()
            .into_iter()
            .filter(|u| !u.is_system)
            .map(|u| format!("{} {}", u.handle, u.display_name))
            .collect();
        let mut out = format!("users {users:?}\n");
        for l in league::list(&self.db).unwrap() {
            let chain = l.league.chain().unwrap();
            let members: Vec<String> = league::members(&self.db, l.league.id)
                .unwrap()
                .into_iter()
                .map(|m| format!("{} {}", m.user.handle, m.role))
                .collect();
            out.push_str(&format!(
                "{} head {:?} {members:?}\n{:?}\n",
                l.league.slug,
                event::head(&self.db, chain).unwrap(),
                event::objects_of_kind(&self.db, chain, "team").unwrap(),
            ));
        }
        out
    }

    /// The call fails and changes nothing; returns the error.
    pub fn refused<T: Debug>(&self, f: impl FnOnce(&World) -> Result<T>) -> Error {
        let before = self.fingerprint();
        let err = match f(self) {
            Ok(v) => panic!("expected a refusal, got {v:?}"),
            Err(e) => e,
        };
        assert_eq!(
            before,
            self.fingerprint(),
            "a refused call changed state: {err}"
        );
        err
    }

    /// [`World::refused`] for one team verb; returns the error's text.
    pub fn refused_act(&self, who: &str, verb: Verb, path: &str, args: Args) -> String {
        self.refused(|w| w.try_act(who, verb, path, args))
            .to_string()
    }
}

impl Default for World {
    fn default() -> Self {
        Self::new()
    }
}
