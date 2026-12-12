//! bbgit core: the data model and its SQLite storage.
//!
//! This crate does no terminal I/O. Every client, including the `bbgit` CLI, goes through its
//! public API (G5).

pub mod actor;
pub mod db;
pub mod dice;
pub mod error;
pub mod event;
pub mod id;
pub mod league;
pub mod matches;
pub mod merge;
pub mod preset;
pub mod ruleset;
pub mod team;
pub mod types;
pub mod user;
pub mod words;

pub use actor::{Actor, Role};
pub use db::Db;
pub use error::{Error, Result};
pub use types::{
    ActionVerb, ChainId, EventId, EventKind, Handle, LeagueId, LeagueSlug, Money, ObjectId,
    PlayerStatus, PositionalId, PresetId, PresetVersionId, RosterId, RulesetId, RulesetVersionId,
    SkillId, Spp, TeamPhase, UserId,
};
