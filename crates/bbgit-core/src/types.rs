//! Typed identifiers and quantities of the data model.
//!
//! Each meaningful value has its own type, so an event id cannot be passed where a player's
//! object id is expected, and gold cannot be added to SPP. Every type here serializes exactly as
//! the raw value it wraps (`#[serde(transparent)]`), so stored JSON and event hashes do not
//! depend on them.
//!
//! The line between raw and typed: what a person types for the library to resolve (a handle, a
//! league slug, a team path, a match spec) is `&str` input; what the library stores or returns as
//! the identity of a thing or as a quantity has one of these types.

use std::fmt;
use std::ops::{Add, AddAssign, Neg, Sub, SubAssign};

use rusqlite::ToSql;
use rusqlite::types::{Assign, FromSql, FromSqlError, FromSqlResult, ValueRef};
use serde::{Deserialize, Serialize};

use crate::{Error, Result};

/// A text identifier: the newtype, its conversions and its SQLite mapping.
macro_rules! text_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            pub fn new(s: impl Into<String>) -> Self {
                $name(s.into())
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }

            pub fn into_string(self) -> String {
                self.0
            }

            /// The short prefix people see and type.
            pub fn short(&self) -> &str {
                crate::id::short(&self.0)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }

        impl std::borrow::Borrow<str> for $name {
            fn borrow(&self) -> &str {
                &self.0
            }
        }

        impl From<&str> for $name {
            fn from(s: &str) -> Self {
                $name(s.to_owned())
            }
        }

        impl From<String> for $name {
            fn from(s: String) -> Self {
                $name(s)
            }
        }

        impl PartialEq<str> for $name {
            fn eq(&self, other: &str) -> bool {
                self.0 == other
            }
        }

        impl PartialEq<&str> for $name {
            fn eq(&self, other: &&str) -> bool {
                self.0 == *other
            }
        }

        /// Read access to the text. The other direction, text into an id, stays explicit.
        impl std::ops::Deref for $name {
            type Target = str;
            fn deref(&self) -> &str {
                &self.0
            }
        }

        impl PartialEq<String> for $name {
            fn eq(&self, other: &String) -> bool {
                self.0 == *other
            }
        }

        impl PartialEq<$name> for String {
            fn eq(&self, other: &$name) -> bool {
                *self == other.0
            }
        }

        impl PartialEq<$name> for str {
            fn eq(&self, other: &$name) -> bool {
                self == other.0
            }
        }

        impl PartialEq<$name> for &str {
            fn eq(&self, other: &$name) -> bool {
                *self == other.0
            }
        }

        impl ToSql for $name {
            fn to_sql(&self, a: Assign) -> rusqlite::Result<()> {
                self.0.to_sql(a)
            }
        }

        impl FromSql for $name {
            fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
                String::column_result(value).map($name)
            }
        }

        impl From<$name> for serde_json::Value {
            fn from(v: $name) -> Self {
                serde_json::Value::String(v.0)
            }
        }
    };
}

/// An integer row id: the newtype and its SQLite mapping.
macro_rules! row_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(
            Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name(pub i64);

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(f)
            }
        }

        impl ToSql for $name {
            fn to_sql(&self, a: Assign) -> rusqlite::Result<()> {
                self.0.to_sql(a)
            }
        }

        impl FromSql for $name {
            fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
                i64::column_result(value).map($name)
            }
        }
    };
}

text_id!(
    /// The id of a stored object: a team, a player, a user's or a league's object.
    ObjectId
);
text_id!(
    /// The id of a stored event.
    EventId
);
text_id!(
    /// The chain an event belongs to: a league's chain or the site chain.
    ChainId
);
text_id!(
    /// A user's handle, as people type it.
    Handle
);
text_id!(
    /// A league's slug, as people type it.
    LeagueSlug
);
text_id!(
    /// A ruleset, e.g. `bb2025`.
    RulesetId
);
text_id!(
    /// One immutable version of a ruleset, e.g. `bb2025_base`.
    RulesetVersionId
);
text_id!(
    /// A league rules preset, e.g. `bb2025-standard`.
    PresetId
);
text_id!(
    /// One immutable version of a preset, e.g. `bb2025-standard@1`.
    PresetVersionId
);
text_id!(
    /// A team roster in the ruleset data, e.g. `bretonnian`.
    RosterId
);
text_id!(
    /// A positional of a roster in the ruleset data, e.g. `grail_knight`.
    PositionalId
);
text_id!(
    /// A skill or trait in the ruleset data, e.g. `block`.
    SkillId
);

row_id!(
    /// A user account's row id.
    UserId
);
row_id!(
    /// A league's row id.
    LeagueId
);

/// An amount of gold pieces. Shown in thousands when it is a whole number of them (`95k`,
/// `1,000k`), in gold otherwise (`1,500`); typed as gold (`95000`) or thousands (`95k`).
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct Money(i64);

