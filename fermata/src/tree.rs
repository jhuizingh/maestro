//! Tree mode for the Tasks and Decisions lists: nest rows under their ancestors. Pure; knows
//! nothing of tasks or decisions. See "Tree mode" in DESIGN.md.
use std::collections::{HashMap, HashSet};

/// An ancestor as a leaf's chain names it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Branch {
    pub id: String,
    /// None when it could not be read.
    pub title: Option<String>,
    /// Its type in the tracker (`epic`, …).
    pub kind: Option<String>,
}

/// One item of the list, in the view's order.
#[derive(Debug, Clone, Default)]
pub struct Leaf {
    pub ctx: String,
    /// Its row key (selection is by it).
    pub key: String,
    /// The id it goes by when it is another leaf's ancestor (a task); None for a decision.
    pub id: Option<String>,
    /// Its ancestors, nearest first.
    pub chain: Vec<Branch>,
    /// Counted in the roll-up's second figure: needs you, or open.
    pub flag: bool,
}

/// The leaves below a row.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Count {
    pub leaves: usize,
    pub flagged: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    /// `leaves[i]`.
    Leaf(usize),
    /// An ancestor that is not itself a leaf.
    Node(Branch),
}

/// How a row sits in the tree.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Shape {
    /// Box-drawing guides before the row's marker: `│  ├─ `.
    pub guide: String,
    /// None: no children. Some(true): folded.
    pub fold: Option<bool>,
    /// The key its fold is kept under, when it has children.
    pub fold_key: Option<String>,
    pub count: Count,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub kind: Kind,
    pub ctx: String,
    pub key: String,
    pub shape: Shape,
}

#[derive(Debug, Default)]
pub struct Tree {
    pub rows: Vec<Row>,
    /// Each row key hidden in a fold, to the key of the folded row it is in.
    pub hidden: HashMap<String, String>,
    /// Every fold key with children, shown or not.
    pub foldable: Vec<String>,
}

/// The key a node's fold is kept under, and (prefixed `node:`) a node row's key.
pub fn node_key(ctx: &str, id: &str) -> String {
    format!("{ctx}/{id}")
}

pub fn node_row_key(ctx: &str, id: &str) -> String {
    format!("node:{}", node_key(ctx, id))
}

struct Vertex {
    /// Some(i): leaves[i]; None: a node.
    leaf: Option<usize>,
    ctx: String,
    branch: Branch,
    parent: Option<usize>,
    decided: bool,
    children: Vec<usize>,
    rank: usize,
    count: Count,
}

/// Nest `leaves` under their chains. Siblings rank by their subtree's earliest leaf, so the
/// view's order holds and a subtree sits where its most urgent member would.
pub fn build(leaves: &[Leaf], folded: &HashSet<String>) -> Tree {
    let mut vs: Vec<Vertex> = vec![];
    let mut by_key: HashMap<String, usize> = HashMap::new();
    for (i, l) in leaves.iter().enumerate() {
        let branch = Branch {
            id: l.id.clone().unwrap_or_default(),
            ..Default::default()
        };
        vs.push(vertex(Some(i), &l.ctx, branch));
        if let Some(id) = &l.id {
            by_key.entry(node_key(&l.ctx, id)).or_insert(i);
        }
    }
    let mut chains: Vec<Vec<usize>> = vec![];
    for l in leaves {
        let ids = l.chain.iter().map(|b| {
            *by_key.entry(node_key(&l.ctx, &b.id)).or_insert_with(|| {
                vs.push(vertex(None, &l.ctx, b.clone()));
                vs.len() - 1
            })
        });
        chains.push(ids.collect());
    }
    // A leaf's own chain decides its parent; the first chain to name a node decides its.
    for (i, c) in chains.iter().enumerate() {
        vs[i].parent = c.first().copied();
        vs[i].decided = true;
    }
    for c in &chains {
        for w in c.windows(2) {
            if !vs[w[0]].decided {
                vs[w[0]].parent = Some(w[1]);
                vs[w[0]].decided = true;
            }
        }
    }
    cut_loops(&mut vs);
    for v in 0..vs.len() {
        if let Some(p) = vs[v].parent {
            vs[p].children.push(v);
        }
    }
    let roots: Vec<usize> = (0..vs.len()).filter(|&v| vs[v].parent.is_none()).collect();
    for &r in &roots {
        tally(&mut vs, leaves, r);
    }
    for v in 0..vs.len() {
        let mut kids = std::mem::take(&mut vs[v].children);
        kids.retain(|&k| shown(&vs[k]));
        kids.sort_by_key(|&k| vs[k].rank);
        vs[v].children = kids;
    }
    let mut roots: Vec<usize> = roots.into_iter().filter(|&r| shown(&vs[r])).collect();
    roots.sort_by_key(|&r| vs[r].rank);
    let mut t = Tree::default();
    for r in roots {
        walk(&vs, leaves, folded, r, "", None, &mut t);
    }
    t
}

