//! Command-line grammar. [`Command`] serves one-shot calls; the shell adds [`ShellCommand`]'s
//! shell-only commands on top of it.

use std::path::PathBuf;

use clap::{Parser, Subcommand, ValueEnum};

#[derive(Parser, Debug)]
#[command(
    name = "bbgit",
    version,
    about = "Blood Bowl league manager (prototype)",
    long_about = "Blood Bowl league manager (prototype).\n\n\
        Run a command once, or open an interactive shell focused on a league with \
        `bbgit open <league>` (or just `bbgit -L <league>`)."
)]
pub struct Cli {
    /// SQLite database file.
    #[arg(long, global = true, env = "BBGIT_DB", default_value = "bbgit.db")]
    pub db: PathBuf,
    /// When to use colours.
    #[arg(long, global = true, value_enum, default_value_t = ColorChoice::Auto)]
    pub color: ColorChoice,
    /// League to focus on.
    #[arg(short = 'L', long, global = true)]
    pub league: Option<String>,
    /// Act as this site user (default: the league's commissioner, or the site admin).
    #[arg(long = "as", global = true, value_name = "HANDLE")]
    pub as_user: Option<String>,
    /// Active role: commissioner, coach, admin or observer.
    #[arg(long, global = true)]
    pub role: Option<String>,
    #[command(subcommand)]
    pub command: Option<Command>,
}

/// A line typed into the interactive shell.
#[derive(Parser, Debug)]
#[command(
    name = "",
    no_binary_name = true,
    disable_version_flag = true,
    about = "Shell commands. Tab completes commands, flags and names; quote names with spaces."
)]
pub struct ShellLine {
    #[command(subcommand)]
    pub command: ShellCommand,
}

/// Everything the shell accepts: every one-shot command plus the shell-only ones.
#[derive(Subcommand, Debug)]
pub enum ShellCommand {
    #[command(flatten)]
    Common(Command),
    /// Act as another site user, optionally in a given role.
    As {
        handle: String,
        #[arg(value_name = "ROLE")]
        as_role: Option<String>,
    },
    /// Switch the active role of the current user.
    Role {
        #[arg(value_name = "ROLE")]
        new_role: String,
    },
    /// Leave the shell.
    #[command(alias = "quit")]
    Exit,
}

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorChoice {
    Auto,
    Always,
    Never,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Create the database, import rulesets and create the site admin.
    Init {
        /// Rulesets directory to import.
        #[arg(long, default_value = "data/rulesets")]
        rulesets: PathBuf,
        /// Handle of the site admin account.
        #[arg(long, default_value = "admin")]
        admin: String,
        /// Display name of the site admin.
        #[arg(long)]
        admin_name: Option<String>,
    },
    /// Browse, import and export rulesets.
    #[command(subcommand)]
    Ruleset(RulesetCmd),
    /// Site user accounts.
    #[command(subcommand)]
    User(UserCmd),
    /// Create and list leagues; without a subcommand, show the focused league.
    League {
        #[command(subcommand)]
        cmd: Option<LeagueCmd>,
    },
    /// Members of the focused league; without a subcommand, list them.
    Member {
        #[command(subcommand)]
        cmd: Option<MemberCmd>,
    },
    /// Teams of the focused league: buy, sell, set, add and sub act on paths like
    /// `Reavers.'Sir Gawain'.skills.dodge`.
    #[command(subcommand)]
    Team(TeamCmd),
    /// Matches of the focused league: results, signatures, the server's rolls.
    #[command(subcommand)]
    Match(MatchCmd),
    /// Event history of the focused league, corrections and verification.
    #[command(subcommand)]
    Event(EventCmd),
    /// League rule presets.
    #[command(subcommand)]
    Preset(PresetCmd),
    /// Show who you are acting as.
    Whoami,
    /// Open an interactive shell focused on a league (offers to create it if missing).
    Open { slug: String },
}

#[derive(Subcommand, Debug)]
pub enum RulesetCmd {
    /// Import rulesets from a directory.
    Import { dir: PathBuf },
    /// Export one version's documents into a directory.
    Export { version: String, dir: PathBuf },
    /// List ruleset versions.
    Versions,
    /// List teams (of the league's version unless -r is given).
    Teams {
        #[arg(short = 'r', long = "ruleset")]
        version: Option<String>,
    },
    /// Show one team's positionals.
    Team {
        id: String,
        #[arg(short = 'r', long = "ruleset")]
        version: Option<String>,
    },
    /// List skills, optionally of one category.
    Skills {
        #[arg(short, long)]
        category: Option<String>,
        #[arg(short = 'r', long = "ruleset")]
        version: Option<String>,
    },
    /// Show what differs between two versions.
    Diff { a: String, b: String },
}