impl Money {
    pub const ZERO: Money = Money(0);

    /// An amount in gold pieces.
    pub const fn gp(gp: i64) -> Self {
        Money(gp)
    }

    /// An amount in thousands of gold pieces: `Money::k(95)` is 95,000.
    pub const fn k(thousands: i64) -> Self {
        Money(thousands * 1000)
    }

    /// The amount in gold pieces.
    pub const fn as_gp(self) -> i64 {
        self.0
    }

    pub fn abs(self) -> Self {
        Money(self.0.saturating_abs())
    }

    /// `n` of something at this price each.
    pub const fn times(self, n: i64) -> Self {
        Money(self.0.saturating_mul(n))
    }

    pub const fn is_negative(self) -> bool {
        self.0 < 0
    }

    /// The amount with an explicit sign when it is not negative: `+60k`, `-100k`.
    pub fn signed(self) -> String {
        if self.0 >= 0 {
            format!("+{self}")
        } else {
            self.to_string()
        }
    }

    /// Parse gold (`10000`) or thousands (`10k`). Amounts are never negative; the verb says
    /// which way they go.
    pub fn parse(s: &str) -> Result<Self> {
        let bad = || {
            Error::Invalid(format!(
                "'{s}' is not an amount of money (use 10000 or 10k)"
            ))
        };
        let (digits, mult) = match s.strip_suffix('k') {
            Some(d) => (d, 1000),
            None => (s, 1),
        };
        if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
            return Err(bad());
        }
        digits
            .parse::<i64>()
            .ok()
            .and_then(|n| n.checked_mul(mult))
            .map(Money)
            .ok_or_else(bad)
    }
}

impl fmt::Display for Money {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sign = if self.0 < 0 { "-" } else { "" };
        let abs = self.0.unsigned_abs();
        let group = |n: u64| {
            let s = n.to_string();
            let mut out = String::new();
            for (i, c) in s.chars().enumerate() {
                if i > 0 && (s.len() - i).is_multiple_of(3) {
                    out.push(',');
                }
                out.push(c);
            }
            out
        };
        if abs.is_multiple_of(1000) {
            write!(f, "{sign}{}k", group(abs / 1000))
        } else {
            write!(f, "{sign}{}", group(abs))
        }
    }
}

impl Add for Money {
    type Output = Money;
    fn add(self, o: Money) -> Money {
        Money(self.0.saturating_add(o.0))
    }
}

impl Sub for Money {
    type Output = Money;
    fn sub(self, o: Money) -> Money {
        Money(self.0.saturating_sub(o.0))
    }
}

impl AddAssign for Money {
    fn add_assign(&mut self, o: Money) {
        *self = *self + o;
    }
}

impl SubAssign for Money {
    fn sub_assign(&mut self, o: Money) {
        *self = *self - o;
    }
}

impl Neg for Money {
    type Output = Money;
    fn neg(self) -> Money {
        Money(self.0.saturating_neg())
    }
}

impl std::iter::Sum for Money {
    fn sum<I: Iterator<Item = Money>>(iter: I) -> Money {
        iter.fold(Money::ZERO, |a, b| a + b)
    }
}

/// A closed set of stored words: an enum that serializes as its word, and parses from it.
macro_rules! word_enum {
    ($(#[$m:meta])* $name:ident { $($(#[$vm:meta])* $v:ident = $w:literal),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        pub enum $name {
            $($(#[$vm])* #[serde(rename = $w)] $v),+
        }

        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$v),+];

            pub const fn as_str(self) -> &'static str {
                match self {
                    $($name::$v => $w),+
                }
            }

            /// The value stored as `word`, if it is one.
            pub fn parse(word: &str) -> Option<Self> {
                match word {
                    $($w => Some($name::$v),)+
                    _ => None,
                }
            }

            /// The value stored in a JSON state field, if it holds one.
            pub fn of(v: &serde_json::Value) -> Option<Self> {
                v.as_str().and_then(Self::parse)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl From<$name> for serde_json::Value {
            fn from(v: $name) -> Self {
                serde_json::Value::String(v.as_str().to_owned())
            }
        }

        impl PartialEq<$name> for serde_json::Value {
            fn eq(&self, other: &$name) -> bool {
                self.as_str() == Some(other.as_str())
            }
        }

        impl ToSql for $name {
            fn to_sql(&self, a: Assign) -> rusqlite::Result<()> {
                self.as_str().to_sql(a)
            }
        }

        impl FromSql for $name {
            fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
                let word = value.as_str()?;
                $name::parse(word).ok_or_else(|| {
                    FromSqlError::Other(
                        format!("'{word}' is not a {}", stringify!($name)).into(),
                    )
                })
            }
        }
    };
}

word_enum!(
    /// Where a player stands on the team sheet.
    PlayerStatus {
        Active = "active",
        Fired = "fired",
        Dead = "dead",
        Retired = "retired",
        /// Undone by a correction: as if never hired.
        Void = "void",
    }
);