fn vertex(leaf: Option<usize>, ctx: &str, branch: Branch) -> Vertex {
    Vertex {
        leaf,
        ctx: ctx.into(),
        branch,
        parent: None,
        decided: false,
        children: vec![],
        rank: usize::MAX,
        count: Count::default(),
    }
}

/// A leaf, or a node with a leaf under it (inconsistent chains can leave a node with none).
fn shown(v: &Vertex) -> bool {
    v.leaf.is_some() || v.count.leaves > 0
}

/// Break every parent loop at the edge that closes it, so each walk up ends.
fn cut_loops(vs: &mut [Vertex]) {
    for v in 0..vs.len() {
        let (mut path, mut cur) = (vec![v], v);
        while let Some(p) = vs[cur].parent {
            if path.contains(&p) {
                vs[cur].parent = None;
                break;
            }
            path.push(p);
            cur = p;
        }
    }
}

/// Fill in each vertex's rank (earliest leaf below or at it) and count (leaves below it).
fn tally(vs: &mut [Vertex], leaves: &[Leaf], v: usize) {
    let mut rank = vs[v].leaf.unwrap_or(usize::MAX);
    let mut count = Count::default();
    for k in vs[v].children.clone() {
        tally(vs, leaves, k);
        rank = rank.min(vs[k].rank);
        let own = vs[k].leaf.map(|i| leaves[i].flag);
        count.leaves += vs[k].count.leaves + usize::from(own.is_some());
        count.flagged += vs[k].count.flagged + usize::from(own == Some(true));
    }
    vs[v].rank = rank;
    vs[v].count = count;
}

fn row_key(vs: &[Vertex], leaves: &[Leaf], v: usize) -> String {
    match vs[v].leaf {
        Some(i) => leaves[i].key.clone(),
        None => node_row_key(&vs[v].ctx, &vs[v].branch.id),
    }
}

fn walk(
    vs: &[Vertex],
    leaves: &[Leaf],
    folded: &HashSet<String>,
    v: usize,
    prefix: &str,
    last: Option<bool>,
    t: &mut Tree,
) {
    let x = &vs[v];
    let guide = match last {
        None => String::new(),
        Some(true) => format!("{prefix}└─ "),
        Some(false) => format!("{prefix}├─ "),
    };
    let fold_key = (!x.children.is_empty()).then(|| node_key(&x.ctx, &x.branch.id));
    let is_folded = fold_key.as_ref().is_some_and(|k| folded.contains(k));
    let key = row_key(vs, leaves, v);
    t.foldable.extend(fold_key.clone());
    t.rows.push(Row {
        kind: match x.leaf {
            Some(i) => Kind::Leaf(i),
            None => Kind::Node(x.branch.clone()),
        },
        ctx: x.ctx.clone(),
        key: key.clone(),
        shape: Shape {
            guide,
            fold: fold_key.as_ref().map(|_| is_folded),
            fold_key,
            count: x.count,
        },
    });
    if is_folded {
        hide(vs, leaves, v, &key, t);
        return;
    }
    let below = match last {
        None => String::new(),
        Some(true) => format!("{prefix}   "),
        Some(false) => format!("{prefix}│  "),
    };
    let n = x.children.len();
    for (j, &k) in x.children.iter().enumerate() {
        walk(vs, leaves, folded, k, &below, Some(j + 1 == n), t);
    }
}

