//! Splitting a line of text into words, as the shell and match reports write them.

use crate::{Error, Result};

/// Split a line into words. Whitespace separates words; quotes group text with spaces, and a
/// backslash outside quotes takes the next character literally. A word that is one quoted string
/// loses its quotes (`"Sir Gawain"`), while quotes inside a longer word are kept for the path
/// parser (`Reavers.'Dr. Gore'.spp`).
pub fn split_words(line: &str) -> Result<Vec<String>> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut in_word = false;
    let mut quote: Option<char> = None;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => {
                quote = None;
                current.push(c);
            }
            (Some(_), c) => current.push(c),
            (None, '\'' | '"') => {
                quote = Some(c);
                in_word = true;
                current.push(c);
            }
            (None, '\\') => {
                if let Some(next) = chars.next() {
                    current.push(next);
                    in_word = true;
                }
            }
            (None, c) if c.is_whitespace() => {
                if in_word {
                    words.push(unquote_whole(std::mem::take(&mut current)));
                    in_word = false;
                }
            }
            (None, c) => {
                current.push(c);
                in_word = true;
            }
        }
    }
    if quote.is_some() {
        return Err(Error::Invalid("unbalanced quotes".into()));
    }
    if in_word {
        words.push(unquote_whole(current));
    }
    Ok(words)
}

/// `'text'` or `"text"` without its quotes, when the quote does not occur inside.
fn unquote_whole(word: String) -> String {
    let mut cs = word.chars();
    match (cs.next(), cs.next_back()) {
        (Some(a @ ('\'' | '"')), Some(b)) if a == b => {
            let inner = &word[1..word.len() - 1];
            if inner.contains(a) {
                word
            } else {
                inner.to_owned()
            }
        }
        _ => word,
    }
}

#[cfg(test)]
mod tests {
    use super::split_words;

    fn words(line: &str) -> Vec<String> {
        split_words(line).unwrap()
    }

    #[test]
    fn whitespace_separates_and_runs_collapse() {
        assert_eq!(words("  team   buy\trerolls  "), ["team", "buy", "rerolls"]);
        assert!(words("").is_empty());
        assert!(words("   ").is_empty());
    }

    #[test]
    fn a_wholly_quoted_word_loses_its_quotes() {
        assert_eq!(
            words(r#"team buy hire.grail_knight "Sir Gawain""#),
            ["team", "buy", "hire.grail_knight", "Sir Gawain"]
        );
        assert_eq!(words("--reason 'a b'"), ["--reason", "a b"]);
        assert_eq!(words("''"), [""]);
    }

    #[test]
    fn quotes_inside_a_word_reach_the_path_parser() {
        assert_eq!(
            words("team add Reavers.'Dr. Gore'.spp 2"),
            ["team", "add", "Reavers.'Dr. Gore'.spp", "2"]
        );
        assert_eq!(
            words("players.'Sir Gawain'.name"),
            ["players.'Sir Gawain'.name"]
        );
    }

    #[test]
    fn the_other_quote_is_plain_text_inside_quotes() {
        assert_eq!(words(r#""O'Brien""#), ["O'Brien"]);
        assert_eq!(words(r#"'say "hi"'"#), [r#"say "hi""#]);
        // A word that is not one quoted string keeps its quotes, even when it starts and ends
        // with the same one.
        assert_eq!(words("'a'b'c'"), ["'a'b'c'"]);
    }

    #[test]
    fn a_backslash_takes_the_next_character_literally() {
        assert_eq!(words(r"Sir\ Gawain"), ["Sir Gawain"]);
        assert_eq!(words(r"it\'s"), ["it's"]);
        assert_eq!(words(r"a\\b"), [r"a\b"]);
        // A trailing backslash escapes nothing.
        assert_eq!(words(r"a\"), ["a"]);
    }

    #[test]
    fn unbalanced_quotes_are_refused() {
        assert!(split_words("team show 'Reavers").is_err());
        assert!(split_words(r#"say "hi"#).is_err());
    }
}