#[derive(Subcommand, Debug)]
pub enum UserCmd {
    /// Create a site account (site admin only).
    New {
        handle: String,
        #[arg(long)]
        name: Option<String>,
    },
    /// List site users with their league roles.
    List,
    /// Change a user field through an event: `user set alice.name "Alice K."`.
    Set { path: String, value: String },
}

#[derive(Subcommand, Debug)]
pub enum LeagueCmd {
    /// Create a league (site admin only).
    New {
        slug: String,
        /// Ruleset version to pin (default: the newest).
        #[arg(long)]
        ruleset: Option<String>,
        /// Existing user who becomes the commissioner.
        #[arg(long)]
        commissioner: String,
        /// League rule preset, `ID` or `ID@VERSION` (default: the ruleset's standard preset).
        #[arg(long)]
        preset: Option<String>,
        #[arg(long)]
        name: Option<String>,
    },
    /// List leagues.
    List,
    /// Show the focused league.
    Info,
    /// Merge another ruleset version or preset into the league (commissioner only).
    ///
    /// `--mode retro` replays the league's history under the new rules and records the
    /// difference; `--mode forward` keeps every existing value and applies the new rules from
    /// now on.
    Merge {
        /// Ruleset version to move to (default: keep the one in force).
        version: Option<String>,
        /// Preset to move to, `ID` or `ID@VERSION` (default: the same preset in the new ruleset).
        #[arg(long)]
        preset: Option<String>,
        /// retro (retro-active) or forward (forward-only).
        #[arg(long)]
        mode: String,
        /// Show what the merge would record, and record nothing.
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        reason: Option<String>,
    },
}

#[derive(Subcommand, Debug)]
pub enum MemberCmd {
    /// List members and their roles.
    List,
    /// Add an existing site user (commissioner only). Role: coach (default) or commissioner.
    Add {
        handle: String,
        #[arg(value_name = "ROLE")]
        member_role: Option<String>,
    },
    /// Remove one of a member's roles, or all of them (commissioner only).
    Remove {
        handle: String,
        #[arg(value_name = "ROLE")]
        member_role: Option<String>,
    },
}

/// Flags shared by the path verbs.
#[derive(clap::Args, Debug, Clone, Default)]
pub struct VerbFlags {
    /// Why (required for commissioner overrides).
    #[arg(long)]
    pub reason: Option<String>,
}

#[derive(Subcommand, Debug, Clone)]
pub enum TeamCmd {
    /// Create a team: treasury = the draft budget, phase draft.
    New {
        name: String,
        /// Roster id, e.g. bretonnian (see `ruleset teams`).
        roster: String,
        /// The coach (a commissioner creates teams for a named coach member).
        #[arg(long)]
        coach: Option<String>,
        /// The roster's league or favoured-of choice, when it has one.
        #[arg(long)]
        choice: Option<String>,
    },
    /// List the league's teams.
    List {
        #[arg(long, value_name = "EVENT")]
        at: Option<String>,
    },
    /// Show a team or one node of it, with ids and derived values.
    Show {
        path: Option<String>,
        /// Show the state after this event.
        #[arg(long, value_name = "EVENT")]
        at: Option<String>,
    },
    /// Acquire at the price the rules set: hire.<positional> NAME, rerolls [N], staff.<id> [N],
    /// fans [N], <player>.skills.<skill>, <player>.<stat> --roll D8.
    Buy {
        path: String,
        /// A name for a hire, or a count.
        args: Vec<String>,
        /// Shirt number for a hire.
        #[arg(long)]
        number: Option<i64>,
        /// Advancement kind: chosen_primary, chosen_secondary, random_primary, characteristic.
        #[arg(long)]
        kind: Option<String>,
        /// Dice: D6,D6 for a random primary skill, D8 for a characteristic.
        #[arg(long)]
        roll: Option<String>,
        #[command(flatten)]
        flags: VerbFlags,
    },
    /// Give up a player, staff, re-rolls or fans; refunds follow the draft rules.
    Sell {
        path: String,
        count: Option<String>,
        #[command(flatten)]
        flags: VerbFlags,
    },
    /// Replace a value (coach: names and numbers; commissioner: any input, with --reason).
    Set {
        path: String,
        value: String,
        #[command(flatten)]
        flags: VerbFlags,
    },
    /// Commissioner: adjust a number by +N, or add a skill or injury.
    Add {
        path: String,
        n: Option<String>,
        /// Dice for injuries.casualty: D16[,D6].
        #[arg(long)]
        roll: Option<String>,
        #[command(flatten)]
        flags: VerbFlags,
    },
    /// Commissioner: adjust a number by -N, or remove a skill or injury.
    Sub {
        path: String,
        n: Option<String>,
        #[command(flatten)]
        flags: VerbFlags,
    },
    /// End the draft, or the post-game of the team's last match (the server then rolls
    /// expensive mistakes).
    Ready { team: Option<String> },
    /// Ask the server to roll for a player's next advancement; take it with `team buy`.
    Roll {
        /// The player, e.g. Reavers.'Sir Gawain'.
        path: String,
        /// characteristic or random_primary.
        kind: String,
        /// The primary skill category of a random_primary roll.
        #[arg(long)]
        category: Option<String>,
    },
    /// Record several team commands as ONE event, read from stdin one per line
    /// (e.g. `buy hire.grail_knight "Sir Gawain"`; `#` starts a comment).
    Batch {
        /// The event's reason (also given to commissioner overrides without their own).
        #[arg(long)]
        reason: Option<String>,
        /// Check and show the event without recording it.
        #[arg(long)]
        dry_run: bool,
    },
    /// Shell: open an event; following team commands queue as its actions.
    Begin {
        #[arg(long)]
        reason: Option<String>,
    },
    /// Shell: record the open event.
    Commit,
    /// Shell: drop the open event.
    Abort,
    /// Shell: show the open event's queued steps.
    Pending,
}

