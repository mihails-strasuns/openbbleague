//! CLI smoke tests for teams, events and presets: argument parsing, output formatting and exit
//! codes. The scenarios behind them are tested through the library's public API in
//! `bbgit-core/tests`; these only check that the CLI parses, calls and prints faithfully.
//!
//! Every test runs the binary one-shot with colours off. Places where the CLI contract leaves a
//! choice open are marked `SPEC-AMBIGUITY`.

use std::cell::{Cell, RefCell};
use std::fs;
use std::path::{Path, PathBuf};

use assert_cmd::Command;

const L: &str = "nuffle-cup";
const ERRATA: &str = "bb2025_e1_2026_12_09";
const GAWAIN: &str = "Reavers.'Sir Gawain'";

// ------------------------------------------------------------------------------------------
// Harness
// ------------------------------------------------------------------------------------------

fn rulesets() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/rulesets")
}

fn copy_dir(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap();
    for entry in fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if from.is_dir() {
            copy_dir(&from, &to);
        } else {
            fs::copy(&from, &to).unwrap();
        }
    }
}

/// A copy of `data/rulesets` with extra files written at the given relative paths.
fn custom_rulesets(extra: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    copy_dir(&rulesets(), dir.path());
    for (rel, content) in extra {
        let path = dir.path().join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    dir
}

struct Out {
    code: i32,
    stdout: String,
    stderr: String,
}

struct Site {
    _dir: tempfile::TempDir,
    _rules: Option<tempfile::TempDir>,
    db: PathBuf,
    /// When set, every invocation gets `BBGIT_ID_SEED` = this value, then it is incremented.
    seed: Cell<Option<u64>>,
    teams: RefCell<Vec<String>>,
}

impl Site {
    fn build(rules: Option<tempfile::TempDir>, seed: Option<u64>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("test.db");
        let path = rules
            .as_ref()
            .map(|d| d.path().to_path_buf())
            .unwrap_or_else(rulesets);
        let site = Site {
            _dir: dir,
            _rules: rules,
            db,
            seed: Cell::new(seed),
            teams: RefCell::new(Vec::new()),
        };
        site.ok_g("", &["init", "--rulesets", path.to_str().unwrap()]);
        site
    }

    fn new() -> Self {
        Self::build(None, None)
    }

    fn with_rulesets(rules: tempfile::TempDir) -> Self {
        Self::build(Some(rules), None)
    }

    /// Users bob, alice, kate and zed; league nuffle-cup (commissioner bob, errata version)
    /// with alice and kate as coaches. zed is a site user but not a member.
    fn populate(self) -> Self {
        for user in ["bob", "alice", "kate", "zed"] {
            self.ok_g("", &["user", "new", user]);
        }
        self.ok_g(
            "",
            &[
                "league",
                "new",
                L,
                "--commissioner",
                "bob",
                "--ruleset",
                ERRATA,
            ],
        );
        self.ok("bob", &["member", "add", "alice", "coach"]);
        self.ok("bob", &["member", "add", "kate", "coach"]);
        self
    }

    /// Plus Reavers (alice, Bretonnian) with Grail Knight 'Sir Gawain', and Grudgebearers
    /// (kate, Dwarf) with Dwarf Blitzer 'Thorin'. Both treasuries end at 900k.
    fn with_teams(self) -> Self {
        self.new_team("alice", "Reavers", "bretonnian");
        self.new_team("kate", "Grudgebearers", "dwarf");
        self.ok("alice", &["team", "buy", "hire.grail_knight", "Sir Gawain"]);
        self.ok("kate", &["team", "buy", "hire.dwarf_blitzer", "Thorin"]);
        self
    }

    fn new_team(&self, who: &str, name: &str, roster: &str) -> Out {
        let out = self.ok(who, &["team", "new", name, roster]);
        self.teams.borrow_mut().push(name.to_string());
        out
    }

    fn command(&self, who: &str, league: Option<&str>, args: &[&str]) -> Command {
        let mut cmd = Command::cargo_bin("bbgit").unwrap();
        cmd.env_remove("BBGIT_DB")
            .env_remove("BBGIT_ID_SEED")
            .env("NO_COLOR", "1")
            .arg("--db")
            .arg(&self.db)
            .arg("--color")
            .arg("never");
        if let Some(seed) = self.seed.get() {
            cmd.env("BBGIT_ID_SEED", seed.to_string());
            self.seed.set(Some(seed + 1));
        }
        if let Some(league) = league {
            cmd.args(["-L", league]);
        }
        if !who.is_empty() {
            let (user, role) = match who.split_once(':') {
                Some((u, r)) => (u, Some(r)),
                None => (who, None),
            };
            cmd.args(["--as", user]);
            if let Some(role) = role {
                cmd.args(["--role", role]);
            }
        }
        cmd.args(args);
        cmd
    }

    fn exec(&self, who: &str, league: Option<&str>, args: &[&str]) -> Out {
        let out = self.command(who, league, args).output().unwrap();
        Out {
            code: out.status.code().unwrap_or(-1),
            stdout: String::from_utf8(out.stdout).unwrap(),
            stderr: String::from_utf8(out.stderr).unwrap(),
        }
    }

    /// Runs in nuffle-cup. `who` is `""`, `"user"` or `"user:role"`.
    fn run(&self, who: &str, args: &[&str]) -> Out {
        self.exec(who, Some(L), args)
    }

    fn expect(out: Out, code: i32, what: &str, args: &[&str]) -> Out {
        assert_eq!(
            out.code, code,
            "{what}: {args:?} exited {}\nstdout:\n{}\nstderr:\n{}",
            out.code, out.stdout, out.stderr
        );
        out
    }

    fn ok(&self, who: &str, args: &[&str]) -> Out {
        Self::expect(self.run(who, args), 0, "expected success", args)
    }

    fn ok_g(&self, who: &str, args: &[&str]) -> Out {
        Self::expect(self.exec(who, None, args), 0, "expected success", args)
    }

    /// Everything a refused command must leave alone.
    fn snapshot(&self) -> String {
        let mut snap = String::new();
        let mut take = |o: Out| {
            snap.push_str(&format!("[{}]\n{}\n{}\n", o.code, o.stdout, o.stderr));
        };
        take(self.exec("", None, &["league", "list"]));
        take(self.exec("", None, &["user", "list"]));
        take(self.run("bob:commissioner", &["event", "log"]));
        for team in self.teams.borrow().iter() {
            take(self.run("bob:commissioner", &["team", "show", team]));
        }
        snap
    }

    fn refused_with(
        &self,
        league: Option<&str>,
        who: &str,
        args: &[&str],
        codes: &[i32],
    ) -> String {
        let before = self.snapshot();
        let out = self.exec(who, league, args);
        assert!(
            codes.contains(&out.code),
            "expected exit {codes:?}: {args:?} exited {}\nstdout:\n{}\nstderr:\n{}",
            out.code,
            out.stdout,
            out.stderr
        );
        if out.code == 1 {
            assert!(
                out.stderr.contains("error:"),
                "refusal without `error:` on stderr: {args:?}\n{}",
                out.stderr
            );
        }
        assert!(
            !out.stdout.contains('✔'),
            "refused command printed a success line: {args:?}\n{}",
            out.stdout
        );
        let after = self.snapshot();
        assert_eq!(before, after, "refused command changed state: {args:?}");
        out.stderr
    }

    /// Exit 1, `error:` on stderr, no state change. Returns stderr.
    fn refused(&self, who: &str, args: &[&str]) -> String {
        self.refused_with(Some(L), who, args, &[1])
    }

    /// Exit 2 (argument parser), no state change.
    fn usage(&self, who: &str, args: &[&str]) -> String {
        self.refused_with(Some(L), who, args, &[2])
    }

    /// Exit 1 or 2 where the spec does not say whether the parser or the command refuses.
    fn rejected(&self, who: &str, args: &[&str]) -> String {
        self.refused_with(Some(L), who, args, &[1, 2])
    }

    /// `team show PATH` as the commissioner.
    fn show(&self, path: &str) -> String {
        self.ok("bob", &["team", "show", path]).stdout
    }

    fn show_at(&self, path: &str, at: &str) -> String {
        self.ok("bob", &["team", "show", path, "--at", at]).stdout
    }

    /// `team add PATH N --reason ..` as the commissioner; returns the event id.
    fn grant(&self, path: &str, n: &str) -> String {
        eid(&self
            .ok("bob", &["team", "add", path, n, "--reason", "test grant"])
            .stdout)
    }

    /// The object id (`@xxxxxxxx`) shown on the row of `team show TEAM` that contains `name`.
    fn object_id(&self, team: &str, name: &str) -> String {
        let out = self.show(team);
        let line = out
            .lines()
            .find(|l| l.contains(name))
            .unwrap_or_else(|| panic!("no row for {name} in:\n{out}"));
        let id = line
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '@'))
            .map(|t| t.trim_start_matches('@'))
            .find(|t| t.len() == 8 && t.chars().all(|c| c.is_ascii_hexdigit()))
            .unwrap_or_else(|| panic!("no 8-hex id on row: {line}"));
        format!("@{id}")
    }
}

