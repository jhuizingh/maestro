//! Rendering. Pure functions of `App` state.
use crate::api::{Badge, Decision, DecisionStatus, EntryKind, Session, Task};
use crate::app::{App, Filter, ListRow, RowItem, Scope, View};
use crate::sort;
use crate::theme::{self, Marks};
use crate::tree;
use crate::util::{parse_ts, rel_age, truncate};
use chrono::Utc;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, Cell, Clear, List, ListItem, ListState, Paragraph, Row, Table, TableState, Wrap,
};

/// Below this many columns the detail replaces its list; at or above it they sit side by side.
pub const WIDE: u16 = 140;

/// The wide layout's (list, detail) column widths, or None for the narrow layout.
pub fn split(width: u16) -> Option<(u16, u16)> {
    if width < WIDE {
        return None;
    }
    let list = (width * 3 / 10).clamp(40, 56);
    Some((list, width - list))
}

/// Tasks older than this (since baton last read the tracker) are flagged in the header.
const STALE_AFTER: chrono::Duration = chrono::Duration::minutes(15);

fn age(ts: Option<&str>) -> String {
    ts.and_then(parse_ts)
        .map(|t| rel_age(t, Utc::now()))
        .unwrap_or_else(|| "-".into())
}

/// A task's last activity: "5m ago — tool: Bash (hook:claude-code)".
fn activity_text(a: &crate::api::Activity) -> String {
    format!("{} ago — {} ({})", age(Some(&a.at)), a.what, a.source)
}

/// When baton last read each part of a task, as ages: "task 3m · decisions 3m · PR 5m".
fn read_ages(o: &crate::api::Observed) -> String {
    let one = |name: &str, at: &Option<String>| match at {
        Some(a) => format!("{name} {}", age(Some(a))),
        None => format!("{name} not read yet"),
    };
    let mut v = vec![
        one("task", &o.tracker),
        one("decisions", &o.decisions),
        one("branches", &o.branches),
    ];
    v.extend(o.pr.as_ref().map(|a| format!("PR {}", age(Some(a)))));
    v.extend(
        o.review
            .as_ref()
            .map(|a| format!("review {}", age(Some(a)))),
    );
    v.join(" · ")
}

fn pr_cell(t: &Task) -> String {
    match &t.pr {
        Some(p) => {
            let st = match (p.state.as_str(), p.is_draft) {
                ("OPEN", true) => "draft",
                ("OPEN", false) => "open",
                ("MERGED", _) => "merged",
                ("CLOSED", _) => "closed",
                _ => "?",
            };
            format!("#{} {st} {}", p.number, p.checks.summary)
        }
        None if t.pr_error.is_some() => "pr error".into(),
        None => "-".into(),
    }
}

pub fn draw(f: &mut Frame, app: &mut App) {
    app.width = f.area().width;
    let [head, body, foot] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(3),
        Constraint::Length(2),
    ])
    .areas(f.area());
    draw_header(f, app, head);
    match app.view {
        View::Tasks => draw_tasks(f, app, body),
        View::Detail => draw_detail(f, app, body),
        View::Decisions => draw_decisions(f, app, body),
        View::Sessions => draw_sessions(f, app, body),
        View::Viewer => draw_viewer(f, app, body),
        View::Help => draw_help(f, body),
        View::Contexts => draw_contexts(f, app, body),
        View::Health => draw_health(f, app, body),
    }
    draw_footer(f, app, foot);
}

