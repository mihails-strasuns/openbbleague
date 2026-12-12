//! Leagues and their memberships.
//!
//! A league pins one ruleset version and records which site users take part, in which role.
//! It never creates or owns accounts.

use rusqlite::{OptionalExtension, params};

use serde_json::json;

use crate::actor::{Actor, Role};
use crate::event::{Workspace, owner_user};
use crate::preset;
use crate::user::{self, User};
use crate::{ActionVerb, EventKind};
use crate::{
    Db, Error, Handle, LeagueId, LeagueSlug, ObjectId, PresetVersionId, Result, RulesetVersionId,
    UserId, ruleset,
};

/// A league.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct League {
    pub id: LeagueId,
    pub slug: LeagueSlug,
    pub name: String,
    pub ruleset_version_id: RulesetVersionId,
    pub created_at: String,
    /// The league's object; its id also names the league's event chain.
    pub object_id: Option<ObjectId>,
    pub preset_version_id: Option<PresetVersionId>,
}

impl League {
    /// The league's event chain.
    pub fn chain(&self) -> Result<&str> {
        self.object_id
            .as_ref()
            .map(ObjectId::as_str)
            .ok_or_else(|| {
                Error::Invalid(format!(
                    "league '{}' has no object yet; reopen the database to backfill it",
                    self.slug
                ))
            })
    }
}

/// A user's membership in a league, in one role. A user holding two roles has two members.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member {
    pub user: User,
    pub role: Role,
    pub added_at: String,
}

/// A league with its commissioners and member count, for listings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LeagueSummary {
    pub league: League,
    pub commissioners: Vec<Handle>,
    pub member_count: usize,
}

const LEAGUE_SELECT: &str = "SELECT id, slug, name, ruleset_version_id, created_at, object_id, \
                             preset_version_id FROM league";

/// The league with the versions in force now, as its league object's state names them (a merge
/// changes them; the row keeps those it was created with).
fn in_force(db: &Db, mut league: League) -> League {
    if let Some(object) = &league.object_id
        && let Ok(state) = crate::event::current_state(db, object.as_str())
    {
        if let Some(r) = state["ruleset_version"].as_str() {
            league.ruleset_version_id = r.into();
        }
        if let Some(p) = state["preset_version"].as_str() {
            league.preset_version_id = Some(p.into());
        }
    }
    league
}

fn league_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<League> {
    Ok(League {
        id: row.get(0)?,
        slug: row.get(1)?,
        name: row.get(2)?,
        ruleset_version_id: row.get(3)?,
        created_at: row.get(4)?,
        object_id: row.get(5)?,
        preset_version_id: row.get(6)?,
    })
}

fn role_to_db(role: Role) -> Result<&'static str> {
    match role {
        Role::Commissioner => Ok("commissioner"),
        Role::Coach => Ok("coach"),
        other => Err(Error::Invalid(format!(
            "'{other}' is not a league role (commissioner or coach)"
        ))),
    }
}

fn role_from_db(s: &str) -> Role {
    if s == "commissioner" {
        Role::Commissioner
    } else {
        Role::Coach
    }
}

/// Create a league with an existing user as its commissioner, on the ruleset's standard preset.
/// Site admin only.
pub fn create(
    db: &Db,
    actor: &Actor,
    slug: &str,
    name: &str,
    ruleset_version: &str,
    commissioner: &str,
) -> Result<League> {
    create_with_preset(db, actor, slug, name, ruleset_version, None, commissioner)
}