fn league() -> Site {
    Site::new().populate()
}

fn teams() -> Site {
    league().with_teams()
}

/// The event id (`e:xxxxxxxx`) from a success line.
fn eid(stdout: &str) -> String {
    let at = stdout
        .find("✔ e:")
        .unwrap_or_else(|| panic!("no success line in:\n{stdout}"));
    let id: String = stdout[at + "✔ e:".len()..].chars().take(8).collect();
    assert!(
        id.len() == 8 && id.chars().all(|c| c.is_ascii_hexdigit()),
        "bad event id {id:?} in:\n{stdout}"
    );
    format!("e:{id}")
}

fn tokens(s: &str) -> Vec<&str> {
    s.split(|c: char| !(c.is_alphanumeric() || matches!(c, ',' | '-' | '_' | '.')))
        .map(|t| t.trim_matches(|c| c == '.' || c == ','))
        .filter(|t| !t.is_empty())
        .collect()
}

/// `tok` appears in `s` as a whole token (so "6" does not match "16" or "60k").
fn has(s: &str, tok: &str) -> bool {
    tokens(s).contains(&tok)
}

fn p(suffix: &str) -> String {
    format!("{GAWAIN}.{suffix}")
}

// ------------------------------------------------------------------------------------------
// Preset fixtures
// ------------------------------------------------------------------------------------------

