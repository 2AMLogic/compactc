//! Scheduling of an expression DAG into straight-line C.
//!
//! A selection evaluates the one alternative it chooses and nothing of the
//! other, and the `sqrt` the diode evaluates below its built-in potential is
//! not evaluated above it, where its argument is negative
//! ([`Lowered::evaluate`]). Straight-line code cannot skip an operand of a
//! ternary it has already computed, so the nodes of an arm are written under
//! an `if` that states the choice of the arm. [`schedule`] finds which: for
//! the nodes a set of roots reaches, the arms every path from a root to each
//! node passes through.
//!
//! An arm is a condition and the way it goes: every selection over one
//! condition node chooses the same way, so two selections that share their
//! condition, as the charge of the diode and its derivative do, name the
//! same arm. Every path from a root to a node passes through the arms of
//! its set, so wherever the evaluation of the DAG reads the node they are
//! chosen; where they are chosen and no path reaches the node, the node is
//! computed for nothing, which changes no output as its value is pure. The
//! arms of a node are those of each node that reads it, apart from the arm
//! of a selection that reads it, which holds wherever the reader chooses
//! it; so the `if` of a node holds exactly when the nodes it reads have
//! their values.
//!
//! The set holds what every path has in common. A node reached through the
//! arms of selections with different conditions, as `c ? f(x) : 0` and
//! `d ? f(x) : 0` reach `f(x)`, has no arm in common, yet must not be
//! computed where neither is chosen: its value changes no output, but
//! computing it can raise a floating-point exception. Such a node is not
//! *exact*: its `if` reads a flag instead, the *demand* of the node, which
//! holds when any of its readers is itself demanded and chooses it.
//!
//! An `if` reads conditions and demands, so they have to be written before
//! it. The order of the DAG does not give that, so the schedule orders
//! [`Item`]s by what each reads. A condition never reads a node under its
//! own arm, but two shared values can each be demanded under a condition
//! that reads the other. No straight-line order exists for those, and their
//! items form a cyclic [`Group`], which the writer repeats until none of
//! them changes.
//!
//! `eval` does not write demands: it tests the [`guards`] of each value, the
//! conjunctions of arms under which it is read, and computes on demand the
//! conditions that are not yet there.
//!
//! A `$limit` call is a leaf here: the block that calls the limiting
//! function computes its access function and its arguments itself, ahead of
//! every block that reads the value it stored ([`super::c`]).
//!
//! [`Lowered::evaluate`]: crate::ad::Lowered::evaluate

use std::collections::BTreeMap;

use crate::ad::{Lowered, NodeId, NodeKind};

/// A condition, and whether every path to a node finds it not zero or zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Arm {
    /// The condition of a selection the path passes through.
    pub condition: NodeId,
    /// Whether the path takes the arm the condition chooses when it is not
    /// zero.
    pub then: bool,
}

/// What one statement of a schedule computes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Item {
    /// Whether any reader selects a node that is not exact.
    Demand(NodeId),
    /// The value of a node.
    Value(NodeId),
}

/// Items written together, after every item they read in another group.
#[derive(Debug)]
pub(super) struct Group {
    /// The items: one, unless the group is cyclic.
    pub items: Vec<Item>,
    /// Whether the items read one another, depending on the arms chosen.
    pub cyclic: bool,
}

/// The nodes a set of roots reaches, in the order they are written, each with
/// the arms every path from a root to it passes through.
#[derive(Debug)]
pub(super) struct Schedule {
    /// The values of the reached nodes and the demands they read, each group
    /// after what it reads; in the order of the DAG where that allows.
    pub groups: Vec<Group>,
    /// For each node of the DAG, indexed by its id, the arms of its `if`;
    /// empty for a node computed unconditionally, and for one not reached.
    arms: Vec<Vec<Arm>>,
    /// For a reached node, the users and arms that can request its value.
    /// Empty when a path from a root reads it unconditionally.
    readers: Vec<Vec<(NodeId, Option<Arm>)>>,
    /// Whether the arms of a node hold exactly when a reader selects it.
    exact: Vec<bool>,
}

impl Schedule {
    /// Exact read dependencies, including independent users of a shared value.
    pub fn readers(&self, node: NodeId) -> &[(NodeId, Option<Arm>)] {
        &self.readers[node.0]
    }

