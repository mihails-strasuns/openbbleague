//! Who is acting: a user plus exactly one active role.
//!
//! A user can hold several roles (commissioner of one league, coach in another, both in a
//! third) but always acts in one of them at a time. Permission checks look only at the active
//! role, so a commissioner acting as coach cannot do commissioner things. That keeps a coach's
//! normal changes apart from the same person's commissioner overrides.

use crate::user::User;
use crate::{Error, LeagueId, Result};

/// The role a user is acting in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Role {
    /// Site-wide administration: creating accounts and leagues.
    SiteAdmin,
    /// League authority: membership, settings, rule overrides.
    Commissioner,
    /// Manages their own team(s) in a league.
    Coach,
    /// No role: read-only.
    Observer,
    /// The server itself, rolling dice away from the table . Never taken by a person.
    Server,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::SiteAdmin => "site admin",
            Role::Commissioner => "commissioner",
            Role::Coach => "coach",
            Role::Observer => "observer",
            Role::Server => "server",
        }
    }

    /// A role as stored with an event (`as_str`), the server's included.
    pub fn from_stored(s: &str) -> Option<Self> {
        [
            Role::SiteAdmin,
            Role::Commissioner,
            Role::Coach,
            Role::Observer,
            Role::Server,
        ]
        .into_iter()
        .find(|r| r.as_str() == s)
    }

    /// Parse a role name as typed by a user.
    pub fn parse(s: &str) -> Result<Self> {
        match s.to_ascii_lowercase().replace(['-', '_'], " ").as_str() {
            "site admin" | "admin" => Ok(Role::SiteAdmin),
            "commissioner" => Ok(Role::Commissioner),
            "coach" => Ok(Role::Coach),
            "observer" | "none" => Ok(Role::Observer),
            other => Err(Error::Invalid(format!(
                "unknown role '{other}' (expected commissioner, coach, admin or observer)"
            ))),
        }
    }
}

impl serde::Serialize for Role {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

impl rusqlite::ToSql for Role {
    fn to_sql(&self, a: rusqlite::types::Assign) -> rusqlite::Result<()> {
        self.as_str().to_sql(a)
    }
}

impl rusqlite::types::FromSql for Role {
    fn column_result(v: rusqlite::types::ValueRef<'_>) -> rusqlite::types::FromSqlResult<Self> {
        let s = String::column_result(v)?;
        Role::from_stored(&s).ok_or_else(|| {
            rusqlite::types::FromSqlError::Other(format!("unknown role '{s}'").into())
        })
    }
}

impl std::fmt::Display for Role {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A user acting in one role, optionally inside one league.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Actor {
    pub user: User,
    pub role: Role,
    /// The league the role applies to; `None` outside any league.
    pub league_id: Option<LeagueId>,
}

impl Actor {
    /// A site admin acting as such, outside any league.
    pub fn site_admin(user: User) -> Self {
        let role = if user.is_site_admin {
            Role::SiteAdmin
        } else {
            Role::Observer
        };
        Actor {
            user,
            role,
            league_id: None,
        }
    }

    /// The server account acting in a league's procedures.
    pub fn server(user: User, league_id: Option<LeagueId>) -> Self {
        Actor {
            user,
            role: Role::Server,
            league_id,
        }
    }

    /// Any user outside a league: site admin if they are one, observer otherwise.
    pub fn site_user(user: User) -> Self {
        Self::site_admin(user)
    }

    /// Fail unless acting in `role`. `what` names the attempted action for the message.
    pub fn require(&self, role: Role, what: &str) -> Result<()> {
        if self.role == role {
            return Ok(());
        }
        let hint = match role {
            Role::Commissioner => " (switch with `role commissioner` if you hold it)",
            _ => "",
        };
        Err(Error::PermissionDenied(format!(
            "{what} needs the {role} role; {} is acting as {}{hint}",
            self.user.handle, self.role
        )))
    }

    /// Fail unless acting as commissioner of `league_id`.
    pub fn require_commissioner_of(&self, league_id: LeagueId, what: &str) -> Result<()> {
        self.require(Role::Commissioner, what)?;
        if self.league_id == Some(league_id) {
            Ok(())
        } else {
            Err(Error::PermissionDenied(format!(
                "{what} needs the commissioner role in this league"
            )))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Role;

    #[test]
    fn typed_roles_ignore_case_and_separators() {
        for (typed, role) in [
            ("commissioner", Role::Commissioner),
            ("Coach", Role::Coach),
            ("admin", Role::SiteAdmin),
            ("site-admin", Role::SiteAdmin),
            ("SITE_ADMIN", Role::SiteAdmin),
            ("observer", Role::Observer),
            ("none", Role::Observer),
        ] {
            assert_eq!(Role::parse(typed).unwrap(), role, "{typed}");
        }
        // The server is no role a person can take.
        for bad in ["server", "wizard", ""] {
            assert!(Role::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn stored_roles_round_trip() {
        for role in [
            Role::SiteAdmin,
            Role::Commissioner,
            Role::Coach,
            Role::Observer,
            Role::Server,
        ] {
            assert_eq!(Role::from_stored(role.as_str()), Some(role));
        }
        assert_eq!(Role::from_stored("Coach"), None);
    }
}
