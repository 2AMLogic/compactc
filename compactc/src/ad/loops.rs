//! Loops that run when an instance is set up.
//!
//! A loop whose count the lowering cannot find when the module is compiled,
//! but which reads nothing that changes while an instance is simulated, is
//! kept as a loop over the DAG. See "# Loops" in [`crate::ad`].
//!
//! A variable the loop assigns is read inside it through
//! [`Input::LoopStart`], the value it has where an iteration begins, and
//! after it through [`Input::LoopValue`], the value the loop left. One
//! iteration is therefore a piece of the DAG over the start values: the test,
//! the values the test leaves, and the values the body leaves. The loops
//! nested in an iteration run first, in the order they are written.

use std::collections::BTreeSet;

use crate::sema::{CaseItem, LoopKind, LoopStmt, Stmt, StmtKind, VarId};

use super::*;

/// How many iterations the loops an instance runs at setup may take in all,
/// counting every iteration of every loop, nested ones included. An instance
/// that needs more reports a fatal error to the simulator.
pub const MAX_RUNTIME_ITERATIONS: usize = 1_000_000;

/// One variable a loop assigns.
#[derive(Debug)]
pub(crate) struct Carried {
    pub var: VarId,
    /// The [`Input::LoopStart`] node of the variable.
    pub start: NodeId,
    /// The [`Input::LoopValue`] node of the variable.
    pub result: NodeId,
    /// The value before the loop.
    pub entry: NodeId,
    /// The value after the test, which is what the loop leaves.
    pub tested: NodeId,
    /// The value after the body, which the next iteration starts from.
    pub next: NodeId,
}

/// What decides whether a loop runs its body again.
#[derive(Clone, Copy, Debug)]
pub(crate) enum LoopTest {
    /// The condition of a `while` or a `for` loop, over the start values.
    While(NodeId),
    /// The count of a `repeat` loop, over the values before the loop.
    Repeat(NodeId),
}

impl LoopTest {
    pub(crate) fn node(self) -> NodeId {
        match self {
            Self::While(node) | Self::Repeat(node) => node,
        }
    }
}

/// What one part of an iteration runs besides computing its values.
#[derive(Debug, Default)]
pub(crate) struct Region {
    /// The loops nested in the part, in order.
    pub loops: Vec<usize>,
    /// The fallible integer operations of the part.
    pub checks: Vec<NodeId>,
}

/// A loop of the DAG.
#[derive(Debug, Default)]
pub(crate) struct RuntimeLoop {
    /// The conditions that lead to the loop, from the iteration around it,
    /// that can be decided at setup.
    pub guards: Vec<(NodeId, bool)>,
    pub vars: Vec<Carried>,
    pub test: Option<LoopTest>,
    /// The part that runs before the condition is tested.
    pub head: Region,
    /// The body and the step of a `for` loop.
    pub body: Region,
}

impl RuntimeLoop {
    /// The nodes the loop itself reads, apart from those of nested loops.
    pub(crate) fn roots(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.guards
            .iter()
            .map(|&(node, _)| node)
            .chain(self.value_roots())
    }

    /// The nodes that make the values the loop leaves: the roots without the
    /// conditions that lead to it.
    fn value_roots(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.test
            .map(LoopTest::node)
            .into_iter()
            .chain(
                self.vars
                    .iter()
                    .flat_map(|var| [var.entry, var.tested, var.next]),
            )
            .chain(self.head.checks.iter().copied())
            .chain(self.body.checks.iter().copied())
    }
}

/// The loops of a module.
#[derive(Debug, Default)]
pub(crate) struct Loops {
    /// Every loop, a loop before those nested in it.
    pub all: Vec<RuntimeLoop>,
    /// The outermost loops of the `analog initial` blocks, which run before
    /// the setup values are computed.
    pub initial: Vec<usize>,
    /// The outermost loops of the analog block, which run after them.
    pub analog: Vec<usize>,
}

/// What a set of nodes reads that no instance has when it is set up.
#[derive(Default)]
struct Unavailable<'a> {
    bias: bool,
    task_phase: bool,
    abstime: bool,
    multiplier: bool,
    connection: bool,
    sim_params: BTreeSet<&'a str>,
}

