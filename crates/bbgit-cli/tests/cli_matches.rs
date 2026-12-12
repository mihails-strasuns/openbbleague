//! CLI smoke tests for matches: one match from result to ready through the binary, and how a
//! pending result prints. The match rules themselves are tested in `bbgit-core/tests/matches.rs`.
//! One-shot, colours off, with the server's dice seeded.

use std::path::{Path, PathBuf};

use assert_cmd::Command;

const L: &str = "nuffle-cup";
const ERRATA: &str = "bb2025_e1_2026_12_09";

const RESULT: &str = "
score 2 1
fan_factor 2 2            # the D3 each side rolled
stalled Dwarfs
Reavers.'Sir Gawain' touchdown
Reavers.'Sir Gawain' touchdown
Dwarfs.Grimli touchdown
Dwarfs.Bomber casualty Reavers.Lance --roll 13,3
mvp Reavers 'Sir Gawain' Lance Kay Percival Tristan Gareth
mvp Dwarfs Bomber Grimli Thorin Balin Dwalin Gloin
";

struct Out {
    code: i32,
    stdout: String,
    stderr: String,
}

struct Site {
    _dir: tempfile::TempDir,
    db: PathBuf,
}

impl Site {
    fn new() -> Site {
        let dir = tempfile::tempdir().unwrap();
        let site = Site {
            db: dir.path().join("t.db"),
            _dir: dir,
        };
        let rules = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/rulesets");
        site.exec(
            None,
            "",
            &["init", "--rulesets", rules.to_str().unwrap()],
            "",
        )
        .ok();
        for u in ["bob", "alice", "kate"] {
            site.exec(None, "", &["user", "new", u], "").ok();
        }
        site.exec(
            None,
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
            "",
        )
        .ok();
        site.ok("bob", &["member", "add", "alice", "coach"]);
        site.ok("bob", &["member", "add", "kate", "coach"]);
        site.ok("alice", &["team", "new", "Reavers", "bretonnian"]);
        site.ok("kate", &["team", "new", "Dwarfs", "dwarf"]);
        site.ok("alice", &["team", "buy", "hire.grail_knight", "Sir Gawain"]);
        for n in ["Lance", "Kay", "Percival", "Tristan", "Gareth"] {
            site.ok("alice", &["team", "buy", "hire.bretonnian_squire", n]);
        }
        site.ok("kate", &["team", "buy", "hire.dwarf_blitzer", "Grimli"]);
        site.ok("kate", &["team", "buy", "hire.troll_slayer", "Bomber"]);
        for n in ["Thorin", "Balin", "Dwalin", "Gloin"] {
            site.ok("kate", &["team", "buy", "hire.dwarf_lineman", n]);
        }
        site.ok("alice", &["team", "ready"]);
        site.ok("kate", &["team", "ready"]);
        site
    }

    fn exec(&self, league: Option<&str>, who: &str, args: &[&str], stdin: &str) -> Out {
        let mut cmd = Command::cargo_bin("bbgit").unwrap();
        cmd.env_remove("BBGIT_DB")
            .env_remove("BBGIT_ID_SEED")
            .env("BBGIT_DICE_SEED", "plan004")
            .env("NO_COLOR", "1")
            .arg("--db")
            .arg(&self.db)
            .args(["--color", "never"]);
        if let Some(l) = league {
            cmd.args(["-L", l]);
        }
        if !who.is_empty() {
            cmd.args(["--as", who]);
        }
        let out = cmd.args(args).write_stdin(stdin).output().unwrap();
        Out {
            code: out.status.code().unwrap_or(-1),
            stdout: String::from_utf8(out.stdout).unwrap(),
            stderr: String::from_utf8(out.stderr).unwrap(),
        }
    }

    fn with(&self, who: &str, args: &[&str], stdin: &str) -> Out {
        self.exec(Some(L), who, args, stdin)
    }

    fn ok(&self, who: &str, args: &[&str]) -> Out {
        self.with(who, args, "").ok()
    }

    fn fails(&self, who: &str, args: &[&str]) -> Out {
        self.with(who, args, "").fails()
    }
}

impl Out {
    fn ok(self) -> Out {
        assert_eq!(
            self.code, 0,
            "stdout:\n{}\nstderr:\n{}",
            self.stdout, self.stderr
        );
        self
    }