/// Create a league on a chosen preset (`id` or `id@version`; default: the standard preset of
/// the ruleset). A preset made for another ruleset is refused (MODEL-010).
pub fn create_with_preset(
    db: &Db,
    actor: &Actor,
    slug: &str,
    name: &str,
    ruleset_version: &str,
    preset_spec: Option<&str>,
    commissioner: &str,
) -> Result<League> {
    actor.require(Role::SiteAdmin, "creating leagues")?;
    user::validate_name("league slug", slug)?;
    if find_unchecked(db, slug)?.is_some() {
        return Err(Error::Conflict(format!("league '{slug}' already exists")));
    }
    let version = ruleset::version(db, ruleset_version)?;
    let preset = match preset_spec {
        Some(spec) => preset::resolve(db, spec)?,
        None => preset::standard(db, version.ruleset_id.as_str())?,
    };
    if preset.ruleset_id != version.ruleset_id {
        return Err(Error::Invalid(format!(
            "preset {} is made for ruleset '{}', but the league uses '{}' ({ruleset_version})",
            preset.id, preset.ruleset_id, version.ruleset_id
        )));
    }
    let (_, warnings) = preset::effective_docs(db, ruleset_version, preset.id.as_str())?;
    let commissioner = user::get(db, commissioner)?;
    let object: ObjectId = db.new_id()?;
    let mut ws = Workspace::begin(db, object.as_str())?;
    db.conn.execute(
        "INSERT INTO league (slug, name, ruleset_version_id, object_id, preset_version_id) \
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![slug, name, ruleset_version, object, preset.id],
    )?;
    let id = db.conn.last_insert_rowid();
    db.conn.execute(
        "INSERT INTO league_member (league_id, user_id, role) VALUES (?1, ?2, 'commissioner')",
        params![id, commissioner.id],
    )?;
    league_object(
        &mut ws,
        actor,
        object,
        slug,
        name,
        ruleset_version,
        preset.id.as_str(),
    )?;
    for w in warnings {
        ws.warn(w)?;
    }
    ws.commit(EventKind::LeagueNew, actor, None, json!([]))?;
    find_unchecked(db, slug)?.ok_or_else(|| Error::NotFound(format!("league '{slug}'")))
}

fn league_object(
    ws: &mut Workspace<'_>,
    actor: &Actor,
    object: ObjectId,
    slug: &str,
    name: &str,
    ruleset_version: &str,
    preset_version: &str,
) -> Result<()> {
    ws.action(
        ActionVerb::New,
        Some(object.as_str()),
        "",
        slug,
        json!({ "ruleset_version": ruleset_version, "preset_version": preset_version }),
        owner_user(actor)?,
    );
    ws.summarize(format!(
        "league {slug} · ruleset {ruleset_version} · preset {preset_version}"
    ))?;
    ws.create_with_id(
        "league",
        object,
        json!({
            "slug": slug,
            "name": name,
            "ruleset_version": ruleset_version,
            "preset_version": preset_version,
        }),
    )?;
    Ok(())
}

/// Give every league created before events existed its league object (run on open).
pub(crate) fn backfill(db: &Db) -> Result<()> {
    let missing: Vec<League> = {
        let mut stmt = db.conn.prepare(&format!(
            "{LEAGUE_SELECT} WHERE object_id IS NULL ORDER BY id"
        ))?;
        stmt.query_map([], league_from_row)?
            .collect::<rusqlite::Result<_>>()?
    };
    if missing.is_empty() {
        return Ok(());
    }
    let Some(admin) = user::site_admin(db)? else {
        return Ok(());
    };
    let actor = Actor::site_admin(admin);
    for league in missing {
        let ruleset_id = ruleset::version(db, league.ruleset_version_id.as_str())?.ruleset_id;
        let Ok(preset) = preset::standard(db, ruleset_id.as_str()) else {
            continue;
        };
        let object: ObjectId = db.new_id()?;
        let mut ws = Workspace::begin(db, object.as_str())?;
        db.conn.execute(
            "UPDATE league SET object_id = ?1, preset_version_id = ?2 WHERE id = ?3",
            params![object, preset.id, league.id],
        )?;
        league_object(
            &mut ws,
            &actor,
            object,
            league.slug.as_str(),
            &league.name,
            league.ruleset_version_id.as_str(),
            preset.id.as_str(),
        )?;
        ws.commit(EventKind::LeagueBackfill, &actor, None, json!([]))?;
    }
    Ok(())
}