fn draw_header(f: &mut Frame, app: &App, area: Rect) {
    let tab = |v: View, name: &str| {
        let on = app.view == v || (v == View::Tasks && app.view == View::Detail);
        Span::styled(
            format!(" {name} "),
            if on { theme::tab_on() } else { theme::muted() },
        )
    };
    let needs = app.tasks().iter().filter(|t| t.needs_you).count();
    let mut spans = vec![
        Span::styled("fermata ", theme::bold()),
        tab(View::Tasks, "t Tasks"),
        tab(
            View::Decisions,
            &format!("d Decisions ({})", app.decision_count(None).short()),
        ),
        tab(
            View::Sessions,
            &format!("s Sessions ({})", app.live_sessions()),
        ),
        Span::raw("  "),
        Span::styled(format!("{} ", scope_label(app)), theme::accent()),
        Span::styled(format!("{}  ", owner_label(app)), theme::muted()),
    ];
    if needs > 0 {
        spans.push(Span::styled(format!("{needs} need you "), theme::alert()));
    }
    let unknown = app.state_unknown();
    if unknown > 0 {
        spans.push(Span::styled(
            format!("{unknown} state unknown "),
            theme::badge(Badge::Unknown),
        ));
    }
    let backlog = app.backlog(None);
    if backlog > 0 {
        spans.push(Span::styled(format!("backlog {backlog} "), theme::muted()));
    }
    let elsewhere = app.needs_elsewhere();
    if elsewhere > 0 {
        spans.push(Span::styled(
            format!("+{elsewhere} elsewhere "),
            Style::default().fg(theme::ALERT),
        ));
    }
    // How old the tasks are: when baton last read the tracker, never when fermata re-read files.
    match app.tasks_read_at() {
        None => {}
        Some(None) => spans.push(Span::styled("⚠ tasks not read yet · R ", theme::alert())),
        Some(Some(at)) => {
            let old = parse_ts(&at).is_some_and(|t| Utc::now() - t > STALE_AFTER);
            let style = if old { theme::alert() } else { theme::dim() };
            let mark = if old { "⚠ " } else { "" };
            spans.push(Span::styled(
                format!("{mark}tasks read {} ago ", age(Some(&at))),
                style,
            ));
        }
    }
    let degraded = app.snap.health.iter().filter(|s| s.degraded).count();
    if degraded > 0 {
        spans.push(Span::styled(
            format!("⚠ {} degraded · H ", plural(degraded, "source", "sources")),
            theme::alert(),
        ));
    }
    if app.server.dry_run {
        spans.push(Span::styled(" DRY-RUN ", theme::banner()));
    }
    match &app.serving {
        Some(Ok(_)) => spans.push(Span::styled("serving ", theme::muted())),
        Some(Err(_)) => spans.push(Span::styled("⚠ not serving · H ", theme::alert())),
        None => {}
    }
    if app.snap.loading {
        spans.push(Span::styled(" loading… ", Style::default().fg(theme::WARN)));
    } else if let Some(at) = &app.snap.loaded_at {
        spans.push(Span::styled(
            format!(" refreshed {} ago ", age(Some(at))),
            theme::dim(),
        ));
    }

    f.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn draw_footer(f: &mut Frame, app: &App, area: Rect) {
    let [l1, l2] = Layout::vertical([Constraint::Length(1), Constraint::Length(1)]).areas(area);
    if let Some(inp) = &app.input {
        let line = Line::from(vec![
            Span::styled(format!("{} › ", inp.label), theme::accent()),
            Span::raw(inp.buf.clone()),
            Span::styled("█", theme::accent()),
        ]);
        f.render_widget(Paragraph::new(line), l1);
        f.render_widget(
            Paragraph::new("Enter send · Esc cancel · Ctrl-U clear").style(theme::dim()),
            l2,
        );
        return;
    }
    if let Some(flt) = app.filter().filter(|f| f.editing) {
        f.render_widget(Paragraph::new(format!("/{}█", flt.query)), l1);
        f.render_widget(
            Paragraph::new("type to filter · Enter lock · Esc clear · Up/Down move · Ctrl-U clear")
                .style(theme::dim()),
            l2,
        );
        return;
    }
    if let (View::Viewer, Some(v)) = (app.view, app.viewer.as_ref())
        && v.searching
    {
        f.render_widget(Paragraph::new(format!("/{}█", v.query)), l1);
    } else {
        let st = if app.confirm.is_some() {
            theme::banner()
        } else {
            Style::default()
        };
        f.render_widget(Paragraph::new(app.status.clone()).style(st), l1);
    }
    let keys = match app.view {
        View::Tasks => {
            "j/k move · / filter · S sort · T tree · space fold · z/Z fold/unfold all · Enter detail · o/e/p/c open ticket/epic/PR/CI · w session · : input · * / + pin · r refresh · u mine/everyone · M mode · C context · ? help · q quit"
        }
        View::Detail if app.wide() && app.list_focus => {
            "j/k list · space fold · Tab/Enter timeline · v conversation · o/e/p/c open · w session · a/: answer · Q ask · A resend · 1-9 option · r refresh · * / + pin · Esc back"
        }
        View::Detail if app.wide() => {
            "j/k timeline · J/K item text · Enter open · v conversation · Tab list · o/e/p/c open · w session · a/: answer · Q ask · A resend · 1-9 option · r refresh · Esc back"
        }
        View::Detail => {
            "o/e/p/c open · w session · v conversation · a/: answer · Q ask · A resend · 1-9 option · j/k timeline · J/K item text · Enter open item · r refresh · * / + pin · Esc back"
        }
        View::Decisions => {
            "j/k move · / filter · S sort · T tree · space fold · z/Z fold/unfold all · 1-9 pick option · a answer · Q ask · Enter detail · o/p open · Esc back"
        }
        View::Sessions => {
            "0-9/M-a..z jump · / filter · S sort · Enter jump/reopen · r reply · e describe · x close · X closed list · B snapshot · L restore · l log · v transcript · o task"
        }
        View::Viewer => {
            "j/k/Space/b scroll · Enter expand · / search · n/N next/prev · t transcript · g/G top/end · Esc back"
        }
        View::Help => "Esc back",
        View::Health => "R re-ask every source · Esc back",
        View::Contexts => "j/k move · Enter show only this context · Esc back",
    };
    let keys = format!("{keys} · m mouse {}", if app.mouse { "on" } else { "off" });
    f.render_widget(Paragraph::new(keys).style(theme::dim()), l2);
}

/// A list's name plus its sort: the column it is sorted by, or while `S` waits on a list with
/// no header row (Decisions), the fields to pick from with their letters bracketed.
fn sorted(app: &App, view: View, name: String) -> String {
    let Some((names, cur)) = app.sort_for(view) else {
        return name;
    };
    if app.sorting && app.view == View::Decisions && view == View::Decisions {
        let fields: Vec<String> = names
            .iter()
            .zip(sort::letters(&names))
            .filter_map(|(n, l)| {
                let i = sort::letter_at(n, l?)?;
                Some(format!("{}[{}]{}", &n[..i], &n[i..i + 1], &n[i + 1..]))
            })
            .collect();
        return format!("{name} · sort: {}", fields.join(" "));
    }
    match cur {
        Some(s) => format!("{name} · {}", sort::label(&names, s)),
        None => name,
    }
}

/// A table's header row. While `S` waits, each sortable column's letter is highlighted; the
/// sorted column carries its direction.
fn sort_header(app: &App, cells: &[&'static str]) -> Row<'static> {
    let Some((names, cur)) = app.sort_for(app.view) else {
        return Row::new(cells.to_vec()).style(theme::header_row());
    };
    let letters = sort::letters(&names);
    Row::new(cells.iter().map(|c| {
        let Some(col) = names.iter().position(|n| n == c) else {
            return Cell::from(*c);
        };
        let mut spans = match letters[col].and_then(|l| sort::letter_at(c, l)) {
            Some(i) if app.sorting => vec![
                Span::raw(&c[..i]),
                Span::styled(&c[i..i + 1], theme::sort_letter()),
                Span::raw(&c[i + 1..]),
            ],
            _ => vec![Span::raw(*c)],
        };
        if let Some(s) = cur.filter(|s| s.col == col) {
            spans.push(Span::raw(format!(" {}", sort::arrow(s))));
        }
        Cell::from(Line::from(spans))
    }))
    .style(theme::header_row())
}

/// A list's title: the count, as `shown/total` plus the filter when one is on.
fn list_title(name: &str, shown: usize, total: usize, flt: &Filter) -> String {
    if flt.is_on() {
        format!(" {name} ({shown}/{total}) · /{} ", flt.query)
    } else {
        format!(" {name} ({total}) ")
    }
}

/// The Decisions list's title: as [`list_title`], but naming answered ones as the tab does.
fn decisions_title(app: &App, name: &str, shown: usize) -> String {
    let n = app.decision_count(None);
    if app.dfilter.is_on() {
        list_title(name, shown, n.total(), &app.dfilter)
    } else {
        format!(" {name} ({}) ", n.label())
    }
}

/// The scope, as the header and the list titles name it.
fn scope_label(app: &App) -> String {
    match &app.scope {
        Scope::All => "all contexts".into(),
        Scope::One(c) => format!("context: {c}"),
    }
}

/// Whose tasks: `everyone`, or `mine` with what the filter hides and where it cannot apply.
fn owner_label(app: &App) -> String {
    if app.everyone {
        return "· everyone".into();
    }
    let mut s = "· mine".to_string();
    let hidden = app.hidden(None);
    if hidden > 0 {
        s.push_str(&format!(" · {hidden} hidden"));
    }
    for c in app.unknown_me() {
        s.push_str(&format!(" · everyone in {c} (who you are is unknown)"));
    }
    s
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn heading_text(name: &str, counts: &str) -> String {
    format!("── {name} · {counts} ──")
}

/// Rows for a scoped list. In all-contexts mode each context's block (the items arrive
/// grouped) opens with a heading; the second value is the row index of item `sel`.
fn with_headings<T: ?Sized, R>(
    app: &App,
    items: &[&T],
    ctx_of: impl Fn(&T) -> Option<String>,
    heading: impl Fn(&str, &[&T]) -> R,
    row: impl Fn(&T) -> R,
    sel: usize,
) -> (Vec<R>, usize) {
    let (mut out, mut at, mut i) = (vec![], sel, 0);
    while i < items.len() {
        let c = ctx_of(items[i]);
        let j = i + items[i..].iter().take_while(|x| ctx_of(x) == c).count();
        if app.grouped() {
            if i <= sel {
                at += 1;
            }
            out.push(heading(c.as_deref().unwrap_or("other"), &items[i..j]));
        }
        out.extend(items[i..j].iter().map(|x| row(x)));
        i = j;
    }
    (out, at)
}

/// A table heading row: the text in column `at`, a rule through every other column.
fn heading_row(text: String, cols: usize, at: usize) -> Row<'static> {
    let rule = "─".repeat(200);
    Row::new((0..cols).map(|i| {
        if i == at {
            Cell::from(Line::from(vec![
                Span::styled(text.clone(), theme::accent().add_modifier(Modifier::BOLD)),
                Span::styled(format!(" {rule}"), theme::dim()),
            ]))
        } else {
            Cell::from(rule.clone()).style(theme::dim())
        }
    }))
}

fn heading_item(text: String) -> ListItem<'static> {
    ListItem::new(Line::from(Span::styled(
        text,
        theme::accent().add_modifier(Modifier::BOLD),
    )))
}

fn task_counts(ts: &[&Task], hidden: usize, backlog: usize) -> String {
    let needs = ts.iter().filter(|t| t.needs_you).count();
    let unknown = ts.iter().filter(|t| t.badge == Badge::Unknown).count();
    let mut s = plural(ts.len(), "task", "tasks");
    if needs > 0 {
        s.push_str(&format!(" · {needs} need you"));
    }
    if unknown > 0 {
        s.push_str(&format!(" · {unknown} state unknown"));
    }
    if hidden > 0 {
        s.push_str(&format!(" · {hidden} hidden"));
    }
    if backlog > 0 {
        s.push_str(&format!(" · backlog {backlog}"));
    }
    s
}

/// A context heading's counts for the Tasks list: every shown task of `c`, folded or not.
fn task_heading(app: &App, shown: &[&Task], c: &str) -> String {
    let b: Vec<&Task> = shown.iter().copied().filter(|t| t.context == c).collect();
    task_counts(&b, app.hidden(Some(c)), app.backlog(Some(c)))
}

/// The task rows shown in the wide detail's column.
fn task_list(app: &App, rows: &[ListRow], sel: usize) -> (Vec<ListItem<'static>>, usize) {
    let shown = app.visible_tasks();
    let refs: Vec<&ListRow> = rows.iter().collect();
    with_headings(
        app,
        &refs,
        |r| Some(r.ctx.clone()),
        |c, _| heading_item(heading_text(c, &task_heading(app, &shown, c))),
        |r| list_row(r, &app.marks),
        sel,
    )
}

/// A tree row's guides and fold marker (`│  └─ ▸ `); nothing in a flat list.
fn tree_prefix(shape: Option<&tree::Shape>) -> Vec<Span<'static>> {
    let Some(s) = shape else { return vec![] };
    let mut v = vec![Span::styled(s.guide.clone(), theme::dim())];
    match s.fold {
        Some(true) => v.push(Span::styled("▸ ", theme::accent())),
        Some(false) => v.push(Span::styled("▾ ", theme::accent())),
        None => {}
    }
    v
}

fn prefix_width(shape: Option<&tree::Shape>) -> usize {
    tree_prefix(shape)
        .iter()
        .map(|s| s.content.chars().count())
        .sum()
}

/// What a tree row holds below it: ` · 3 tasks · 1 needs you`, or in Decisions
/// ` · 2 open · 1 answered`. Shown on node rows, and on task rows while folded.
fn rollup(view: View, shape: Option<&tree::Shape>) -> Vec<Span<'static>> {
    let Some(s) = shape.filter(|s| s.fold.is_some()) else {
        return vec![];
    };
    let tree::Count { leaves, flagged } = s.count;
    let flag = |n: usize| {
        if n > 0 {
            theme::alert()
        } else {
            theme::muted()
        }
    };
    let mut v = vec![];
    if view == View::Decisions {
        v.push(Span::styled(format!(" · {flagged} open"), flag(flagged)));
        if leaves > flagged {
            let a = leaves - flagged;
            v.push(Span::styled(format!(" · {a} answered"), theme::muted()));
        }
    } else {
        let n = plural(leaves, "task", "tasks");
        v.push(Span::styled(format!(" · {n}"), theme::muted()));
        if flagged > 0 {
            let need = if flagged == 1 { "needs" } else { "need" };
            v.push(Span::styled(
                format!(" · {flagged} {need} you"),
                flag(flagged),
            ));
        }
    }
    v
}

/// A node row's title: bold, `(not read)` when baton could not read it.
fn node_title(b: &tree::Branch) -> Span<'static> {
    match &b.title {
        Some(t) => Span::styled(t.clone(), theme::bold()),
        None => Span::styled("(not read)", theme::dim()),
    }
}