// SPEC-AMBIGUITY ("League rule presets"): the spec does not say how the standard preset's
// version is written; these fixtures assume integer versions and that the shipped
// `bb2025-standard` is version 1. The step body follows the spec's own example exactly (no
// `source`/`ref`/`field`, which the errata schema requires on ruleset errata).
const HOUSE_V1: &str = r#"{"id":"house","name":"House rules","ruleset":"bb2025","version":1,
 "parent":{"id":"bb2025-standard","version":1},
 "steps":[{"op":"set","doc":"league.json","path":"advancement_spp_cost",
           "key":{"advancement_number":2},"attr":"chosen_primary","value":10}]}"#;

// SPEC-AMBIGUITY ("League rule presets"): how several versions of one preset are laid out on
// disk is not specified; one file per version is assumed.
const HOUSE_V2: &str = r#"{"id":"house","name":"House rules","ruleset":"bb2025","version":2,
 "parent":{"id":"bb2025-standard","version":1},
 "steps":[{"op":"set","doc":"league.json","path":"advancement_spp_cost",
           "key":{"advancement_number":2},"attr":"chosen_primary","value":12}]}"#;

fn house_site() -> Site {
    let site = Site::with_rulesets(custom_rulesets(&[
        ("bb2025/presets/house.json", HOUSE_V1),
        ("bb2025/presets/house-v2.json", HOUSE_V2),
    ]));
    site.populate()
}

// ==========================================================================================
// 1. Presets
// ==========================================================================================

#[test]
fn preset_show_lists_steps_and_effective_values() {
    let site = house_site();
    let out = site.ok_g("", &["preset", "show", "house@1"]).stdout;
    assert!(out.contains("chosen_primary") && has(&out, "10"), "{out}");
    let latest = site.ok_g("", &["preset", "show", "house"]).stdout;
    assert!(has(&latest, "12"), "latest version is v2:\n{latest}");
}

// ==========================================================================================
// 2. Event verification and ids
// ==========================================================================================