/// Record everything under folded `v` as hidden in it; nested folds are still foldable.
fn hide(vs: &[Vertex], leaves: &[Leaf], v: usize, into: &str, t: &mut Tree) {
    for &k in &vs[v].children {
        t.hidden.insert(row_key(vs, leaves, k), into.to_string());
        if !vs[k].children.is_empty() {
            t.foldable.push(node_key(&vs[k].ctx, &vs[k].branch.id));
        }
        hide(vs, leaves, k, into, t);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b(id: &str) -> Branch {
        Branch {
            id: id.into(),
            title: Some(format!("T {id}")),
            kind: Some("epic".into()),
        }
    }

    /// A task leaf: key = id, chain from the ids given nearest first.
    fn task(id: &str, chain: &[&str]) -> Leaf {
        Leaf {
            ctx: "c".into(),
            key: id.into(),
            id: Some(id.into()),
            chain: chain.iter().map(|c| b(c)).collect(),
            flag: false,
        }
    }

    fn lines(t: &Tree, leaves: &[Leaf]) -> Vec<String> {
        t.rows
            .iter()
            .map(|r| {
                let mark = match r.shape.fold {
                    Some(true) => "▸ ",
                    Some(false) => "▾ ",
                    None => "",
                };
                let what = match &r.kind {
                    Kind::Leaf(i) => leaves[*i].key.clone(),
                    Kind::Node(b) => format!("[{}]", b.id),
                };
                format!("{}{mark}{what}", r.shape.guide)
            })
            .collect()
    }

    #[test]
    fn nests_under_ancestors_with_guides() {
        let ls = vec![
            task("a.1", &["a", "e"]),
            task("x", &[]),
            task("a.2", &["a", "e"]),
            task("b.1", &["b", "e"]),
        ];
        let t = build(&ls, &HashSet::new());
        assert_eq!(
            lines(&t, &ls),
            [
                "▾ [e]",
                "├─ ▾ [a]",
                "│  ├─ a.1",
                "│  └─ a.2",
                "└─ ▾ [b]",
                "   └─ b.1",
                "x",
            ]
        );
        assert_eq!(t.rows[0].key, "node:c/e");
        assert_eq!(t.rows[0].shape.count.leaves, 3);
    }

    #[test]
    fn a_leaf_that_is_an_ancestor_holds_its_children() {
        let ls = vec![task("p.1", &["p", "e"]), task("p", &["e"])];
        let t = build(&ls, &HashSet::new());
        assert_eq!(lines(&t, &ls), ["▾ [e]", "└─ ▾ p", "   └─ p.1"]);
        assert_eq!(t.rows[1].shape.count.leaves, 1, "below it, not itself");
    }

    #[test]
    fn subtrees_rank_by_their_most_urgent_member() {
        // Order in: z (no parent), then b's child, then a's child: b's tree floats above a's.
        let ls = vec![
            task("z", &[]),
            task("b.1", &["b"]),
            task("a.1", &["a"]),
            task("b.2", &["b"]),
        ];
        let t = build(&ls, &HashSet::new());
        assert_eq!(
            lines(&t, &ls),
            ["z", "▾ [b]", "├─ b.1", "└─ b.2", "▾ [a]", "└─ a.1"]
        );
    }

    #[test]
    fn rollups_count_leaves_and_flags() {
        let mut ls = vec![
            task("a.1", &["a"]),
            task("a.2", &["a"]),
            task("a.3", &["a"]),
        ];
        ls[1].flag = true;
        let t = build(&ls, &HashSet::new());
        assert_eq!(
            t.rows[0].shape.count,
            Count {
                leaves: 3,
                flagged: 1
            }
        );
    }

    #[test]
    fn folds_hide_the_subtree_and_say_where() {
        let ls = vec![task("a.1", &["a", "e"]), task("x", &["e"])];
        let folded: HashSet<String> = ["c/a".to_string()].into();
        let t = build(&ls, &folded);
        assert_eq!(lines(&t, &ls), ["▾ [e]", "├─ ▸ [a]", "└─ x"]);
        assert_eq!(t.hidden.get("a.1").map(String::as_str), Some("node:c/a"));
        let folded: HashSet<String> = ["c/e".to_string()].into();
        let t = build(&ls, &folded);
        assert_eq!(lines(&t, &ls), ["▸ [e]"]);
        assert_eq!(t.hidden.get("a.1").map(String::as_str), Some("node:c/e"));
        assert_eq!(
            t.hidden.get("node:c/a").map(String::as_str),
            Some("node:c/e")
        );
        let mut f = t.foldable.clone();
        f.sort();
        assert_eq!(f, ["c/a", "c/e"], "hidden folds still count");
    }

    #[test]
    fn a_filtered_list_keeps_only_the_ancestors_it_needs() {
        // The leaves are what the filter left: only a.1 of a's and b's children.
        let ls = vec![task("a.1", &["a", "e"])];
        let t = build(&ls, &HashSet::new());
        assert_eq!(lines(&t, &ls), ["▾ [e]", "└─ ▾ [a]", "   └─ a.1"]);
    }

    #[test]
    fn loops_and_self_parents_end() {
        let ls = vec![
            task("a", &["b", "a", "b"]),
            task("b", &["a"]),
            task("s", &["s"]),
        ];
        let t = build(&ls, &HashSet::new());
        let l = lines(&t, &ls);
        assert_eq!(l.len(), 3, "{l:?}");
        assert!(l.contains(&"s".to_string()), "{l:?}");
    }

    #[test]
    fn unreadable_ancestors_are_nodes_without_titles() {
        let mut ls = vec![task("a.1", &["a"])];
        ls[0].chain[0].title = None;
        let t = build(&ls, &HashSet::new());
        assert_eq!(
            t.rows[0].kind,
            Kind::Node(Branch {
                id: "a".into(),
                title: None,
                kind: Some("epic".into())
            })
        );
    }

    #[test]
    fn contexts_do_not_share_nodes() {
        let mut other = task("y.1", &["e"]);
        other.ctx = "d".into();
        let ls = vec![task("x.1", &["e"]), other];
        let t = build(&ls, &HashSet::new());
        let keys: Vec<&str> = t.rows.iter().map(|r| r.key.as_str()).collect();
        assert_eq!(keys, ["node:c/e", "x.1", "node:d/e", "y.1"]);
    }

    #[test]
    fn decisions_nest_under_their_task_node() {
        let d = |key: &str, task: &str| Leaf {
            ctx: "c".into(),
            key: key.into(),
            id: None,
            chain: vec![b(task), b("e")],
            flag: true,
        };
        let ls = vec![d("t1/d1", "t1"), d("t2/d1", "t2"), d("t1/d2", "t1")];
        let t = build(&ls, &HashSet::new());
        assert_eq!(
            lines(&t, &ls),
            [
                "▾ [e]",
                "├─ ▾ [t1]",
                "│  ├─ t1/d1",
                "│  └─ t1/d2",
                "└─ ▾ [t2]",
                "   └─ t2/d1",
            ]
        );
        assert_eq!(t.rows[1].shape.count.flagged, 2);
    }
}