/// A list's name with its tree mode: `· tree`, plus `· N folded` while rows shown are folded.
fn tree_name(app: &App, view: View, name: String, rows: &[ListRow]) -> String {
    if !app.tree_on(view) {
        return name;
    }
    let folded = rows
        .iter()
        .filter(|r| r.shape.as_ref().and_then(|s| s.fold) == Some(true))
        .count();
    match folded {
        0 => format!("{name} · tree"),
        n => format!("{name} · tree · {n} folded"),
    }
}

/// How long after an answer the orchestrator not acting on it is shown as a warning.
const ANSWER_WAIT_WARN: chrono::Duration = chrono::Duration::minutes(30);

/// A decision's state for display: who it is waiting on, and for how long.
fn decision_state(d: &Decision, now: chrono::DateTime<Utc>) -> (String, Style) {
    let age = |ts: &Option<String>| ts.as_deref().and_then(parse_ts);
    let ago = |ts: &Option<String>| age(ts).map(|t| format!(" {} ago", rel_age(t, now)));
    match d.status {
        DecisionStatus::Answered => {
            let late = age(&d.answered_at).is_some_and(|t| now - t >= ANSWER_WAIT_WARN);
            let st = if late {
                Style::default().fg(theme::WARN)
            } else {
                theme::muted()
            };
            let a = ago(&d.answered_at).unwrap_or_default();
            (format!("answered{a}, waiting on the orchestrator"), st)
        }
        DecisionStatus::Resolved => ("resolved".into(), theme::dim()),
        DecisionStatus::Open if d.prompt.is_some() => {
            let a = ago(&d.asked_at)
                .map(|a| format!(", asked{a}"))
                .unwrap_or_default();
            let what = match d.prompt.as_deref() {
                Some("input") => "waiting at its input",
                _ => "open in the pane",
            };
            (format!("{what}{a} · Enter goes there"), theme::alert())
        }
        DecisionStatus::Open if d.pending_question.is_some() => (
            "open · your question is waiting on a response".into(),
            Style::default().fg(theme::WARN),
        ),
        DecisionStatus::Open if d.id.is_none() => ("open · legacy note".into(), theme::alert()),
        DecisionStatus::Open => {
            let a = ago(&d.asked_at)
                .map(|a| format!(", asked{a}"))
                .unwrap_or_default();
            (format!("open{a}"), theme::alert())
        }
    }
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Decision rows grouped like the task list: the task, then the question and its state. In
/// tree mode, nested under their task's node.
fn decision_list(app: &App, rows: &[ListRow], sel: usize) -> (Vec<ListItem<'static>>, usize) {
    let refs: Vec<&ListRow> = rows.iter().collect();
    let shown = app.visible_decisions();
    let now = Utc::now();
    with_headings(
        app,
        &refs,
        |r| Some(r.ctx.clone()),
        |c, _| {
            let n = shown.iter().filter(|r| r.task.context == c).count();
            heading_item(heading_text(c, &plural(n, "decision", "decisions")))
        },
        |row| {
            let r = match &row.item {
                RowItem::Decision(r) => r,
                RowItem::Node(b) => return node_item(View::Decisions, b, row),
                RowItem::Task(t) => return list_row_of(t, row, &app.marks),
            };
            let (t, d) = (r.task, r.decision);
            let (state, st) = decision_state(d, now);
            let dot = if d.status == DecisionStatus::Open {
                theme::alert()
            } else {
                theme::muted()
            };
            let mut spans = tree_prefix(row.shape.as_ref());
            let mark = if row.shape.is_some() { "● " } else { " ● " };
            spans.extend([
                Span::styled(mark, dot),
                Span::styled(
                    format!("{} ", t.id),
                    theme::id().add_modifier(Modifier::BOLD),
                ),
            ]);
            spans.extend(
                app.marks
                    .spans(&truncate(&one_line(&d.text), 60), Style::default()),
            );
            if d.status != DecisionStatus::Open
                || d.pending_question.is_some()
                || d.prompt.is_some()
            {
                spans.push(Span::styled(format!("  {state}"), st));
            }
            ListItem::new(Line::from(spans))
        },
        sel,
    )
}

/// The context picker: one row per context, with what it holds.
fn draw_contexts(f: &mut Frame, app: &App, area: Rect) {
    let rows: Vec<Row> = app
        .contexts()
        .map(|c| {
            let ts: Vec<&Task> = app
                .snap
                .tasks
                .iter()
                .filter(|t| t.context == c.name)
                .collect();
            // Shown under the current mine/everyone setting, with what it hides.
            let hidden = app.hidden(Some(&c.name));
            let shown = match ts.len() - hidden {
                n if hidden > 0 => format!("{n} (+{hidden})"),
                n => n.to_string(),
            };
            let cur = app.scope == Scope::One(c.name.clone());
            let needs = ts.iter().filter(|t| t.needs_you).count();
            Row::new(vec![
                Cell::from(if cur { "•" } else { " " }).style(theme::accent()),
                Cell::from(c.name.clone()).style(theme::bold()),
                Cell::from(shown),
                Cell::from(if needs > 0 {
                    needs.to_string()
                } else {
                    "-".into()
                })
                .style(if needs > 0 {
                    theme::alert()
                } else {
                    theme::muted()
                }),
                Cell::from(app.decision_count(Some(&c.name)).label()),
                Cell::from(c.counts.sessions.to_string()),
            ])
        })
        .collect();
    let widths = [
        Constraint::Length(1),
        Constraint::Min(16),
        Constraint::Length(11),
        Constraint::Length(9),
        Constraint::Length(20),
        Constraint::Length(9),
    ];
    let header = Row::new(["", "context", "tasks", "need you", "decisions", "sessions"])
        .style(theme::header_row());
    let mut st = TableState::default().with_selected(Some(app.csel));
    f.render_stateful_widget(
        Table::new(rows, widths)
            .header(header)
            .block(
                Block::bordered()
                    .border_style(theme::border(true))
                    .title(format!(
                        " Contexts ({}) — pick one to show only it ",
                        app.contexts().count()
                    )),
            )
            .row_highlight_style(theme::selected())
            .highlight_symbol("› "),
        area,
        &mut st,
    );
}

fn draw_tasks(f: &mut Frame, app: &App, area: Rect) {
    let m = &app.marks;
    let shown = app.visible_tasks();
    let rows = app.task_rows();
    let tree_on = app.tree_on(View::Tasks);
    let task_row = |t: &Task, r: &ListRow| {
        let pin = if t.pin_rank.is_some() { "★" } else { " " };
        let check = t
            .progress
            .checklist
            .map(|(d, n)| format!("{d}/{n}"))
            .unwrap_or_default();
        let mut id = tree_prefix(r.shape.as_ref());
        id.push(Span::styled(t.id.clone(), theme::id()));
        let mut title = m.spans(&title_cell(t), Style::default());
        title.extend(rollup(
            View::Tasks,
            r.shape.as_ref().filter(|s| s.fold == Some(true)),
        ));
        let mut cells = vec![
            Cell::from(pin).style(theme::pin()),
            Cell::from(t.badge_text.clone()).style(theme::badge(t.badge)),
            Cell::from(Line::from(id)),
            Cell::from(Line::from(title)),
            Cell::from(t.ticket_key.clone().unwrap_or_default()).style(theme::id()),
            Cell::from(Line::from(m.spans(&pr_cell(t), Style::default()))),
        ];
        if !tree_on {
            cells.push(Cell::from(parent_cell(t)).style(theme::muted()));
        }
        cells.push(Cell::from(check));
        cells.push(Cell::from(age(t
            .last_activity
            .as_ref()
            .map(|a| a.at.as_str()))));
        Row::new(cells)
    };
    let node_row = |b: &tree::Branch, r: &ListRow| {
        let mut id = tree_prefix(r.shape.as_ref());
        id.push(Span::styled(b.id.clone(), theme::id()));
        let mut title = vec![node_title(b)];
        title.extend(rollup(View::Tasks, r.shape.as_ref()));
        Row::new(vec![
            Cell::from(""),
            Cell::from(b.kind.clone().unwrap_or_default()).style(theme::dim()),
            Cell::from(Line::from(id)),
            Cell::from(Line::from(title)),
        ])
    };
    let refs: Vec<&ListRow> = rows.iter().collect();
    let cols = if tree_on { 8 } else { 9 };
    let (table_rows, at) = with_headings(
        app,
        &refs,
        |r| Some(r.ctx.clone()),
        |c, _| heading_row(heading_text(c, &task_heading(app, &shown, c)), cols, 3),
        |r| match &r.item {
            RowItem::Task(t) => task_row(t, r),
            RowItem::Decision(d) => task_row(d.task, r),
            RowItem::Node(b) => node_row(b, r),
        },
        app.sel,
    );
    // The task column widens to hold the tree's guides, up to a third of the screen.
    let idw = rows
        .iter()
        .map(|r| {
            let id = match &r.item {
                RowItem::Task(t) => t.id.chars().count(),
                RowItem::Decision(d) => d.task.id.chars().count(),
                RowItem::Node(b) => b.id.chars().count(),
            };
            prefix_width(r.shape.as_ref()) + id
        })
        .max()
        .unwrap_or(0)
        .clamp(8, (area.width / 3).max(8) as usize) as u16;
    let mut widths = vec![
        Constraint::Length(1),
        Constraint::Length(14),
        Constraint::Length(idw),
        Constraint::Min(20),
        Constraint::Length(11),
        Constraint::Length(20),
    ];
    let mut names = vec!["", "state", "task", "title", "ticket", "PR"];
    if !tree_on {
        widths.push(Constraint::Length(24));
        names.push("parent");
    }
    widths.extend([Constraint::Length(6), Constraint::Length(6)]);
    names.extend(["list", "active"]);
    let header = sort_header(app, &names);
    let name = sorted(app, View::Tasks, format!("Tasks · {}", scope_label(app)));
    let name = tree_name(app, View::Tasks, name, &rows);
    let title = if app.tasks().is_empty() && !app.snap.loading {
        format!(" {name} — none in flight ")
    } else {
        list_title(&name, shown.len(), app.tasks().len(), &app.tfilter)
    };
    let table = Table::new(table_rows, widths)
        .header(header)
        .block(Block::bordered().title(title))
        .row_highlight_style(theme::selected())
        .highlight_symbol("› ");
    let mut st = TableState::default().with_selected((!rows.is_empty()).then_some(at));
    f.render_stateful_widget(table, area, &mut st);
}

/// A parked or overdue row carries what it waits on after the title; a review, why it waits or
/// why its state is unknown.
fn title_cell(t: &Task) -> String {
    if let Some(why) = &t.review_waiting {
        return format!("{} — {why}", t.title);
    }
    if let Some(why) = &t.review_unknown {
        return format!("{} — review status unknown: {why}", t.title);
    }
    let mut tail: Vec<String> = vec![];
    if let Some(l) = &t.launch {
        tail.push(l.text.clone());
    }
    if let Some(st) = &t.state {
        tail.push(st.text.clone());
    }
    match &t.waiting {
        Some(w) if matches!(t.badge, Badge::Parked | Badge::Overdue) => tail.push(w.clone()),
        _ => {}
    }
    if tail.is_empty() {
        t.title.clone()
    } else {
        format!("{} — {}", t.title, tail.join(" · "))
    }
}

/// The Tasks list's parent cell: the parent's id and title.
fn parent_cell(t: &Task) -> String {
    match t.ancestors.first() {
        Some(a) => match &a.title {
            Some(title) => format!("{} {title}", a.id),
            None => a.id.clone(),
        },
        None => t.parent.clone().unwrap_or_default(),
    }
}

/// The local tree above a task, root first, ending at the task: `a Title › b Title › leaf`.
fn local_trail(t: &Task) -> Option<String> {
    if t.ancestors.is_empty() {
        return None;
    }
    let mut parts: Vec<String> = t
        .ancestors
        .iter()
        .rev()
        .map(|a| match &a.title {
            Some(title) => format!("{} {title}", a.id),
            None => format!("{} (not read)", a.id),
        })
        .collect();
    if t.ancestors_truncated {
        parts.insert(0, "…".into());
    }
    parts.push(t.id.clone());
    Some(parts.join(" › "))
}

/// The ticket's chain in its own tracker, root first, and where the ref came from.
fn remote_trail(t: &Task) -> Option<String> {
    let r = t.remote.as_ref()?;
    let tk = t.ticket.as_ref();
    let mut parts: Vec<String> = tk
        .map(|i| {
            i.ancestors
                .iter()
                .rev()
                .map(|a| {
                    let kind = a
                        .kind
                        .as_deref()
                        .map(|k| format!(" ({k})"))
                        .unwrap_or_default();
                    format!("{} {}{kind}", a.key, a.title.clone().unwrap_or_default())
                })
                .collect()
        })
        .unwrap_or_default();
    parts.push(match (&t.ticket_key, tk) {
        (Some(k), Some(i)) => format!("{k} {}", i.title.clone().unwrap_or_default()),
        (Some(k), None) => k.clone(),
        (None, _) => r.reference.clone(),
    });
    let from = r
        .from
        .as_deref()
        .map(|f| format!("  · inherited from {f}"))
        .unwrap_or_default();
    Some(format!("{}{from}", parts.join(" › ").trim_end()))
}

/// A task's agent that hasn't started: where, what, and (not started) the way to its pane.
fn launch_line(l: &crate::api::Launch) -> String {
    let at = l.pane.clone().unwrap_or_default();
    let open = match (l.state, &l.pane_id) {
        (crate::api::LaunchState::Starting, _) | (_, None) => "",
        _ => " — w: open the pane",
    };
    format!("{at} {}{open}", l.text).trim().to_string()
}

fn detail_lines(
    t: &Task,
    focus: Option<&str>,
    snap: &crate::api::State,
    m: &Marks,
) -> Vec<Line<'static>> {
    let kv = |k: &str, v: String, vs: Style| -> Line<'static> {
        let mut spans = vec![Span::styled(format!("{k:>9} "), theme::dim())];
        spans.extend(m.spans(&v, vs));
        Line::from(spans)
    };
    let mut l: Vec<Line<'static>> = vec![];
    let plain = Style::default();
    l.push(Line::from(vec![
        Span::styled(
            format!("{}  ", t.id),
            theme::id().add_modifier(Modifier::BOLD),
        ),
        Span::styled(t.badge_text.clone(), theme::badge(t.badge)),
        Span::raw(format!("  [{}]", t.context)),
        Span::styled(
            if t.pin_rank.is_some() {
                "  ★ pinned"
            } else {
                ""
            }
            .to_string(),
            theme::pin(),
        ),
    ]));
    l.push(Line::from(m.spans(&t.title, plain)));
    if let Some(trail) = local_trail(t) {
        l.push(kv("local", trail, plain));
    }
    if let Some(trail) = remote_trail(t) {
        l.push(kv("remote", trail, plain));
    }
    if let Some(a) = &t.last_activity {
        l.push(kv("active", activity_text(a), theme::muted()));
    }
    l.push(kv("read", read_ages(&t.observed), theme::muted()));
    if let Some(st) = &t.state {
        let mut v = st.text.clone();
        if st.by.is_some() || st.at.is_some() {
            v.push_str(&format!(
                "  (set{}{})",
                st.by
                    .as_deref()
                    .map(|b| format!(" by {b}"))
                    .unwrap_or_default(),
                st.at
                    .as_deref()
                    .map(|a| format!(" {}", crate::util::short_ts(a)))
                    .unwrap_or_default()
            ));
        }
        l.push(kv("state", v, theme::badge(st.badge)));
    }
    if t.kept_open {
        let w = t
            .waiting
            .clone()
            .unwrap_or_else(|| "no reason recorded".into());
        let st = theme::badge(t.badge);
        l.push(kv("parked", w, st));
    }
    let ticket = match (&t.ticket_key, &t.ticket, &t.ticket_error) {
        (Some(k), Some(i), _) => format!(
            "{k} — {} [{}]",
            i.title.clone().unwrap_or_default(),
            i.status.clone().unwrap_or_default()
        ),
        (Some(k), None, Some(e)) => format!("{k} ({})", truncate(e, 80)),
        (Some(k), None, None) => k.clone(),
        _ => "-".into(),
    };
    l.push(kv("ticket", ticket, plain));
    if let (Some(_), Some(st)) = (&t.ticket, &t.ticket_stale) {
        l.push(kv("", truncate(&st.text(), 100), theme::muted()));
    }
    if let Some(e) = t.ticket.as_ref().and_then(|i| i.epic.as_ref()) {
        l.push(kv(
            "epic",
            format!("{} — {}", e.key, e.title.clone().unwrap_or_default()),
            plain,
        ));
    }
    let pr = match (&t.pr, &t.pr_error) {
        (Some(p), _) => format!(
            "{} · {}{} · review {} · checks {}",
            pr_cell(t),
            p.state,
            if p.is_draft { " (draft)" } else { "" },
            p.review_decision.clone().unwrap_or_else(|| "-".into()),
            p.checks.summary
        ),
        (None, Some(e)) => format!("error: {}", truncate(e, 80)),
        _ => "-".into(),
    };
    l.push(kv("PR", pr, plain));
    for b in &t.branches {
        l.push(kv(
            "branch",
            format!("{}:{} [{}] {}", b.repo, b.branch, b.status, b.worktree),
            theme::muted(),
        ));
    }
    if let Some(s) = t.session_id.as_deref().and_then(|id| snap.session(id)) {
        // An open decision below already says what it waits on, so the line is only its status.
        let asked = t.decisions.iter().any(|d| d.status == DecisionStatus::Open);
        let what = match (&s.waiting_on, &s.status_message) {
            _ if asked && matches!(s.status.as_str(), "idle" | "needs_input") => None,
            (Some(w), _) => Some(w.clone()),
            (None, m) => m.clone().filter(|m| !m.trim().is_empty()),
        };
        let line = match what {
            Some(w) => format!("{} {} — {w}", s.pane, s.status),
            None => format!("{} {}", s.pane, s.status),
        };
        l.push(kv("session", line, plain));
    }
    if let Some(x) = &t.launch {
        let st = match x.state {
            crate::api::LaunchState::Starting => theme::muted(),
            _ => theme::badge(Badge::NeedsYou),
        };
        l.push(kv("session", launch_line(x), st));
    }
    if let Some(x) = t.ticket.as_ref() {
        for e in &x.extra_links {
            l.push(kv("link", format!("{} {}", e.label, e.url), plain));
        }
    }
    let now = Utc::now();
    let many = t.decisions.len() > 1;
    for d in &t.decisions {
        let (state, st) = decision_state(d, now);
        l.push(Line::from(""));
        let mark = if many && focus == Some(d.key.as_str()) {
            "▶ "
        } else {
            ""
        };
        let head = match &d.id {
            Some(id) => format!("{mark}DECISION {id}"),
            None if d.prompt.is_some() => format!("{mark}PROMPT"),
            None if d.label_missing => format!("{mark}DECISION (label missing: no needs-decision)"),
            None => format!("{mark}DECISION"),
        };
        let hs = if d.status == DecisionStatus::Open {
            theme::alert()
        } else {
            theme::muted()
        };
        l.push(Line::from(vec![
            Span::styled(head, hs),
            Span::styled(format!("  {state}"), st),
        ]));
        for line in d.text.lines() {
            l.push(Line::from(m.spans(line, plain)));
        }
        for (i, o) in d.options.iter().enumerate() {
            l.push(Line::from(
                m.spans(&format!("  {}. {o}", i + 1), theme::accent()),
            ));
        }
        if let Some(r) = &d.recommendation {
            let good = Style::default().fg(theme::GOOD);
            l.push(Line::from(m.spans(&format!("  rec: {r}"), good)));
        }
        if let Some(q) = &d.pending_question {
            l.push(Line::from(
                m.spans(&format!("  you asked: {q}"), theme::muted()),
            ));
        }
        if let Some(a) = &d.answer {
            l.push(Line::from(
                m.spans(&format!("  your answer: {a}"), theme::muted()),
            ));
        }
    }
    let p = &t.progress;
    if p.status_line.is_some() || p.checklist.is_some() {
        l.push(Line::from(""));
        if let Some(s) = &p.status_line {
            l.push(kv("status", s.clone(), plain));
        }
        if let Some((d, n)) = p.checklist {
            l.push(kv("checklist", format!("{d}/{n}"), plain));
        }
        for d in &p.done {
            l.push(kv("done", d.clone(), theme::dim()));
        }
        for n in &p.next {
            l.push(kv("next", n.clone(), plain));
        }
    }
    l
}

