//! A CLI session: the open database, the focused league and the acting identity.

use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
use bbgit_core::league::{self, League};
use bbgit_core::{Actor, Db, Role, RulesetVersionId};

use crate::render::Out;

pub struct Session {
    pub db: Db,
    /// Team steps queued in the shell by `team begin`, recorded as one event by `team commit`.
    pub pending: Option<bbgit_core::team::Draft>,
    /// True inside the interactive shell, where `team begin` may open an event.
    pub shell: bool,
    pub league: Option<League>,
    pub actor: Option<Actor>,
    pub out: Out,
}

impl Session {
    /// Open an existing database. Creating one is `init`'s job.
    pub fn open(path: &Path, out: Out) -> Result<Self> {
        if !path.exists() {
            bail!(
                "no database at {} (run `bbgit init` first, or pass --db)",
                path.display()
            );
        }
        let db = Db::open(path).with_context(|| format!("opening {}", path.display()))?;
        Ok(Session {
            db,
            pending: None,
            shell: false,
            league: None,
            actor: None,
            out,
        })
    }

    /// Focus on a league (or none) and resolve who is acting.
    pub fn focus(
        &mut self,
        league: Option<&str>,
        as_user: Option<&str>,
        role: Option<&str>,
    ) -> Result<()> {
        // EVENT-014: opening a league checks its hash chain and rules (in the library).
        let league = league.map(|slug| league::get(&self.db, slug)).transpose()?;
        let role = role.map(Role::parse).transpose()?;
        self.actor = league::resolve_actor(&self.db, league.as_ref(), as_user, role)?;
        self.league = league;
        Ok(())
    }

    pub fn league(&self) -> Result<&League> {
        self.league.as_ref().ok_or_else(|| {
            anyhow!("no league selected: use -L <league>, or `open <league>` in the shell")
        })
    }

    pub fn actor(&self) -> Result<&Actor> {
        self.actor
            .as_ref()
            .ok_or_else(|| anyhow!("no users yet: run `bbgit init` to create the site admin"))
    }

    /// Ruleset version in scope: explicit, else the focused league's, else the newest.
    pub fn version(&self, explicit: Option<&str>) -> Result<RulesetVersionId> {
        Ok(bbgit_core::ruleset::in_scope(
            &self.db,
            explicit,
            self.league.as_ref(),
        )?)
    }

    /// Prompt text: `league · handle (role) > `.
    /// The prompt's place: the league, plus the pending step count while an event is open.
    pub fn place(&self) -> String {
        let slug = self
            .league
            .as_ref()
            .map(|l| l.slug.to_string())
            .unwrap_or_else(|| "bbgit".into());
        match &self.pending {
            Some(p) => format!("{slug} [{} pending]", p.len()),
            None => slug,
        }
    }

    pub fn prompt(&self) -> String {
        let place = self.place();
        match &self.actor {
            Some(a) => format!("{place} · {} ({}) > ", a.user.handle, a.role),
            None => format!("{place} > "),
        }
    }
}
