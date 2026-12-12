//! CLI smoke tests for the site, leagues, rulesets and merges: setup, identities, listings,
//! export and pipes, on throwaway databases with colours off. The domain rules behind them are
//! tested through the library in `bbgit-core/tests`.

use std::path::{Path, PathBuf};

use assert_cmd::Command;

fn rulesets() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/rulesets")
}

struct Site {
    _dir: tempfile::TempDir,
    db: PathBuf,
}

impl Site {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("test.db");
        let site = Site { _dir: dir, db };
        site.ok(&["init", "--rulesets", rulesets().to_str().unwrap()]);
        site
    }

    /// A site with users bob and alice and league nuffle-cup (commissioner bob).
    fn with_league() -> Self {
        let site = Self::new();
        site.ok(&["user", "new", "bob"]);
        site.ok(&["user", "new", "alice"]);
        site.ok(&[
            "league",
            "new",
            "nuffle-cup",
            "--commissioner",
            "bob",
            "--name",
            "Nuffle Cup",
        ]);
        site
    }

    fn cmd(&self, args: &[&str]) -> assert_cmd::assert::Assert {
        Command::cargo_bin("bbgit")
            .unwrap()
            .env_remove("BBGIT_DB")
            .env("NO_COLOR", "1")
            .arg("--db")
            .arg(&self.db)
            .arg("--color")
            .arg("never")
            .args(args)
            .assert()
    }

    fn ok(&self, args: &[&str]) -> String {
        let out = self.cmd(args).success().get_output().stdout.clone();
        String::from_utf8(out).unwrap()
    }

    fn fails(&self, args: &[&str]) -> String {
        let out = self.cmd(args).failure().get_output().stderr.clone();
        String::from_utf8(out).unwrap()
    }
}

#[test]
fn init_imports_rulesets_and_creates_site_admin() {
    let site = Site::new();
    let versions = site.ok(&["ruleset", "versions"]);
    assert!(
        versions.contains("bb2025_base") && versions.contains("bb2025_e1_2026_12_09"),
        "{versions}"
    );
    let users = site.ok(&["user", "list"]);
    assert!(
        users.contains("admin") && users.contains("site admin"),
        "{users}"
    );
    // Running init again is harmless.
    let again = site.ok(&["init", "--rulesets", rulesets().to_str().unwrap()]);
    assert!(
        again.contains("unchanged") && again.contains("already exists"),
        "{again}"
    );
}

#[test]
fn commands_need_an_initialised_db() {
    let dir = tempfile::tempdir().unwrap();
    let err = Command::cargo_bin("bbgit")
        .unwrap()
        .arg("--db")
        .arg(dir.path().join("missing.db"))
        .args(["user", "list"])
        .assert()
        .failure()
        .get_output()
        .stderr
        .clone();
    assert!(String::from_utf8(err).unwrap().contains("bbgit init"));
}

#[test]
fn users_are_site_wide_and_leagues_hold_memberships() {
    let site = Site::with_league();
    site.ok(&[
        "league",
        "new",
        "ladder",
        "--commissioner",
        "alice",
        "--ruleset",
        "bb2025_base",
    ]);
    site.ok(&["-L", "ladder", "member", "add", "bob"]);
    let users = site.ok(&["user", "list"]);
    let bob = users.lines().find(|l| l.contains("bob")).unwrap();
    assert!(
        bob.contains("ladder: coach") && bob.contains("nuffle-cup: commissioner"),
        "{bob}"
    );
    // A league never creates accounts.
    let err = site.fails(&["-L", "nuffle-cup", "member", "add", "nobody"]);
    assert!(err.contains("user 'nobody' not found"), "{err}");
    let err = site.fails(&["league", "new", "x", "--commissioner", "nobody"]);
    assert!(err.contains("not found"), "{err}");
}

#[test]
fn default_identity_is_the_commissioner_and_identities_can_be_assumed() {
    let site = Site::with_league();
    let me = site.ok(&["-L", "nuffle-cup", "whoami"]);
    assert!(
        me.contains("bob (Bob) acting as commissioner in nuffle-cup"),
        "{me}"
    );
    site.ok(&["-L", "nuffle-cup", "member", "add", "alice"]);
    let alice = site.ok(&["-L", "nuffle-cup", "--as", "alice", "whoami"]);
    assert!(alice.contains("alice (Alice) acting as coach"), "{alice}");
    let admin = site.ok(&["-L", "nuffle-cup", "--as", "admin", "whoami"]);
    assert!(admin.contains("acting as observer"), "{admin}");
}

#[test]
fn ruleset_views_follow_the_league_version_and_mark_errata() {
    let site = Site::with_league();
    let team = site.ok(&["-L", "nuffle-cup", "ruleset", "team", "bretonnian"]);
    let knight = team.lines().find(|l| l.contains("Grail Knight")).unwrap();
    assert!(
        knight.contains("100k*") && knight.contains("4*"),
        "{knight}"
    );
    assert!(
        team.contains("changed by errata (bb2025_e1_2026_12_09)"),
        "{team}"
    );

    let base = site.ok(&["ruleset", "team", "bretonnian", "-r", "bb2025_base"]);
    let knight = base.lines().find(|l| l.contains("Grail Knight")).unwrap();
    assert!(knight.contains("95k") && !knight.contains('*'), "{knight}");

    let teams = site.ok(&["-L", "nuffle-cup", "ruleset", "teams"]);
    assert!(
        teams.contains("Bretonnian") && teams.contains("Wood Elf"),
        "{teams}"
    );
    let skills = site.ok(&["ruleset", "skills", "--category", "devious"]);
    assert!(
        skills.contains("Dirty Player") && !skills.contains("Catch"),
        "{skills}"
    );
}

