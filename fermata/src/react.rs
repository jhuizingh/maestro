//! Acting on what is new in baton's state directory: the jobs fermata's own hooks used to do.
//! A `prompt` line marks deliveries received, an `answer` line keeps a mirrored question's
//! answer, a home session's `prompt` and `turn-end` lines open and close its turn records, and
//! an open question in a task's session is mirrored. See "Sessions: the baton state directory".
use crate::model::Session;
use crate::state::Index;
use crate::store::Store;
use crate::{delivery, log, prompts, turns};
use anyhow::Result;
use baton_state::model::Body;
use std::collections::{BTreeMap, HashMap};

/// What one pass did.
#[derive(Debug, Default, PartialEq)]
pub struct Reaction {
    /// Delivery ids marked received.
    pub received: Vec<String>,
    /// A mirror was written or changed, so the tracker wants a sync.
    pub mirrors: bool,
}

/// Act on every log line past the offset saved for its file, then save the new offsets. On the
/// very first pass every log starts at its end, so old history is not acted on late; after
/// that a file with no saved offset is new, and is read from its start. Offsets are kept by
/// file identity (`state::file_id`), so the home log's rotation is not read twice, and the index
/// is refreshed under the lock, so two fermata processes never act on a line twice.
pub fn react(store: &Store, idx: &mut Index, sessions: &[Session]) -> Result<Reaction> {
    let _lock = store.acting()?;
    idx.refresh();
    let by_id: HashMap<&str, &Session> = sessions
        .iter()
        .map(|s| (s.session_id.as_str(), s))
        .collect();
    let first = !store.has_offsets();
    let saved = store.offsets();
    let mut next = BTreeMap::new();
    let mut out = Reaction::default();
    for (path, key, now) in idx.offsets() {
        let from = match saved.get(&key) {
            Some(&o) => o,
            None if first => now,
            None => 0,
        };
        // Never backwards: another process may have acted past what this index has read.
        next.insert(key, now.max(from));
        for line in idx.lines_after(&path, from) {
            if let Err(e) = one(store, &line.ev, &by_id, &mut out) {
                log::warn(format!(
                    "state event {} in {}: {e:#}",
                    line.ev.kind,
                    path.display()
                ));
            }
        }
    }
    if first || next != saved {
        store.set_offsets(&next)?;
    }
    let qs = |sid: &str, at: &str| idx.questions_at(sid, at);
    out.mirrors |= prompts::pose_open(store, sessions, &qs)?;
    Ok(out)
}

