//! Questions in baton's fixed format (baton/references/asking-questions.md), read out of a turn's
//! final message: the turn-end fallback for a session that asked and recorded nothing.
//!
//! This is a format match, not a guess at what a message means. A message (or, in a home session,
//! one `### <task-id>` section of it) counts only when its last line is exactly [`FOOTER`], and a
//! question in it only when numbered options `1.` to `N.` and a line of text stand above that
//! footer. Anything else a session writes is left alone.

/// The line that ends every question a baton session asks.
pub const FOOTER: &str = "Reply with a number, or your own answer.";

/// One question, as it goes to `tracker.sh ask`.
#[derive(Debug, Clone, PartialEq)]
pub struct Ask {
    /// The section's task id; `None` outside every `### <task-id>` section.
    pub leaf: Option<String>,
    pub question: String,
    pub options: Vec<String>,
    /// 1-based: the one option marked `(recommended)`.
    pub rec: Option<usize>,
}

/// The questions `message` ends with. `by_section` (a home session) reads each task's section as
/// its own message; otherwise the whole message is one.
pub fn parse(message: &str, by_section: bool) -> Vec<Ask> {
    let lines = unfenced(message);
    let sections = if by_section {
        sections(&lines)
    } else {
        vec![(None, lines)]
    };
    sections
        .into_iter()
        .flat_map(|(leaf, lines)| in_section(leaf, &lines))
        .collect()
}

/// The lines of `text`, those in (or delimiting) a fenced code block as `None`: an example of the
/// format is not a question.
fn unfenced(text: &str) -> Vec<Option<&str>> {
    let mut open: Option<(char, usize)> = None;
    text.lines()
        .map(|l| {
            let t = l.trim();
            let c = t.chars().next().filter(|c| matches!(c, '`' | '~'));
            let n = c.map_or(0, |c| t.chars().take_while(|x| *x == c).count());
            match (open, c.filter(|_| n >= 3)) {
                (None, Some(c)) => {
                    open = Some((c, n));
                    None
                }
                (Some((o, m)), Some(c)) if o == c && n >= m && t.chars().all(|x| x == c) => {
                    open = None;
                    None
                }
                (Some(_), _) => None,
                (None, None) => Some(l),
            }
        })
        .collect()
}

type Lines<'a> = Vec<Option<&'a str>>;

/// Cut at headings of level 1 to 3, as readers cut a home session's reply
/// (baton/references/orchestrator-replies.md): only `### <task-id>`, naming one task, has a leaf.
fn sections<'a>(lines: &[Option<&'a str>]) -> Vec<(Option<String>, Lines<'a>)> {
    let mut out: Vec<(Option<String>, Lines)> = vec![(None, vec![])];
    for l in lines {
        match l.and_then(heading) {
            Some((level, text)) if level <= 3 => {
                out.push(((level == 3).then(|| one_id(text)).flatten(), vec![]))
            }
            _ => out.last_mut().expect("never empty").1.push(*l),
        }
    }
    out
}

fn heading(line: &str) -> Option<(usize, &str)> {
    let t = line.trim_start_matches(' ');
    let n = t.chars().take_while(|c| *c == '#').count();
    let rest = &t[n..];
    (line.len() - t.len() < 4 && (1..=6).contains(&n) && rest.starts_with([' ', '\t']))
        .then(|| (n, rest.trim()))
}

/// The id a heading opens with, when it names exactly one (`ctx-3`, `` `ctx-3`: waiting ``).
/// Whether the tracker has such a task is for the tracker to say.
fn one_id(text: &str) -> Option<String> {
    let mut words = text.split_whitespace();
    let first = words.next()?;
    if first.ends_with(',') || matches!(words.next(), Some("and" | "&" | "+" | "/")) {
        return None;
    }
    let id = first.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '#');
    let body = id.strip_prefix('#').unwrap_or(id);
    let shaped = body.starts_with(|c: char| c.is_ascii_alphanumeric())
        && body
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        && (body.contains('-') || body.contains(|c: char| c.is_ascii_digit()));
    shaped.then(|| id.to_string())
}