    /// The arms of the `if` of `node`, in the order of the conditions.
    pub fn arms(&self, node: NodeId) -> &[Arm] {
        &self.arms[node.0]
    }

    /// Whether the arms of `node` state exactly when it is read. Otherwise
    /// its demand does.
    pub fn is_exact(&self, node: NodeId) -> bool {
        self.exact[node.0]
    }
}

/// The arms every path from one of `roots` to each node passes through, and
/// the order of the statements.
pub(super) fn schedule(lowered: &Lowered, roots: &[NodeId]) -> Schedule {
    let count = lowered.nodes().len();
    let mut reached = vec![false; count];
    let mut is_root = vec![false; count];
    let mut stack: Vec<NodeId> = Vec::new();
    for root in roots {
        if !is_root[root.0] {
            is_root[root.0] = true;
            stack.push(*root);
        }
    }
    while let Some(node) = stack.pop() {
        if reached[node.0] {
            continue;
        }
        reached[node.0] = true;
        // A selection reaches all three of its operands: the condition, and
        // each arm as the `if` of the nodes under it names it.
        stack.extend(operands(&lowered[node].kind));
    }

    // The users of a node, and the arm of a selection an edge to it enters.
    let mut users: Vec<Vec<(NodeId, Option<Arm>)>> = vec![Vec::new(); count];
    for (index, &is_reached) in reached.iter().enumerate() {
        if !is_reached {
            continue;
        }
        let node = NodeId(index);
        match lowered[node].kind {
            NodeKind::Select {
                condition,
                then,
                otherwise,
            } => {
                let arm = |then| Some(Arm { condition, then });
                users[condition.0].push((node, None));
                users[then.0].push((node, arm(true)));
                users[otherwise.0].push((node, arm(false)));
            }
            ref kind => {
                for operand in operands(kind) {
                    users[operand.0].push((node, None));
                }
            }
        }
    }

    // The users of a node come after it, so their arms are known when the
    // nodes are taken from the last to the first.
    let mut arms: Vec<Vec<Arm>> = vec![Vec::new(); count];
    for index in (0..count).rev() {
        // A root, or an ordinary operand of an unconditional reader, has a
        // path that needs no selection. Its other uses add no constraint.
        if !reached[index]
            || is_root[index]
            || users[index]
                .iter()
                .any(|(user, arm)| arm.is_none() && users[user.0].is_empty())
        {
            users[index].clear();
            continue;
        }
        let mut context: Option<Vec<Arm>> = None;
        for (user, arm) in &users[index] {
            let mut path = arms[user.0].clone();
            if let Some(arm) = arm {
                insert(&mut path, *arm);
            }
            context = Some(match context {
                None => path,
                Some(so_far) => so_far.into_iter().filter(|a| path.contains(a)).collect(),
            });
        }
        debug_assert!(
            context.is_some(),
            "{index} is reached, so a reached node reads it"
        );
        arms[index] = context.unwrap_or_default();
        // Every reader supplies the operand's guards, including the arm
        // of a selection that chooses that operand.
        for (user, own) in &users[index] {
            debug_assert!(
                arms[index]
                    .iter()
                    .all(|arm| arms[user.0].contains(arm) || Some(*arm) == *own),
                "{user:?} reads operand {index} outside its `if`"
            );
        }
    }
    // A node is exact when one of its readers adds no arm to those common to
    // all of them: its demand is then theirs.
    let mut exact = vec![true; count];
    for index in (0..count).rev() {
        exact[index] = users[index].is_empty()
            || users[index].iter().any(|(user, own)| {
                let mut path = arms[user.0].clone();
                if let Some(arm) = own {
                    insert(&mut path, *arm);
                }
                exact[user.0] && path == arms[index]
            });
    }
    let mut schedule = Schedule {
        groups: Vec::new(),
        arms,
        readers: users,
        exact,
    };
    let starts = reached_nodes(&reached).map(Item::Value);
    schedule.groups = ordered(lowered, &schedule, roots, starts);
    schedule
}

/// At most this many alternative paths, each at most this many arms deep.
/// In particular, successive overrides would otherwise copy an ever longer
/// conjunction for each earlier value.
const MAX_GUARD_WIDTH: usize = 32;

/// Budget for comparisons across the module, per DAG node. Small guards can
/// always be kept even after longer guards have spent the shared budget.
const ARMS_PER_NODE: usize = 10;
/// The most arms a guard can have after the shared budget runs out.
const SHORT_GUARD: usize = 8;