/// Opens the DB behind the binary's back and drops the immutability triggers.
fn tamper_db(site: &Site) -> rusqlite::Connection {
    let conn = rusqlite::Connection::open(&site.db).unwrap();
    // Changed after the blind pass: rusqlite's bundled SQLite enforces foreign keys by default,
    // unlike a hand edit in the sqlite3 shell, so the tamper turns them off first.
    conn.execute_batch("PRAGMA foreign_keys = OFF").unwrap();
    let triggers: Vec<String> = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'trigger'")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    for t in triggers {
        conn.execute_batch(&format!("DROP TRIGGER \"{t}\""))
            .unwrap();
    }
    conn
}

#[test]
fn event_verify_passes_on_a_clean_db() {
    let site = teams();
    site.grant(&p("spp"), "6");
    site.ok(
        "alice",
        &["team", "buy", "players.'Sir Gawain'.skills.tackle"],
    );
    let out = site.ok("bob", &["event", "verify"]);
    assert!(!out.stderr.contains("error"), "{}", out.stderr);
}

#[test]
fn event_verify_detects_a_tampered_state_cache() {
    let site = teams();
    site.grant(&p("spp"), "6");
    tamper_db(&site)
        .execute_batch("UPDATE object_state SET state = '{}'")
        .unwrap();
    let out = site.run("bob", &["event", "verify"]);
    assert_eq!(out.code, 1, "{}", out.stdout);
    assert!(out.stderr.contains("error:"), "{}", out.stderr);
}

#[test]
fn same_id_seed_gives_same_ids() {
    // SPEC-AMBIGUITY ("CLI contract", deterministic ids): whether the seed is per process or
    // mixed with DB state is not said. Each invocation here gets its own seed value (0, 1, 2…),
    // which is deterministic either way and never repeats a seed within one DB.
    let build = || {
        let site = Site::build(None, Some(0)).populate();
        site.new_team("alice", "Reavers", "bretonnian")
    };
    let a = eid(&build().stdout);
    let b = eid(&build().stdout);
    assert_eq!(a, b);
}

// ==========================================================================================
// 3. Team verbs: arguments and counts
// ==========================================================================================

#[test]
fn hire_without_a_name_is_rejected() {
    // SPEC-AMBIGUITY ("buy and sell per node"): NAME is required for hire, but `buy PATH
    // [ARGS]` is generic, so the parser may or may not catch it: exit 1 or 2.
    let site = teams();
    site.rejected("alice", &["team", "buy", "hire.grail_knight"]);
}

#[test]
fn negative_n_is_a_usage_error() {
    let site = teams();
    site.usage("bob", &["team", "add", &p("spp"), "-3", "--reason", "x"]);
    site.usage(
        "bob",
        &["team", "sub", "Reavers.treasury", "-10k", "--reason", "x"],
    );
    site.usage("alice", &["team", "buy", "rerolls", "-1"]);
}

#[test]
fn non_numeric_n_is_rejected() {
    // SPEC-AMBIGUITY ("CLI contract"): whether N is parsed by clap (exit 2) or by the command
    // per path (exit 1) is not said.
    let site = teams();
    site.rejected("bob", &["team", "add", &p("spp"), "six", "--reason", "x"]);
    site.rejected("alice", &["team", "buy", "rerolls", "two"]);
    site.rejected("alice", &["team", "buy", "staff.apothecary", "1.5"]);
}

#[test]
fn n_defaults_to_one() {
    let site = teams();
    site.ok("bob", &["team", "add", &p("spp"), "--reason", "x"]);
    assert!(has(&site.show(&p("spp")), "1"));
    site.ok("alice", &["team", "buy", "staff.cheerleader"]);
    assert!(has(&site.show("Reavers.staff.cheerleader"), "1"));
}

// ==========================================================================================
// 4. History: event log and show
// ==========================================================================================

#[test]
fn event_log_refusals() {
    let site = teams();
    site.refused("bob", &["event", "log", "Reavers.'Sir Nobody'"]);
    site.refused("bob", &["event", "log", "--by", "nobody"]);
    site.rejected("bob", &["event", "log", "--actor-role", "wizard"]);
}

