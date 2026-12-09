//! Column sorts for the list views: `S`, then a column's highlighted letter. See "Sorting
//! lists" in DESIGN.md.
use crate::api::{Decision, DecisionStatus, Session, Task};
use crate::util::parse_ts;
use std::cmp::Ordering;

/// One sortable value. `None` from a key sorts last in either direction.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Key {
    Num(i64),
    Text(String),
}

/// A sortable column: the header it lives under and how to read its value.
pub struct Column<T: ?Sized> {
    pub name: &'static str,
    pub key: fn(&T) -> Option<Key>,
}

/// The column sort a list shows; `None` on a list means its default order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sort {
    pub col: usize,
    pub desc: bool,
}

/// Each column's sort letter: its first letter when no earlier column's first letter took it,
/// else its first later letter still free. First letters win, so `age` keeps `a` after `task`.
pub fn letters(names: &[&str]) -> Vec<Option<char>> {
    let lower = |n: &str| -> Vec<char> {
        n.chars()
            .map(|c| c.to_ascii_lowercase())
            .filter(|c| c.is_ascii_lowercase())
            .collect()
    };
    let mut taken: Vec<char> = vec![];
    let mut out: Vec<Option<char>> = names
        .iter()
        .map(|n| {
            let c = lower(n).first().copied().filter(|c| !taken.contains(c));
            taken.extend(c);
            c
        })
        .collect();
    for (i, n) in names.iter().enumerate() {
        if out[i].is_none() {
            out[i] = lower(n).into_iter().find(|c| !taken.contains(c));
            taken.extend(out[i]);
        }
    }
    out
}

/// Where in `name` the letter `c` sits, for highlighting it in a header.
pub fn letter_at(name: &str, c: char) -> Option<usize> {
    name.char_indices()
        .find(|(_, x)| x.to_ascii_lowercase() == c)
        .map(|(i, _)| i)
}

/// The sort a letter picks: a new column ascending, the same column again flips it.
pub fn pick(cur: Option<Sort>, names: &[&str], c: char) -> Option<Option<Sort>> {
    let col = letters(names).iter().position(|l| *l == Some(c))?;
    Some(Some(match cur {
        Some(s) if s.col == col => Sort { col, desc: !s.desc },
        _ => Sort { col, desc: false },
    }))
}

/// Stable-sort `v` by `s`, so ties keep the order they came in (the default order).
pub fn apply<T: ?Sized>(v: &mut [&T], cols: &[Column<T>], s: Sort) {
    let Some(c) = cols.get(s.col) else { return };
    v.sort_by(|a, b| cmp((c.key)(a), (c.key)(b), s.desc));
}