fn in_section(leaf: Option<String>, lines: &[Option<&str>]) -> Vec<Ask> {
    let is_footer = |l: &Option<&str>| l.is_some_and(|l| l.trim() == FOOTER);
    let last = lines
        .iter()
        .rposition(|l| l.is_none_or(|l| !l.trim().is_empty()));
    if !last.is_some_and(|i| is_footer(&lines[i])) {
        return vec![];
    }
    lines
        .split(is_footer)
        .filter_map(|b| block(leaf.clone(), b))
        .collect()
}

/// The question in the lines above one footer: the last run of options `1.` to `N.`, and the
/// paragraph above it.
fn block(leaf: Option<String>, lines: &[Option<&str>]) -> Option<Ask> {
    // From the bottom up: the last numbered line is option N, and each above it counts down.
    let mut at: Vec<usize> = vec![];
    let mut want: Option<usize> = None;
    for (i, l) in lines.iter().enumerate().rev() {
        let Some((n, _)) = l.and_then(item) else {
            continue;
        };
        if want.is_none_or(|w| w == n) {
            at.push(i);
            if n == 1 {
                break;
            }
            want = Some(n - 1);
        }
    }
    let first = *at.last()?;
    if item(lines[first]?)?.0 != 1 {
        return None;
    }
    at.reverse();
    let texts: Vec<String> = at
        .iter()
        .enumerate()
        .map(|(k, &i)| {
            let end = at.get(k + 1).copied().unwrap_or(lines.len());
            let mut t = item(lines[i].unwrap_or("")).map_or("", |x| x.1).to_string();
            // Wrapped text belongs to the option; a paragraph after a blank line does not.
            for l in lines[i + 1..end]
                .iter()
                .map_while(|l| l.map(str::trim).filter(|l| !l.is_empty()))
            {
                t.push(' ');
                t.push_str(l);
            }
            plain(&t)
        })
        .collect();

    let text_above = lines[..first]
        .iter()
        .rposition(|l| l.is_some_and(|l| !l.trim().is_empty()))?;
    let start = lines[..text_above]
        .iter()
        .rposition(|l| l.is_none_or(|l| l.trim().is_empty()))
        .map_or(0, |i| i + 1);
    let question = plain(
        &lines[start..=text_above]
            .iter()
            .map(|l| l.unwrap_or("").trim())
            .collect::<Vec<_>>()
            .join("\n"),
    );

    let marked: Vec<usize> = (0..texts.len())
        .filter(|&i| texts[i].to_lowercase().contains("(recommended"))
        .collect();
    let options: Vec<String> = texts.iter().map(|t| unmark(t)).collect();
    if question.is_empty() || options.iter().any(String::is_empty) {
        return None;
    }
    Some(Ask {
        leaf,
        question,
        options,
        rec: (marked.len() == 1).then(|| marked[0] + 1),
    })
}

/// `1. text` or `1) text` at the left margin: its number and text.
fn item(line: &str) -> Option<(usize, &str)> {
    let t = line.trim_start_matches(' ');
    if line.len() - t.len() > 3 {
        return None;
    }
    let digits = t.len() - t.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let rest = t[digits..].strip_prefix(['.', ')'])?;
    if !(1..=2).contains(&digits) || !rest.starts_with([' ', '\t']) {
        return None;
    }
    Some((t[..digits].parse().ok().filter(|n| *n > 0)?, rest.trim()))
}

/// Without bold markers: a frontend shows the text as it is.
fn plain(s: &str) -> String {
    s.replace("**", "").trim().to_string()
}

