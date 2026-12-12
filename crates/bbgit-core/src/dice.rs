//! Dice the server rolls away from the table (G4).
//!
//! Procedures that roll take a `&mut dyn Dice`, so a test can script exact rolls or seed them
//! (EVENT-020). The default source is the OS random generator; `BBGIT_DICE_SEED` replaces it
//! with a seeded one, for tests only, as `BBGIT_ID_SEED` does for ids. Clients never roll:
//! they pass [`default`] and the library decides when dice are needed.
//!
//! Dice rolled at the table are typed in: [`parse_rolls`] and [`parse_exact`] read them.

use std::collections::VecDeque;

use sha2::{Digest, Sha256};

use crate::{Error, Result};

/// A source of dice.
pub trait Dice {
    /// One die with `sides` faces: 1 to `sides`.
    fn roll(&mut self, sides: u32) -> Result<u32>;
}

/// The OS random generator.
pub struct OsDice;

impl Dice for OsDice {
    fn roll(&mut self, sides: u32) -> Result<u32> {
        check(sides)?;
        // Rejection sampling keeps every face equally likely.
        let limit = u32::MAX - u32::MAX % sides;
        loop {
            let mut b = [0u8; 4];
            getrandom::fill(&mut b)
                .map_err(|e| Error::Invalid(format!("no system randomness: {e}")))?;
            let n = u32::from_le_bytes(b);
            if n < limit {
                return Ok(n % sides + 1);
            }
        }
    }
}

/// A deterministic source: the same seed gives the same rolls.
pub struct SeededDice {
    seed: String,
    n: u64,
}

impl SeededDice {
    pub fn new(seed: impl Into<String>) -> Self {
        SeededDice {
            seed: seed.into(),
            n: 0,
        }
    }
}

impl Dice for SeededDice {
    fn roll(&mut self, sides: u32) -> Result<u32> {
        check(sides)?;
        let digest = Sha256::digest(format!("{}:{}", self.seed, self.n).as_bytes());
        self.n += 1;
        let n = u64::from_le_bytes(digest[..8].try_into().expect("8 bytes"));
        Ok((n % sides as u64) as u32 + 1)
    }
}

/// Exact rolls, in order, for tests. Running out, or a roll a die cannot show, is an error.
#[derive(Default)]
pub struct Scripted(VecDeque<u32>);

impl Scripted {
    pub fn new(rolls: &[u32]) -> Self {
        Scripted(rolls.iter().copied().collect())
    }

    /// Rolls not used yet.
    pub fn left(&self) -> usize {
        self.0.len()
    }
}

impl Dice for Scripted {
    fn roll(&mut self, sides: u32) -> Result<u32> {
        check(sides)?;
        let r = self
            .0
            .pop_front()
            .ok_or_else(|| Error::Invalid(format!("no scripted roll left for a D{sides}")))?;
        if r == 0 || r > sides {
            return Err(Error::Invalid(format!("a D{sides} cannot roll {r}")));
        }
        Ok(r)
    }
}

fn check(sides: u32) -> Result<()> {
    if sides == 0 {
        return Err(Error::Invalid("a die needs at least one side".into()));
    }
    Ok(())
}

/// The library's default source: seeded from `BBGIT_DICE_SEED` when set, else the OS.
pub fn default() -> Box<dyn Dice> {
    match std::env::var("BBGIT_DICE_SEED") {
        Ok(seed) if !seed.is_empty() => Box::new(SeededDice::new(seed)),
        _ => Box::new(OsDice),
    }
}

/// Parse a die name such as `D6`, `D8`, `D16`.
pub fn sides(name: &str) -> Result<u32> {
    name.strip_prefix(['D', 'd'])
        .and_then(|n| n.parse::<u32>().ok())
        .filter(|n| *n > 0)
        .ok_or_else(|| Error::Invalid(format!("'{name}' is not a die (e.g. D6)")))
}

/// Dice as typed: whole numbers separated by commas (`13,3`), spaces around each allowed.
/// Whether they fit a table is the table's call.
pub fn parse_rolls(text: &str) -> Option<Vec<i64>> {
    text.split(',').map(|d| d.trim().parse().ok()).collect()
}

/// Exactly `count` dice of `sides` faces each, as typed (`4,4` for two D6).
pub fn parse_exact(text: &str, count: usize, sides: i64) -> Option<Vec<i64>> {
    parse_rolls(text).filter(|d| d.len() == count && d.iter().all(|n| (1..=sides).contains(n)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_rolls_are_comma_separated_whole_numbers() {
        assert_eq!(parse_rolls("13,3"), Some(vec![13, 3]));
        assert_eq!(parse_rolls(" 4 , 4 "), Some(vec![4, 4]));
        assert_eq!(parse_rolls("17"), Some(vec![17]));
        assert_eq!(parse_rolls("-1"), Some(vec![-1]));
        for bad in ["", "x", "4,", ",4", "4;4", "D6,D6", "1.5"] {
            assert_eq!(parse_rolls(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn exact_rolls_check_the_count_and_the_faces() {
        assert_eq!(parse_exact("4,4", 2, 6), Some(vec![4, 4]));
        assert_eq!(parse_exact("1,6", 2, 6), Some(vec![1, 6]));
        assert_eq!(parse_exact("8", 1, 8), Some(vec![8]));
        for (bad, count, sides) in [
            ("7,1", 2, 6),
            ("0,4", 2, 6),
            ("4", 2, 6),
            ("4,4,4", 2, 6),
            ("9", 1, 8),
            ("7,7", 1, 8),
        ] {
            assert_eq!(parse_exact(bad, count, sides), None, "{bad:?}");
        }
    }

    #[test]
    fn seeded_dice_repeat_and_stay_in_range() {
        let a: Vec<u32> = {
            let mut d = SeededDice::new("x");
            (0..200).map(|_| d.roll(6).unwrap()).collect()
        };
        let b: Vec<u32> = {
            let mut d = SeededDice::new("x");
            (0..200).map(|_| d.roll(6).unwrap()).collect()
        };
        assert_eq!(a, b);
        assert!(a.iter().all(|r| (1..=6).contains(r)));
        for face in 1..=6 {
            assert!(a.contains(&face), "face {face} never came up");
        }
        let mut c = SeededDice::new("y");
        assert_ne!(a, (0..200).map(|_| c.roll(6).unwrap()).collect::<Vec<_>>());
    }

    #[test]
    fn os_dice_stay_in_range() {
        let mut d = OsDice;
        assert!((0..500).all(|_| (1..=8).contains(&d.roll(8).unwrap())));
    }

    #[test]
    fn scripted_dice_refuse_impossible_rolls() {
        let mut d = Scripted::new(&[3, 9]);
        assert_eq!(d.roll(6).unwrap(), 3);
        assert!(d.roll(8).is_err());
        assert!(d.roll(6).is_err(), "nothing left");
        assert_eq!(sides("D16").unwrap(), 16);
        assert!(sides("6").is_err());
    }
}