impl Unavailable<'_> {
    fn describe(&self) -> Vec<String> {
        let mut depends = Vec::new();
        if self.bias {
            depends.push("the bias, through a branch signal".to_owned());
        }
        if self.abstime {
            depends.push("simulation time, through `$abstime`".to_owned());
        }
        if self.task_phase {
            depends.push("the phase in which a system task runs".to_owned());
        }
        if self.multiplier {
            depends.push("the instance multiplier `$mfactor`".to_owned());
        }
        for name in &self.sim_params {
            depends.push(format!("the simulation parameter `{name}`"));
        }
        if self.connection {
            depends.push("the connection of a port, through `$port_connected`".to_owned());
        }
        depends
    }
}

/// Adds what each iteration of `inner` runs.
fn push_loop<'a>(stack: &mut Vec<&'a Stmt>, inner: &'a LoopStmt) {
    stack.extend(inner.step.as_deref());
    stack.push(&inner.body);
    // A `repeat` reads its count, and runs its calls, before the loop.
    if inner.kind != LoopKind::Repeat {
        stack.extend(&inner.condition_steps);
    }
}

/// The variables the statements of a loop assign, its initial assignment
/// apart.
fn assigned(loop_stmt: &LoopStmt) -> BTreeSet<VarId> {
    let mut found = BTreeSet::new();
    let mut stack: Vec<&Stmt> = Vec::new();
    push_loop(&mut stack, loop_stmt);
    while let Some(stmt) = stack.pop() {
        match &stmt.kind {
            StmtKind::Assignment { target, .. } => {
                found.insert(*target);
            }
            StmtKind::Block(statements) | StmtKind::MessageIntegral(statements) => {
                stack.extend(statements)
            }
            StmtKind::If { arms, otherwise } => {
                stack.extend(arms.iter().map(|arm| &arm.statement));
                stack.extend(otherwise.as_deref());
            }
            StmtKind::Case { items, .. } => stack.extend(items.iter().map(|item| match item {
                CaseItem::Default(statement) | CaseItem::Labels { statement, .. } => statement,
            })),
            // `ad::event` refuses an `@(initial_step)` block in a loop. The
            // walk still enters it: leaving an assigned variable out would
            // keep its value from before the loop, with nothing to say so.
            StmtKind::InitialStep(body) => stack.push(body),
            StmtKind::Loop(inner) => {
                stack.extend(inner.initial.as_deref());
                stack.extend(inner.condition_steps.iter());
                push_loop(&mut stack, inner);
            }
            StmtKind::Task(task) => stack.extend(&task.argument_steps.statements),
            StmtKind::BoundStep { argument_steps, .. } => stack.extend(&argument_steps.statements),
            StmtKind::Contribution { .. } | StmtKind::Null | StmtKind::Invalid => {}
        }
    }
    found
}

impl<'a> Builder<'a> {
    fn check_list(&mut self) -> &mut Vec<NodeId> {
        if self.initial {
            &mut self.checks.initial
        } else {
            &mut self.checks.analog
        }
    }