/// The ruleset and preset versions in force in a league at a position (default: now).
pub fn versions_at(
    db: &Db,
    league: &League,
    seq: Option<i64>,
) -> Result<(RulesetVersionId, PresetVersionId)> {
    let chain = league.chain()?;
    let state = match seq {
        None => crate::event::current_state(db, chain)?,
        Some(seq) => crate::event::states_at(db, chain, seq)?
            .remove(chain)
            .ok_or_else(|| Error::Invalid(format!("league '{}' did not exist yet", league.slug)))?,
    };
    let get = |k: &str| {
        state
            .get(k)
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| Error::Invalid(format!("league '{}' has no {k}", league.slug)))
    };
    Ok((
        get("ruleset_version")?.into(),
        get("preset_version")?.into(),
    ))
}

fn find_unchecked(db: &Db, slug: &str) -> Result<Option<League>> {
    Ok(db
        .conn
        .query_row(
            &format!("{LEAGUE_SELECT} WHERE slug = ?1"),
            [slug],
            league_from_row,
        )
        .optional()?
        .map(|l| in_force(db, l)))
}

/// A league by slug, if present, checked with [`verify`] before it is returned: this and
/// [`get`] are how a client opens a league.
pub fn find(db: &Db, slug: &str) -> Result<Option<League>> {
    let found = find_unchecked(db, slug)?;
    if let Some(l) = &found {
        verify(db, l)?;
    }
    Ok(found)
}

/// A league by slug, checked with [`verify`].
pub fn get(db: &Db, slug: &str) -> Result<League> {
    find(db, slug)?.ok_or_else(|| Error::NotFound(format!("league '{slug}'")))
}