fn one(
    store: &Store,
    ev: &baton_state::Event,
    sessions: &HashMap<&str, &Session>,
    out: &mut Reaction,
) -> Result<()> {
    let Some(sid) = ev.session_id.as_deref() else {
        return Ok(());
    };
    let s = sessions.get(sid).copied();
    // Turn records are for home sessions, whose transcript fermata can read.
    let home_transcript = s
        .filter(|s| s.leaf.is_none())
        .and_then(|s| s.transcript_path.as_deref());
    match ev.body() {
        Some(Body::Prompt { text, .. }) => {
            let pane = s.and_then(|s| s.tmux_pane_id.as_deref()).unwrap_or("");
            out.received
                .extend(delivery::mark_received(store, sid, pane, &text)?);
            if let Some(t) = home_transcript {
                turns::open(store, sid, t, &text)?;
            }
        }
        Some(Body::TurnEnd { .. }) => {
            if let Some(t) = home_transcript {
                turns::close(store, sid, t)?;
            }
        }
        Some(Body::Answer { text, .. }) => {
            prompts::answered(store, sid, &text)?;
            out.mirrors = true;
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::tests::{append, scratch as state_scratch};
    use crate::store::tests::scratch;

    fn home(sid: &str) -> Session {
        Session {
            session_id: sid.into(),
            tmux_pane_id: Some("%1".into()),
            ..Default::default()
        }
    }

    fn prompt(text: &str) -> Body {
        Body::Prompt {
            text: text.into(),
            from: "person".into(),
        }
    }

    #[test]
    fn acts_once_on_what_is_new() {
        let (st, sc) = (state_scratch("react"), scratch("react"));
        let store = &sc.1;
        let mut idx = Index::new(st.0.clone());
        append(
            &st.0,
            "c",
            "s-1",
            None,
            "2026-12-04T10:00:00Z",
            prompt("old"),
        );
        idx.refresh();
        let ss = [home("s-1")];
        // History before the first pass is not acted on.
        let mut d = delivery::Delivery::new("c", "t-1", "old", "old", "session");
        d.session_id = "s-1".into();
        d.sent_at = Some(crate::store::now());
        delivery::write(store, &d).unwrap();
        assert_eq!(react(store, &mut idx, &ss).unwrap(), Reaction::default());
        // A new prompt carrying the payload marks it received, once.
        append(
            &st.0,
            "c",
            "s-1",
            None,
            "2026-12-04T10:01:00Z",
            prompt("x  old y"),
        );
        idx.refresh();
        let r = react(store, &mut idx, &ss).unwrap();
        assert_eq!(r.received, vec![d.id.clone()]);
        assert!(react(store, &mut idx, &ss).unwrap().received.is_empty());
        assert_eq!(
            delivery::all(store)[0].received_via.as_deref(),
            Some("hook")
        );
    }

    #[test]
    fn an_answer_line_reaches_the_mirror() {
        let (st, sc) = (state_scratch("react-ans"), scratch("react-ans"));
        let store = &sc.1;
        let mut idx = Index::new(st.0.clone());
        react(store, &mut idx, &[]).unwrap();
        let mut s = home("s-1");
        s.leaf = Some("t-1".into());
        s.prompt_open = Some("AskUserQuestion".into());
        s.prompt = Some(crate::model::Prompt {
            text: "Which?".into(),
            at: "2026-12-04T10:00:00Z".into(),
            ..Default::default()
        });
        let ss = [s];
        assert!(react(store, &mut idx, &ss).unwrap().mirrors, "posed");
        append(
            &st.0,
            "c",
            "s-1",
            Some("t-1"),
            "2026-12-04T10:02:00Z",
            Body::Answer {
                text: "Which? → b".into(),
                decision: None,
                from: "person".into(),
            },
        );
        // The task's log is new since the first pass, so it is read from its start.
        assert!(react(store, &mut idx, &ss).unwrap().mirrors);
        assert_eq!(prompts::all(store)[0].answer.as_deref(), Some("b"));
    }

    /// The home log's rotation renames the file; what was acted on in it is not acted on again,
    /// and a second index (another fermata process) that lags behind acts on nothing twice.
    #[test]
    fn rotation_and_a_lagging_reader_act_on_nothing_twice() {
        let (st, sc) = (state_scratch("react-rot"), scratch("react-rot"));
        let store = &sc.1;
        let (mut a, mut b) = (Index::new(st.0.clone()), Index::new(st.0.clone()));
        let ss = [home("s-1")];
        let sent = |text: &str| {
            let mut d = delivery::Delivery::new("c", "t-1", text, text, "session");
            d.session_id = "s-1".into();
            d.sent_at = Some(crate::store::now());
            delivery::write(store, &d).unwrap();
            d.id
        };
        react(store, &mut a, &ss).unwrap();
        b.refresh();
        let one = sent("one");
        append(
            &st.0,
            "c",
            "s-1",
            None,
            "2026-12-04T10:01:00Z",
            prompt("one"),
        );
        assert_eq!(react(store, &mut a, &ss).unwrap().received, vec![one]);
        // `b` read before the line: it must not act on it again, nor move the offset back.
        assert!(react(store, &mut b, &ss).unwrap().received.is_empty());
        let ev = st.0.join("c/events");
        std::fs::rename(ev.join("_home.jsonl"), ev.join("_home.1.jsonl")).unwrap();
        let two = sent("two");
        append(
            &st.0,
            "c",
            "s-1",
            None,
            "2026-12-04T10:02:00Z",
            prompt("two"),
        );
        let _ = sent("one");
        let r = react(store, &mut a, &ss).unwrap();
        assert_eq!(r.received, vec![two], "the rotated file is not read again");
    }
}
