//! Shell `case` pattern matching, as the shell hooks matched `member_repos` entries: `*` and `?`
//! cross `/`, `[...]` (with `!` or `^`) is a class, and `\` quotes the next character.

pub fn matches(pat: &str, s: &str) -> bool {
    let p: Vec<char> = pat.chars().collect();
    let s: Vec<char> = s.chars().collect();
    go(&p, &s)
}

fn go(p: &[char], s: &[char]) -> bool {
    match p.first() {
        None => s.is_empty(),
        Some('*') => (0..=s.len()).any(|i| go(&p[1..], &s[i..])),
        Some('?') => !s.is_empty() && go(&p[1..], &s[1..]),
        Some('[') => match class(p) {
            Some((hit, rest)) => s.first().is_some_and(|&c| hit(c)) && go(rest, &s[1..]),
            None => s.first() == Some(&'[') && go(&p[1..], &s[1..]),
        },
        Some('\\') if p.len() > 1 => s.first() == Some(&p[1]) && go(&p[2..], &s[1..]),
        Some(c) => s.first() == Some(c) && go(&p[1..], &s[1..]),
    }
}

/// A bracket expression at the start of `p`: its test and the pattern after it.
#[allow(clippy::type_complexity)]
fn class(p: &[char]) -> Option<(Box<dyn Fn(char) -> bool + '_>, &[char])> {
    let mut i = 1;
    let negate = matches!(p.get(i), Some('!' | '^'));
    if negate {
        i += 1;
    }
    let start = i;
    // A `]` first in the class is literal.
    if p.get(i) == Some(&']') {
        i += 1;
    }
    while p.get(i)? != &']' {
        i += 1;
    }
    let body = &p[start..i];
    let hit = move |c: char| {
        let mut j = 0;
        let mut found = false;
        while j < body.len() {
            if j + 2 < body.len() && body[j + 1] == '-' {
                found |= body[j] <= c && c <= body[j + 2];
                j += 3;
            } else {
                found |= body[j] == c;
                j += 1;
            }
        }
        found != negate
    };
    Some((Box::new(hit), &p[i + 1..]))
}

#[cfg(test)]
mod tests {
    use super::matches;

    #[test]
    fn shell_case_semantics() {
        assert!(matches("/h/code/jbh-*", "/h/code/jbh-workspace"));
        assert!(matches("/h/*", "/h/a/b"), "* crosses /");
        assert!(matches("/h/code/maestro", "/h/code/maestro"));
        assert!(!matches("/h/code/maestro", "/h/code/maestro-worktrees"));
        assert!(matches("/h/a?c", "/h/abc"));
        assert!(matches("/h/[ab]x", "/h/bx"));
        assert!(!matches("/h/[!ab]x", "/h/bx"));
        assert!(matches("/h/[a-c]x", "/h/cx"));
        assert!(matches("/h/\\*", "/h/*"));
        assert!(!matches("/h/\\*", "/h/x"));
        assert!(matches("/h/[x", "/h/[x"), "an unclosed [ is literal");
    }
}