word_enum!(
    /// What an event records, as stored in its `type`.
    EventKind {
        UserNew = "user.new",
        UserSet = "user.set",
        /// A user object created for an account that predates user objects.
        UserBackfill = "user.backfill",
        LeagueNew = "league.new",
        /// A league object created for a league that predates league objects.
        LeagueBackfill = "league.backfill",
        /// A move to other ruleset or preset versions (G1).
        LeagueMerge = "league.merge",
        TeamNew = "team.new",
        TeamReady = "team.ready",
        /// A server roll away from the table (G4).
        TeamRoll = "team.roll",
        TeamBuy = "team.buy",
        TeamSell = "team.sell",
        TeamSet = "team.set",
        TeamAdd = "team.add",
        TeamSub = "team.sub",
        /// Several team-management actions as one event.
        TeamBatch = "team.batch",
        MatchResult = "match.result",
        MatchContest = "match.contest",
        /// The server's post-game rolls.
        MatchRolls = "match.rolls",
        EventCorrect = "event.correct",
    }
);

word_enum!(
    /// What one action of an event does, as stored in its `verb`.
    ActionVerb {
        New = "new",
        Buy = "buy",
        Sell = "sell",
        Set = "set",
        Add = "add",
        Sub = "sub",
        Ready = "ready",
        Roll = "roll",
        Result = "result",
        Spp = "spp",
        Casualty = "casualty",
        Mvp = "mvp",
        Fans = "fans",
        Winnings = "winnings",
        ExpensiveMistakes = "expensive_mistakes",
        Recover = "recover",
        Contest = "contest",
        Correct = "correct",
        Merge = "merge",
        /// A merge's change to one object's values (G1).
        Revalue = "revalue",
    }
);

word_enum!(
    /// Where a team is in its league life: being drafted, ready to play, or between a match and
    /// its post-game sequence's end.
    TeamPhase {
        Draft = "draft",
        Ready = "ready",
        Postgame = "postgame",
    }
);

/// Star Player Points.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct Spp(pub i64);

impl fmt::Display for Spp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl Add for Spp {
    type Output = Spp;
    fn add(self, o: Spp) -> Spp {
        Spp(self.0.saturating_add(o.0))
    }
}

impl Sub for Spp {
    type Output = Spp;
    fn sub(self, o: Spp) -> Spp {
        Spp(self.0.saturating_sub(o.0))
    }
}

impl std::iter::Sum for Spp {
    fn sum<I: Iterator<Item = Spp>>(iter: I) -> Spp {
        Spp(iter.map(|s| s.0).sum())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn money_shows_in_thousands() {
        assert_eq!(Money::k(95).to_string(), "95k");
        assert_eq!(Money::k(1_000).to_string(), "1,000k");
        assert_eq!(Money::gp(1_500).to_string(), "1,500");
        assert_eq!(Money::ZERO.to_string(), "0k");
        assert_eq!(Money::k(-20).to_string(), "-20k");
        assert_eq!(Money::k(60).signed(), "+60k");
        assert_eq!(Money::ZERO.signed(), "+0k");
        assert_eq!(Money::k(-100).signed(), "-100k");
    }

    #[test]
    fn money_parses_gold_or_thousands() {
        for (s, gp) in [("95k", 95_000), ("95000", 95_000), ("0", 0), ("0k", 0)] {
            assert_eq!(Money::parse(s).unwrap(), Money::gp(gp), "{s}");
        }
        for s in [
            "",
            "k",
            "abc",
            "1.5k",
            "-20k",
            "+5k",
            "95K",
            "9x",
            "99999999999999999999k",
        ] {
            assert!(Money::parse(s).is_err(), "{s}");
        }
    }

    #[test]
    fn words_round_trip() {
        for s in PlayerStatus::ALL {
            assert_eq!(PlayerStatus::parse(s.as_str()), Some(*s));
            assert_eq!(
                serde_json::to_value(s).unwrap(),
                serde_json::Value::from(*s)
            );
        }
        assert_eq!(
            TeamPhase::of(&serde_json::json!("postgame")),
            Some(TeamPhase::Postgame)
        );
        assert_eq!(TeamPhase::parse("Draft"), None);
    }

    #[test]
    fn money_saturates() {
        assert_eq!(Money::gp(i64::MAX) + Money::k(1), Money::gp(i64::MAX));
        assert_eq!(Money::k(50).times(3), Money::k(150));
    }

    #[test]
    fn ids_serialize_as_their_text() {
        let id = ObjectId::new("abc");
        assert_eq!(serde_json::to_value(&id).unwrap(), serde_json::json!("abc"));
        assert_eq!(id, "abc");
        assert_eq!(
            serde_json::to_value(Money::k(5)).unwrap(),
            serde_json::json!(5000)
        );
    }
}