#[test]
fn team_show_lists_ids_and_derived_values() {
    let site = teams();
    let show = site.show("Reavers");
    assert!(show.contains("Id"), "{show}");
    assert!(
        show.contains("Sir Gawain") && show.contains("Grail Knight"),
        "{show}"
    );
    let id = site.object_id("Reavers", "Sir Gawain");
    assert_eq!(id.len(), 9);
    assert!(has(&show, "100k"), "{show}");
}

// ==========================================================================================
// 5. Corrections
// ==========================================================================================

#[test]
fn correction_with_a_replacement_is_one_event() {
    let site = teams();
    site.ok(
        "alice",
        &["team", "buy", "hire.bretonnian_squire", "Lancelot"],
    );
    let add = site.grant(&p("spp"), "6");
    let out = site.ok(
        "bob",
        &[
            "event",
            "correct",
            &add,
            "--reason",
            "wrong player",
            "--",
            "team",
            "add",
            "Reavers.Lancelot.spp",
            "6",
        ],
    );
    assert_eq!(out.stdout.matches('✔').count(), 1, "{}", out.stdout);
    let fix = eid(&out.stdout);
    assert!(has(&site.show(&p("spp")), "0"));
    assert!(has(&site.show("Reavers.Lancelot.spp"), "6"));
    // Neither position shows neither record: at the correction both changed together.
    assert!(has(&site.show_at("Reavers.Lancelot.spp", &fix), "6"));
    assert!(has(&site.show_at(&p("spp"), &fix), "0"));
    let log = site.ok("bob", &["event", "log"]).stdout;
    assert_eq!(log.matches("event.correct").count(), 1, "{log}");
}

// ==========================================================================================
// 6. Output contract and batches
// ==========================================================================================

#[test]
fn success_is_one_line_with_event_id_and_type() {
    let site = league();
    site.new_team("alice", "Reavers", "bretonnian");
    let out = site.ok("alice", &["team", "buy", "staff.apothecary"]);
    assert_eq!(out.stdout.lines().count(), 1, "{}", out.stdout);
    let line = out.stdout.trim_end();
    let id = eid(line);
    assert!(line.starts_with(&format!("✔ {id} team.buy · ")), "{line}");
    assert!(out.stderr.is_empty(), "{}", out.stderr);
}

#[test]
fn warnings_go_to_stderr_with_exit_zero() {
    let site = teams();
    site.grant(&p("spp"), "6");
    let out = site.ok(
        "alice",
        &["team", "buy", "players.'Sir Gawain'.skills.dodge"],
    );
    assert!(
        out.stderr.lines().any(|l| l.starts_with("⚠ warning: ")),
        "{}",
        out.stderr
    );
    assert!(!out.stdout.contains("warning"), "{}", out.stdout);
}

#[test]
fn errors_go_to_stderr_with_exit_one() {
    let site = teams();
    let out = site.run("alice", &["team", "add", &p("spp"), "6", "--reason", "x"]);
    assert_eq!(out.code, 1);
    assert!(
        out.stderr.lines().any(|l| l.starts_with("error: ")),
        "{}",
        out.stderr
    );
    assert!(out.stdout.is_empty(), "{}", out.stdout);
}

#[test]
fn money_is_formatted_with_k_and_ascii_minus() {
    let site = league();
    let made = site.new_team("alice", "Reavers", "bretonnian");
    assert!(made.stdout.contains("1,000k"), "{}", made.stdout);
    let out = site.ok("alice", &["team", "buy", "hire.grail_knight", "Sir Gawain"]);
    assert!(
        out.stdout.contains("-100k") && !out.stdout.contains('\u{2212}'),
        "{}",
        out.stdout
    );
    site.ok(
        "bob",
        &["team", "sub", "Reavers.treasury", "1000k", "--reason", "x"],
    );
    let t = site.show("Reavers.treasury");
    assert!(has(&t, "-100k") && !t.contains('\u{2212}'), "{t}");
}

#[test]
fn unknown_subcommands_and_flags_are_usage_errors() {
    let site = teams();
    site.usage("alice", &["team", "steal", "Grudgebearers.Thorin"]);
    site.usage("alice", &["team", "buy", "staff.apothecary", "--free"]);
    site.usage("bob", &["event", "frobnicate"]);
    site.usage("bob", &["team", "add"]);
    site.usage("bob", &["team", "set", &p("name")]);
}

// ---- Multi-action events: `team batch` ----