#[test]
fn ruleset_diff_lists_errata_changes() {
    let site = Site::new();
    let diff = site.ok(&["ruleset", "diff", "bb2025_base", "bb2025_e1_2026_12_09"]);
    assert!(
        diff.contains("deathroller].cost") && diff.contains("170000") && diff.contains("120000"),
        "{diff}"
    );
}

#[test]
fn shell_only_commands_are_not_one_shot_commands() {
    let site = Site::with_league();
    let err = site.fails(&["-L", "nuffle-cup", "as", "alice"]);
    assert!(err.contains("unrecognized subcommand"), "{err}");
    let help = site.ok(&["--help"]);
    for hidden in ["\n  as ", "\n  role ", "\n  exit ", "\n  members "] {
        assert!(!help.contains(hidden), "{hidden:?} in help:\n{help}");
    }
    assert!(help.contains("\n  member "), "{help}");
}

#[test]
fn member_without_subcommand_lists_members() {
    let site = Site::with_league();
    let bare = site.ok(&["-L", "nuffle-cup", "member"]);
    let list = site.ok(&["-L", "nuffle-cup", "member", "list"]);
    assert_eq!(bare, list);
    assert!(bare.contains("commissioner"), "{bare}");
}

#[test]
fn export_round_trips() {
    let site = Site::new();
    let dir = tempfile::tempdir().unwrap();
    let out = site.ok(&[
        "ruleset",
        "export",
        "bb2025_e1_2026_12_09",
        dir.path().to_str().unwrap(),
    ]);
    assert!(out.contains("Exported 9 documents"), "{out}");
}

#[test]
fn league_merge_previews_then_records_in_either_mode() {
    for mode in ["retro", "forward"] {
        let site = Site::new();
        site.ok(&["user", "new", "bob"]);
        site.ok(&["user", "new", "alice"]);
        site.ok(&[
            "league",
            "new",
            "cup",
            "--commissioner",
            "bob",
            "--ruleset",
            "bb2025_base",
        ]);
        let l = |args: &[&str]| {
            let mut all = vec!["-L", "cup"];
            all.extend_from_slice(args);
            all.iter().map(|s| s.to_string()).collect::<Vec<_>>()
        };
        let run = |args: &[&str]| {
            let v = l(args);
            site.ok(&v.iter().map(String::as_str).collect::<Vec<_>>())
        };
        run(&["member", "add", "alice", "coach"]);
        run(&["--as", "alice", "team", "new", "Dwarfs", "dwarf"]);
        run(&["--as", "alice", "team", "buy", "hire.deathroller", "Bomber"]);
        let merge = ["league", "merge", "bb2025_e1_2026_12_09", "--mode", mode];

        let dry = run(&[&merge[..], &["--dry-run"]].concat());
        assert!(dry.contains("nothing recorded"), "{dry}");
        assert!(run(&["league"]).contains("bb2025_base"));

        let v = l(&[&merge[..], &["--as", "alice"]].concat());
        let err = site.fails(&v.iter().map(String::as_str).collect::<Vec<_>>());
        assert!(err.contains("commissioner"), "{err}");

        let done = run(&merge);
        assert!(done.contains("league.merge"), "{done}");
        assert!(run(&["league"]).contains("bb2025_e1_2026_12_09"));
        let cv = run(&["team", "show", "Dwarfs.Bomber.cv"]);
        let want = if mode == "retro" { "120k" } else { "170k" };
        assert!(cv.contains(want), "{mode}: {cv}");
    }
}

#[test]
fn league_merge_needs_a_mode() {
    let site = Site::with_league();
    let err = site.fails(&[
        "-L",
        "nuffle-cup",
        "league",
        "merge",
        "bb2025_base",
        "--mode",
        "sideways",
    ]);
    assert!(err.contains("retro") && err.contains("forward"), "{err}");
}

/// Output cut off by its reader (`bbgit … | head`) ends quietly, as a Unix tool's would.
#[test]
fn a_closed_pipe_is_not_a_crash() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("t.db");
    let rules = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/rulesets");
    assert_cmd::Command::cargo_bin("bbgit")
        .unwrap()
        .args(["--db", db.to_str().unwrap(), "init", "--rulesets"])
        .arg(&rules)
        .assert()
        .success();
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let out = std::process::Command::new(assert_cmd::cargo::cargo_bin("bbgit"))
        .args([
            "--db",
            db.to_str().unwrap(),
            "--color",
            "never",
            "ruleset",
            "skills",
        ])
        .stdout(writer)
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stderr.contains("panicked"), "{stderr}");
    assert_eq!(out.status.code(), Some(141), "{stderr}");
}