/// How many of a task's routed answers the detail lists.
const ANSWERS_SHOWN: usize = 3;

/// The task's latest routed answers and what became of each; see "Answer delivery".
fn answer_lines(app: &App, task: &Task) -> Vec<Line<'static>> {
    let ds = app.deliveries_for(task);
    if ds.is_empty() {
        return vec![];
    }
    let mut l = vec![Line::from("")];
    for d in ds.iter().take(ANSWERS_SHOWN) {
        let st = if d.alarm {
            theme::alert()
        } else {
            theme::muted()
        };
        let when = chrono::DateTime::parse_from_rfc3339(&d.created_at)
            .map(|t| t.with_timezone(&chrono::Local).format("%H:%M").to_string())
            .unwrap_or_default();
        let resend = if d.alarm { " · A resends" } else { "" };
        l.push(Line::from(vec![
            Span::styled(format!("{:>9} ", "answer"), theme::dim()),
            Span::raw(format!("{when} {} ", truncate(&d.text, 50))),
            Span::styled(format!("— {}{resend}", d.label), st),
        ]));
    }
    if ds.len() > ANSWERS_SHOWN {
        l.push(Line::styled(
            format!("{:>9} +{} earlier", "", ds.len() - ANSWERS_SHOWN),
            theme::dim(),
        ));
    }
    l
}

