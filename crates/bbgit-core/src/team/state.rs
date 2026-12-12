//! Typed read access to the stored state of players and teams.
//!
//! An object's state is generic JSON in the event store. The fields a player's or a team's state
//! holds are named here, once: code elsewhere reads them through [`PlayerState`] and
//! [`TeamState`] rather than by indexing the JSON. Ids are returned as `&str` because they key
//! rule lookups; quantities and closed sets of words come back typed.

use serde_json::Value;

use crate::{Money, PlayerStatus, Spp, TeamPhase};

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}

fn int(v: &Value) -> i64 {
    v.as_i64().unwrap_or(0)
}

fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

/// A player's stored state.
#[derive(Clone, Copy, Debug)]
pub struct PlayerState<'a>(&'a Value);

impl<'a> PlayerState<'a> {
    pub fn of(state: &'a Value) -> Self {
        PlayerState(state)
    }

    pub fn raw(self) -> &'a Value {
        self.0
    }

    pub fn name(self) -> &'a str {
        text(&self.0["name"])
    }

    pub fn number(self) -> i64 {
        int(&self.0["number"])
    }

    /// The number, or `None` when the sheet has none.
    pub fn number_opt(self) -> Option<i64> {
        self.0["number"].as_i64()
    }

    /// The status; a sheet without a valid one counts as void (never hired).
    pub fn status(self) -> PlayerStatus {
        PlayerStatus::of(&self.0["status"]).unwrap_or(PlayerStatus::Void)
    }

    pub fn is_active(self) -> bool {
        self.status() == PlayerStatus::Active
    }

    /// The team object the player belongs to.
    pub fn team(self) -> &'a str {
        text(&self.0["team"])
    }

    pub fn roster(self) -> &'a str {
        text(&self.0["roster"])
    }

    pub fn positional(self) -> &'a str {
        text(&self.0["positional"])
    }

    pub fn spp(self) -> Spp {
        Spp(int(&self.0["spp"]))
    }

    pub fn advancements(self) -> &'a [Value] {
        list(&self.0["advancements"])
    }

    pub fn injuries(self) -> &'a [Value] {
        list(&self.0["injuries"])
    }

    pub fn grants(self) -> &'a [Value] {
        list(&self.0["grants"])
    }

    /// Whether the injury with this element id has been recovered from by missing a match.
    pub fn recovered(self, injury: &str) -> bool {
        !self.0["recovered"][injury].is_null()
    }
}

/// A team's stored state.
#[derive(Clone, Copy, Debug)]
pub struct TeamState<'a>(&'a Value);

impl<'a> TeamState<'a> {
    pub fn of(state: &'a Value) -> Self {
        TeamState(state)
    }

    pub fn raw(self) -> &'a Value {
        self.0
    }

    pub fn name(self) -> &'a str {
        text(&self.0["name"])
    }

    /// Whether a correction undid the team's creation.
    pub fn is_void(self) -> bool {
        self.0["status"] == PlayerStatus::Void
    }

    pub fn roster(self) -> &'a str {
        text(&self.0["roster"])
    }

    /// The coach's user object.
    pub fn coach(self) -> &'a str {
        text(&self.0["coach"])
    }

    /// The phase; a sheet without a valid one is still in its draft.
    pub fn phase(self) -> TeamPhase {
        TeamPhase::of(&self.0["phase"]).unwrap_or(TeamPhase::Draft)
    }

    pub fn treasury(self) -> Money {
        Money::gp(int(&self.0["treasury"]))
    }

    pub fn rerolls(self) -> i64 {
        int(&self.0["rerolls"])
    }

    /// Re-rolls bought after the draft, at the mid-league price.
    pub fn rerolls_mid_league(self) -> i64 {
        int(&self.0["rerolls_mid_league"])
    }

    pub fn fans(self) -> i64 {
        int(&self.0["fans"])
    }

    /// How many of a sideline staff member the team has.
    pub fn staff(self, id: &str) -> i64 {
        int(&self.0["staff"][id])
    }

    /// Every staff member hired, by id: how many of each.
    pub fn staff_all(self) -> Vec<(String, i64)> {
        self.0["staff"]
            .as_object()
            .map(|m| m.iter().map(|(k, v)| (k.clone(), int(v))).collect())
            .unwrap_or_default()
    }

    /// The match whose post-game the team is in (empty outside a post-game).
    pub fn postgame_match(self) -> &'a str {
        text(&self.0["match"])
    }

    /// The roster choice made at the draft, if the roster asks for one.
    pub fn choice(self) -> Option<&'a str> {
        self.0["choice"].as_str()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn missing_fields_read_as_defaults() {
        let empty = json!({});
        let p = PlayerState::of(&empty);
        assert_eq!((p.name(), p.number(), p.spp()), ("", 0, Spp(0)));
        assert_eq!(p.status(), PlayerStatus::Void);
        assert!(p.advancements().is_empty());
        let t = TeamState::of(&empty);
        assert_eq!(
            (t.phase(), t.treasury(), t.staff("apothecary")),
            (TeamPhase::Draft, Money::ZERO, 0)
        );
    }

    #[test]
    fn fields_read_typed() {
        let s = json!({ "status": "dead", "spp": 7, "number": 3 });
        let p = PlayerState::of(&s);
        assert_eq!(
            (p.status(), p.spp(), p.number_opt()),
            (PlayerStatus::Dead, Spp(7), Some(3))
        );
        let t = json!({ "phase": "postgame", "treasury": 45000, "staff": { "apothecary": 1 } });
        let t = TeamState::of(&t);
        assert_eq!(
            (t.phase(), t.treasury()),
            (TeamPhase::Postgame, Money::k(45))
        );
        assert_eq!(t.staff_all(), [("apothecary".to_owned(), 1)]);
    }
}