/// One line of `team batch`.
#[derive(Parser, Debug)]
#[command(name = "", no_binary_name = true)]
pub struct TeamLine {
    #[command(subcommand)]
    pub command: TeamCmd,
}

#[derive(Subcommand, Debug, Clone)]
pub enum MatchCmd {
    /// Record a result HOME vs AWAY, read from stdin: `score H A`, `fan_factor D3 D3`,
    /// `stalled TEAM`, `PLAYER EVENT`, `PLAYER casualty VICTIM --roll D16[,D6]`,
    /// `mvp TEAM NAME...` (`#` starts a comment). Pending until the other coach signs it.
    Submit { home: String, away: String },
    /// Sign a pending result (e:ID, @MATCH or last); the signature that completes it has the
    /// server roll dedicated fans and MVP.
    Sign {
        #[arg(default_value = "last")]
        result: String,
    },
    /// The other coach contests a pending result; the commissioner signs or corrects it.
    Contest {
        #[arg(default_value = "last")]
        result: String,
        #[arg(long)]
        reason: Option<String>,
    },
    /// A match: both teams at kick-off, the result and its status, the server's rolls, each
    /// team after its post-game, and every layer.
    Show {
        #[arg(default_value = "last")]
        result: String,
    },
    /// The league's matches with their status.
    List,
    /// Commissioner: correct a result (e:ID) or one fact of it (e:ID/N), optionally replacing
    /// it with an SPP event after `--` (e.g. `-- Reavers.Lance touchdown`).
    Correct {
        target: String,
        #[arg(long)]
        reason: Option<String>,
        #[arg(last = true, value_name = "PLAYER EVENT")]
        replacement: Vec<String>,
    },
}

#[derive(Subcommand, Debug, Clone)]
pub enum EventCmd {
    /// Events that touched a node, oldest first; on a derived node, its derivation trace.
    Log {
        path: Option<String>,
        #[arg(long, value_name = "EVENT")]
        at: Option<String>,
        /// Only events by this user.
        #[arg(long, value_name = "HANDLE")]
        by: Option<String>,
        /// Only events made in this role.
        #[arg(long, value_name = "ROLE")]
        actor_role: Option<String>,
        /// Only events with an action owned by this kind (commissioner, coach, rule).
        #[arg(long, value_name = "KIND")]
        owner_kind: Option<String>,
    },
    /// One event: header, actions, inputs, owners, warnings and changes.
    Show { event: String },
    /// Commissioner: invert an event (or its action N), optionally with a replacement command
    /// after `--`.
    Correct {
        /// e:ID or e:ID/N.
        target: String,
        #[arg(long)]
        reason: Option<String>,
        #[arg(last = true, value_name = "COMMAND")]
        replacement: Vec<String>,
    },
    /// Check the hash chain, the signatures and the state cache.
    Verify,
}

#[derive(Subcommand, Debug, Clone)]
pub enum PresetCmd {
    /// List preset versions.
    List {
        #[arg(long)]
        ruleset: Option<String>,
    },
    /// Show a preset's steps and the values they change.
    Show { preset: String },
}

/// A correction's replacement command, parsed like a one-shot command.
#[derive(Parser, Debug)]
#[command(name = "", no_binary_name = true)]
pub struct ReplacementLine {
    #[command(subcommand)]
    pub command: Command,
}