fn draw_detail(f: &mut Frame, app: &App, area: Rect) {
    let (list_area, area) = match split(area.width) {
        Some((l, _)) => {
            let [a, b] =
                Layout::horizontal([Constraint::Length(l), Constraint::Min(1)]).areas(area);
            (Some(a), b)
        }
        None => (None, area),
    };
    // Focus only shows in the wide layout, where there is something to choose between.
    let (list_focus, detail_focus) = match list_area {
        Some(_) => (app.list_focus, !app.list_focus),
        // Narrow: j/k always drive the timeline.
        None => (false, true),
    };
    if let Some(la) = list_area {
        draw_list_column(f, app, la, list_focus);
    }
    let Some(t) = app.current() else {
        f.render_widget(Paragraph::new("task no longer in progress — Esc"), area);
        return;
    };
    let m = &app.marks;
    let focus = app.current_decision().map(|d| d.key.clone());
    let mut lines = detail_lines(t, focus.as_deref(), &app.snap, m);
    lines.extend(answer_lines(app, t));
    let h = (lines.len() as u16 + 2)
        .min(area.height.saturating_sub(5))
        .max(5);
    // Leave the timeline and its preview at least half the height.
    let h = h.min((area.height / 2).max(5));
    let [top, bot] = Layout::vertical([Constraint::Length(h), Constraint::Min(3)]).areas(area);
    let [bot, preview] =
        Layout::vertical([Constraint::Percentage(40), Constraint::Percentage(60)]).areas(bot);
    f.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .block(Block::bordered().title(" Task ")),
        top,
    );
    let items: Vec<ListItem> = app
        .timeline
        .iter()
        .map(|i| {
            let mut spans = vec![
                Span::styled(
                    format!(
                        "{:<11} ",
                        i.ts.as_deref()
                            .map(crate::util::short_ts)
                            .unwrap_or_default()
                    ),
                    theme::dim(),
                ),
                Span::styled(format!("{:<14} ", i.source), theme::accent()),
            ];
            spans.extend(m.spans(&i.title, Style::default()));
            ListItem::new(Line::from(spans))
        })
        .collect();
    let list = List::new(items)
        .block(
            Block::bordered()
                .border_style(theme::border(detail_focus))
                .title(format!(" Timeline ({}) ", app.timeline.len())),
        )
        .highlight_style(theme::selected());
    let mut st = ListState::default().with_selected(Some(app.tsel));
    f.render_stateful_widget(list, bot, &mut st);
    draw_preview(f, app, preview);
}

/// The full text of the highlighted timeline item, wrapped; `J`/`K` scroll it.
fn draw_preview(f: &mut Frame, app: &App, area: Rect) {
    let Some(i) = app.timeline.get(app.tsel) else {
        f.render_widget(Block::bordered().title(" Item "), area);
        return;
    };
    let body = if i.body.trim().is_empty() {
        i.transcript.clone().unwrap_or_default()
    } else {
        i.body.clone()
    };
    // A title that is just the body's start, shortened, is not repeated above it.
    let short = i.title.trim().trim_end_matches('…').trim_end();
    let mut lines = vec![];
    if body.trim().is_empty() || !body.trim_start().starts_with(short) {
        lines.push(Line::from(app.marks.spans(&i.title, theme::bold())));
        lines.push(Line::from(""));
    }
    lines.extend(
        body.lines()
            .map(|l| Line::from(app.marks.spans(l, Style::default()))),
    );
    let ts =
        i.ts.as_deref()
            .map(crate::util::short_ts)
            .unwrap_or_default();
    f.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((app.pscroll, 0))
            .block(
                Block::bordered()
                    .title(format!(" {} {ts} ", i.source))
                    .title_bottom(" J/K scroll · Enter open "),
            ),
        area,
    );
}

/// One compact row of a list column: pin, badge dot, id, title; or a tree node.
fn list_row(r: &ListRow, m: &Marks) -> ListItem<'static> {
    match &r.item {
        RowItem::Task(t) => list_row_of(t, r, m),
        RowItem::Decision(d) => list_row_of(d.task, r, m),
        RowItem::Node(b) => node_item(View::Tasks, b, r),
    }
}

/// A tree node as a list item: guides, marker, id, bold title, type, roll-up.
fn node_item(view: View, b: &tree::Branch, r: &ListRow) -> ListItem<'static> {
    let mut spans = tree_prefix(r.shape.as_ref());
    spans.push(Span::styled(
        format!("{} ", b.id),
        theme::id().add_modifier(Modifier::BOLD),
    ));
    spans.push(node_title(b));
    if let Some(k) = &b.kind {
        spans.push(Span::styled(format!(" ({k})"), theme::dim()));
    }
    spans.extend(rollup(view, r.shape.as_ref()));
    ListItem::new(Line::from(spans))
}

fn list_row_of(t: &Task, r: &ListRow, m: &Marks) -> ListItem<'static> {
    let mut spans = tree_prefix(r.shape.as_ref());
    spans.extend([
        Span::styled(if t.pin_rank.is_some() { "★" } else { " " }, theme::pin()),
        Span::styled("● ", theme::badge(t.badge)),
        Span::styled(
            format!("{} ", t.id),
            theme::id().add_modifier(Modifier::BOLD),
        ),
    ]);
    spans.extend(m.spans(&t.title, Style::default()));
    spans.extend(rollup(
        View::Tasks,
        r.shape.as_ref().filter(|s| s.fold == Some(true)),
    ));
    ListItem::new(Line::from(spans))
}

