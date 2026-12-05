//! Where the directory is, and how ids become file names (state.md, "Where it is").

use std::path::PathBuf;

/// `${XDG_STATE_HOME:-$HOME/.local/state}/baton/contexts`: the directory every context's state
/// sits under. `None` when neither variable is set.
pub fn contexts_root() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|v| !v.is_empty())
                .map(|h| PathBuf::from(h).join(".local/state"))
        })?;
    Some(base.join("baton/contexts"))
}

/// Whether `name` is a context name the schema allows (`^[a-z0-9][a-z0-9-]*$`), and so usable as
/// a directory name as is.
pub fn valid_context(name: &str) -> bool {
    let mut b = name.bytes();
    matches!(b.next(), Some(c) if c.is_ascii_lowercase() || c.is_ascii_digit())
        && b.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

/// encode(id): every byte outside `A-Z a-z 0-9 . -` as `%XX`, and a leading `.` as `%2E`, so an
/// encoded id never starts with `_` (baton's own names) or `.` (temporary files and locks).
pub fn encode(id: &str) -> String {
    let mut out = String::with_capacity(id.len());
    for (i, b) in id.bytes().enumerate() {
        let plain = b.is_ascii_alphanumeric() || b == b'-' || (b == b'.' && i > 0);
        if plain {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The context's summary, in the context directory itself.
pub const SUMMARY: &str = "context.json";

/// The reserved event log of the home sessions.
pub const HOME_LOG: &str = "_home.jsonl";
/// Where `_home.jsonl` is rotated to once it passes [`HOME_LOG_CAP`].
pub const HOME_LOG_OLD: &str = "_home.1.jsonl";
pub const HOME_LOG_CAP: u64 = 1024 * 1024;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_as_the_contract_says() {
        assert_eq!(encode("wk-12.3"), "wk-12.3");
        assert_eq!(encode("DOT/1234"), "DOT%2F1234");
        assert_eq!(encode("_x%y"), "%5Fx%25y");
        assert_eq!(encode(".hidden"), "%2Ehidden");
        assert_eq!(encode("a.b"), "a.b");
        assert_eq!(encode("é"), "%C3%A9");
        assert_eq!(encode(""), "");
    }

    #[test]
    fn context_names() {
        for ok in ["work", "a-b", "0x"] {
            assert!(valid_context(ok), "{ok}");
        }
        for bad in ["", "-a", "A", "a_b", "a/b", "..", "a.b"] {
            assert!(!valid_context(bad), "{bad}");
        }
    }
}
