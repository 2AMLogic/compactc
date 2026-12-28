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
//! `d ? f(x) : 0` reach `f(x)`, is computed unconditionally: its value is
//! pure, so computing it where nothing reads it changes no output.
//!
//! The `if` reads its conditions, so they have to be written before it.
//! The order of the DAG does not give that: the condition of a selection
//! comes before the selection, but not necessarily before the nodes of its
//! arms, which may have been built first, as a variable assigned before the
//! selection that reads it is. The schedule therefore orders each node after
//! its operands and after the conditions of its arms.
//!
//! An integer remainder by zero, or a power by a negative exponent, has no
//! value, and the evaluation of the DAG reports it where it reaches the
//! node ([`Evaluated::failed`]). Its value alone, `nan`, is pure, so the C
//! computes it as it computes any node, under the arms of its `if` or
//! nowhere; what it reports is the node holding `nan` *and* the evaluation
//! of the DAG reaching it, which is under the arms of any path from a root
//! to it. [`Schedule::paths`] gives those: for each node, the sets of arms
//! its paths pass through, as a disjunction.
//!
//! [`Lowered::evaluate`]: crate::ad::Lowered::evaluate
//! [`Evaluated::failed`]: crate::ad::Evaluated::failed

use crate::ad::{Lowered, NodeId, NodeKind};
use crate::sema::BinaryOp;

/// Whether a node of the kind `kind` is an integer operator that may have
/// no value at an evaluation: a remainder, whose divisor may be zero, or a
/// power, whose exponent may be negative (Accellera Verilog-AMS LRM, 4.2).
pub(super) fn may_have_no_value(kind: &NodeKind) -> bool {
    matches!(
        kind,
        NodeKind::IntBinary {
            op: BinaryOp::Rem | BinaryOp::Pow,
            ..
        }
    )
}

/// A condition, and whether every path to a node finds it not zero or zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Arm {
    /// The condition of a selection the path passes through.
    pub condition: NodeId,
    /// Whether the path takes the arm the condition chooses when it is not
    /// zero.
    pub then: bool,
}

/// The nodes a set of roots reaches, in the order they are written, each with
/// the arms every path from a root to it passes through.
#[derive(Debug)]
pub(super) struct Schedule {
    /// The reached nodes, each after every node it reads and after the
    /// condition of every arm of its `if`; in the order of the DAG where
    /// that allows.
    pub nodes: Vec<NodeId>,
    /// For each node of the DAG, indexed by its id, the arms of its `if`;
    /// empty for a node computed unconditionally, and for one not reached.
    pub arms: Vec<Vec<Arm>>,
    /// For each node of the DAG, indexed by its id, every set of arms a
    /// path from a root to it passes through: the evaluation of the DAG
    /// reaches the node exactly where one of them holds. A root has the
    /// empty set alone. A node not reached has none, and so has one that
    /// reads no integer operator without a value: theirs are the paths
    /// asked for, and the only ones computed.
    pub paths: Vec<Vec<Vec<Arm>>>,
}

impl Schedule {
    /// The arms of the `if` of `node`, in the order of the conditions.
    pub fn arms(&self, node: NodeId) -> &[Arm] {
        &self.arms[node.0]
    }

    /// The sets of arms the paths from the roots to `node` pass through:
    /// the evaluation reaches `node` where one of them holds. Asked of a
    /// node that reads an integer operator without a value.
    pub fn paths(&self, node: NodeId) -> &[Vec<Arm>] {
        &self.paths[node.0]
    }
}