/// The wide detail's left column: the list the detail was opened from.
fn draw_list_column(f: &mut Frame, app: &App, area: Rect, focused: bool) {
    let (items, sel, title): (Vec<ListItem>, usize, String) = match app.detail_from {
        View::Decisions => {
            let rows = app.decision_rows();
            let name = sorted(
                app,
                View::Decisions,
                format!("Decisions · {}", scope_label(app)),
            );
            let name = tree_name(app, View::Decisions, name, &rows);
            let title = decisions_title(app, &name, app.visible_decisions().len());
            let (items, at) = decision_list(app, &rows, app.dsel);
            (items, at, title)
        }
        _ => {
            let rows = app.origin_rows();
            let name = sorted(app, View::Tasks, format!("Tasks · {}", scope_label(app)));
            let name = tree_name(app, View::Tasks, name, &rows);
            let shown = app.visible_tasks().len();
            let title = list_title(&name, shown, app.tasks().len(), &app.tfilter);
            let (items, at) = task_list(app, &rows, app.sel);
            (items, at, title)
        }
    };
    let mut st = ListState::default().with_selected(Some(sel));
    f.render_stateful_widget(
        List::new(items)
            .block(
                Block::bordered()
                    .border_style(theme::border(focused))
                    .title(title),
            )
            .highlight_style(theme::selected()),
        area,
        &mut st,
    );
}

fn draw_decisions(f: &mut Frame, app: &App, area: Rect) {
    let total = app.decisions().len();
    let ds = app.visible_decisions();
    let name = sorted(
        app,
        View::Decisions,
        format!("Decisions · {}", scope_label(app)),
    );
    if total == 0 {
        f.render_widget(
            Paragraph::new("No decisions.").block(Block::bordered().title(format!(" {name} "))),
            area,
        );
        return;
    }
    let [left, right] =
        Layout::horizontal([Constraint::Percentage(40), Constraint::Percentage(60)]).areas(area);
    let rows = app.decision_rows();
    let name = tree_name(app, View::Decisions, name, &rows);
    let (items, at) = decision_list(app, &rows, app.dsel);
    let mut st = ListState::default().with_selected((!rows.is_empty()).then_some(at));
    f.render_stateful_widget(
        List::new(items)
            .block(
                Block::bordered()
                    .border_style(theme::border(true))
                    .title(decisions_title(app, &name, ds.len())),
            )
            .highlight_style(theme::selected()),
        left,
        &mut st,
    );
    let picked = rows.get(app.dsel).map(|r| (&r.item, r));
    if let Some((RowItem::Node(b), row)) = picked {
        let mut spans = vec![
            Span::styled(format!("{} ", b.id), theme::id()),
            node_title(b),
        ];
        spans.extend(rollup(View::Decisions, row.shape.as_ref()));
        let hint = Line::styled(
            "space folds or unfolds it · z folds all · Z unfolds all",
            theme::dim(),
        );
        f.render_widget(
            Paragraph::new(vec![Line::from(spans), hint])
                .wrap(Wrap { trim: false })
                .block(Block::bordered()),
            right,
        );
    }
    if let Some((RowItem::Decision(r), _)) = picked {
        let t = r.task;
        f.render_widget(
            Paragraph::new({
                let mut l = detail_lines(t, Some(&r.decision.key), &app.snap, &app.marks);
                l.extend(answer_lines(app, t));
                l
            })
            .wrap(Wrap { trim: false })
            .block(Block::bordered()),
            right,
        );
    }
}

fn draw_sessions(f: &mut Frame, app: &App, area: Rect) {
    let m = &app.marks;
    let shown = app.sessions_sorted();
    let n = shown.len();
    let row = |s: &Session| {
        let st = match s.status.as_str() {
            "needs_input" | "needs_permission" => Style::default().fg(theme::ALERT),
            "working" => Style::default().fg(theme::WARN),
            _ => theme::muted(),
        };
        let repo = std::path::Path::new(&s.worktree)
            .file_name()
            .map(|x| x.to_string_lossy().into_owned())
            .unwrap_or_default();
        let task = app
            .task_for_session(s)
            .map(|t| t.id.clone())
            .unwrap_or_else(|| {
                if s.orchestrator {
                    "orchestrator".into()
                } else {
                    String::new()
                }
            });
        let i = shown.iter().position(|x| std::ptr::eq(*x, s));
        Row::new(vec![
            Cell::from(i.map(crate::app::index_label).unwrap_or_default())
                .style(theme::index_key()),
            Cell::from(if s.closed {
                "closed".into()
            } else {
                s.status.clone()
            })
            .style(st),
            Cell::from(if s.closed {
                s.tmux.clone()
            } else {
                s.pane.clone()
            }),
            Cell::from(repo),
            Cell::from(Line::from(
                m.spans(&s.branch.clone().unwrap_or_default(), Style::default()),
            )),
            Cell::from(task.clone()).style(if task == "orchestrator" {
                theme::muted()
            } else {
                theme::id()
            }),
            Cell::from(Line::from(m.spans(
                &s.description.clone().unwrap_or_default(),
                Style::default(),
            ))),
            Cell::from(age(s.last_activity.as_deref().or(s.closed_at.as_deref()))),
            Cell::from(s.tool_calls.map(|n| n.to_string()).unwrap_or_default()),
        ])
    };
    let (rows, at) = with_headings(
        app,
        &shown,
        |s| s.context.clone(),
        |c, b| {
            heading_row(
                heading_text(c, &plural(b.len(), "session", "sessions")),
                9,
                2,
            )
        },
        row,
        app.ssel,
    );
    let widths = [
        Constraint::Length(3),
        Constraint::Length(16),
        Constraint::Length(32),
        Constraint::Length(30),
        Constraint::Length(28),
        Constraint::Length(12),
        Constraint::Min(12),
        Constraint::Length(4),
        Constraint::Length(6),
    ];
    let header = sort_header(
        app,
        &[
            "",
            "status",
            "tmux",
            "worktree",
            "branch",
            "task",
            "description",
            "age",
            "calls",
        ],
    );
    let mut st = TableState::default().with_selected((n > 0).then_some(at));
    f.render_stateful_widget(
        Table::new(rows, widths)
            .header(header)
            .block(Block::bordered().title(if app.show_closed {
                format!(
                    "{}— Enter reopen · e describe · X live ",
                    list_title(
                        &sorted(
                            app,
                            View::Sessions,
                            format!("Closed sessions · {}", scope_label(app))
                        ),
                        n,
                        app.session_total(),
                        &app.sfilter
                    )
                )
            } else {
                format!(
                    "{}— X closed ",
                    list_title(
                        &sorted(
                            app,
                            View::Sessions,
                            format!("Sessions · {}", scope_label(app))
                        ),
                        n,
                        app.session_total(),
                        &app.sfilter
                    )
                )
            }))
            .row_highlight_style(theme::selected()),
        area,
        &mut st,
    );
}

fn draw_viewer(f: &mut Frame, app: &mut App, area: Rect) {
    let Some(v) = app.viewer.as_mut() else {
        return;
    };
    if v.width != area.width {
        v.rebuild(area.width);
    }
    let h = area.height.saturating_sub(2) as usize;
    v.fit(h);
    let matches: std::collections::HashSet<usize> = v.matches.iter().copied().collect();
    let lines: Vec<Line> = v
        .lines
        .iter()
        .enumerate()
        .skip(v.scroll)
        .take(h)
        .map(|(n, (text, i, head))| {
            let e = &v.entries[*i];
            let mut st = match (e.kind, head) {
                (EntryKind::User, true) => Style::default()
                    .fg(theme::GOOD)
                    .add_modifier(Modifier::BOLD),
                (EntryKind::Assistant, true) => Style::default()
                    .fg(theme::ACCENT)
                    .add_modifier(Modifier::BOLD),
                (EntryKind::Tool | EntryKind::ToolResult, _) => theme::dim(),
                _ => Style::default(),
            };
            if matches.contains(&n) {
                st = st.patch(theme::banner());
            }
            if n == v.cursor {
                st = st.patch(theme::selected());
            }
            Line::styled(text.clone(), st)
        })
        .collect();
    let title = format!(
        " {} — {}/{}{} ",
        truncate(&v.title, 60),
        v.cursor + 1,
        v.lines.len(),
        if v.query.is_empty() {
            String::new()
        } else {
            format!(" · /{} ({} hits)", v.query, v.matches.len())
        }
    );
    f.render_widget(Clear, area);
    f.render_widget(
        Paragraph::new(lines).block(Block::bordered().title(title)),
        area,
    );
}