    fn fails(self) -> Out {
        assert_ne!(self.code, 0, "expected a refusal; stdout:\n{}", self.stdout);
        self
    }
}

/// A whole match and its post-game, step by step.
#[test]
fn a_match_from_result_to_ready() {
    let s = Site::new();
    let out = s
        .with("alice", &["match", "submit", "Reavers", "Dwarfs"], RESULT)
        .ok();
    assert!(out.stdout.contains("match.result"), "{}", out.stdout);
    assert!(out.stdout.contains("Reavers 2-1 Dwarfs"), "{}", out.stdout);
    assert!(
        out.stdout.contains("pending: needs kate's signature"),
        "{}",
        out.stdout
    );
    // The result locks what it changed.
    let err = s.fails(
        "alice",
        &["team", "buy", "Reavers.'Sir Gawain'.skills.tackle"],
    );
    assert!(err.stderr.contains("locked"), "{}", err.stderr);
    // Kate's signature completes it, and the server rolls.
    let out = s.ok("kate", &["match", "sign"]);
    assert!(out.stdout.contains("signed e:"), "{}", out.stdout);
    assert!(out.stdout.contains("complete"), "{}", out.stdout);
    assert!(out.stdout.contains("match.rolls"), "{}", out.stdout);
    assert!(out.stdout.contains("MVP"), "{}", out.stdout);
    // Coaches never enter the server's dice.
    let err = s.fails(
        "alice",
        &["team", "buy", "Reavers.'Sir Gawain'.st", "--roll", "8"],
    );
    assert!(err.stderr.contains("team roll"), "{}", err.stderr);
    // An advancement: the server rolls, Alice takes it.
    let out = s.ok(
        "alice",
        &["team", "roll", "Reavers.'Sir Gawain'", "characteristic"],
    );
    assert!(out.stdout.contains("team.roll"), "{}", out.stdout);
    let options = out.stdout.split("D8 ").nth(1).unwrap();
    let first = options
        .split(": ")
        .nth(1)
        .unwrap()
        .split([' ', '\n'])
        .next()
        .unwrap()
        .to_lowercase();
    s.ok(
        "alice",
        &["team", "buy", &format!("Reavers.'Sir Gawain'.{first}")],
    );
    // Ready ends the post-game; with 600k+ the server rolls expensive mistakes.
    let out = s.ok("alice", &["team", "ready"]);
    assert!(out.stdout.contains("post-game done"), "{}", out.stdout);
    assert!(
        out.stdout.contains("expensive mistakes D6"),
        "{}",
        out.stdout
    );
    // The views.
    let out = s.ok("bob", &["match", "list"]);
    assert!(out.stdout.contains("Reavers 2-1 Dwarfs") && out.stdout.contains("complete"));
    let out = s.ok("bob", &["match", "show"]);
    for part in [
        "Kick-off",
        "After the post-game",
        "Dwarfs: post-game in progress",
        "Layers",
    ] {
        assert!(out.stdout.contains(part), "{part}: {}", out.stdout);
    }
    assert!(
        out.stdout.contains("signed by kate (coach)"),
        "{}",
        out.stdout
    );
    let id = out
        .stdout
        .split_whitespace()
        .find(|w| w.starts_with('@'))
        .unwrap()
        .to_owned();
    let log = s.ok("bob", &["event", "log", &id]);
    for kind in [
        "match.result",
        "match.rolls",
        "team.roll",
        "team.buy",
        "team.ready",
    ] {
        assert!(log.stdout.contains(kind), "{kind}: {}", log.stdout);
    }
    s.ok("bob", &["event", "verify"]);
}

#[test]
fn event_show_tells_a_pending_result() {
    let s = Site::new();
    s.with("alice", &["match", "submit", "Reavers", "Dwarfs"], RESULT)
        .ok();
    let out = s.ok("bob", &["event", "show", "last"]);
    assert!(
        out.stdout
            .contains("status: pending: needs kate's signature"),
        "{}",
        out.stdout
    );
    assert!(
        out.stdout.contains("signed by alice · valid · as coach"),
        "{}",
        out.stdout
    );
}