/// The arms every path from one of `roots` to each node passes through.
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
        stack.extend(lowered[node].kind.operands());
    }

    // The nodes that read, through whatever nodes, an integer operator that
    // may have no value: a remainder or a power. The nodes come in order, so
    // the nodes one reads are done.
    let mut reads_no_value = vec![false; count];
    for (index, node) in lowered.nodes().iter().enumerate() {
        reads_no_value[index] = reached[index]
            && (may_have_no_value(&node.kind)
                || node
                    .kind
                    .operands()
                    .iter()
                    .any(|operand| reads_no_value[operand.0]));
    }

    // The users of a node, and the arm of a selection an edge to it enters.
    let mut users: Vec<Vec<(NodeId, Option<Arm>)>> = vec![Vec::new(); count];
    for (index, &is_reached) in reached.iter().enumerate() {
        if !is_reached {
            continue;
        }
        let node = NodeId(index);
        let labels = match &lowered[node].kind {
            NodeKind::Select { condition, .. } => [
                None,
                Some(Arm {
                    condition: *condition,
                    then: true,
                }),
                Some(Arm {
                    condition: *condition,
                    then: false,
                }),
            ],
            _ => [None, None, None],
        };
        for (operand, arm) in lowered[node].kind.operands().into_iter().zip(labels) {
            users[operand.0].push((node, arm));
        }
    }

    // The users of a node come after it, so their arms are known when the
    // nodes are taken from the last to the first.
    let mut arms: Vec<Vec<Arm>> = vec![Vec::new(); count];
    for index in (0..count).rev() {
        if !reached[index] || is_root[index] {
            // The empty path from a root to itself selects nothing.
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
    }
    // The paths from the roots to the nodes that read an integer operator
    // without a value, which alone are asked for: a root is reached
    // unconditionally, and any other node where a node that reads it is
    // reached, under the arm the edge to it enters when a selection reads
    // it. The sets are kept free of one another: a set that holds wherever
    // another holds is left out.
    let mut paths: Vec<Vec<Vec<Arm>>> = vec![Vec::new(); count];
    for index in (0..count).rev() {
        if !reached[index] || !reads_no_value[index] {
            continue;
        }
        if is_root[index] {
            paths[index] = vec![Vec::new()];
            continue;
        }
        let mut needs: Vec<Vec<Arm>> = Vec::new();
        for (user, arm) in &users[index] {
            for path in &paths[user.0] {
                let mut path = path.clone();
                if let Some(arm) = arm {
                    insert(&mut path, *arm);
                }
                absorb(&mut needs, path);
            }
        }
        paths[index] = needs;
    }
    // A node reads an operand where the arms of the operand hold: they are
    // its own, apart from the arm of a selection that reads it.
    for node in reached_nodes(&reached) {
        let NodeKind::Select { condition, .. } = &lowered[node].kind else {
            for operand in lowered[node].kind.operands() {
                debug_assert!(
                    arms[operand.0].iter().all(|arm| arms[node.0].contains(arm)),
                    "{node:?} reads {operand:?} outside its `if`"
                );
            }
            continue;
        };
        let condition = *condition;
        for (operand, then) in
            lowered[node]
                .kind
                .operands()
                .into_iter()
                .zip([None, Some(true), Some(false)])
        {
            let own = then.map(|then| Arm { condition, then });
            debug_assert!(
                arms[operand.0]
                    .iter()
                    .all(|arm| arms[node.0].contains(arm) || own == Some(*arm)),
                "{node:?} reads {operand:?} outside its `if`"
            );
        }
    }
    Schedule {
        nodes: ordered(lowered, &reached, &arms),
        arms,
        paths,
    }
}

/// The reached nodes, each after its operands and after the conditions of its
/// arms: a depth-first walk in the order of the DAG that writes what a node
/// needs before the node.
///
/// The conditions add no cycle, as a condition does not read a node that is
/// under its own arm: the path to that node through the condition of the
/// outermost selection over it passes through no such arm.
fn ordered(lowered: &Lowered, reached: &[bool], arms: &[Vec<Arm>]) -> Vec<NodeId> {
    let needs = |node: NodeId| {
        let conditions = arms[node.0].iter().map(|arm| arm.condition);
        lowered[node].kind.operands().into_iter().chain(conditions)
    };
    let mut order = Vec::new();
    let mut visited = vec![false; reached.len()];
    let mut written = vec![false; reached.len()];
    for root in reached_nodes(reached) {
        // A node is taken twice: to push what it needs, and to write it.
        let mut stack = vec![(root, false)];
        while let Some((node, ready)) = stack.pop() {
            if ready {
                debug_assert!(
                    needs(node).all(|before| written[before.0]),
                    "{node:?} is written before what it needs"
                );
                written[node.0] = true;
                order.push(node);
            } else if !visited[node.0] {
                visited[node.0] = true;
                stack.push((node, true));
                let first = stack.len();
                stack.extend(needs(node).map(|before| (before, false)));
                // The first of them is taken first.
                stack[first..].reverse();
            }
        }
    }
    order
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

/// Adds the set of arms `path` to the disjunction `needs`, which stays free
/// of a set that holds wherever another of them holds.
fn absorb(needs: &mut Vec<Vec<Arm>>, path: Vec<Arm>) {
    let holds_where = |one: &[Arm], other: &[Arm]| one.iter().all(|arm| other.contains(arm));
    if needs.iter().any(|found| holds_where(found, &path)) {
        return;
    }
    needs.retain(|found| !holds_where(&path, found));
    needs.push(path);
}