/// The integrity check every opening of a league runs (EVENT-014): the league's and the site's
/// hash chains, and the content of every ruleset and preset version the league has been on,
/// since its history refers to their values.
pub fn verify(db: &Db, league: &League) -> Result<()> {
    let chain = league.chain()?;
    crate::event::check_chain(db, chain)?;
    crate::event::check_chain(db, crate::event::SITE_CHAIN)?;
    let mut rulesets = std::collections::BTreeSet::new();
    let mut presets = std::collections::BTreeSet::new();
    rulesets.insert(league.ruleset_version_id.clone());
    presets.extend(league.preset_version_id.clone());
    let mut stmt = db
        .conn
        .prepare("SELECT field, value FROM change WHERE object_id = ?1")?;
    let rows = stmt
        .query_map([chain], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (field, value) in rows {
        let v: serde_json::Value = serde_json::from_str(&value)?;
        let (r, p) = match field.as_str() {
            "" => (
                v.get("ruleset_version").cloned(),
                v.get("preset_version").cloned(),
            ),
            "ruleset_version" => (Some(v), None),
            "preset_version" => (None, Some(v)),
            _ => continue,
        };
        rulesets.extend(r.and_then(|x| x.as_str().map(RulesetVersionId::from)));
        presets.extend(p.and_then(|x| x.as_str().map(PresetVersionId::from)));
    }
    for r in &rulesets {
        ruleset::verify_version(db, r.as_str())?;
    }
    for p in &presets {
        preset::verify_version(db, p.as_str())?;
    }
    Ok(())
}

/// Who acts when a client names no one: the league's commissioner inside a league, the site
/// admin outside one. `role` must be one the user holds (see [`actor`]). `None`: the site has
/// no users yet.
pub fn resolve_actor(
    db: &Db,
    league: Option<&League>,
    as_user: Option<&str>,
    role: Option<Role>,
) -> Result<Option<Actor>> {
    match league {
        Some(league) => {
            let (user, role) = match as_user {
                Some(handle) => (user::get(db, handle)?, role),
                None => {
                    let commissioner = members(db, league.id)?
                        .into_iter()
                        .find(|m| m.role == Role::Commissioner)
                        .ok_or_else(|| {
                            Error::Invalid(format!("league {} has no commissioner", league.slug))
                        })?;
                    (commissioner.user, role.or(Some(Role::Commissioner)))
                }
            };
            Ok(Some(actor(db, league, user, role)?))
        }
        None => {
            let user = match as_user {
                Some(handle) => user::get(db, handle)?,
                None => match user::site_admin(db)? {
                    Some(admin) => admin,
                    None => return Ok(None),
                },
            };
            refuse_system(&user)?;
            let site = Actor::site_user(user);
            match role {
                None => Ok(Some(site)),
                Some(r) if r == site.role || r == Role::Observer => {
                    Ok(Some(Actor { role: r, ..site }))
                }
                Some(Role::SiteAdmin) => Err(Error::PermissionDenied(format!(
                    "{} is not a site admin",
                    site.user.handle
                ))),
                Some(r) => Err(Error::Invalid(format!(
                    "the {r} role only exists inside a league; add -L <league>"
                ))),
            }
        }
    }
}

/// The warnings recorded when the league was created (e.g. about its preset).
/// The acting user after a membership change: their current role kept if they still hold it,
/// else their remaining role in the league; `None` once they hold no role there.
pub fn refresh_actor(db: &Db, league: &League, actor: &Actor) -> Result<Option<Actor>> {
    if actor.role == Role::SiteAdmin {
        return Ok(Some(actor.clone()));
    }
    let user = crate::user::get(db, actor.user.handle.as_str())?;
    Ok(self::actor(db, league, user.clone(), Some(actor.role))
        .or_else(|_| self::actor(db, league, user, None))
        .ok())
}

pub fn creation_warnings(db: &Db, league: &League) -> Result<Vec<String>> {
    Ok(crate::event::chain_events(db, league.chain()?)?
        .first()
        .map(|e| e.warnings().cloned().collect())
        .unwrap_or_default())
}

/// Every league with its commissioners and member count.
pub fn list(db: &Db) -> Result<Vec<LeagueSummary>> {
    let mut stmt = db.conn.prepare(&format!("{LEAGUE_SELECT} ORDER BY slug"))?;
    let leagues = stmt
        .query_map([], league_from_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    leagues
        .into_iter()
        .map(|league| in_force(db, league))
        .map(|league| {
            let members = members(db, league.id)?;
            let commissioners = members
                .iter()
                .filter(|m| m.role == Role::Commissioner)
                .map(|m| m.user.handle.clone())
                .collect();
            let mut users: Vec<UserId> = members.iter().map(|m| m.user.id).collect();
            users.dedup();
            Ok(LeagueSummary {
                league,
                commissioners,
                member_count: users.len(),
            })
        })
        .collect()
}

/// Members of a league, commissioners first, then by handle.
pub fn members(db: &Db, league_id: LeagueId) -> Result<Vec<Member>> {
    let mut stmt = db.conn.prepare(
        "SELECT m.user_id, m.role, m.added_at FROM league_member m JOIN app_user u ON u.id = m.user_id \
         WHERE m.league_id = ?1 ORDER BY u.handle, m.role DESC",
    )?;
    let rows = stmt
        .query_map([league_id], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut out = Vec::new();
    for (user_id, role, added_at) in rows {
        out.push(Member {
            user: user::get_by_id(db, user_id)?,
            role: role_from_db(&role),
            added_at,
        });
    }
    out.sort_by(|a, b| (a.role, &a.user.handle).cmp(&(b.role, &b.user.handle)));
    Ok(out)
}

/// The league roles a user holds, commissioner first.
pub fn roles_of(db: &Db, league_id: LeagueId, user_id: UserId) -> Result<Vec<Role>> {
    let mut stmt = db
        .conn
        .prepare("SELECT role FROM league_member WHERE league_id = ?1 AND user_id = ?2")?;
    let mut roles: Vec<Role> = stmt
        .query_map(params![league_id, user_id], |r| r.get::<_, String>(0))?
        .map(|r| r.map(|s| role_from_db(&s)))
        .collect::<rusqlite::Result<_>>()?;
    roles.sort();
    Ok(roles)
}

/// Every (league slug, role) a user holds, across the site.
pub fn memberships_of(db: &Db, user_id: UserId) -> Result<Vec<(LeagueSlug, Role)>> {
    let mut stmt = db.conn.prepare(
        "SELECT l.slug, m.role FROM league_member m JOIN league l ON l.id = m.league_id \
         WHERE m.user_id = ?1 ORDER BY l.slug, m.role DESC",
    )?;
    Ok(stmt
        .query_map([user_id], |r| {
            Ok((
                r.get::<_, LeagueSlug>(0)?,
                role_from_db(&r.get::<_, String>(1)?),
            ))
        })?
        .collect::<rusqlite::Result<_>>()?)
}

/// Resolve the actor for `user` inside `league`.
///
/// With `requested`, the user must hold that role (site admin: be one; observer: always).
/// Without it: no league role means observer, one role means that role, and both roles
/// default to coach, so commissioner powers are always asked for explicitly.
pub fn actor(db: &Db, league: &League, user: User, requested: Option<Role>) -> Result<Actor> {
    refuse_system(&user)?;
    let held = roles_of(db, league.id, user.id)?;
    let role = match requested {
        Some(Role::Observer) => Role::Observer,
        Some(Role::SiteAdmin) if user.is_site_admin => Role::SiteAdmin,
        Some(Role::SiteAdmin) => {
            return Err(Error::PermissionDenied(format!(
                "{} is not a site admin",
                user.handle
            )));
        }
        Some(role) if held.contains(&role) => role,
        Some(role) => {
            return Err(Error::PermissionDenied(format!(
                "{} does not hold the {role} role in {}",
                user.handle, league.slug
            )));
        }
        None => match held.as_slice() {
            [] => Role::Observer,
            [only] => *only,
            _ => Role::Coach,
        },
    };
    Ok(Actor {
        user,
        role,
        league_id: Some(league.id),
    })
}

/// The server's account is never acted as, and never a member.
fn refuse_system(user: &User) -> Result<()> {
    if user.is_system {
        return Err(Error::PermissionDenied(format!(
            "{} is the server's own account; nobody acts as it",
            user.handle
        )));
    }
    Ok(())
}

/// Add an existing site user to the league in `role`. Commissioner only.
pub fn add_member(
    db: &Db,
    actor: &Actor,
    league: &League,
    handle: &str,
    role: Role,
) -> Result<Member> {
    actor.require_commissioner_of(league.id, "adding members")?;
    let db_role = role_to_db(role)?;
    let user = user::get(db, handle)?;
    if roles_of(db, league.id, user.id)?.contains(&role) {
        return Err(Error::Conflict(format!(
            "{handle} is already a {role} in {}",
            league.slug
        )));
    }
    db.conn.execute(
        "INSERT INTO league_member (league_id, user_id, role) VALUES (?1, ?2, ?3)",
        params![league.id, user.id, db_role],
    )?;
    members(db, league.id)?
        .into_iter()
        .find(|m| m.user.id == user.id && m.role == role)
        .ok_or_else(|| Error::NotFound("new membership".into()))
}

/// Remove a user's role from the league, or every role when `role` is `None`. Commissioner
/// only. The last commissioner cannot be removed.
pub fn remove_member(
    db: &Db,
    actor: &Actor,
    league: &League,
    handle: &str,
    role: Option<Role>,
) -> Result<Vec<Role>> {
    actor.require_commissioner_of(league.id, "removing members")?;
    let user = user::get(db, handle)?;
    let held = roles_of(db, league.id, user.id)?;
    let removing: Vec<Role> = match role {
        Some(r) if held.contains(&r) => vec![r],
        Some(r) => {
            return Err(Error::NotFound(format!(
                "{handle} as {r} in {}",
                league.slug
            )));
        }
        None if held.is_empty() => {
            return Err(Error::NotFound(format!(
                "{handle} as a member of {}",
                league.slug
            )));
        }
        None => held,
    };
    if removing.contains(&Role::Commissioner) {
        let commissioners = members(db, league.id)?
            .iter()
            .filter(|m| m.role == Role::Commissioner)
            .count();
        if commissioners <= 1 {
            return Err(Error::Conflict(format!(
                "{handle} is the last commissioner of {}; add another commissioner first",
                league.slug
            )));
        }
    }
    let tx = db.conn.unchecked_transaction()?;
    for r in &removing {
        tx.execute(
            "DELETE FROM league_member WHERE league_id = ?1 AND user_id = ?2 AND role = ?3",
            params![league.id, user.id, role_to_db(*r)?],
        )?;
    }
    tx.commit()?;
    Ok(removing)
}