/// Without a bare `(recommended)`; one that says more (`(recommended if …)`) is part of the text.
fn unmark(s: &str) -> String {
    const MARK: &str = "(recommended)";
    let Some(i) = s.to_ascii_lowercase().find(MARK) else {
        return s.to_string();
    };
    let (a, b) = (s[..i].trim_end(), &s[i + MARK.len()..]);
    if a.is_empty() {
        b.trim_start().to_string()
    } else {
        format!("{a}{b}").trim().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(m: &str) -> Ask {
        let v = parse(m, false);
        assert_eq!(v.len(), 1, "{m}");
        v.into_iter().next().unwrap()
    }

    #[test]
    fn reads_the_documented_format() {
        let a = one(
            "Checks are green.\n\nMerge #12 now?\n\n1. Merge and finish (recommended): checks are green.\n2. Keep it open: wait.\n\nReply with a number, or your own answer.\n",
        );
        assert_eq!(a.question, "Merge #12 now?");
        assert_eq!(
            a.options,
            ["Merge and finish: checks are green.", "Keep it open: wait."]
        );
        assert_eq!((a.rec, a.leaf), (Some(1), None));
    }

    #[test]
    fn reads_the_shapes_sessions_write() {
        // Adjacent question, wrapped and bold options, a marker that says more.
        let a = one(
            "1. an earlier list\n2. of findings\n\n**One decision:** it is slow.\nWhat should I do?\n1. **Start it now (recommended).** It will\n   take an hour.\n2. Wait\n\nReply with a number, or your own answer.",
        );
        assert_eq!(a.question, "One decision: it is slow.\nWhat should I do?");
        assert_eq!(a.options, ["Start it now. It will take an hour.", "Wait"]);
        assert_eq!(a.rec, Some(1));
        let a = one(
            "Which?\n\n1. A\n\n2. B (recommended if you don't need C)\n\nI lean to B.\n\nReply with a number, or your own answer.",
        );
        assert_eq!(a.options, ["A", "B (recommended if you don't need C)"]);
        assert_eq!(a.rec, Some(2));
        assert_eq!(
            one("Q?\n1. **(Recommended)** Do it\n2. Don't\n\nReply with a number, or your own answer.").options[0],
            "Do it"
        );
        // Two marked: neither is taken.
        assert_eq!(
            one("Q?\n1. a (recommended)\n2. b (recommended)\n\nReply with a number, or your own answer.").rec,
            None
        );
    }

    #[test]
    fn reads_each_block_of_several() {
        let v = parse(
            "First?\n\n1. a\n2. b\n\nReply with a number, or your own answer.\n\nSecond?\n\n1. c\n2. d\n\nReply with a number, or your own answer.",
            false,
        );
        let q: Vec<_> = v.iter().map(|a| a.question.as_str()).collect();
        assert_eq!(q, ["First?", "Second?"]);
        assert_eq!(v[1].options, ["c", "d"]);
    }

    #[test]
    fn leaves_everything_else_alone() {
        for m in [
            "",
            "Should I merge it?",
            "Merge?\n1. Yes\n2. No",
            // Not the last line.
            "Merge?\n1. Yes\n2. No\n\nReply with a number, or your own answer.\n\nAlso recording it.",
            // Not exactly the line.
            "Merge?\n1. Yes\n2. No\n\nReply with a number.",
            // No options, options that don't start at 1, no question.
            "Merge?\n\nReply with a number, or your own answer.",
            "Merge?\n2. Yes\n3. No\n\nReply with a number, or your own answer.",
            "1. Yes\n2. No\n\nReply with a number, or your own answer.",
            // An example of the format.
            "```\nMerge?\n1. Yes\n2. No\n\nReply with a number, or your own answer.\n```",
            "```\nMerge?\n1. Yes\n2. No\n```\n\nReply with a number, or your own answer.",
        ] {
            assert_eq!(parse(m, false), [], "{m}");
        }
    }

    #[test]
    fn a_home_reply_is_read_by_section() {
        let q = "Go?\n\n1. Yes\n2. No\n\nReply with a number, or your own answer.\n\n";
        let v = parse(
            &format!(
                "{q}### ctx-1\n\n{q}### `ctx-2.3`: waiting\n\nAll good.\n\n### ctx-4, ctx-5\n{q}### ctx-6: one more\n{q}## Notes\n{q}### ctx-7\n{q}trailing"
            ),
            true,
        );
        let leaves: Vec<_> = v.iter().map(|a| a.leaf.as_deref()).collect();
        assert_eq!(leaves, [None, Some("ctx-1"), None, Some("ctx-6"), None]);
    }
}