/// `a` against `b` in direction `desc`, with missing values last either way.
pub fn cmp(a: Option<Key>, b: Option<Key>, desc: bool) -> Ordering {
    match (a, b) {
        (Some(a), Some(b)) if desc => b.cmp(&a),
        (Some(a), Some(b)) => a.cmp(&b),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

/// The label a sorted list's title carries, e.g. `by age ▲`.
pub fn label(names: &[&str], s: Sort) -> String {
    let name = names.get(s.col).copied().unwrap_or("?");
    format!("by {name} {}", arrow(s))
}

pub fn arrow(s: Sort) -> char {
    if s.desc { '▼' } else { '▲' }
}

fn text(s: &str) -> Option<Key> {
    (!s.is_empty()).then(|| Key::Text(s.to_lowercase()))
}

/// Age ascending is newest first, as the column reads.
fn age(ts: Option<&str>) -> Option<Key> {
    ts.and_then(parse_ts).map(|t| Key::Num(-t.timestamp()))
}

fn num(s: &str) -> Option<Key> {
    s.trim_start_matches('#').parse().ok().map(Key::Num)
}

/// The Tasks table's sortable columns, in header order.
pub const TASKS: &[Column<Task>] = &[
    Column {
        name: "state",
        key: |t| Some(Key::Num(t.badge as i64)),
    },
    Column {
        name: "task",
        key: |t| text(&t.id),
    },
    Column {
        name: "title",
        key: |t| text(&t.title),
    },
    Column {
        name: "ticket",
        key: |t| t.ticket_key.as_deref().and_then(text),
    },
    Column {
        name: "PR",
        key: |t| t.pr.as_ref().and_then(|p| num(&p.number)),
    },
    Column {
        name: "parent",
        key: |t| t.parent.as_deref().and_then(text),
    },
    Column {
        name: "list",
        key: |t| {
            let (d, n) = t.progress.checklist?;
            (n > 0).then(|| Key::Num((d * 1000 / n) as i64))
        },
    },
    Column {
        name: "active",
        key: |t| age(t.last_activity.as_ref().map(|a| a.at.as_str())),
    },
];

/// The Decisions list's sort fields. It has no header row, so they show in its title.
pub const DECISIONS: &[&str] = &["task", "question", "state", "age"];

/// A Decisions row's value for field `col` of [`DECISIONS`].
pub fn decision_key(col: usize, t: &Task, d: &Decision) -> Option<Key> {
    match col {
        0 => text(&t.id),
        1 => text(&d.text),
        2 => Some(Key::Num((d.status != DecisionStatus::Open) as i64)),
        _ => age(d.asked_at.as_deref()),
    }
}

/// The Sessions table's sortable columns, in header order.
pub const SESSIONS: &[Column<Session>] = &[
    Column {
        name: "status",
        key: |s| {
            let tier = match s.status.as_str() {
                _ if s.closed => 3,
                "needs_input" | "needs_permission" => 0,
                "working" => 1,
                _ => 2,
            };
            Some(Key::Text(format!("{tier}{}", s.status)))
        },
    },
    Column {
        name: "tmux",
        key: |s| text(if s.closed { &s.tmux } else { &s.pane }),
    },
    Column {
        name: "worktree",
        key: |s| text(s.worktree.rsplit('/').next().unwrap_or_default()),
    },
    Column {
        name: "branch",
        key: |s| s.branch.as_deref().and_then(text),
    },
    Column {
        name: "task",
        key: |s| s.task.as_ref().and_then(|t| text(&t.id)),
    },
    Column {
        name: "description",
        key: |s| s.description.as_deref().and_then(text),
    },
    Column {
        name: "age",
        key: |s| age(s.last_activity.as_deref().or(s.closed_at.as_deref())),
    },
    Column {
        name: "calls",
        key: |s| s.tool_calls.map(|n| Key::Num(n as i64)),
    },
];

pub fn names<T: ?Sized>(cols: &[Column<T>]) -> Vec<&'static str> {
    cols.iter().map(|c| c.name).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_take_the_first_free_one() {
        let l = letters(&["state", "task", "title", "ticket", "PR", "list", "age"]);
        assert_eq!(
            l,
            [
                Some('s'),
                Some('t'),
                Some('i'),
                Some('c'),
                Some('p'),
                Some('l'),
                Some('a')
            ]
        );
        assert_eq!(letters(&["ab", "ab", "ab"]), [Some('a'), Some('b'), None]);
    }

    #[test]
    fn a_first_letter_beats_an_earlier_fallback() {
        let l = letters(&names(SESSIONS));
        let at = |n: &str| l[SESSIONS.iter().position(|c| c.name == n).unwrap()];
        assert_eq!(at("age"), Some('a'));
        assert_eq!(at("task"), Some('k'));
        assert_eq!(at("tmux"), Some('t'));
        let t = letters(&names(TASKS));
        let at = |n: &str| t[TASKS.iter().position(|c| c.name == n).unwrap()];
        assert_eq!(
            at("active"),
            Some('a'),
            "the last-activity column kept age's letter"
        );
        assert_eq!(at("parent"), Some('r'));
        let d = letters(DECISIONS);
        assert_eq!(d, [Some('t'), Some('q'), Some('s'), Some('a')]);
    }

    #[test]
    fn age_sorts_by_elapsed_time_not_text() {
        // 5m, 2h and 3d ago, with mixed offsets: text order would put 2h first.
        let ts = [
            "2026-11-29T11:55:00Z",
            "2026-11-29T02:00:00-08:00",
            "2026-11-26T12:00:00+00:00",
        ];
        let mut v: Vec<&str> = vec![ts[2], ts[0], ts[1]];
        v.sort_by(|a, b| cmp(age(Some(a)), age(Some(b)), false));
        assert_eq!(v, ts);
        v.sort_by(|a, b| cmp(age(Some(a)), age(Some(b)), true));
        assert_eq!(v, [ts[2], ts[1], ts[0]]);
    }

    #[test]
    fn same_letter_flips_and_unknown_letter_is_none() {
        let n = ["state", "age"];
        let s = pick(None, &n, 'a').unwrap().unwrap();
        assert_eq!(
            s,
            Sort {
                col: 1,
                desc: false
            }
        );
        let s = pick(Some(s), &n, 'a').unwrap().unwrap();
        assert!(s.desc);
        let s = pick(Some(s), &n, 's').unwrap().unwrap();
        assert_eq!(
            s,
            Sort {
                col: 0,
                desc: false
            }
        );
        assert!(pick(Some(s), &n, 'z').is_none());
    }

    #[test]
    fn missing_sorts_last_both_ways() {
        let k = |n| Some(Key::Num(n));
        for desc in [false, true] {
            assert_eq!(cmp(k(1), None, desc), Ordering::Less);
            assert_eq!(cmp(None, k(1), desc), Ordering::Greater);
        }
        assert_eq!(cmp(k(1), k(2), true), Ordering::Greater);
    }
}