/// The build, where fermata reads and writes, then one row per source.
fn draw_health(f: &mut Frame, app: &App, area: Rect) {
    use crate::health;
    let paths = &app.server.paths;
    let serving = app.serving.is_some() as u16;
    let [top, table] = Layout::vertical([
        Constraint::Length(paths.len() as u16 + 3 + serving),
        Constraint::Min(3),
    ])
    .areas(area);
    let mut lines = vec![Line::styled(health::build_line(), theme::bold())];
    lines.extend(paths.iter().map(|p| {
        Line::from(vec![
            Span::styled(format!("{:<6} ", p.name), theme::muted()),
            Span::raw(p.path.clone()),
        ])
    }));
    if let Some(s) = &app.serving {
        let (text, style) = match s {
            Ok(url) => (url.clone(), Style::default()),
            Err(why) => (format!("not serving: {why}"), theme::alert()),
        };
        lines.push(Line::from(vec![
            Span::styled(format!("{:<6} ", "api"), theme::muted()),
            Span::styled(text, style),
        ]));
    }
    f.render_widget(
        Paragraph::new(lines).block(Block::bordered().title(" Diagnostics ")),
        top,
    );
    let now = Utc::now();
    let all = &app.snap.health;
    let degraded = all.iter().filter(|r| r.degraded).count();
    let rows: Vec<Row> = all
        .iter()
        .map(|r| {
            let c = health::cells(r, now);
            let state = if r.degraded {
                theme::alert()
            } else {
                theme::muted()
            };
            Row::new(vec![
                Cell::from(c[0].clone()).style(theme::bold()),
                Cell::from(c[1].clone()),
                Cell::from(c[2].clone()).style(state),
                Cell::from(c[3].clone()),
                Cell::from(c[4].clone()),
                Cell::from(c[5].clone()),
            ])
        })
        .collect();
    let widths = [
        Constraint::Length(12),
        Constraint::Length(15),
        Constraint::Length(20),
        Constraint::Length(9),
        Constraint::Length(9),
        Constraint::Min(20),
    ];
    let title = match degraded {
        0 => " Sources — all ok ".to_string(),
        n => format!(" Sources — {} degraded ", plural(n, "source", "sources")),
    };
    f.render_widget(
        Table::new(rows, widths)
            .header(Row::new(health::HEADERS).style(theme::header_row()))
            .block(Block::bordered().title(title)),
        table,
    );
}