    /// Lowers a loop to run at setup, from the values `env` holds. `count`
    /// is the count of a `repeat` loop, and `None` for the other loops.
    pub(super) fn runtime_loop(
        &mut self,
        loop_stmt: &LoopStmt,
        env: &mut Env,
        span: Span,
        count: Option<NodeId>,
    ) {
        let keyword = loop_stmt.kind.as_str();
        let id = self.loops.all.len();
        self.loops.all.push(RuntimeLoop::default());
        let value = |builder: &mut Self, var: VarId, form: Option<Form>| match form {
            Some(form) => {
                builder.loop_holds_charge |= form.charge.is_some();
                form.static_part.unwrap_or(builder.zero)
            }
            None => builder.setup_input(var).unwrap_or(builder.zero),
        };
        let mut vars = Vec::new();
        for var in assigned(loop_stmt) {
            let entry = value(self, var, env[var.0]);
            let start = self.intern(NodeKind::Input(Input::LoopStart { id, var }), span);
            let result = self.intern(NodeKind::Input(Input::LoopValue { id, var }), span);
            env[var.0] = Some(Form::of(start));
            vars.push(Carried {
                var,
                start,
                result,
                entry,
                tested: start,
                next: start,
            });
        }

        // An iteration is lowered on its own: the conditions that lead to
        // the loop decide whether it runs at all.
        let guards = std::mem::take(&mut self.guards);
        let fatal_reached = self.fatal_reached.take();
        let around = std::mem::take(&mut self.region);
        let tasks = (self.messages.len(), self.bounds.len());
        let start = self.check_list().len();
        let test = match count {
            Some(count) => Some(LoopTest::Repeat(count)),
            None => {
                for step in &loop_stmt.condition_steps {
                    self.statement(step, env);
                }
                let form = self.expr(&loop_stmt.condition, env);
                self.plain(
                    form,
                    &format!("is the condition of the `{keyword}` loop"),
                    loop_stmt.condition.span,
                )
                .map(LoopTest::While)
            }
        };
        let head = Region {
            loops: std::mem::take(&mut self.region),
            checks: self.check_list().split_off(start),
        };
        for var in &mut vars {
            var.tested = value(self, var.var, env[var.var.0]);
        }
        self.statement(&loop_stmt.body, env);
        if let Some(step) = &loop_stmt.step {
            self.statement(step, env);
        }
        let body = Region {
            loops: std::mem::take(&mut self.region),
            checks: self.check_list().split_off(start),
        };
        for var in &mut vars {
            var.next = value(self, var.var, env[var.var.0]);
        }
        self.guards = guards;
        self.fatal_reached = fatal_reached;
        self.region = around;
        self.region.push(id);
        for var in &vars {
            env[var.var.0] = Some(Form::of(var.result));
        }
        if (self.messages.len(), self.bounds.len()) != tasks {
            self.unsupported(
                span,
                format!(
                    "the `{keyword}` loop runs when an instance is set up, and a system task in it is not supported"
                ),
            );
        }

        // The phase of a system task is among them: setup cannot tell
        // whether the task runs, and a loop can fail.
        let guards = self.path();
        let entry = &mut self.loops.all[id];
        *entry = RuntimeLoop {
            guards,
            vars,
            test,
            head,
            body,
        };
        // The outermost loop answers for those nested in it.
        self.open_loops -= 1;
        if self.open_loops != 0 {
            return;
        }
        let holds_charge = std::mem::take(&mut self.loop_holds_charge);
        let limits = std::mem::take(&mut self.loop_limits);
        // Every value assigned counts, one a later assignment replaces too.
        let mut roots = std::mem::take(&mut self.loop_assigned);
        let mut conditions = Vec::new();
        let mut pending = vec![id];
        while let Some(id) = pending.pop() {
            let entry = &self.loops.all[id];
            roots.extend(entry.value_roots());
            conditions.extend(entry.guards.iter().map(|&(node, _)| node));
            pending.extend(entry.head.loops.iter().chain(&entry.body.loops));
        }
        let mut found = self.unavailable(roots);
        // A `$limit` call runs in `eval` even where nothing reads it.
        found.bias |= limits;
        let mut depends = found.describe();
        if holds_charge && depends.is_empty() {
            depends.push("the bias, through `ddt`".to_owned());
        }
        if !depends.is_empty() {
            self.unsupported(
                span,
                format!(
                    "the `{keyword}` loop depends on {}, so it can neither be unrolled when the module is compiled nor run when an instance is set up",
                    depends.join(" and ")
                ),
            );
            return;
        }
        let depends = self.unavailable(conditions).describe();
        if !depends.is_empty() {
            self.unsupported(
                span,
                format!(
                    "the `{keyword}` loop stands under a condition that depends on {}, so it cannot run when an instance is set up",
                    depends.join(" and ")
                ),
            );
        }
    }

    /// What `roots` read that an instance does not have when it is set up.
    fn unavailable(&self, roots: impl IntoIterator<Item = NodeId>) -> Unavailable<'a> {
        let module = self.module;
        let mut found = Unavailable::default();
        let mut seen = vec![false; self.nodes.len()];
        let mut stack: Vec<NodeId> = roots.into_iter().collect();
        while let Some(node) = stack.pop() {
            if std::mem::replace(&mut seen[node.0], true) {
                continue;
            }
            match self.nodes[node.0].kind {
                NodeKind::Input(
                    Input::Probe { .. }
                    | Input::Integral(_)
                    | Input::HoldsInitialCondition
                    | Input::SeedingHistory
                    | Input::InitialStepSize,
                )
                | NodeKind::Limit { .. } => found.bias = true,
                NodeKind::Input(Input::Abstime) => found.abstime = true,
                NodeKind::Input(Input::TaskPhase(_)) => found.task_phase = true,
                NodeKind::Input(Input::Mfactor) => found.multiplier = true,
                // Known at `setup_instance`, but refused deliberately, to
                // be conservative (#111).
                NodeKind::Input(Input::Connected(_)) => found.connection = true,
                NodeKind::Input(Input::SimParam(id)) | NodeKind::SimParamGiven(id) => {
                    found
                        .sim_params
                        .insert(module.sim_params[id.0].param.as_str());
                }
                NodeKind::Input(Input::Setup(var)) => {
                    stack.extend(self.setup[var.0].map(|setup| setup.value));
                }
                NodeKind::Input(Input::LoopStart { id, .. } | Input::LoopValue { id, .. }) => {
                    let entry = &self.loops.all[id];
                    // A loop under a condition setup cannot decide is
                    // reported for itself, not through what reads it.
                    stack.extend(entry.value_roots());
                }
                ref kind => stack.extend(kind.operands()),
            }
        }
        found
    }
}

