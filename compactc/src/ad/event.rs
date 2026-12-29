//! What `@(initial_step)` blocks can be computed when an instance is set up
//! (Accellera Verilog-AMS LRM, 5.10.2).
//!
//! The block runs in the analyses at their first point, and what it assigns
//! is held from then on. The setup of an instance gives the same values only
//! where the block reads nothing the analog block assigns, where the analog
//! block assigns nothing the block assigns and reads none of it before the
//! block stands, and where no condition or loop decides whether the event
//! control is reached. Every other case is reported.

use std::collections::{HashMap, HashSet};

use crate::sema::{CaseItem, Expr, ExprKind, Module, Stmt, StmtKind, VarId};
use crate::syntax::Span;

/// The statements under `@(initial_step)` of the analog blocks of `module`,
/// in the order they are written, and what keeps the setup of an instance
/// from computing them.
pub(super) fn initial_steps(module: &Module) -> (Vec<&Stmt>, Vec<(Span, String)>) {
    let mut scan = Scan {
        module,
        events: Vec::new(),
        errors: Vec::new(),
        ordinary: HashSet::new(),
        assigned: HashSet::new(),
    };
    for block in module.analog() {
        scan.collect(&block.statement, false);
    }
    if scan.events.is_empty() {
        return (scan.events, scan.errors);
    }
    let mut reported = HashSet::new();
    for event in scan.events.clone() {
        visit(event, &mut |access| {
            if let Access::Read(var, span) = access {
                if scan.ordinary.contains(&var) && reported.insert(var) {
                    scan.errors.push((
                        span,
                        format!(
                            "the `@(initial_step)` block reads `{}`, which the analog block assigns outside it: the block is computed when an instance is set up, where that value does not exist",
                            module.vars[var.0].name.name
                        ),
                    ));
                }
            }
        });
    }
    // How many of the event blocks still ahead assign each variable.
    let mut ahead = HashMap::new();
    for event in &scan.events {
        for var in writes(event) {
            *ahead.entry(var).or_insert(0) += 1;
        }
    }
    for block in module.analog() {
        scan.order(&block.statement, &mut ahead, &mut reported);
    }
    (scan.events, scan.errors)
}

struct Scan<'a> {
    module: &'a Module,
    events: Vec<&'a Stmt>,
    errors: Vec<(Span, String)>,
    /// The variables assigned outside every event block.
    ordinary: HashSet<VarId>,
    /// The variables assigned in an event block.
    assigned: HashSet<VarId>,
}

impl<'a> Scan<'a> {
    /// Finds the event blocks, `nested` under a condition or a loop, and
    /// what is assigned inside and outside them.
    fn collect(&mut self, stmt: &'a Stmt, nested: bool) {
        match &stmt.kind {
            StmtKind::InitialStep(body) => {
                if nested {
                    self.errors.push((
                        stmt.span,
                        "an `@(initial_step)` block under a condition or in a loop is not supported: write it outside them".to_owned(),
                    ));
                }
                self.events.push(body);
                self.assigned.extend(writes(body));
            }
            StmtKind::Block(statements) | StmtKind::MessageIntegral(statements) => {
                for statement in statements {
                    self.collect(statement, nested);
                }
            }
            StmtKind::If { arms, otherwise } => {
                for arm in arms {
                    self.collect(&arm.statement, true);
                }
                if let Some(otherwise) = otherwise {
                    self.collect(otherwise, true);
                }
            }
            StmtKind::Case { items, .. } => {
                for item in items {
                    let (CaseItem::Default(statement) | CaseItem::Labels { statement, .. }) = item;
                    self.collect(statement, true);
                }
            }
            StmtKind::Loop(loop_stmt) => {
                for statement in [&loop_stmt.initial, &loop_stmt.step].into_iter().flatten() {
                    self.collect(statement, true);
                }
                // The calls of the condition assign their `output` arguments.
                for statement in &loop_stmt.condition_steps {
                    self.collect(statement, true);
                }
                self.collect(&loop_stmt.body, true);
            }
            _ => visit(stmt, &mut |access| {
                if let Access::Write(var, _) = access {
                    self.ordinary.insert(var);
                }
            }),
        }
    }