fn draw_help(f: &mut Frame, area: Rect) {
    let text = "\
Views:   t tasks · d decisions · s sessions · H health · ? help · q quit · Esc back · R ask baton to refresh
Sort:    S then a highlighted letter: sort by that column (again flips it) · S S default order
Tree:    T (Tasks, Decisions) nests rows under their parents, epics and tasks · T again: flat list
         space or Enter on a node folds/unfolds it · z folds all · Z unfolds all
Scope:   M all contexts ↔ one context · C pick the context · [ ] previous/next context
         all contexts: each context's items in their own block, under a heading
         u mine ↔ everyone (Tasks): mine = assigned to you, unassigned, or waiting on you
Tasks:   j/k move · Enter detail · o ticket · e epic · p PR · c CI run · r reload
         w go to the task's session (else a new window in its worktree) · W new window in worktree
         : or i  type an instruction/answer for the selected task · * pin ticket · + pin epic
Detail:  same open keys · a answer · 1-9 pre-fill an option · j/k timeline · Enter open item · r ask baton to refresh this task
         v conversation: this task's turns, decisions, workers and notes, oldest first
         A resend the latest answer that failed or was not received
         J/K scroll the highlighted item's full text (the panel under the timeline)
         wide (140+ cols): list beside detail · j/k move the list · Tab/Enter timeline · Tab list
Decide:  1-9 pre-fill option N into the input bar · a free-form answer · Enter detail
         on a prompt open in a pane (question, permission, waiting session): Enter goes to the pane
Session: Enter jump (tmux switch-client) · r quick reply · l session log · v transcript · o its task
         0-9, M-a..M-z  act on the row with that key, as Enter (M- needs Option sent as Meta)
         e describe · x close (confirm: y kill claude + pane, k kill claude only) · X closed list
         (Enter there reopens with the agent's resume, confirmed) · B save snapshot · L restore (confirmed)
Filter:  / on Tasks, Decisions or Sessions narrows the list as you type · Enter locks it
         Esc (typing or locked) shows the whole list again · Up/Down move while typing
Mouse:   m toggles mouse capture (off by default so text selection works)
Viewer:  j/k scroll · Enter expand/collapse tool call · / search · n/N next/prev
         t open the transcript behind the entry (Esc comes back)

Routing: input goes to the task's live session pane if there is one, else to the orchestrator
pane prefixed [fermata <id>], and is always recorded as a tracker note (ANSWER …, with what
happened to it). A non-Claude pane whose session is 'working' asks for confirmation first. A
pane at a dialog (AskUserQuestion, permission) is not typed into: the answer is held and sent
when the dialog closes. The detail shows each answer's state; 'not yet received' means the
session never saw it (A resends). --dry-run logs instead of sending/noting.";
    f.render_widget(
        Paragraph::new(text)
            .block(Block::bordered().title(format!(" Help — {} ", crate::health::build_line()))),
        area,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::Item;
    use crate::app::tests::{Fix, ctx, fix};
    use crate::core::tests::jt;
    use crate::model;

    #[test]
    fn pr_cells() {
        let mut t = Task::default();
        assert_eq!(pr_cell(&t), "-");
        t.pr = Some(crate::api::Pr {
            number: "7".into(),
            state: "OPEN".into(),
            is_draft: true,
            checks: crate::api::Checks {
                summary: "no checks".into(),
                ..Default::default()
            },
            ..Default::default()
        });
        assert_eq!(pr_cell(&t), "#7 draft no checks");
    }

    #[test]
    fn prompts_show_their_text_in_decisions() {
        let mut app = fix();
        let mut t = jt("ctx-1");
        t.session = Some(model::Session {
            status: "needs_permission".into(),
            prompt: Some(model::Prompt {
                kind: "permission".into(),
                text: "May I?\nBash: make it".into(),
                ..Default::default()
            }),
            ..Default::default()
        });
        crate::prompts::apply(&mut t);
        app.m.tasks = vec![t];
        app.load();
        app.view = View::Decisions;
        let s = screen(&mut app, 200);
        for x in [
            "May I? Bash: make it",
            "PROMPT",
            "open in the pane · Enter goes there",
        ] {
            assert!(s.contains(x), "{x}");
        }
    }

    #[test]
    fn tree_mode_draws_guides_and_rollups() {
        use crate::app::tests::under;
        let mut app = fix();
        let mut a2 = under("a.2", &["e"]);
        a2.badge = model::Badge::NeedsYou;
        app.m.tasks = vec![under("a.1", &["e"]), under("x", &[]), a2];
        app.load();
        app.on_key(ratatui::crossterm::event::KeyEvent::from(
            ratatui::crossterm::event::KeyCode::Char('T'),
        ));
        let s = screen(&mut app, 160);
        for x in [
            "Tasks · all contexts · tree (3)",
            "▾ e",
            "Stream e · 2 tasks · 1 needs you",
            "├─ a.1",
            "└─ a.2",
            "epic",
        ] {
            assert!(s.contains(x), "{x}: {s}");
        }
        assert!(!s.contains("parent"), "the tree shows the parent");
        app.on_key(ratatui::crossterm::event::KeyEvent::from(
            ratatui::crossterm::event::KeyCode::Char('z'),
        ));
        let s = screen(&mut app, 160);
        assert!(s.contains("· tree · 1 folded") && s.contains("▸ e"), "{s}");
        assert!(s.contains("1 needs you") && !s.contains("a.2"), "{s}");
        app.view = View::Decisions;
        app.on_key(ratatui::crossterm::event::KeyEvent::from(
            ratatui::crossterm::event::KeyCode::Char('T'),
        ));
        let s = screen(&mut app, 200);
        assert!(s.contains("▾ e Stream e (epic) · 2 open"), "{s}");
        assert!(
            s.contains("│  └─ ● a.1") && s.contains("▾ x title x · 1 open"),
            "{s}"
        );
        assert!(s.contains("└─ ▾ a.2 title a.2 · 1 open"), "{s}");
    }

    #[test]
    fn layout_by_width() {
        assert_eq!(split(80), None);
        assert_eq!(split(WIDE - 1), None);
        assert_eq!(split(WIDE), Some((42, 98)));
        assert_eq!(split(160), Some((48, 112)));
        assert_eq!(split(240), Some((56, 184)));
    }

    fn screen(app: &mut App, w: u16) -> String {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let mut term = Terminal::new(TestBackend::new(w, 30)).unwrap();
        term.draw(|f| draw(f, app)).unwrap();
        let buf = term.backend().buffer().clone();
        buf.content().iter().map(|c| c.symbol()).collect()
    }

    #[test]
    fn sorted_lists_say_so_in_the_header_and_title() {
        let mut app = fix();
        app.m.tasks = vec![jt("ctx-1"), jt("ctx-2")];
        app.load();
        app.tsort = Some(crate::sort::Sort {
            col: 7,
            desc: false,
        });
        let s = screen(&mut app, 120);
        assert!(
            s.contains("active ▲") && s.contains("Tasks · all contexts · by active ▲"),
            "{s}"
        );
        app.view = View::Decisions;
        app.sorting = true;
        let s = screen(&mut app, 160);
        assert!(s.contains("sort: [t]ask [q]uestion [s]tate [a]ge"), "{s}");
    }

    /// An answered decision is listed, so the tab and the list title both name it.
    #[test]
    fn decisions_tab_and_title_agree_on_answered_ones() {
        use crate::model::{Decision, DecisionStatus};
        let mut app = fix();
        let mut t = jt("ctx-1");
        t.decisions = vec![Decision {
            status: DecisionStatus::Answered,
            ..Default::default()
        }];
        app.m.tasks = vec![t];
        app.load();
        app.view = View::Decisions;
        let s = screen(&mut app, 160);
        assert!(s.contains("d Decisions (0 +1 answered)"), "{s}");
        assert!(
            s.contains("Decisions · all contexts (0 open · 1 answered)"),
            "{s}"
        );
    }

    #[test]
    fn detail_layout_switches_with_width() {
        let mut app = fix();
        app.m.tasks = vec![jt("ctx-1"), jt("ctx-2")];
        app.load();
        app.view = View::Detail;
        app.detail_id = Some("ctx-2".into());
        app.sel = 1;
        let wide = screen(&mut app, 160);
        assert!(wide.contains("Tasks · all contexts (2)") && wide.contains("ctx-1"));
        let narrow = screen(&mut app, 120);
        assert!(!narrow.contains("Tasks · all contexts (2)") && !narrow.contains("ctx-1"));
        assert_eq!(app.width, 120);
        assert!(screen(&mut app, 160).contains("Tasks · all contexts (2)"));
        assert_eq!((app.detail_id.as_deref(), app.sel), (Some("ctx-2"), 1));
    }

    #[test]
    fn timeline_preview_shows_the_highlighted_item_in_full() {
        let mut app = fix();
        app.m.tasks = vec![jt("ctx-1")];
        app.load();
        app.view = View::Detail;
        app.detail_id = Some("ctx-1".into());
        let item = |title: &str, body: &str| Item {
            ts: None,
            source: "note".into(),
            title: title.into(),
            body: body.into(),
            transcript: None,
        };
        app.timeline = vec![
            item("first", "first body line one\nfirst body line two"),
            item("second", "second body, much longer"),
        ];
        let s = screen(&mut app, 100);
        assert!(s.contains("first body line two") && !s.contains("second body"));
        app.tsel = 1;
        let s = screen(&mut app, 100);
        assert!(s.contains("second body, much longer") && !s.contains("first body"));
    }

    #[test]
    fn ids_and_prs_are_coloured_in_the_task_list() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let mut app = fix();
        let mut t = jt("ctx-9");
        t.pr = Some(model::PrInfo {
            number: "42".into(),
            state: "OPEN".into(),
            ..Default::default()
        });
        app.m.tasks = vec![t];
        app.load();
        let mut term = Terminal::new(TestBackend::new(140, 10)).unwrap();
        term.draw(|f| draw(f, &mut app)).unwrap();
        let buf = term.backend().buffer().clone();
        let fg_of = |needle: &str| {
            let cells = buf.content();
            let n: Vec<String> = needle.chars().map(String::from).collect();
            let at = (0..cells.len())
                .find(|&i| {
                    n.iter()
                        .enumerate()
                        .all(|(k, ch)| cells.get(i + k).is_some_and(|c| c.symbol() == ch))
                })
                .unwrap();
            cells[at].fg
        };
        assert_eq!(fg_of("ctx-9"), theme::ID);
        assert_eq!(fg_of("#42"), theme::PR);
    }

    #[test]
    fn renders_without_panic() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let mut app = fix();
        let mut t = jt("ctx-1");
        t.badge = model::Badge::NeedsYou;
        t.decisions = vec![
            model::Decision {
                text: "ship?".into(),
                options: vec!["yes".into()],
                recommendation: Some("yes".into()),
                label_missing: true,
                ..Default::default()
            },
            model::Decision {
                id: Some("d0000001".into()),
                text: "rename?".into(),
                status: model::DecisionStatus::Answered,
                answered_at: Some("2026-01-01T00:00:00Z".into()),
                ..Default::default()
            },
        ];
        app.m.tasks.push(t);
        app.load();
        let mut term = Terminal::new(TestBackend::new(120, 32)).unwrap();
        for v in [
            View::Tasks,
            View::Decisions,
            View::Sessions,
            View::Help,
            View::Detail,
        ] {
            app.view = v;
            app.detail_id = Some("ctx-1".into());
            term.draw(|f| draw(f, &mut app)).unwrap();
        }
        let buf = term.backend().buffer().clone();
        let text: String = buf.content().iter().map(|c| c.symbol()).collect();
        assert!(text.contains("DECISION"));
        assert!(text.contains("label missing"));
        assert!(text.contains("DECISION d0000001"));
        assert!(text.contains("waiting on the orchestrator"));

        app.health.fail(
            "ctx",
            crate::health::Source::State,
            "tasks",
            "timeout",
            "timed out",
        );
        app.load();
        app.view = View::Health;
        term.draw(|f| draw(f, &mut app)).unwrap();
        let buf = term.backend().buffer().clone();
        let text: String = buf.content().iter().map(|c| c.symbol()).collect();
        assert!(text.contains("⚠ 1 source degraded · H"));
        assert!(text.contains("Sources — 1 source degraded"));
        assert!(text.contains("timeout [tasks]: timed out"));
    }

    #[test]
    fn filter_shows_in_title_and_footer() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let mut app = fix();
        app.m.tasks = vec![jt("ctx-1"), jt("ctx-2"), jt("other-3")];
        app.load();
        app.tfilter = Filter {
            query: "ctx".into(),
            editing: true,
        };
        let mut term = Terminal::new(TestBackend::new(160, 20)).unwrap();
        term.draw(|f| draw(f, &mut app)).unwrap();
        let text: String = term
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(text.contains("Tasks · all contexts (2/3) · /ctx"));
        assert!(text.contains("/ctx█"));
        assert!(!text.contains("other-3"));
    }

    #[test]
    fn sessions_rows_start_with_their_index_key() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let mut app = fix();
        app.m.sessions = (0..12)
            .map(|i| model::Session {
                session_id: format!("s-{i}"),
                branch: Some(format!("branch-{i:02}")),
                worktree: format!("/wt/{i}"),
                ..Default::default()
            })
            .collect();
        app.load();
        app.view = View::Sessions;
        let mut term = Terminal::new(TestBackend::new(160, 20)).unwrap();
        term.draw(|f| draw(f, &mut app)).unwrap();
        let buf = term.backend().buffer();
        let lines: Vec<String> = (0..buf.area.height)
            .map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect())
            .collect();
        let row = |br: &str| lines.iter().find(|l| l.contains(br)).unwrap().clone();
        assert!(
            row("branch-00")
                .trim_start_matches(['│', ' '])
                .starts_with("0 ")
        );
        assert!(
            row("branch-09")
                .trim_start_matches(['│', ' '])
                .starts_with("9 ")
        );
        assert!(
            row("branch-11")
                .trim_start_matches(['│', ' '])
                .starts_with("M-b")
        );
    }

    fn two_contexts(app: &mut Fix) {
        app.m.contexts = vec![ctx("alpha"), ctx("beta")];
        let t = |id: &str, c: &str| {
            let mut t = jt(id);
            t.context = c.into();
            t
        };
        // Sorted by urgency, interleaving the contexts, as the loader leaves them.
        app.m.tasks = vec![t("b-1", "beta"), t("a-1", "alpha"), t("b-2", "beta")];
        app.load();
    }

    #[test]
    fn all_contexts_mode_groups_tasks_under_headings() {
        let mut app = fix();
        two_contexts(&mut app);
        let text = screen(&mut app, 160);
        let at = |s: &str| text.find(s).unwrap_or_else(|| panic!("{s} not shown"));
        assert!(text.contains("all contexts"));
        assert!(at("alpha · 1 task") < at("a-1"));
        assert!(at("a-1") < at("beta · 2 tasks"));
        assert!(at("beta · 2 tasks") < at("b-1") && at("b-1") < at("b-2"));
    }

    #[test]
    fn mine_mode_says_what_it_hides_and_where_it_cannot_apply() {
        let mut app = fix();
        two_contexts(&mut app);
        app.m.me.insert("alpha".into(), "Me".into());
        let mut theirs = jt("a-2");
        theirs.context = "alpha".into();
        theirs.task.assignee = Some("Someone".into());
        app.m.tasks.push(theirs);
        app.load();
        let text = screen(&mut app, 200);
        assert!(text.contains("· mine · 1 hidden · everyone in beta (who you are is unknown)"));
        assert!(text.contains("alpha · 1 task · 1 state unknown · 1 hidden"));
        assert!(!text.contains("a-2"));
        app.everyone = true;
        let text = screen(&mut app, 200);
        assert!(text.contains("· everyone") && text.contains("a-2"));
        assert!(text.contains("alpha · 2 tasks · 2 state unknown ──"));
    }

    #[test]
    fn declared_state_and_backlog_are_shown() {
        let mut app = fix();
        two_contexts(&mut app);
        let t = &mut app.m.tasks[0];
        t.task.state = Some(model::TaskState {
            state: "paused".into(),
            why: Some("user stopped the CI wait".into()),
            ..Default::default()
        });
        t.badge = model::Badge::Paused;
        app.m.backlog.insert("alpha".into(), 7);
        app.load();
        let text = screen(&mut app, 220);
        assert!(text.contains("paused: user stopped the CI wait"));
        assert!(text.contains("backlog 7"));
    }

    #[test]
    fn one_context_mode_shows_only_that_context_without_headings() {
        let mut app = fix();
        two_contexts(&mut app);
        app.set_scope(Scope::One("beta".into()));
        let text = screen(&mut app, 160);
        assert!(text.contains("context: beta") && text.contains("b-1") && text.contains("b-2"));
        assert!(!text.contains("a-1") && !text.contains("── beta"));
    }
}