impl Lowered {
    /// Runs `loops` over `values`, as a generated library does at setup.
    /// Every node an iteration computes is forgotten after it; `touched`
    /// records what stays computed for the iteration around this one.
    /// Returns whether an integer operation had no value, and `None` once
    /// `budget` is spent.
    pub(super) fn run_loops(
        &self,
        loops: &[usize],
        inputs: &Inputs,
        values: &mut [Option<f64>],
        touched: &mut Vec<usize>,
        budget: &mut usize,
    ) -> Option<bool> {
        let mut failed = false;
        for &id in loops {
            let entry = &self.loops.all[id];
            // Each condition is evaluated where those before it hold, and
            // the values before the loop and the count where all do.
            let read = |values: &[Option<f64>], node: NodeId| values[node.0].unwrap_or(f64::NAN);
            let reached = entry.guards.iter().all(|&(node, when_true)| {
                self.reach_noting(std::iter::once(node), inputs, values, touched);
                (read(values, node) != 0.0) == when_true
            });
            let count = match entry.test {
                Some(LoopTest::Repeat(count)) if reached => Some(count),
                _ => None,
            };
            let mut state = vec![0.0; entry.vars.len()];
            if reached {
                let entries = entry.vars.iter().map(|var| var.entry);
                self.reach_noting(entries.chain(count), inputs, values, touched);
                state = entry
                    .vars
                    .iter()
                    .map(|var| read(values, var.entry))
                    .collect();
            }
            let count = count.map(|count| read(values, count));
            let mut run = reached && entry.test.is_some();
            let mut iteration = 0.0;
            while run {
                iteration += 1.0;
                if count.is_some_and(|count| count.is_nan() || iteration > count) {
                    break;
                }
                let mut mine = Vec::new();
                for (var, value) in entry.vars.iter().zip(&state) {
                    values[var.start.0] = Some(*value);
                    mine.push(var.start.0);
                }
                failed |= self.run_loops(&entry.head.loops, inputs, values, &mut mine, budget)?;
                let test = match entry.test {
                    Some(LoopTest::While(node)) => Some(node),
                    _ => None,
                };
                self.reach_noting(
                    test.into_iter()
                        .chain(entry.vars.iter().map(|var| var.tested))
                        .chain(entry.head.checks.iter().copied()),
                    inputs,
                    values,
                    &mut mine,
                );
                failed |= entry
                    .head
                    .checks
                    .iter()
                    .any(|&node| read(values, node).is_nan());
                if test.is_some_and(|node| read(values, node) == 0.0) {
                    state = entry
                        .vars
                        .iter()
                        .map(|var| read(values, var.tested))
                        .collect();
                    run = false;
                } else {
                    *budget = budget.checked_sub(1)?;
                    failed |=
                        self.run_loops(&entry.body.loops, inputs, values, &mut mine, budget)?;
                    self.reach_noting(
                        entry
                            .vars
                            .iter()
                            .map(|var| var.next)
                            .chain(entry.body.checks.iter().copied()),
                        inputs,
                        values,
                        &mut mine,
                    );
                    failed |= entry
                        .body
                        .checks
                        .iter()
                        .any(|&node| read(values, node).is_nan());
                    state = entry
                        .vars
                        .iter()
                        .map(|var| read(values, var.next))
                        .collect();
                }
                for index in mine {
                    values[index] = None;
                }
            }
            for (var, value) in entry.vars.iter().zip(state) {
                values[var.result.0] = Some(value);
                touched.push(var.result.0);
            }
        }
        Some(failed)
    }
}