/// When a node is read: under any of these conjunctions of arms, each listed
/// from the outermost selection in, so that testing it in order computes no
/// condition that the arms before it do not lead to. One empty conjunction
/// stands for every evaluation.
pub(super) type Guard = Vec<Vec<Arm>>;

/// For each node `roots` reach, indexed by its id, exactly when it is read;
/// `None` for a node not reached, or whose guard or that of a reader is
/// larger than is kept. `max_arms` is the number of comparisons the writer
/// can fit alongside a single value in one helper.
pub(super) fn guards(lowered: &Lowered, roots: &[NodeId], max_arms: usize) -> Vec<Option<Guard>> {
    let count = lowered.nodes().len();
    let mut terms: Vec<Guard> = vec![Vec::new(); count];
    let mut complete = vec![true; count];
    for root in roots {
        terms[root.0] = vec![Vec::new()];
    }
    let mut guards = vec![None; count];
    let mut arms_left = ARMS_PER_NODE * count;
    // The readers of a node come after it.
    for index in (0..count).rev() {
        if terms[index].is_empty() && complete[index] {
            continue;
        }
        let own = std::mem::take(&mut terms[index]);
        // A node read in every evaluation is exactly known, whatever else
        // reads it.
        let size = own.iter().map(Vec::len).sum::<usize>();
        let known = own.iter().any(Vec::is_empty)
            || complete[index]
                && size <= max_arms
                && (size <= SHORT_GUARD || size <= arms_left)
                && own.iter().all(|term| term.len() <= MAX_GUARD_WIDTH);
        let kind = &lowered[NodeId(index)].kind;
        let edges = match *kind {
            NodeKind::Select {
                condition,
                then,
                otherwise,
            } => {
                let arm = |then| Some(Arm { condition, then });
                vec![
                    (condition, None),
                    (then, arm(true)),
                    (otherwise, arm(false)),
                ]
            }
            ref kind => operands(kind)
                .into_iter()
                .map(|node| (node, None))
                .collect(),
        };
        for (operand, arm) in edges {
            complete[operand.0] &= known;
            // What reads an operand is all that is lost with an unknown
            // guard, so it is not extended further.
            if !known {
                continue;
            }
            for term in &own {
                let mut path = term.clone();
                if let Some(arm) = arm {
                    // No evaluation takes both ways of a condition.
                    let opposite = Arm {
                        then: !arm.then,
                        ..arm
                    };
                    if path.contains(&opposite) {
                        continue;
                    }
                    if !path.contains(&arm) {
                        path.push(arm);
                    }
                }
                complete[operand.0] &= add_term(&mut terms[operand.0], path);
            }
        }
        if known {
            arms_left = arms_left.saturating_sub(size);
            guards[index] = Some(own);
        }
    }
    guards
}

/// Adds the conjunction `term` to `terms`: one that another already covers is
/// dropped, and two that differ in the way of their last condition only are
/// replaced by what they share, as the alternatives of `if (c) x = f(x);`
/// leave the earlier `x` read either way. Whether nothing had to be left out.
///
/// Only the last arm is ever removed. The condition of an arm may be computed
/// only where the arms before it lead to it, so without an earlier one a
/// later condition would be tested where the source does not read it.
fn add_term(terms: &mut Guard, mut term: Vec<Arm>) -> bool {
    let within = |small: &[Arm], large: &[Arm]| small.iter().all(|arm| large.contains(arm));
    loop {
        if terms.iter().any(|held| within(held, &term)) {
            return true;
        }
        // The last arm can be dropped if a held term has its opposite, the
        // rest of that term being within what stays.
        let Some((last, rest)) = term.split_last() else {
            break;
        };
        let opposite = Arm {
            then: !last.then,
            ..*last
        };
        let resolved = terms.iter().any(|held| {
            held.contains(&opposite)
                && held
                    .iter()
                    .all(|arm| *arm == opposite || rest.contains(arm))
        });
        if !resolved {
            break;
        }
        term.pop();
    }
    terms.retain(|held| !within(&term, held));
    if terms.len() == MAX_GUARD_WIDTH {
        return false;
    }
    terms.push(term);
    true
}