impl Site {
    /// Runs `team batch` with `lines` on stdin.
    fn batch(&self, who: &str, extra: &[&str], lines: &str) -> Out {
        let mut args = vec!["team", "batch"];
        args.extend_from_slice(extra);
        let out = self
            .command(who, Some(L), &args)
            .write_stdin(lines.to_string())
            .output()
            .unwrap();
        Out {
            code: out.status.code().unwrap_or(-1),
            stdout: String::from_utf8(out.stdout).unwrap(),
            stderr: String::from_utf8(out.stderr).unwrap(),
        }
    }
}

const DRAFT: &str = "# draft night\n\
team new Reavers bretonnian\n\
buy hire.grail_knight \"Sir Gawain\"\n\
\n\
buy staff.apothecary\n";

fn event_count(site: &Site) -> usize {
    site.ok("bob", &["event", "log"])
        .stdout
        .lines()
        .filter(|l| l.starts_with("e:"))
        .count()
}

#[test]
fn batch_records_one_event_with_every_step_as_an_action() {
    let site = league();
    let before = event_count(&site);
    let out = site.batch("alice", &["--reason", "draft night"], DRAFT);
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    assert!(
        out.stdout.contains("team.batch · 3 actions"),
        "{}",
        out.stdout
    );
    assert_eq!(event_count(&site), before + 1);
    // Steps see what earlier steps of the same event made: the team, then its player.
    let t = site.show("Reavers");
    assert!(t.contains("Sir Gawain") && has(&t, "850k"), "{t}");
    let shown = site.ok("bob", &["event", "show", &eid(&out.stdout)]).stdout;
    for n in 1..=3 {
        assert!(shown.contains(&format!("action {n}:")), "{shown}");
    }
    assert!(shown.contains("reason: draft night"), "{shown}");
}

#[test]
fn batch_rejects_lines_that_are_not_team_steps() {
    let site = teams();
    let before = site.snapshot();
    for bad in ["show Reavers\n", "frobnicate x\n", "buy\n"] {
        let out = site.batch("alice", &[], bad);
        assert_eq!(out.code, 1, "{bad:?}: {}", out.stdout);
        assert!(out.stderr.contains("line 1:"), "{bad:?}: {}", out.stderr);
    }
    assert_eq!(before, site.snapshot());
}

#[test]
fn batch_dry_run_shows_the_actions_and_records_nothing() {
    let site = league();
    let before = site.snapshot();
    let out = site.batch("alice", &["--dry-run"], DRAFT);
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert!(
        out.stdout.contains("Sir Gawain") && !out.stdout.contains('✔'),
        "{}",
        out.stdout
    );
    assert_eq!(before, site.snapshot());
}

#[test]
fn team_begin_is_shell_only() {
    let site = teams();
    let err = site.refused("alice", &["team", "begin"]);
    assert!(err.contains("team batch"), "{err}");
}

#[test]
fn event_show_reports_the_signature() {
    let site = teams();
    let out = site.ok("alice", &["team", "buy", "staff.apothecary"]);
    let shown = site.ok("bob", &["event", "show", &eid(&out.stdout)]).stdout;
    assert!(shown.contains("signed by alice · valid"), "{shown}");
}

#[test]
fn derived_traces_show_the_reasons_of_commissioner_changes() {
    let site = teams();
    site.ok(
        "bob",
        &[
            "team",
            "add",
            &format!("{GAWAIN}.st"),
            "1",
            "--reason",
            "errata fix",
        ],
    );
    site.ok(
        "bob",
        &[
            "team",
            "add",
            &format!("{GAWAIN}.skills.tackle"),
            "--reason",
            "league award",
        ],
    );
    let st = site
        .ok("bob", &["event", "log", &format!("{GAWAIN}.st")])
        .stdout;
    assert!(st.contains("errata fix (bob)"), "{st}");
    let skills = site
        .ok("bob", &["event", "log", &format!("{GAWAIN}.skills")])
        .stdout;
    assert!(skills.contains("league award (bob)"), "{skills}");
    // No reasons anywhere: no empty Reason column.
    let ma = site
        .ok("bob", &["event", "log", &format!("{GAWAIN}.ma")])
        .stdout;
    assert!(!ma.contains("Reason"), "{ma}");
}
