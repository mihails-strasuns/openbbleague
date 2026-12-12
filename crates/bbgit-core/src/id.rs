//! Random object and event ids.
//!
//! Ids are 128 random bits written as 32 lowercase hex characters (a UUIDv4 without dashes,
//! version and variant bits set). They are never sequential, so an id cannot be guessed and a
//! typo cannot land on another object. People see and type short prefixes.
//!
//! Setting `BBGIT_ID_SEED` makes ids deterministic, for tests only: each id is then derived from
//! the seed and a counter that continues from the number of ids already stored.

use std::cell::Cell;

use sha2::{Digest, Sha256};

use crate::{Db, Error, Result};

/// Shortest prefix accepted when typing an id.
pub const MIN_PREFIX: usize = 4;
/// Length of an id as displayed.
pub const SHOWN: usize = 8;

pub(crate) struct IdGen {
    seed: Option<String>,
    issued: Cell<u64>,
}

impl IdGen {
    pub(crate) fn from_env() -> Self {
        IdGen {
            seed: std::env::var("BBGIT_ID_SEED")
                .ok()
                .filter(|s| !s.is_empty()),
            issued: Cell::new(0),
        }
    }
}

fn format_uuid4(mut bytes: [u8; 16]) -> String {
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    hex::encode(bytes)
}

impl Db {
    /// A fresh id for an object or event, as the id type the caller needs.
    pub fn new_id<T: From<String>>(&self) -> Result<T> {
        let mut bytes = [0u8; 16];
        match &self.ids.seed {
            None => getrandom::fill(&mut bytes)
                .map_err(|e| Error::Invalid(format!("no system randomness: {e}")))?,
            Some(seed) => {
                let stored: i64 = self.conn.query_row(
                    "SELECT (SELECT count(*) FROM object) + (SELECT count(*) FROM event)",
                    [],
                    |r| r.get(0),
                )?;
                let n = stored as u64 + self.ids.issued.get();
                self.ids.issued.set(self.ids.issued.get() + 1);
                let digest = Sha256::digest(format!("{seed}:{n}").as_bytes());
                bytes.copy_from_slice(&digest[..16]);
            }
        }
        Ok(T::from(format_uuid4(bytes)))
    }

    /// Make ids deterministic from here on, as `BBGIT_ID_SEED` does: for tests only.
    pub fn seed_ids(&mut self, seed: &str) {
        self.ids.seed = Some(seed.to_owned());
        self.ids.issued.set(0);
    }

    /// Forget ids issued in this process but never stored (after a refused event).
    pub(crate) fn reset_issued(&self) {
        self.ids.issued.set(0);
    }
}

/// Short form of an id for display.
pub fn short(id: &str) -> &str {
    &id[..SHOWN.min(id.len())]
}

/// Validate a typed id prefix: hex, at least [`MIN_PREFIX`] characters.
pub fn check_prefix(prefix: &str) -> Result<String> {
    let p = prefix.to_ascii_lowercase();
    if p.len() < MIN_PREFIX || !p.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(Error::Invalid(format!(
            "'{prefix}' is not an id prefix: use at least {MIN_PREFIX} hex characters"
        )));
    }
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ObjectId;

    fn is_uuid4(id: &str) -> bool {
        id.len() == 32
            && id.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'))
            && &id[12..13] == "4"
            && matches!(&id[16..17], "8" | "9" | "a" | "b")
    }

    #[test]
    fn ids_are_lowercase_uuid4_hex() {
        let db = Db::open_in_memory().unwrap();
        let a: ObjectId = db.new_id().unwrap();
        let b: ObjectId = db.new_id().unwrap();
        assert!(is_uuid4(&a) && is_uuid4(&b), "{a} {b}");
        assert_ne!(a, b);
        assert!(is_uuid4(&format_uuid4([0xff; 16])));
        assert!(is_uuid4(&format_uuid4([0; 16])));
    }

    #[test]
    fn a_seed_makes_ids_repeat_and_a_reset_reissues_them() {
        let ids = |seed: &str| -> Vec<String> {
            let mut db = Db::open_in_memory().unwrap();
            db.seed_ids(seed);
            (0..3).map(|_| db.new_id().unwrap()).collect()
        };
        assert_eq!(ids("s"), ids("s"));
        assert_ne!(ids("s"), ids("t"));
        assert!(ids("s").iter().all(|id| is_uuid4(id)));
        let mut db = Db::open_in_memory().unwrap();
        db.seed_ids("s");
        let first: String = db.new_id().unwrap();
        db.reset_issued();
        assert_eq!(
            db.new_id::<String>().unwrap(),
            first,
            "a refused event's ids are reissued"
        );
    }

    #[test]
    fn short_shows_eight_characters_at_most() {
        assert_eq!(short("0123456789abcdef"), "01234567");
        assert_eq!(short("abc"), "abc");
    }

    #[test]
    fn prefixes_are_hex_of_at_least_four_characters() {
        assert_eq!(check_prefix("3E9B").unwrap(), "3e9b");
        assert_eq!(
            check_prefix("0123456789abcdef").unwrap(),
            "0123456789abcdef"
        );
        for bad in ["", "3e9", "zzzz", "3e9b-", "e:3e9b", "@3e9b"] {
            assert!(check_prefix(bad).is_err(), "{bad:?}");
        }
    }
}