/// The items `item` reads.
fn needs(lowered: &Lowered, schedule: &Schedule, roots: &[NodeId], item: Item) -> Vec<Item> {
    let conditions = |node: NodeId| {
        let arms = schedule.arms(node).iter();
        arms.map(|arm| Item::Value(arm.condition))
    };
    match item {
        // An inline value that is not a root waits for nothing in this block.
        Item::Value(node) if inline(&lowered[node].kind) && !roots.contains(&node) => Vec::new(),
        Item::Value(node) => {
            let operands = operands(&lowered[node].kind).into_iter().map(Item::Value);
            if schedule.is_exact(node) {
                operands.chain(conditions(node)).collect()
            } else {
                operands.chain([Item::Demand(node)]).collect()
            }
        }
        Item::Demand(node) => {
            let mut needs = Vec::new();
            for &(user, arm) in schedule.readers(node) {
                if schedule.is_exact(user) {
                    needs.extend(conditions(user));
                } else {
                    needs.push(Item::Demand(user));
                }
                needs.extend(arm.map(|arm| Item::Value(arm.condition)));
            }
            needs
        }
    }
}

/// The strongly connected components of the items `starts` reach, each after
/// those it reads (Tarjan, SIAM J. Comput. 1(2), 1972), without recursion.
fn ordered(
    lowered: &Lowered,
    schedule: &Schedule,
    roots: &[NodeId],
    starts: impl Iterator<Item = Item>,
) -> Vec<Group> {
    // The visit number of an item, and the lowest one it can return to;
    // `usize::MAX` once its group is written.
    let mut low: BTreeMap<Item, usize> = BTreeMap::new();
    let mut open: Vec<Item> = Vec::new();
    let mut groups = Vec::new();
    let mut visits = 0;
    for start in starts {
        if low.contains_key(&start) {
            continue;
        }
        let mut stack = Vec::new();
        let mut next = Some(start);
        loop {
            if let Some(item) = next.take() {
                low.insert(item, visits);
                stack.push((
                    item,
                    visits,
                    needs(lowered, schedule, roots, item).into_iter(),
                ));
                open.push(item);
                visits += 1;
            }
            let Some((item, number, rest)) = stack.last_mut() else {
                break;
            };
            let (item, number) = (*item, *number);
            if let Some(before) = rest.next() {
                match low.get(&before).copied() {
                    None => next = Some(before),
                    Some(reached) => {
                        low.entry(item).and_modify(|l| *l = reached.min(*l));
                    }
                }
                continue;
            }
            stack.pop();
            let reached = low[&item];
            if let Some((user, ..)) = stack.last() {
                low.entry(*user).and_modify(|l| *l = reached.min(*l));
            }
            if reached == number {
                let at = open.iter().rposition(|&i| i == item).unwrap_or_default();
                let mut items = open.split_off(at);
                for item in &items {
                    low.insert(*item, usize::MAX);
                }
                let cyclic = items.len() > 1;
                items.sort_by_key(|item| match *item {
                    Item::Demand(node) => (node, 0),
                    Item::Value(node) => (node, 1),
                });
                groups.push(Group { items, cyclic });
            }
        }
    }
    groups
}

/// The operands the current block must compute for a node. A
/// `$limit` call reads none here: the block that calls the limiting function
/// reaches its access function and its arguments itself, and every other
/// block reads the value the call stored ([`super::c`]).
pub(super) fn operands(kind: &NodeKind) -> Vec<NodeId> {
    match kind {
        NodeKind::Limit { .. } => Vec::new(),
        kind => kind.operands(),
    }
}

/// Whether a non-root value can be read directly at its use site.
/// The limiting callback has already stored its result in an eval local.
pub(super) fn inline(kind: &NodeKind) -> bool {
    matches!(
        kind,
        NodeKind::Const(_) | NodeKind::Input(_) | NodeKind::Limit { .. }
    )
}

/// The reached nodes, in the order of the DAG.
fn reached_nodes(reached: &[bool]) -> impl Iterator<Item = NodeId> + '_ {
    reached
        .iter()
        .enumerate()
        .filter(|(_, &reached)| reached)
        .map(|(index, _)| NodeId(index))
}

/// Inserts `arm` into the sorted `arms`, which keeps it there once.
fn insert(arms: &mut Vec<Arm>, arm: Arm) {
    match arms.binary_search(&arm) {
        Ok(_) => {}
        Err(at) => arms.insert(at, arm),
    }
}