    /// Walks the statements outside the event blocks in the order they are
    /// written. Setup keeps only what the last block leaves in a variable,
    /// so a read with a block `ahead` that assigns it is reported.
    fn order(
        &mut self,
        stmt: &Stmt,
        ahead: &mut HashMap<VarId, usize>,
        reported: &mut HashSet<VarId>,
    ) {
        match &stmt.kind {
            StmtKind::InitialStep(body) => {
                for var in writes(body) {
                    if let Some(count) = ahead.get_mut(&var) {
                        *count -= 1;
                    }
                }
            }
            StmtKind::Block(statements) | StmtKind::MessageIntegral(statements) => {
                for statement in statements {
                    self.order(statement, ahead, reported);
                }
            }
            // An event block nested in a statement is reported above.
            _ => visit(stmt, &mut |access| match access {
                Access::Read(var, span) => {
                    if ahead.get(&var).is_some_and(|&count| count > 0) && reported.insert(var) {
                        self.errors.push((
                            span,
                            format!(
                                "`{}` is read before an `@(initial_step)` block that assigns it, which is not supported",
                                self.module.vars[var.0].name.name
                            ),
                        ));
                    }
                }
                Access::Write(var, span) => {
                    if self.assigned.contains(&var) && reported.insert(var) {
                        self.errors.push((
                            span,
                            format!(
                                "`{}` is assigned both in an `@(initial_step)` block and outside it, which is not supported",
                                self.module.vars[var.0].name.name
                            ),
                        ));
                    }
                }
            }),
        }
    }
}

/// The variables `stmt` assigns, each once.
fn writes(stmt: &Stmt) -> HashSet<VarId> {
    let mut vars = HashSet::new();
    visit(stmt, &mut |access| {
        if let Access::Write(var, _) = access {
            vars.insert(var);
        }
    });
    vars
}

enum Access {
    Read(VarId, Span),
    Write(VarId, Span),
}

/// Calls `found` for every variable `stmt` reads or assigns, the statements
/// it holds included.
fn visit(stmt: &Stmt, found: &mut impl FnMut(Access)) {
    match &stmt.kind {
        StmtKind::Null | StmtKind::Invalid => {}
        StmtKind::Block(statements) | StmtKind::MessageIntegral(statements) => {
            for statement in statements {
                visit(statement, found);
            }
        }
        StmtKind::InitialStep(body) => visit(body, found),
        StmtKind::Assignment { target, value } => {
            read(value, found);
            found(Access::Write(*target, stmt.span));
        }
        StmtKind::Contribution { value, noise, .. } => {
            if let Some(expr) = value {
                read(expr, found);
            }
            for source in noise {
                for expr in source
                    .power
                    .iter()
                    .chain(&source.exponent)
                    .chain(&source.factor)
                {
                    read(expr, found);
                }
            }
        }
        StmtKind::If { arms, otherwise } => {
            for arm in arms {
                read(&arm.condition, found);
                visit(&arm.statement, found);
            }
            if let Some(otherwise) = otherwise {
                visit(otherwise, found);
            }
        }
        StmtKind::Case {
            selector, items, ..
        } => {
            read(selector, found);
            for item in items {
                match item {
                    CaseItem::Default(statement) => visit(statement, found),
                    CaseItem::Labels { labels, statement } => {
                        for label in labels {
                            read(label, found);
                        }
                        visit(statement, found);
                    }
                }
            }
        }
        StmtKind::Loop(loop_stmt) => {
            for statement in loop_stmt.initial.iter() {
                visit(statement, found);
            }
            for statement in &loop_stmt.condition_steps {
                visit(statement, found);
            }
            read(&loop_stmt.condition, found);
            visit(&loop_stmt.body, found);
            for statement in loop_stmt.step.iter() {
                visit(statement, found);
            }
        }
        StmtKind::Task(task) => {
            for statement in &task.argument_steps.statements {
                visit(statement, found);
            }
            if let Some(number) = &task.finish_number {
                read(number, found);
            }
            for expr in task.arguments() {
                read(expr, found);
            }
        }
        StmtKind::BoundStep {
            argument_steps,
            value,
        } => {
            for statement in &argument_steps.statements {
                visit(statement, found);
            }
            read(value, found);
        }
    }
}

fn read(expr: &Expr, found: &mut impl FnMut(Access)) {
    match &expr.kind {
        ExprKind::Var(var) => found(Access::Read(*var, expr.span)),
        ExprKind::Unary { operand, .. } | ExprKind::Convert { operand, .. } => read(operand, found),
        ExprKind::Binary { lhs, rhs, .. } => {
            read(lhs, found);
            read(rhs, found);
        }
        ExprKind::Conditional {
            condition,
            then,
            otherwise,
        } => {
            read(condition, found);
            read(then, found);
            read(otherwise, found);
        }
        ExprKind::Call { args, .. } => {
            for arg in args {
                read(arg, found);
            }
        }
        ExprKind::Limit(limit) => {
            for arg in &limit.args {
                read(arg, found);
            }
        }
        ExprKind::Const(_)
        | ExprKind::Param(_)
        | ExprKind::SimParamGiven(_)
        | ExprKind::Probe(_)
        | ExprKind::Nature(_)
        | ExprKind::Invalid => {}
    }
}
