#![allow(dead_code)]

use std::path::{Path, PathBuf};

use bbgit_core::{Actor, Db, ruleset, user};

pub const BASE: &str = "bb2025_base";
pub const ERRATA: &str = "bb2025_e1_2026_12_09";

pub fn rulesets_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/rulesets")
}

/// A fresh in-memory DB with the shipped rulesets imported.
pub fn seeded() -> Db {
    let db = Db::open_in_memory().unwrap();
    ruleset::import_dir(&db, &rulesets_dir()).unwrap();
    db
}

/// Seeded DB plus a site admin and two users.
pub fn site() -> (Db, Actor) {
    site_on(seeded())
}

/// [`site`] on a database of the caller's (e.g. a file a test edits by hand).
pub fn site_on(db: Db) -> (Db, Actor) {
    let admin = Actor::site_admin(user::bootstrap_admin(&db, "admin", "Admin").unwrap());
    user::create(&db, &admin, "bob", "Bob").unwrap();
    user::create(&db, &admin, "alice", "Alice").unwrap();
    (db, admin)
}

/// Copy the shipped rulesets into a temp dir so a test can modify them.
pub fn copy_rulesets(dest: &Path) {
    fn copy(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap() {
            let path = entry.unwrap().path();
            let target = to.join(path.file_name().unwrap());
            if path.is_dir() {
                copy(&path, &target)
            } else {
                std::fs::copy(&path, &target).unwrap();
            }
        }
    }
    copy(&rulesets_dir(), dest);
}

pub mod world;
