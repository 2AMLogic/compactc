//! `compactc::sema` through its public interface: the models the parser
//! read, resolved and typed; the branch identity and orientation the HIR
//! keeps; the types of expressions and the bindings of names; the
//! parameters with their ranges; and what is reported of what cannot be
//! resolved or typed.

mod common;

use common::{crate_dir, shown, Scratch, Sequence};
use compactc::preproc::preprocess;
use compactc::preproc::{preprocess_source, Options as SourceOptions, Preprocessed};
use compactc::sema::{
    self, AnalogOperator, Analyzed, BinaryOp, BranchKind, CaseItem, Direction, Exclusion, Expr,
    ExprKind, Format, Function, Kind, Limit, LimitFunction, LoopKind, MathFunction, Module,
    NodeKind, NoiseFunction, NoisePoint, Number, Orientation, Part, Probe, Range, Side, Stmt,
    StmtKind, Task, TaskKind, Terminal, Type, ValueRange,
};
use compactc::syntax;

const RESISTOR: &str = include_str!("fixtures/analog/resistor.va");
const PARALLEL_RC: &str = include_str!("fixtures/analog/parallel_rc.va");
const DIODE: &str = include_str!("fixtures/analog/diode.va");
const VCCS: &str = include_str!("fixtures/analog/vccs.va");

/// The model `name`, read from `text`: the output of the preprocessor, what
/// the parser makes of it, and what the semantic stage makes of that. These
/// are the three stages a file passes.
fn lower(name: &str, text: &str) -> (Preprocessed, syntax::Parsed, Analyzed) {
    let (out, parsed, analyzed) = lower_any(name, text);
    assert!(
        !parsed.has_errors(),
        "the parse succeeds: {}",
        parsed.render(&out)
    );
    (out, parsed, analyzed)
}

/// Like [`lower`], for a text the parser may report: the semantic stage
/// has to stand whatever the parser hands on.
fn lower_any(name: &str, text: &str) -> (Preprocessed, syntax::Parsed, Analyzed) {
    let out = preprocess_source(name, text, &SourceOptions::default())
        .expect("the preprocessor succeeds");
    let parsed = syntax::parse(&out, &syntax::Options::default());
    let analyzed = sema::analyze(parsed.items(), &sema::Options::default());
    (out, parsed, analyzed)
}

/// The last module of a pass, the one a fixture defines after the header.
fn model(analyzed: &Analyzed) -> &Module {
    let [.., module] = analyzed.modules() else {
        panic!("a module comes last: {} modules", analyzed.modules().len())
    };
    module
}

/// The one-based line and column of the first place `needle` is in `text`.
fn place(text: &str, needle: &str) -> (usize, usize) {
    let at = text
        .find(needle)
        .unwrap_or_else(|| panic!("{needle:?} is in the text"));
    let before = &text[..at];
    (
        before.matches('\n').count() + 1,
        before.rsplit('\n').next().unwrap_or("").chars().count() + 1,
    )
}

/// Where a diagnostic is anchored: the name of the file, the line and the
/// column.
fn anchored<'a>(out: &'a Preprocessed, diagnostic: &sema::Diagnostic) -> (&'a str, usize, usize) {
    let map = out.source_map();
    let span = diagnostic.span.expect("every diagnostic has a span");
    let loc = map.lookup(span.lo).expect("the span starts in a file");
    (map.file(loc.file).name(), loc.line, loc.column)
}

fn kinds(analyzed: &Analyzed) -> Vec<Kind> {
    analyzed.diagnostics().iter().map(|d| d.kind).collect()
}

/// The statements of an analog block and of everything it nests, in the
/// order they are written.
fn statements<'a>(statement: &'a Stmt, out: &mut Vec<&'a Stmt>) {
    out.push(statement);
    match &statement.kind {
        StmtKind::Block(statements_in) => statements_in
            .iter()
            .for_each(|statement| statements(statement, out)),
        StmtKind::If { arms, otherwise } => {
            arms.iter().for_each(|arm| statements(&arm.statement, out));
            if let Some(otherwise) = otherwise {
                statements(otherwise, out);
            }
        }
        StmtKind::Case { items, .. } => items.iter().for_each(|item| match item {
            CaseItem::Labels { statement, .. } | CaseItem::Default(statement) => {
                statements(statement, out)
            }
        }),
        StmtKind::Loop(loop_stmt) => {
            for part in [&loop_stmt.initial, &loop_stmt.step].into_iter().flatten() {
                statements(part, out);
            }
            for step in &loop_stmt.condition_steps {
                statements(step, out);
            }
            statements(&loop_stmt.body, out);
        }
        StmtKind::Task(Task { argument_steps, .. })
        | StmtKind::BoundStep { argument_steps, .. } => {
            for step in &argument_steps.statements {
                statements(step, out);
            }
        }
        StmtKind::InitialStep(statement) => statements(statement, out),
        StmtKind::Null | StmtKind::Invalid => {}
        StmtKind::Assignment { .. } | StmtKind::Contribution { .. } => {}
    }
}

/// Every statement of the analog blocks of a module, nested ones included.
fn all_statements(module: &Module) -> Vec<&Stmt> {
    let mut found = Vec::new();
    for block in &module.analog {
        statements(&block.statement, &mut found);
    }
    found
}

/// An expression and every expression it holds, the outermost first.
fn expressions<'a>(expr: &'a Expr, out: &mut Vec<&'a Expr>) {
    out.push(expr);
    match &expr.kind {
        ExprKind::Unary { operand, .. } => expressions(operand, out),
        ExprKind::Binary { lhs, rhs, .. } => {
            expressions(lhs, out);
            expressions(rhs, out);
        }
        ExprKind::Conditional {
            condition,
            then,
            otherwise,
        } => {
            expressions(condition, out);
            expressions(then, out);
            expressions(otherwise, out);
        }
        ExprKind::Call { args, .. } => args.iter().for_each(|arg| expressions(arg, out)),
        ExprKind::Limit(limit) => limit.args.iter().for_each(|arg| expressions(arg, out)),
        ExprKind::Convert { operand, .. } => expressions(operand, out),
        ExprKind::Const(_)
        | ExprKind::Param(_)
        | ExprKind::SimParamGiven(_)
        | ExprKind::Var(_)
        | ExprKind::Probe(_)
        | ExprKind::Nature(_)
        | ExprKind::Invalid => {}
    }
}

/// Every expression the analog blocks of a module hold.
fn all_expressions(module: &Module) -> Vec<&Expr> {
    let mut found = Vec::new();
    for statement in all_statements(module) {
        let roots: Vec<&Expr> = match &statement.kind {
            StmtKind::Assignment { value, .. } => vec![value],
            StmtKind::Contribution { value, noise, .. } => value
                .iter()
                .chain(noise.iter().flat_map(|source| {
                    source
                        .power
                        .iter()
                        .chain(source.exponent.iter())
                        .chain(source.factor.iter())
                }))
                .collect(),
            StmtKind::If { arms, .. } => arms.iter().map(|arm| &arm.condition).collect(),
            StmtKind::Case {
                selector, items, ..
            } => {
                let mut roots = vec![selector];
                for item in items {
                    if let CaseItem::Labels { labels, .. } = item {
                        roots.extend(labels);
                    }
                }
                roots
            }
            StmtKind::Loop(loop_stmt) => vec![&loop_stmt.condition],
            StmtKind::Task(task) => task.arguments().collect(),
            StmtKind::Null | StmtKind::Invalid | StmtKind::Block(_) | StmtKind::InitialStep(_) => {
                Vec::new()
            }
            StmtKind::BoundStep { value, .. } => vec![value],
        };
        for root in roots {
            expressions(root, &mut found);
        }
    }
    found
}

/// The assignments of the analog blocks of a module, in order: the variable
/// each one writes and the value it writes.
fn assignments(module: &Module) -> Vec<(sema::VarId, &Expr)> {
    all_statements(module)
        .into_iter()
        .filter_map(|statement| match &statement.kind {
            StmtKind::Assignment { target, value } => Some((*target, value)),
            _ => None,
        })
        .collect()
}

/// The contributions of the analog blocks of a module that add a value,
/// with the noise sources of each.
fn contributions(module: &Module) -> Vec<(&Probe, &Expr)> {
    all_statements(module)
        .into_iter()
        .filter_map(|statement| match &statement.kind {
            StmtKind::Contribution { target, value, .. } => {
                value.as_ref().map(|value| (target, value))
            }
            _ => None,
        })
        .collect()
}

/// The noise sources of the contributions of the analog blocks of a module,
/// in the order they are written, with the value of each contribution.
fn noise(module: &Module) -> Vec<(Option<&Expr>, &[sema::NoiseSource])> {
    all_statements(module)
        .into_iter()
        .filter_map(|statement| match &statement.kind {
            StmtKind::Contribution { value, noise, .. } => Some((value.as_ref(), noise.as_slice())),
            _ => None,
        })
        .collect()
}

/// Every access function the analog blocks of a module apply to a branch.
fn probes(module: &Module) -> Vec<&Probe> {
    all_expressions(module)
        .into_iter()
        .filter_map(|expr| match &expr.kind {
            ExprKind::Probe(probe) => Some(probe),
            _ => None,
        })
        .collect()
}

fn names(module: &Module, terminals: (Terminal, Terminal)) -> (&str, &str) {
    let name = |terminal| match terminal {
        Terminal::Node(id) => module[id].name.name.as_str(),
        Terminal::Ground => "<ground>",
    };
    (name(terminals.0), name(terminals.1))
}

/// What a fixture declares, as the HIR shall hold it.
struct Fixture {
    /// The file the fixture is read under.
    file: &'static str,
    /// The text of the fixture.
    text: &'static str,
    /// The ports of the module, in order.
    ports: &'static [&'static str],
    /// The parameters of the module with their types, in order.
    params: &'static [(&'static str, Type)],
    /// How many branches the analog block accesses, named and unnamed.
    branches: usize,
    /// How many variables the module declares.
    variables: usize,
}

const FIXTURES: [Fixture; 4] = [
    Fixture {
        file: "resistor.va",
        text: RESISTOR,
        ports: &["p", "n"],
        params: &[("r", Type::Real)],
        branches: 1,
        variables: 0,
    },
    Fixture {
        file: "parallel_rc.va",
        text: PARALLEL_RC,
        ports: &["p", "n"],
        params: &[("r", Type::Real), ("c", Type::Real)],
        branches: 1,
        variables: 1,
    },
    Fixture {
        file: "diode.va",
        text: DIODE,
        ports: &["a", "c"],
        params: &[
            ("is", Type::Real),
            ("n", Type::Real),
            ("cjo", Type::Real),
            ("phi", Type::Real),
            ("tt", Type::Real),
        ],
        branches: 3,
        variables: 3,
    },
    Fixture {
        file: "vccs.va",
        text: VCCS,
        ports: &["p", "n", "cp", "cn"],
        params: &[("gm", Type::Real), ("law", Type::Integer)],
        branches: 2,
        variables: 2,
    },
];

#[test]
fn the_analog_fixtures_lower_to_the_hir_with_no_diagnostic() {
    for Fixture {
        file,
        text,
        ports,
        params,
        branches,
        variables,
    } in FIXTURES
    {
        let (out, parsed, analyzed) = lower(file, text);
        assert!(!parsed.has_errors(), "{file}: {}", parsed.render(&out));
        assert!(!analyzed.has_errors(), "{file}: {}", analyzed.render(&out));
        let module = model(&analyzed);
        assert_eq!(module.name.name, file.trim_end_matches(".va"));
        assert_eq!(
            module
                .nodes
                .iter()
                .map(|node| (
                    node.name.name.as_str(),
                    matches!(node.kind, NodeKind::Port { .. })
                ))
                .collect::<Vec<_>>(),
            ports.iter().map(|port| (*port, true)).collect::<Vec<_>>(),
            "{file}"
        );
        for node in &module.nodes {
            assert_eq!(
                (
                    matches!(
                        node.kind,
                        NodeKind::Port {
                            direction: Some(Direction::Inout)
                        }
                    ),
                    node.discipline.map(|id| analyzed[id].name.name.as_str())
                ),
                (true, Some("electrical")),
                "{file}: {}",
                node.name.name
            );
        }
        assert_eq!(
            module
                .params
                .iter()
                .map(|param| (param.name.name.as_str(), param.ty))
                .collect::<Vec<_>>(),
            params,
            "{file}"
        );
        assert_eq!(module.branches.len(), branches, "{file}");
        assert_eq!(module.vars.len(), variables, "{file}");
        assert_eq!(module.analog.len(), 1, "{file}");
        assert!(!module.analog[0].initial, "{file}");
        assert!(module.analog_initial().next().is_none(), "{file}");
        for param in &module.params {
            assert_eq!(param.depth, 0, "{file}: {}", param.name.name);
            assert!(param.value.is_some(), "{file}: {}", param.name.name);
            assert!(
                !param.ranges.is_empty(),
                "{file}: {} has a range",
                param.name.name
            );
        }
        // The module and everything in its analog block is written in the
        // model file, at a real place.
        let map = out.source_map();
        let module_loc = map.lookup(module.span.lo).expect("located");
        assert_eq!(map.file(module_loc.file).name(), file);
        assert!(map.snippet(module.span).is_some(), "{file}");
        let statement_count = all_statements(module).len();
        let expression_count = all_expressions(module).len();
        for statement in all_statements(module) {
            let loc = map.lookup(statement.span.lo).expect("located");
            assert_eq!(map.file(loc.file).name(), file, "{file}: {statement:?}");
        }
        for expr in all_expressions(module) {
            let loc = map.lookup(expr.span.lo).expect("located");
            assert_eq!(map.file(loc.file).name(), file, "{file}: {expr:?}");
        }
        // The header declares six natures and four disciplines, resolved.
        assert_eq!(analyzed.natures().len(), 6, "{file}");
        assert_eq!(analyzed.disciplines().len(), 4, "{file}");
        let electrical = analyzed.discipline("electrical").expect("electrical");
        assert_eq!(
            (
                analyzed[electrical]
                    .potential
                    .map(|id| analyzed[id].name.name.as_str()),
                analyzed[electrical]
                    .flow
                    .map(|id| analyzed[id].name.name.as_str()),
            ),
            (Some("Voltage"), Some("Current"))
        );
        // Every statement holds at least one expression.
        assert!(expression_count >= statement_count, "{file}");
    }
}

#[test]
fn the_stepped_source_lowers_with_three_taps_and_with_four() {
    let dir = crate_dir().join("tests/fixtures/analog");
    let top = dir.join("top.va");
    let top = top.to_str().expect("the path is UTF-8");
    for (defined, taps) in [("", 3), ("`define FOUR_TAPS\n", 4)] {
        let (out, parsed, analyzed) =
            lower(top, &format!("{defined}`include \"stepped_source.va\"\n"));
        assert!(!parsed.has_errors(), "{}", parsed.render(&out));
        assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
        let module = model(&analyzed);
        assert_eq!(module.name.name, "stepped_source");
        assert_eq!(module.nodes.len(), taps + 2, "{defined:?}");
        assert_eq!(module.node("out4").is_some(), !defined.is_empty());
        // Each tap is a contribution to its own branch, from the output to n.
        let found = contributions(module);
        assert_eq!(found.len(), taps, "{defined:?}");
        for (k, (probe, value)) in found.iter().enumerate() {
            let branch = &module[probe.branch];
            assert_eq!(branch.kind, BranchKind::Unnamed);
            assert_eq!(
                names(module, (branch.from, branch.to)),
                (format!("out{}", k + 1).as_str(), "n")
            );
            assert_eq!(
                (probe.side, probe.orientation),
                (Side::Flow, Orientation::Forward)
            );
            assert_eq!(value.ty, Type::Real);
            // gm * (vctl - (k) * `STEP): the step is a real, so the whole
            // product is real; the index is an integer converted.
            let ExprKind::Binary { op, lhs, rhs } = &value.kind else {
                panic!("a product: {value:?}")
            };
            assert_eq!(*op, sema::BinaryOp::Mul);
            assert!(matches!(lhs.kind, ExprKind::Param(_)));
            let ExprKind::Binary { rhs: step, .. } = &rhs.kind else {
                panic!("a difference: {rhs:?}")
            };
            let ExprKind::Binary { lhs: index, .. } = &step.kind else {
                panic!("a product: {step:?}")
            };
            assert_eq!(index.ty, Type::Real);
            assert!(matches!(
                &index.kind,
                ExprKind::Convert { to: Type::Real, .. }
            ));
        }
        // The one assignment reads the control voltage, forward.
        let assignments = assignments(module);
        let [(target, value)] = &assignments[..] else {
            panic!("one assignment: {assignments:?}")
        };
        assert_eq!(module[*target].name.name, "vctl");
        let ExprKind::Probe(probe) = &value.kind else {
            panic!("a probe: {value:?}")
        };
        let branch = &module[probe.branch];
        assert_eq!(names(module, (branch.from, branch.to)), ("ctl", "n"));
        assert_eq!(
            (probe.side, probe.orientation),
            (Side::Potential, Orientation::Forward)
        );
    }
}

#[test]
fn reversed_accesses_and_contributions_share_a_branch_and_differ_in_orientation() {
    let (out, parsed, analyzed) = lower(
        "reversed.va",
        concat!(
            "`include \"disciplines.vams\"\n",
            "module reversed(p, n);\n",
            "  inout p, n;\n",
            "  electrical p, n;\n",
            "  real v, w;\n",
            "  analog begin\n",
            "    v = V(p, n) + V(n, p);\n",
            "    w = V(n, p) - V(p, n);\n",
            "    I(p, n) <+ v;\n",
            "    I(n, p) <+ w;\n",
            "  end\n",
            "endmodule\n",
        ),
    );
    let _ = parsed;
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
    let module = model(&analyzed);
    assert_eq!(module.branches.len(), 1, "one branch between p and n");
    let branch = sema::BranchId(0);
    let declared = &module[branch];
    assert_eq!(declared.name, None);
    assert_eq!(declared.kind, BranchKind::Unnamed);
    assert_eq!(names(module, (declared.from, declared.to)), ("p", "n"));
    // The branch is created where it is first accessed.
    assert_eq!(out.source_map().snippet(declared.span), Some("V(p, n)"));

    let found = probes(module);
    let [first, second, third, fourth] = &found[..] else {
        panic!("four accesses: {found:?}")
    };
    for probe in &found {
        assert_eq!(probe.branch, branch, "{probe:?}");
    }
    assert_eq!(
        (
            first.orientation,
            second.orientation,
            third.orientation,
            fourth.orientation
        ),
        (
            Orientation::Forward,
            Orientation::Reverse,
            Orientation::Reverse,
            Orientation::Forward
        )
    );
    for probe in found {
        assert_eq!(probe.side, Side::Potential);
        assert_eq!(analyzed[probe.nature].name.name, "Voltage");
    }
    // The contributions land on the same branch, with the same orientations.
    let found = contributions(module);
    let [(to_forward, _), (to_reverse, _)] = &found[..] else {
        panic!("two contributions: {found:?}")
    };
    assert_eq!(to_forward.branch, branch);
    assert_eq!(to_reverse.branch, branch);
    assert_eq!(
        (to_forward.orientation, to_reverse.orientation),
        (Orientation::Forward, Orientation::Reverse)
    );
    for probe in [to_forward, to_reverse] {
        assert_eq!(probe.side, Side::Flow);
        assert_eq!(analyzed[probe.nature].name.name, "Current");
    }
}

#[test]
fn a_one_terminal_access_resolves_to_the_net_and_the_ground() {
    let (out, _, analyzed) = lower(
        "shunt.va",
        concat!(
            "`include \"disciplines.vams\"\n",
            "module shunt(a, b);\n",
            "  inout a, b;\n",
            "  electrical a, b;\n",
            "  analog begin\n",
            "    I(a) <+ V(a) / 1k;\n",
            "    I(b) <+ V(b) / 1k;\n",
            "    I(a, b) <+ 0.0;\n",
            "  end\n",
            "endmodule\n",
        ),
    );
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
    let module = model(&analyzed);
    let a = module.node("a").expect("a");
    let b = module.node("b").expect("b");
    assert_eq!(
        module[b].kind,
        NodeKind::Port {
            direction: Some(Direction::Inout)
        }
    );
    assert_eq!(
        module
            .branches
            .iter()
            .map(|branch| (names(module, (branch.from, branch.to)), branch.kind))
            .collect::<Vec<_>>(),
        [
            (("a", "<ground>"), BranchKind::Unnamed),
            (("b", "<ground>"), BranchKind::Unnamed),
            (("a", "b"), BranchKind::Unnamed),
        ]
    );
    assert_eq!(
        module.branches[0].from,
        Terminal::Node(a),
        "the net is the first terminal, the ground the second"
    );
    assert_eq!(module.branches[0].to, Terminal::Ground);
    // V(a) in the first contribution and I(a) on its left are one branch.
    let found = contributions(module);
    let [(shunt_a, value_a), (shunt_b, value_b), (bridge, _)] = &found[..] else {
        panic!("three contributions: {found:?}")
    };
    let ExprKind::Binary { lhs: probe_a, .. } = &value_a.kind else {
        panic!("a quotient: {value_a:?}")
    };
    let ExprKind::Binary { lhs: probe_b, .. } = &value_b.kind else {
        panic!("a quotient: {value_b:?}")
    };
    let ExprKind::Probe(probe_a) = &probe_a.kind else {
        panic!("a probe: {probe_a:?}")
    };
    let ExprKind::Probe(probe_b) = &probe_b.kind else {
        panic!("a probe: {probe_b:?}")
    };
    assert_eq!(probe_a.branch, shunt_a.branch);
    assert_eq!(probe_b.branch, shunt_b.branch);
    assert_ne!(shunt_a.branch, shunt_b.branch);
    assert_ne!(shunt_a.branch, bridge.branch);
    for probe in [probe_a, probe_b, shunt_a, shunt_b, bridge] {
        assert_eq!(probe.orientation, Orientation::Forward);
    }
    assert_eq!(
        (
            probe_a.side,
            shunt_a.side,
            probe_a.nature == analyzed.nature("Voltage").expect("Voltage"),
            shunt_a.nature == analyzed.nature("Current").expect("Current"),
        ),
        (Side::Potential, Side::Flow, true, true)
    );
}

#[test]
fn named_branches_keep_their_declared_orientation_and_stay_distinct() {
    let (out, _, analyzed) = lower(
        "named.va",
        concat!(
            "`include \"disciplines.vams\"\n",
            "module named(a, c);\n",
            "  inout a, c;\n",
            "  electrical a, c;\n",
            "  branch (c, a) back;\n",
            "  branch (a) leg;\n",
            "  analog begin\n",
            "    I(back) <+ V(back);\n",
            "    V(leg) <+ I(leg) + V(a, c);\n",
            "  end\n",
            "endmodule\n",
        ),
    );
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
    let module = model(&analyzed);
    let a = module.node("a").expect("a");
    let c = module.node("c").expect("c");
    let back = module.branch("back").expect("back");
    let leg = module.branch("leg").expect("leg");
    assert_eq!(
        (module[back].from, module[back].to),
        (Terminal::Node(c), Terminal::Node(a))
    );
    assert_eq!(module[back].kind, BranchKind::Named);
    assert_eq!(
        module[back].name.as_ref().map(|name| name.name.as_str()),
        Some("back")
    );
    assert_eq!(
        (module[leg].from, module[leg].to),
        (Terminal::Node(a), Terminal::Ground)
    );
    // The unnamed branch from a to c is a third one, however it is written.
    let found = probes(module);
    let [probe_back, probe_leg, probe_pair] = &found[..] else {
        panic!("three accesses: {found:?}")
    };
    assert_eq!(probe_back.branch, back);
    assert_eq!(probe_leg.branch, leg);
    assert_ne!(probe_pair.branch, back);
    assert_ne!(probe_pair.branch, leg);
    assert_eq!(
        (module[probe_pair.branch].from, module[probe_pair.branch].to),
        (Terminal::Node(a), Terminal::Node(c))
    );
    for probe in found {
        // Every access is written the way its branch is declared.
        assert_eq!(probe.orientation, Orientation::Forward, "{probe:?}");
    }
    let found = contributions(module);
    let [(to_back, value_back), (to_leg, _)] = &found[..] else {
        panic!("two contributions: {found:?}")
    };
    assert_eq!((to_back.branch, to_back.side), (back, Side::Flow));
    assert_eq!((to_leg.branch, to_leg.side), (leg, Side::Potential));
    // I(back) <+ V(back): one branch, probed for its potential and
    // contributed to for its flow, both forward.
    assert!(
        matches!(&value_back.kind, ExprKind::Probe(probe) if probe.branch == back && probe.side == Side::Potential && probe.orientation == Orientation::Forward)
    );
}

#[test]
fn the_diode_branches_are_distinguishable_while_sharing_terminals() {
    let (out, _, analyzed) = lower("diode.va", DIODE);
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
    let module = model(&analyzed);
    let junction = module.branch("junction").expect("junction");
    let capacitance = module.branch("capacitance").expect("capacitance");
    assert_ne!(junction, capacitance);
    let pair = names(module, (module[junction].from, module[junction].to));
    assert_eq!(pair, ("a", "c"));
    assert_eq!(
        names(module, (module[capacitance].from, module[capacitance].to)),
        pair
    );
    // The junction takes the conductive current, the capacitance the
    // displacement current; neither reads the other's branch.
    let found = contributions(module);
    let [(to_junction, current), (to_capacitance, charge)] = &found[..] else {
        panic!("two contributions: {found:?}")
    };
    assert_eq!(to_junction.branch, junction);
    assert_eq!(to_capacitance.branch, capacitance);
    for probe in [to_junction, to_capacitance] {
        assert_eq!(
            (probe.side, probe.orientation),
            (Side::Flow, Orientation::Forward)
        );
    }
    assert!(matches!(&current.kind, ExprKind::Var(id) if module[*id].name.name == "id"));
    // The displacement current is the derivative of the stored charge.
    assert!(
        matches!(&charge.kind, ExprKind::Call { function: Function::Operator(AnalogOperator::Ddt), args } if args.len() == 1
            && matches!(&args[0].kind, ExprKind::Var(id) if module[*id].name.name == "qd")
            && args[0].ty == Type::Real),
        "{charge:?}"
    );
    assert_eq!(charge.ty, Type::Real);
    // The diode keeps its conditional statement, with its `if` and `else`.
    let StmtKind::Block(statements) = &module.analog().next().expect("analog").statement.kind
    else {
        panic!("a block")
    };
    let StmtKind::If { arms, otherwise } = &statements[2].kind else {
        panic!("the conditional statement: {:?}", statements[2])
    };
    assert_eq!(arms.len(), 1);
    assert!(matches!(
        &arms[0].condition.kind,
        ExprKind::Binary {
            op: sema::BinaryOp::Lt,
            ..
        }
    ));
    assert_eq!(arms[0].condition.ty, Type::Integer);
    assert!(
        matches!(&arms[0].statement.kind, StmtKind::Block(inner) if inner.len() == 1
            && matches!(inner[0].kind, StmtKind::Assignment { target, .. } if module[target].name.name == "qd"))
    );
    assert!(
        matches!(otherwise.as_deref().map(|stmt| &stmt.kind), Some(StmtKind::Block(inner)) if inner.len() == 1
            && matches!(inner[0].kind, StmtKind::Assignment { target, .. } if module[target].name.name == "qd"))
    );
    // The block voltage is read once into vd, forward from a to c.
    let assignments = assignments(module);
    let (vd, value) = assignments[0];
    assert_eq!(module[vd].name.name, "vd");
    let ExprKind::Probe(probe) = &value.kind else {
        panic!("a probe: {value:?}")
    };
    assert_eq!(
        names(module, (module[probe.branch].from, module[probe.branch].to)),
        ("a", "c")
    );
    assert_eq!(probe.orientation, Orientation::Forward);
    // It is a fourth branch, the unnamed one: the diode declares none, so
    // it is created by this access and shares its terminals with the two.
    assert_ne!(probe.branch, junction);
    assert_ne!(probe.branch, capacitance);
    assert_eq!(module.branches.len(), 3);
}

#[test]
fn the_parallel_rc_and_vccs_keep_their_shapes_and_typed_operands() {
    // The RC: two contributions to one unnamed branch, one with a ddt.
    let (out, _, analyzed) = lower("parallel_rc.va", PARALLEL_RC);
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
    let module = model(&analyzed);
    let v = module.var("v").expect("v");
    assert_eq!((module[v].depth, module[v].ty), (1, Type::Real));
    let found = contributions(module);
    let [(conductance, current), (capacitance, displacement)] = &found[..] else {
        panic!("two contributions: {found:?}")
    };
    assert_eq!(conductance.branch, capacitance.branch);
    assert_eq!(module[conductance.branch].name, None);
    // v / r: the block's v over the module's r.
    assert_eq!(
        (
            binary(current).op,
            reads_variable(module, binary(current).lhs),
            reads_parameter(module, binary(current).rhs)
        ),
        (sema::BinaryOp::Div, Some("v"), Some("r"))
    );
    // c * ddt(v): the capacitance times the derivative of the block's v.
    assert_eq!(
        (
            binary(displacement).op,
            reads_parameter(module, binary(displacement).lhs)
        ),
        (sema::BinaryOp::Mul, Some("c"))
    );
    let (function, args) = call(binary(displacement).rhs);
    assert_eq!(function, Function::Operator(AnalogOperator::Ddt));
    assert_eq!(args.len(), 1);
    assert_eq!(
        (args[0].ty, reads_variable(module, &args[0])),
        (Type::Real, Some("v"))
    );
    assert_eq!(displacement.ty, Type::Real);

    // The VCCS: the case statement keeps its four items, three labelled
    // and the default, and its selector is the integer parameter.
    let (out, _, analyzed) = lower("vccs.va", VCCS);
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
    let module = model(&analyzed);
    let law = module.param("law").expect("law");
    let StmtKind::Block(statements) = &module.analog().next().expect("analog").statement.kind
    else {
        panic!("a block")
    };
    let StmtKind::Case {
        kind,
        selector,
        items,
    } = &statements[1].kind
    else {
        panic!("the case statement: {:?}", statements[1])
    };
    assert_eq!(*kind, sema::CaseKind::Case);
    assert!(matches!(&selector.kind, ExprKind::Param(id) if *id == law));
    assert_eq!(
        (selector.ty, module[law].ty, module[law].value),
        (Type::Integer, Type::Integer, Some(Number::Int(1)))
    );
    let [CaseItem::Labels {
        labels: linear_labels,
        statement: linear,
    }, CaseItem::Labels {
        labels: saturating_labels,
        statement: saturating,
    }, CaseItem::Labels {
        labels: softplus_labels,
        statement: softplus,
    }, CaseItem::Default(fallback)] = &items[..]
    else {
        panic!("four items: {items:?}")
    };
    // Each labelled item compares the selector with one integer.
    for (labels, value) in [
        (linear_labels, 1),
        (saturating_labels, 2),
        (softplus_labels, 3),
    ] {
        assert_eq!(labels.len(), 1);
        assert!(
            matches!(&labels[0].kind, ExprKind::Const(Number::Int(v)) if *v == value),
            "{labels:?}"
        );
        assert_eq!(labels[0].ty, Type::Integer);
    }
    let functions: Vec<Vec<Function>> = [linear, saturating, softplus, fallback]
        .into_iter()
        .map(|statement| {
            let StmtKind::Assignment { target, value } = &statement.kind else {
                panic!("an assignment: {statement:?}")
            };
            assert_eq!(module[*target].name.name, "out");
            all_functions(value)
        })
        .collect();
    assert!(functions[0].is_empty(), "{functions:?}");
    assert!(
        matches!(
            functions[1].as_slice(),
            [Function::Math(MathFunction::Tanh)]
        ),
        "{functions:?}"
    );
    assert!(
        matches!(
            functions[2].as_slice(),
            [
                Function::Math(MathFunction::Ln),
                Function::Math(MathFunction::Exp)
            ]
        ),
        "{functions:?}"
    );
    assert!(
        matches!(
            functions[3].as_slice(),
            [Function::Math(MathFunction::Hypot)]
        ),
        "{functions:?}"
    );
    // The output current is contributed from p to n, and reads `out`.
    let [(output, value)] = &contributions(module)[..] else {
        panic!("one contribution")
    };
    assert_eq!(
        names(
            module,
            (module[output.branch].from, module[output.branch].to)
        ),
        ("p", "n")
    );
    assert!(matches!(&value.kind, ExprKind::Var(id) if module[*id].name.name == "out"));
    // The control voltage is read from cp to cn: a second unnamed branch.
    let (vc, control) = assignments(module)[0];
    assert_eq!(module[vc].name.name, "vc");
    let ExprKind::Probe(probe) = &control.kind else {
        panic!("a probe: {control:?}")
    };
    assert_eq!(
        names(module, (module[probe.branch].from, module[probe.branch].to)),
        ("cp", "cn")
    );
    assert_eq!(module.branches.len(), 2);
}

/// The operator and the operands of a binary expression.
struct Operands<'a> {
    op: sema::BinaryOp,
    lhs: &'a Expr,
    rhs: &'a Expr,
}

fn binary(expr: &Expr) -> Operands<'_> {
    match &expr.kind {
        ExprKind::Binary { op, lhs, rhs } => Operands { op: *op, lhs, rhs },
        _ => panic!("a binary expression: {expr:?}"),
    }
}

/// The function and the arguments of a call.
fn call(expr: &Expr) -> (Function, &[Expr]) {
    match &expr.kind {
        ExprKind::Call { function, args } => (*function, args),
        _ => panic!("a call: {expr:?}"),
    }
}

/// The access an expression applies to a branch.
fn probe(expr: &Expr) -> &Probe {
    match &expr.kind {
        ExprKind::Probe(probe) => probe,
        _ => panic!("an access: {expr:?}"),
    }
}

/// The name of the variable an expression reads.
fn reads_variable<'a>(module: &'a Module, expr: &Expr) -> Option<&'a str> {
    match &expr.kind {
        ExprKind::Var(id) => Some(module[*id].name.name.as_str()),
        _ => None,
    }
}

/// The name of the parameter an expression reads.
fn reads_parameter<'a>(module: &'a Module, expr: &Expr) -> Option<&'a str> {
    match &expr.kind {
        ExprKind::Param(id) => Some(module[*id].name.name.as_str()),
        _ => None,
    }
}

/// The functions an expression calls, in order.
fn all_functions(expr: &Expr) -> Vec<Function> {
    let mut found = Vec::new();
    let mut all = Vec::new();
    expressions(expr, &mut all);
    for expr in all {
        if let ExprKind::Call { function, .. } = &expr.kind {
            found.push(*function);
        }
    }
    found
}

/// A module with two ports, a parameter, a real and an integer variable,
/// and an analog block that holds `body`: the frame the small tests fill in.
/// The body starts on line 9.
fn framed(body: &str) -> String {
    format!(
        concat!(
            "`include \"disciplines.vams\"\n",
            "module m(a, b);\n",
            "  inout a, b;\n",
            "  electrical a, b;\n",
            "  parameter real r = 1.0;\n",
            "  real x;\n",
            "  integer i;\n",
            "  analog begin\n",
            "{}",
            "  end\n",
            "endmodule\n",
        ),
        body
    )
}

/// A module with the parameter declarations `declarations`, which shall each
/// stand on its own line, a port, and an analog block that reads `q`.
fn with_parameters(declarations: &str) -> String {
    format!(
        concat!(
            "`include \"disciplines.vams\"\n",
            "module m(a);\n",
            "  inout a;\n",
            "  electrical a;\n",
            "{}",
            "  analog V(a) <+ q;\n",
            "endmodule\n",
        ),
        declarations
    )
}

/// Lowers `text`, which parses cleanly, and returns the one diagnostic it
/// expects: its kind, where it is anchored, and its message.
fn one_diagnostic(text: &str) -> (Kind, (usize, usize), String) {
    let (out, parsed, analyzed) = lower("m.va", text);
    assert!(
        !parsed.has_errors(),
        "the parse succeeds: {}",
        parsed.render(&out)
    );
    let [diagnostic] = analyzed.diagnostics().iter().collect::<Vec<_>>()[..] else {
        panic!("one diagnostic: {}", analyzed.render(&out))
    };
    let (file, line, column) = anchored(&out, diagnostic);
    assert_eq!(file, "m.va");
    (diagnostic.kind, (line, column), diagnostic.message.clone())
}

/// The expression under the conversions the stage put around it.
fn unconverted(expr: &Expr) -> &Expr {
    match &expr.kind {
        ExprKind::Convert { operand, .. } => unconverted(operand),
        _ => expr,
    }
}

/// The parameter `name` declares, with its evaluated default.
fn param_value(module: &Module, name: &str) -> (Type, Option<Number>) {
    let param = &module[module
        .param(name)
        .unwrap_or_else(|| panic!("{name} is a parameter"))];
    (param.ty, param.value)
}

/// Whether an expression, or anything it holds, is a conversion.
fn holds_conversion(expr: &Expr) -> bool {
    let mut all = Vec::new();
    expressions(expr, &mut all);
    all.iter()
        .any(|expr| matches!(expr.kind, ExprKind::Convert { .. }))
}

#[test]
fn expressions_are_typed_real_or_integer_and_converted_explicitly() {
    let text = concat!(
        "`include \"disciplines.vams\"\n",
        "module types(a, b);\n",
        "  inout a, b;\n",
        "  electrical a, b;\n",
        "  parameter real r = 1k from (0:inf);\n",
        "  parameter integer n = 2 from [1:3];\n",
        "  real x, y;\n",
        "  integer i, j;\n",
        "  analog begin\n",
        "    x = 1 + 2;\n",
        "    y = 1 + 2.0;\n",
        "    i = 3 * 4 - 6 / 4;\n",
        "    j = n;\n",
        "    x = r * 2;\n",
        "    i = 2.6;\n",
        "    x = -n;\n",
        "    x = (V(a) < V(b)) ? 1 : n;\n",
        "    y = $vt + $vt(300.0) + $param_given(r);\n",
        "    i = !n && (n == 2);\n",
        "  end\n",
        "endmodule\n",
    );
    let (out, _, analyzed) = lower("types.va", text);
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
    let module = model(&analyzed);
    let r = module.param("r").expect("r");
    let n = module.param("n").expect("n");
    let found = assignments(module);
    let names: Vec<&str> = found
        .iter()
        .map(|(target, _)| module[*target].name.name.as_str())
        .collect();
    assert_eq!(names, ["x", "y", "i", "j", "x", "i", "x", "x", "y", "i"]);
    // The assignment destination is the declared variable, of its type.
    assert_eq!(
        found
            .iter()
            .map(|(target, value)| (module[*target].ty, value.ty))
            .collect::<Vec<_>>(),
        [
            (Type::Real, Type::Real),
            (Type::Real, Type::Real),
            (Type::Integer, Type::Integer),
            (Type::Integer, Type::Integer),
            (Type::Real, Type::Real),
            (Type::Integer, Type::Integer),
            (Type::Real, Type::Real),
            (Type::Real, Type::Real),
            (Type::Real, Type::Real),
            (Type::Integer, Type::Integer),
        ]
    );

    // 1 + 2 is an integer sum, converted for the real variable.
    let value = found[0].1;
    let inner = unconverted(value);
    assert!(matches!(
        &value.kind,
        ExprKind::Convert { to: Type::Real, .. }
    ));
    assert_eq!(
        (binary(inner).op, inner.ty),
        (sema::BinaryOp::Add, Type::Integer)
    );
    assert_eq!(
        (&binary(inner).lhs.kind, &binary(inner).rhs.kind),
        (
            &ExprKind::Const(Number::Int(1)),
            &ExprKind::Const(Number::Int(2))
        )
    );

    // 1 + 2.0 is a real sum, with its left operand converted.
    let value = found[1].1;
    assert_eq!(
        (value.ty, binary(value).op),
        (Type::Real, sema::BinaryOp::Add)
    );
    assert!(
        matches!(&binary(value).lhs.kind, ExprKind::Convert { to: Type::Real, operand } if unconverted(operand).kind == ExprKind::Const(Number::Int(1)))
    );
    assert_eq!(binary(value).rhs.kind, ExprKind::Const(Number::Real(2.0)));

    // Integer arithmetic stays integer, with nothing converted.
    let value = found[2].1;
    assert_eq!(value.ty, Type::Integer);
    assert!(!holds_conversion(value));
    assert_eq!(binary(value).op, sema::BinaryOp::Sub);
    assert_eq!(
        (binary(binary(value).lhs).op, binary(binary(value).rhs).op),
        (sema::BinaryOp::Mul, sema::BinaryOp::Div)
    );

    // An integer parameter reads into an integer variable unchanged.
    let value = found[3].1;
    assert_eq!(
        (value.ty, reads_parameter(module, value)),
        (Type::Integer, Some("n"))
    );

    // r * 2 is real: the parameter is real and the integer is converted.
    let value = found[4].1;
    assert_eq!(
        (value.ty, binary(value).op),
        (Type::Real, sema::BinaryOp::Mul)
    );
    assert!(matches!(&binary(value).lhs.kind, ExprKind::Param(id) if *id == r));
    assert!(matches!(
        &binary(value).rhs.kind,
        ExprKind::Convert { to: Type::Real, .. }
    ));

    // A real is rounded for an integer variable.
    assert!(
        matches!(&found[5].1.kind, ExprKind::Convert { to: Type::Integer, operand } if matches!(&operand.kind, ExprKind::Const(Number::Real(v)) if *v == 2.6)),
        "{:?}",
        found[5].1
    );
    assert_eq!(found[5].1.ty, Type::Integer);

    // -n is an integer negation, converted for x.
    let value = found[6].1;
    assert!(matches!(
        &value.kind,
        ExprKind::Convert { to: Type::Real, .. }
    ));
    assert!(
        matches!(&unconverted(value).kind, ExprKind::Unary { op: sema::UnaryOp::Minus, operand } if reads_parameter(module, operand) == Some("n"))
    );

    // The conditional gives an integer here, as both alternatives are.
    let value = unconverted(found[7].1);
    let ExprKind::Conditional {
        condition,
        then,
        otherwise,
    } = &value.kind
    else {
        panic!("a conditional: {value:?}")
    };
    assert_eq!(
        (value.ty, then.ty, otherwise.ty),
        (Type::Integer, Type::Integer, Type::Integer)
    );
    assert_eq!(condition.ty, Type::Integer);
    assert_eq!(
        (
            binary(condition).op,
            probe(binary(condition).lhs).side,
            probe(binary(condition).rhs).side
        ),
        (sema::BinaryOp::Lt, Side::Potential, Side::Potential)
    );
    assert_eq!(then.kind, ExprKind::Const(Number::Int(1)));
    assert_eq!((&otherwise.kind, n), (&ExprKind::Param(n), n));

    // $vt is real with or without its argument list; $param_given is an
    // integer, converted where it joins a real sum.
    let value = found[8].1;
    assert_eq!(
        (value.ty, binary(value).op),
        (Type::Real, sema::BinaryOp::Add)
    );
    let sum = binary(value).lhs;
    assert_eq!(
        (
            binary(sum).op,
            call(binary(sum).lhs).0,
            call(binary(sum).lhs).1.len()
        ),
        (sema::BinaryOp::Add, Function::Vt, 0)
    );
    assert_eq!(
        (call(binary(sum).rhs).0, call(binary(sum).rhs).1.len()),
        (Function::Vt, 1)
    );
    assert_eq!(
        call(binary(sum).rhs).1[0].kind,
        ExprKind::Const(Number::Real(300.0))
    );
    assert!(
        matches!(&binary(value).rhs.kind, ExprKind::Convert { to: Type::Real, operand } if call(operand).0 == Function::ParamGiven(r) && operand.ty == Type::Integer),
        "{:?}",
        binary(value).rhs
    );

    // !n && (n == 2) is an integer, as logical operators always are.
    let value = found[9].1;
    assert_eq!(
        (value.ty, binary(value).op),
        (Type::Integer, sema::BinaryOp::LogAnd)
    );
    assert!(matches!(
        &binary(value).lhs.kind,
        ExprKind::Unary {
            op: sema::UnaryOp::LogicalNot,
            ..
        }
    ));
    assert_eq!(binary(binary(value).rhs).op, sema::BinaryOp::Eq);
}

#[test]
fn references_resolve_to_the_nearest_declaration_that_precedes_them() {
    let (out, _, analyzed) = lower(
        "scopes.va",
        concat!(
            "`include \"disciplines.vams\"\n",
            "module scopes(a);\n",
            "  inout a;\n",
            "  electrical a;\n",
            "  real x, y;\n",
            "  parameter real k = 1.0;\n",
            "  analog begin : outer\n",
            "    real x;\n",
            "    parameter real k = 2.0;\n",
            "    x = 1.0;\n",
            "    y = x + k;\n",
            "    begin : inner\n",
            "      integer x;\n",
            "      x = 3;\n",
            "      y = x;\n",
            "    end\n",
            "    x = k;\n",
            "  end\n",
            "  analog initial x = 0.0;\n",
            "endmodule\n",
        ),
    );
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
    let module = model(&analyzed);
    let (module_x, module_y) = (module.var("x").expect("x"), module.var("y").expect("y"));
    let module_k = module.param("k").expect("k");
    assert_eq!(
        (
            module[module_x].depth,
            module[module_y].depth,
            module[module_k].depth
        ),
        (0, 0, 0)
    );
    let variables: Vec<(&str, usize, Type)> = module
        .vars
        .iter()
        .map(|var| (var.name.name.as_str(), var.depth, var.ty))
        .collect();
    assert_eq!(
        variables,
        [
            ("x", 0, Type::Real),
            ("y", 0, Type::Real),
            ("x", 1, Type::Real),
            ("x", 2, Type::Integer),
        ]
    );
    let parameters: Vec<(&str, usize)> = module
        .params
        .iter()
        .map(|param| (param.name.name.as_str(), param.depth))
        .collect();
    assert_eq!(parameters, [("k", 0), ("k", 1)]);
    let block_x = sema::VarId(2);
    let inner_x = sema::VarId(3);
    let block_k = sema::ParamId(1);

    // The destinations, in the order they are written.
    let found = assignments(module);
    let targets: Vec<sema::VarId> = found.iter().map(|(target, _)| *target).collect();
    assert_eq!(
        targets,
        [block_x, module_y, inner_x, module_y, block_x, module_x]
    );
    // y = x + k: the block's x and the block's k.
    assert_eq!(
        (
            id_of_var(binary(found[1].1).lhs),
            id_of_param(binary(found[1].1).rhs),
        ),
        (block_x, block_k)
    );
    // x = 3 in the inner block: the integer, with nothing converted.
    assert_eq!(found[2].1.kind, ExprKind::Const(Number::Int(3)));
    // y = x inside the inner block: the inner integer x, converted.
    assert!(
        matches!(&found[3].1.kind, ExprKind::Convert { to: Type::Real, operand } if id_of_var(operand) == inner_x)
    );
    // x = k after the inner block: the outer block's x and its k again.
    assert_eq!(id_of_param(found[4].1), block_k);
    // The initial block writes the module's x.
    let initial = module.analog_initial().next().expect("an initial block");
    assert!(initial.initial);
    let StmtKind::Assignment { target, value } = &initial.statement.kind else {
        panic!("an assignment: {:?}", initial.statement)
    };
    assert_eq!(
        (*target, &value.kind),
        (module_x, &ExprKind::Const(Number::Real(0.0)))
    );
    assert!(!module.analog().next().expect("an analog block").initial);
    // The outer block holds four statements; the inner one is the third.
    let StmtKind::Block(outer) = &module.analog().next().expect("analog").statement.kind else {
        panic!("a block")
    };
    assert_eq!(outer.len(), 4);
    assert!(matches!(&outer[2].kind, StmtKind::Block(inner) if inner.len() == 2));
    // Every declaration is in the model file.
    let map = out.source_map();
    for var in &module.vars {
        assert!(map.lookup(var.span.lo).is_some());
    }
    for param in &module.params {
        assert!(map.lookup(param.span.lo).is_some());
    }
}

fn id_of_var(expr: &Expr) -> sema::VarId {
    match &expr.kind {
        ExprKind::Var(id) => *id,
        _ => panic!("a variable: {expr:?}"),
    }
}

fn id_of_param(expr: &Expr) -> sema::ParamId {
    match &expr.kind {
        ExprKind::Param(id) => *id,
        _ => panic!("a parameter: {expr:?}"),
    }
}

#[test]
fn intrinsics_check_their_argument_counts_types_and_result_types() {
    use AnalogOperator::*;
    use MathFunction::*;
    let one = [
        ("ln", Ln),
        ("ln1p", Ln1p),
        ("log", Log),
        ("exp", Exp),
        ("expm1", Expm1),
        ("sqrt", Sqrt),
        ("abs", Abs),
        ("floor", Floor),
        ("ceil", Ceil),
        ("sin", Sin),
        ("cos", Cos),
        ("tan", Tan),
        ("asin", Asin),
        ("acos", Acos),
        ("atan", Atan),
        ("sinh", Sinh),
        ("cosh", Cosh),
        ("tanh", Tanh),
        ("asinh", Asinh),
        ("acosh", Acosh),
        ("atanh", Atanh),
    ];
    let mut body = String::new();
    let mut expected: Vec<(Function, usize, Type)> = Vec::new();
    for (name, function) in one {
        body.push_str(&format!("    x = {name}(2);\n"));
        let ty = if function == Abs {
            Type::Integer
        } else {
            Type::Real
        };
        expected.push((Function::Math(function), 1, ty));
    }
    for (name, function) in [
        ("min", Min),
        ("max", Max),
        ("pow", Pow),
        ("atan2", Atan2),
        ("hypot", Hypot),
    ] {
        body.push_str(&format!("    x = {name}(x, 1);\n"));
        expected.push((Function::Math(function), 2, Type::Real));
    }
    for (call, operator, count) in [
        ("ddt(x)", Ddt, 1),
        ("ddt(x, 1e-6)", Ddt, 2),
        ("idt(x, 0.0, 0, 1e-6)", Idt, 4),
        ("transition(x)", Transition, 1),
        ("last_crossing(x)", LastCrossing, 1),
        ("limexp(x)", Limexp, 1),
        ("idt(x)", Idt, 1),
        ("idt(x, 0.0)", Idt, 2),
        ("idt(x, 0.0, 1)", Idt, 3),
        ("absdelay(x, 1n)", AbsDelay, 2),
        ("absdelay(x, 1n, 2n)", AbsDelay, 3),
        ("transition(x, 1n)", Transition, 2),
        ("transition(x, 1n, 1n, 2n)", Transition, 4),
        ("transition(x, 1n, 1n, 2n, 3n)", Transition, 5),
        ("slew(x)", Slew, 1),
        ("slew(x, 1.0, 2.0)", Slew, 3),
        ("last_crossing(x, 1)", LastCrossing, 2),
        ("ddx(x, V(a))", Ddx, 2),
    ] {
        body.push_str(&format!("    x = {call};\n"));
        expected.push((Function::Operator(operator), count, Type::Real));
    }
    for call in ["$vt()", "$vt", "$vt(300)"] {
        body.push_str(&format!("    x = {call};\n"));
        expected.push((
            Function::Vt,
            if call == "$vt(300)" { 1 } else { 0 },
            Type::Real,
        ));
    }
    for call in ["$temperature", "$temperature()"] {
        body.push_str(&format!("    x = {call};\n"));
        expected.push((Function::Temperature, 0, Type::Real));
    }
    body.push_str("    i = $param_given(r);\n");
    expected.push((Function::ParamGiven(sema::ParamId(0)), 0, Type::Integer));

    let (out, _, analyzed) = lower("intrinsics.va", &framed(&body));
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
    let module = model(&analyzed);
    let found = assignments(module);
    assert_eq!(found.len(), expected.len());
    for ((_, value), (function, count, ty)) in found.iter().zip(&expected) {
        let (function, count, ty) = (*function, *count, *ty);
        let value = unconverted(value);
        assert_eq!((value.ty, function), (ty, function), "{value:?}");
        let (called, args) = call(value);
        assert_eq!((called, args.len()), (function, count), "{value:?}");
        // Every argument is real, an integer one converted, except the
        // direction of last_crossing, which stays an integer, and the
        // branch access ddx differentiates with respect to.
        for arg in args {
            match function {
                Function::Operator(LastCrossing) if arg.ty == Type::Integer => {}
                Function::Operator(Ddx) if matches!(arg.kind, ExprKind::Probe(_)) => {}
                Function::Math(Abs) => assert_eq!(arg.ty, Type::Integer, "{value:?}"),
                _ => assert_eq!(arg.ty, Type::Real, "{value:?}"),
            }
        }
    }
    // The first call, ln(2), takes its integer converted.
    let (_, first) = found[0];
    assert!(matches!(
        &call(unconverted(first)).1[0].kind,
        ExprKind::Convert { to: Type::Real, .. }
    ));
    // $vt() and $vt are the same call, without an argument.
    assert_eq!(call(unconverted(found[expected.len() - 6].1)).1.len(), 0);
    assert_eq!(call(unconverted(found[expected.len() - 5].1)).1.len(), 0);
    assert_eq!(call(unconverted(found[expected.len() - 4].1)).1.len(), 1);
    // The parameter of $param_given is resolved.
    assert_eq!(
        call(unconverted(found[expected.len() - 1].1)).0,
        Function::ParamGiven(module.param("r").expect("r"))
    );
}

#[test]
fn an_invalid_intrinsic_call_is_reported_where_it_is_written() {
    let cases: [(&str, Kind, &str); 23] = [
        ("x = ddt();", Kind::InvalidCall, "ddt()"),
        ("x = ddt(x, x, x);", Kind::InvalidCall, "ddt(x, x, x)"),
        ("x = ln(x, x);", Kind::InvalidCall, "ln(x, x)"),
        ("x = min(x);", Kind::InvalidCall, "min(x)"),
        (
            "x = idt(x, 0.0, 1, 1, 1);",
            Kind::InvalidCall,
            "idt(x, 0.0, 1, 1, 1)",
        ),
        ("x = transition();", Kind::InvalidCall, "transition()"),
        (
            "x = slew(x, 1.0, 2.0, 3.0);",
            Kind::InvalidCall,
            "slew(x, 1.0, 2.0, 3.0)",
        ),
        ("x = last_crossing(x, 1.0);", Kind::TypeMismatch, "1.0)"),
        ("x = ddx(x, r);", Kind::TypeMismatch, "r)"),
        ("x = foo(x);", Kind::InvalidCall, "foo(x)"),
        ("x = x(1);", Kind::InvalidCall, "x(1)"),
        ("x = r(1);", Kind::InvalidCall, "r(1)"),
        ("x = a(1);", Kind::InvalidCall, "a(1)"),
        ("x = $vt(1.0, 2.0);", Kind::InvalidCall, "$vt(1.0, 2.0)"),
        ("x = $vt(\"temp\");", Kind::TypeMismatch, "\"temp\""),
        ("i = $param_given();", Kind::InvalidCall, "$param_given()"),
        (
            "i = $param_given(r, r);",
            Kind::InvalidCall,
            "$param_given(r, r)",
        ),
        ("i = $param_given(x);", Kind::Undeclared, "x);"),
        ("i = $param_given(1);", Kind::TypeMismatch, "1)"),
        ("x = $param_given;", Kind::InvalidCall, "$param_given"),
        (
            "x = $temperature(1.0);",
            Kind::InvalidCall,
            "$temperature(1.0)",
        ),
        ("x = ln(\"s\");", Kind::TypeMismatch, "\"s\""),
        ("x = sqrt();", Kind::InvalidCall, "sqrt()"),
    ];
    for (body, kind, needle) in cases {
        let text = framed(&format!("    {body}\n"));
        let (found, at, message) = one_diagnostic(&text);
        assert_eq!(found, kind, "{body:?}: {message}");
        assert_eq!(at, place(&text, needle), "{body:?}: {message}");
    }
    // The messages say what the function takes.
    for (body, message) in [
        (
            "x = ddt();",
            "`ddt` takes from 1 to 2 arguments, found 0",
        ),
        (
            "x = ddt(x, x, x);",
            "`ddt` takes from 1 to 2 arguments, found 3",
        ),
        (
            "x = min(x);",
            "`min` takes 2 arguments, found 1",
        ),
        (
            "x = transition();",
            "`transition` takes from 1 to 5 arguments, found 0",
        ),
        (
            "x = last_crossing(x, 1.0);",
            "argument 2 of `last_crossing` shall be an integer, found a real",
        ),
        (
            "x = ddx(x, r);",
            "argument 2 of `ddx` shall be an access function applied to a branch, as in `V(a)` or `I(ab)`",
        ),
        (
            "x = foo(x);",
            "`foo` is not a function of the language: the analog block calls an access function, a mathematical function, an analog operator, a system function or an analog function of the module",
        ),
        (
            "x = r(1);",
            "`r` is a parameter: the analog block calls an access function, a mathematical function, an analog operator, a system function or an analog function of the module",
        ),
        (
            "i = $param_given(x);",
            "`x` is not a parameter",
        ),
    ] {
        let text = framed(&format!("    {body}\n"));
        assert_eq!(one_diagnostic(&text).2, message, "{body:?}");
    }
}

#[test]
fn parameters_keep_their_types_ranges_and_evaluated_defaults() {
    let (out, _, analyzed) = lower(
        "parameters.va",
        concat!(
            "`include \"disciplines.vams\"\n",
            "module parameters(a);\n",
            "  inout a;\n",
            "  electrical a;\n",
            "  parameter real zero = 0 from [0:inf);\n",
            "  parameter real one = 1 exclude 0;\n",
            "  parameter real five = 5 exclude (10:20);\n",
            "  parameter integer two = 2 from [1:3] from (0:inf);\n",
            "  parameter real derived = two * 1.5 + sqrt(2) from (0:inf) exclude 2 exclude [5:6];\n",
            "  parameter real negative = -derived from (-inf:0);\n",
            "  parameter real many = 1 exclude 2 exclude 3;\n",
            "  analog V(a) <+ zero + one + five + two + derived + negative + many;\n",
            "endmodule\n",
        ),
    );
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
    let module = model(&analyzed);
    let named: Vec<(&str, Type)> = module
        .params
        .iter()
        .map(|param| (param.name.name.as_str(), param.ty))
        .collect();
    assert_eq!(
        named,
        [
            ("zero", Type::Real),
            ("one", Type::Real),
            ("five", Type::Real),
            ("two", Type::Integer),
            ("derived", Type::Real),
            ("negative", Type::Real),
            ("many", Type::Real),
        ]
    );
    assert_eq!(
        param_value(module, "zero"),
        (Type::Real, Some(Number::Real(0.0)))
    );
    assert_eq!(
        param_value(module, "one"),
        (Type::Real, Some(Number::Real(1.0)))
    );
    assert_eq!(
        param_value(module, "five"),
        (Type::Real, Some(Number::Real(5.0)))
    );
    assert_eq!(
        param_value(module, "two"),
        (Type::Integer, Some(Number::Int(2)))
    );
    assert_eq!(
        param_value(module, "derived"),
        (Type::Real, Some(Number::Real(3.0 + 2.0f64.sqrt())))
    );
    assert_eq!(
        param_value(module, "negative"),
        (Type::Real, Some(Number::Real(-(3.0 + 2.0f64.sqrt()))))
    );
    assert_eq!(
        param_value(module, "many"),
        (Type::Real, Some(Number::Real(1.0)))
    );
    // The defaults are typed and converted: an integer default is a real
    // in the HIR of a real parameter, and the integer parameter's default
    // stays an integer.
    assert!(
        matches!(&module[module.param("zero").expect("zero")].default.kind, ExprKind::Convert { to: Type::Real, operand } if matches!(&operand.kind, ExprKind::Const(Number::Int(0))))
    );
    assert_eq!(
        module[module.param("two").expect("two")].default.kind,
        ExprKind::Const(Number::Int(2))
    );
    // A default may name the parameters declared before it.
    let derived = &module[module.param("derived").expect("derived")];
    assert_eq!(binary(&derived.default).op, sema::BinaryOp::Add);
    assert_eq!(reads_parameter(module, binary(&derived.default).rhs), None);
    assert_eq!(
        call(binary(&derived.default).rhs).0,
        Function::Math(MathFunction::Sqrt)
    );
    // The ranges and exclusions are kept, with their inclusiveness and
    // their typed bounds.
    let zero = &module[module.param("zero").expect("zero")];
    let [ValueRange::From(range)] = &zero.ranges[..] else {
        panic!("one range: {:?}", zero.ranges)
    };
    assert_eq!((range.lo.inclusive, range.hi.inclusive), (true, false));
    assert_eq!(
        (&unconverted(&range.lo.value).kind, &range.hi.value.kind),
        (
            &ExprKind::Const(Number::Int(0)),
            &ExprKind::Const(Number::Real(f64::INFINITY))
        )
    );
    assert_eq!(out.source_map().snippet(range.span), Some("[0:inf)"));
    let five = &module[module.param("five").expect("five")];
    let [ValueRange::Exclude(Exclusion::Range(range))] = &five.ranges[..] else {
        panic!("one exclusion: {:?}", five.ranges)
    };
    assert_eq!((range.lo.inclusive, range.hi.inclusive), (false, false));
    assert_eq!(
        (&range.lo.value.kind, &range.hi.value.kind),
        (
            &ExprKind::Const(Number::Int(10)),
            &ExprKind::Const(Number::Int(20))
        )
    );
    let two = &module[module.param("two").expect("two")];
    assert_eq!(two.ranges.len(), 2);
    assert!(
        matches!(&two.ranges[1], ValueRange::From(Range { lo, hi, .. }) if !lo.inclusive && !hi.inclusive)
    );
    let derived = &module[module.param("derived").expect("derived")];
    let [ValueRange::From(_), ValueRange::Exclude(Exclusion::Value(first)), ValueRange::Exclude(Exclusion::Range(closed))] =
        &derived.ranges[..]
    else {
        panic!("three ranges: {:?}", derived.ranges)
    };
    assert_eq!(first.kind, ExprKind::Const(Number::Int(2)));
    assert_eq!((closed.lo.inclusive, closed.hi.inclusive), (true, true));
    // The negative default lies in a range that opens at -inf.
    let negative = &module[module.param("negative").expect("negative")];
    let [ValueRange::From(range)] = &negative.ranges[..] else {
        panic!("one range: {:?}", negative.ranges)
    };
    let ExprKind::Unary { op, operand } = &unconverted(&range.lo.value).kind else {
        panic!("-inf: {:?}", range.lo.value)
    };
    assert_eq!(
        (*op, &operand.kind),
        (
            sema::UnaryOp::Minus,
            &ExprKind::Const(Number::Real(f64::INFINITY))
        )
    );
}

#[test]
fn a_default_outside_its_range_or_in_an_exclusion_is_reported_at_the_range() {
    let cases: [(&str, Kind, &str, &str); 7] = [
        (
            "parameter real q = 0 from (0:inf);\n",
            Kind::OutOfRange,
            "(0:inf)",
            "the default 0 of `q` lies outside its range (0:inf)",
        ),
        (
            "parameter real q = 1 from [0:1);\n",
            Kind::OutOfRange,
            "[0:1)",
            "the default 1 of `q` lies outside its range [0:1)",
        ),
        (
            "parameter real q = 0 from (0:1];\n",
            Kind::OutOfRange,
            "(0:1]",
            "the default 0 of `q` lies outside its range (0:1]",
        ),
        (
            "parameter real q = 0 exclude 0;\n",
            Kind::OutOfRange,
            "0;",
            "the default 0 of `q` is a value it excludes",
        ),
        (
            "parameter real q = 15 exclude (10:20);\n",
            Kind::OutOfRange,
            "(10:20)",
            "the default 15 of `q` lies in a range it excludes (10:20)",
        ),
        (
            "parameter real q = 10 exclude [10:20];\n",
            Kind::OutOfRange,
            "[10:20]",
            "the default 10 of `q` lies in a range it excludes [10:20]",
        ),
        (
            "parameter integer q = 4 from [1:3];\n",
            Kind::OutOfRange,
            "[1:3]",
            "the default 4 of `q` lies outside its range [1:3]",
        ),
    ];
    for (declaration, kind, needle, message) in cases {
        let text = with_parameters(&format!("  {declaration}"));
        let (found, at, found_message) = one_diagnostic(&text);
        assert_eq!(
            (found, found_message.as_str()),
            (kind, message),
            "{declaration}"
        );
        assert_eq!(at, place(&text, needle), "{declaration}");
    }
    // The endpoints a range or an exclusion leaves out are allowed.
    for declaration in [
        "parameter real q = 0 from [0:inf);\n",
        "parameter real q = 1 from [0:1];\n",
        "parameter real q = 10 exclude (10:20);\n",
        "parameter real q = 20 exclude (10:20);\n",
        "parameter integer q = 1 from [1:3] from (0:inf);\n",
    ] {
        let (out, _, analyzed) = lower("m.va", &with_parameters(&format!("  {declaration}")));
        assert!(
            !analyzed.has_errors(),
            "{declaration}: {}",
            analyzed.render(&out)
        );
    }
}

#[test]
fn malformed_defaults_and_bounds_are_reported() {
    // A lower bound above the upper one, a bound that is not constant, a
    // default that is not constant, and a default of the wrong type.
    for (declaration, kind, needle, message) in [
        (
            "parameter real q = 1 from [1:0];\n",
            Kind::InvalidParameter,
            "[1:0]",
            "the lower bound of the range of `q` is not below its upper bound",
        ),
        (
            "real w;\n  parameter real q = 1 from [w:inf);\n",
            Kind::InvalidParameter,
            "w:inf)",
            "the lower bound of the range of `q` is not a constant expression",
        ),
        (
            "real vw, other;\n  parameter real q = vw;\n",
            Kind::InvalidParameter,
            "vw;",
            "the default of the parameter `q` is not a constant expression",
        ),
        (
            "parameter real q = $vt;\n",
            Kind::InvalidParameter,
            "$vt",
            "the default of the parameter `q` is not a constant expression",
        ),
        (
            "parameter real q = ddt(1);\n",
            Kind::InvalidParameter,
            "ddt(1)",
            "the default of the parameter `q` is not a constant expression",
        ),
        (
            "parameter real q = \"s\";\n",
            Kind::TypeMismatch,
            "\"s\"",
            "a string is not an operand of an analog expression",
        ),
    ] {
        let text = with_parameters(&format!("  {declaration}"));
        let (found, at, found_message) = one_diagnostic(&text);
        assert_eq!(
            (found, found_message.as_str()),
            (kind, message),
            "{declaration}"
        );
        assert_eq!(at, place(&text, needle), "{declaration}");
    }
    // An excluded value that is not constant.
    let text = with_parameters("  real vw, other;\n  parameter real q = 1 exclude vw;\n");
    let (found, at, message) = one_diagnostic(&text);
    assert_eq!(
        (found, message.as_str()),
        (
            Kind::InvalidParameter,
            "the value `q` excludes is not a constant expression"
        )
    );
    let (line, column) = place(&text, "e vw;");
    assert_eq!(at, (line, column + 2));
    // A bound or a default that names nothing declared before it is
    // reported there alone: nothing further is reported of it.
    for (declaration, expected) in [
        (
            "parameter real q = 1 from [x:inf);\n",
            [Kind::Undeclared].as_slice(),
        ),
        (
            "parameter real q = q0 + 1;\n  parameter real q0 = 1.0;\n",
            [Kind::Undeclared].as_slice(),
        ),
        ("parameter real q = q;\n", [Kind::Undeclared].as_slice()),
        (
            "parameter real q = V(a);\n",
            [Kind::InvalidParameter].as_slice(),
        ),
        ("parameter real q = a;\n", [Kind::TypeMismatch].as_slice()),
    ] {
        let (out, parsed, analyzed) = lower("m.va", &with_parameters(&format!("  {declaration}")));
        assert!(!parsed.has_errors(), "{declaration}");
        assert_eq!(
            kinds(&analyzed),
            expected,
            "{declaration}: {}",
            analyzed.render(&out)
        );
    }
}

#[test]
fn the_range_diagnostics_of_a_parameter_are_bounded_as_they_are_found() {
    // One parameter: a range it excludes whose two bounds are evaluated
    // outside their domain, 130 exclusions of its default, and two `from`
    // ranges that miss it. Every failure is reported where it stands, and
    // the one about the `from` ranges last, whatever the limit.
    let exclusion = "exclude 5 ";
    let text = with_parameters(&format!(
        "  parameter real q = 5 exclude [ln(-1):ln(-2)] {}from [0:1] from [2:3];\n",
        exclusion.repeat(130)
    ));
    let out = preprocess_source("m.va", &text, &SourceOptions::default()).expect("no include");
    let parsed = syntax::parse(&out, &syntax::Options::default());
    assert!(!parsed.has_errors(), "{}", parsed.render(&out));
    let outside = "a constant function or power is evaluated outside its domain";
    let (line, first) = place(&text, exclusion);
    let mut expected = vec![
        (
            Kind::InvalidParameter,
            place(&text, "ln(-1)"),
            outside.to_owned(),
        ),
        (
            Kind::InvalidParameter,
            place(&text, "ln(-2)"),
            outside.to_owned(),
        ),
    ];
    for at in 0..130 {
        expected.push((
            Kind::OutOfRange,
            (line, first + "exclude ".len() + at * exclusion.len()),
            "the default 5 of `q` is a value it excludes".to_owned(),
        ));
    }
    expected.push((
        Kind::OutOfRange,
        place(&text, "[0:1]"),
        "the default 5 of `q` lies outside its range [0:1] and [2:3]".to_owned(),
    ));
    let total = expected.len();
    assert_eq!(total, 133);
    for max_diagnostics in [0, 1, 3, 100, 133, 200] {
        let analyzed = sema::analyze(parsed.items(), &sema::Options { max_diagnostics });
        let recorded = max_diagnostics.min(total);
        let found: Vec<_> = analyzed
            .diagnostics()
            .iter()
            .map(|diagnostic| {
                let (.., line, column) = anchored(&out, diagnostic);
                (diagnostic.kind, (line, column), diagnostic.message.clone())
            })
            .collect();
        assert_eq!(
            (found.len(), analyzed.diagnostics().suppressed()),
            (recorded, total - recorded),
            "limit {max_diagnostics}"
        );
        assert_eq!(found, expected[..recorded], "limit {max_diagnostics}");
        assert!(analyzed.has_errors(), "limit {max_diagnostics}");
    }
}

/// The one-based line and column of the place `offset` characters after the
/// first `needle` in `text`, which lies on the same line.
fn place_after(text: &str, needle: &str, offset: usize) -> (usize, usize) {
    let (line, column) = place(text, needle);
    (line, column + offset)
}

/// The diagnostics of a pass with where each is anchored.
fn anchors<'a>(out: &'a Preprocessed, analyzed: &'a Analyzed) -> Vec<(Kind, usize, usize)> {
    analyzed
        .diagnostics()
        .iter()
        .map(|diagnostic| {
            let (.., line, column) = anchored(out, diagnostic);
            (diagnostic.kind, line, column)
        })
        .collect()
}

#[test]
fn what_cannot_be_resolved_or_typed_is_reported_at_its_file_line_and_column() {
    let text = concat!(
        "`include \"disciplines.vams\"\n",
        "module wrong(a, b);\n",
        "  inout a, b;\n",
        "  electrical a, b;\n",
        "  parameter real r = 1k;\n",
        "  real x;\n",
        "  analog begin\n",
        "    x = V(a, zz);\n",
        "    I(nobranch) <+ 1.0;\n",
        "    y = 1.0;\n",
        "    Temp(a, b) <+ 1.0;\n",
        "    r = 2.0;\n",
        "    x = x & 1.5;\n",
        "    x = ddt();\n",
        "    I(a, b) <+ x;\n",
        "  end\n",
        "endmodule\n",
    );
    let (out, _, analyzed) = lower("wrong.va", text);
    assert_eq!(
        anchors(&out, &analyzed),
        [
            (Kind::Undeclared, 8, 14),
            (Kind::Undeclared, 9, 7),
            (Kind::Undeclared, 10, 5),
            (Kind::DisciplineMismatch, 11, 5),
            (Kind::InvalidAssignment, 12, 5),
            (Kind::TypeMismatch, 13, 9),
            (Kind::InvalidCall, 14, 9),
        ]
    );
    // Each is anchored at the offending name, operand or call.
    let map = out.source_map();
    let snippets: Vec<&str> = analyzed
        .diagnostics()
        .iter()
        .map(|diagnostic| {
            map.snippet(diagnostic.span.expect("a span"))
                .expect("in one file")
        })
        .collect();
    assert_eq!(
        snippets,
        ["zz", "nobranch", "y", "Temp(a, b)", "r", "x", "ddt()"]
    );
    // The same places, counted from the text: the operands of `&` shall be
    // integers, and the first real one is reported.
    for (needle, at) in [
        ("zz", (8, 14)),
        ("nobranch", (9, 7)),
        ("y = 1.0", (10, 5)),
        ("Temp(", (11, 5)),
        ("r = 2.0", (12, 5)),
        ("x & 1.5", (13, 9)),
        ("ddt()", (14, 9)),
    ] {
        assert_eq!(place(text, needle), at, "{needle}");
    }
    // The render names the file, the line and the column of each.
    let rendered = analyzed.render(&out);
    assert_eq!(rendered.lines().count(), 7, "{rendered}");
    assert!(
        rendered.lines().all(|line| line.starts_with("wrong.va:")),
        "{rendered}"
    );
    assert!(
        rendered.starts_with("wrong.va:8:14: error: `zz` is not a declared net or port\n"),
        "{rendered}"
    );
    for line in [
        "wrong.va:9:7: error: `nobranch` is neither a declared branch nor a net\n",
        "wrong.va:10:5: error: `y` is not a declared variable\n",
        "wrong.va:11:5: error: `Temp` is the access function of nature `Temperature`, which the discipline `electrical` of the branch binds to neither its potential nor its flow\n",
        "wrong.va:12:5: error: `r` is a parameter and cannot be assigned to: only a variable can\n",
        "wrong.va:13:9: error: the operands of `&` shall be integers, found a real\n",
        "wrong.va:14:9: error: `ddt` takes from 1 to 2 arguments, found 0\n",
    ] {
        assert!(rendered.contains(line), "{rendered}");
    }
    // What did lower is in the HIR; each statement that did not is a hole.
    let module = model(&analyzed);
    let statements = all_statements(module);
    assert_eq!(statements.len(), 9);
    let holes = statements
        .iter()
        .filter(|statement| matches!(statement.kind, StmtKind::Invalid))
        .count();
    assert_eq!(holes, 4, "{statements:?}");
    assert_eq!(assignments(module).len(), 3);
    let [(target, value)] = &contributions(module)[..] else {
        panic!("one contribution")
    };
    assert_eq!(
        (
            reads_variable(module, value).map(|_| ()),
            map.snippet(statements[8].span),
        ),
        (Some(()), Some("I(a, b) <+ x;"))
    );
    let _ = target;
}

#[test]
fn a_parsed_construct_outside_the_supported_subset_is_reported_with_its_span() {
    // Analog operators the stage does not type: filters over arrays of
    // coefficients, and the generic `potential` and `flow`. The noise
    // functions are lowered from contributions, and reported elsewhere
    // (`a_noise_function_outside_a_contribution_to_a_flow`).
    for (body, needle) in [
        ("x = laplace_nd(x, r, r);", "laplace_nd(x, r, r)"),
        ("x = zi_np(x, r, r);", "zi_np(x, r, r)"),
        ("x = analysis(\"ac\");", "analysis(\"ac\")"),
        ("x = potential(a);", "potential(a)"),
        ("x = flow(a);", "flow(a)"),
        ("x = idtmod(x, 0.0, 1.0);", "idtmod(x, 0.0, 1.0)"),
    ] {
        let text = framed(&format!("    {body}\n"));
        let (kind, at, message) = one_diagnostic(&text);
        assert_eq!(kind, Kind::Unsupported, "{body}: {message}");
        assert_eq!(at, place(&text, needle), "{body}: {message}");
        assert!(
            message.starts_with("the semantic stage does not lower a call of"),
            "{message}"
        );
    }
    let text = framed("    x = laplace_nd(x, r, r);\n");
    let (out, _, analyzed) = lower("m.va", &text);
    let [diagnostic] = analyzed.diagnostics().iter().collect::<Vec<_>>()[..] else {
        panic!("one diagnostic")
    };
    assert_eq!(
        out.source_map().snippet(diagnostic.span.expect("a span")),
        Some("laplace_nd(x, r, r)")
    );
    // The statement stays, with its value left out.
    let module = model(&analyzed);
    let [(_, value)] = &assignments(module)[..] else {
        panic!("one assignment")
    };
    assert!(value.is_invalid());
    assert_eq!(value.span, diagnostic.span.expect("a span"));

    // An initial value in the declaration of a net is parsed and not
    // lowered: the message says why.
    let text = concat!(
        "`include \"disciplines.vams\"\n",
        "module m(a);\n",
        "  inout a;\n",
        "  electrical a;\n",
        "  electrical c = 0;\n",
        "  analog V(a) <+ 0;\n",
        "endmodule\n",
    );
    let (kind, at, found) = one_diagnostic(text);
    assert_eq!(kind, Kind::Unsupported);
    assert_eq!(at, place(text, "0"));
    assert_eq!(
        found,
        "the semantic stage does not lower an initial value in the declaration of a net: the interface gives an unknown no starting value, so the solver would never read it"
    );

    // A statement the parser does not read reaches the stage as it is: the
    // stage stands it, reports it again with its span, and leaves a hole.
    let text = framed("    forever begin x = 1.0; end\n");
    let (out, parsed, analyzed) = lower_any("m.va", &text);
    assert!(parsed.has_errors());
    assert!(parsed
        .diagnostics()
        .iter()
        .all(|diagnostic| diagnostic.kind == Kind::Unsupported));
    assert_eq!(anchors(&out, &analyzed), [(Kind::Unsupported, 9, 5)]);
    assert_eq!(
        out.source_map().snippet(
            analyzed
                .diagnostics()
                .iter()
                .next()
                .expect("one")
                .span
                .expect("a span")
        ),
        Some("forever begin x = 1.0; end")
    );
    let module = model(&analyzed);
    let found = all_statements(module);
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(matches!(&found[0].kind, StmtKind::Block(_)));
    assert!(matches!(found[1].kind, StmtKind::Invalid));
}

#[test]
fn an_analog_initial_block_takes_no_contribution_and_no_access() {
    let text = concat!(
        "`include \"disciplines.vams\"\n",
        "module m(a);\n",
        "  inout a;\n",
        "  electrical a;\n",
        "  real x;\n",
        "  analog initial begin\n",
        "    x = 0.0;\n",
        "    I(a) <+ 1.0;\n",
        "    x = V(a);\n",
        "  end\n",
        "  analog V(a) <+ x;\n",
        "  analog V(a) <+ 1.0;\n",
        "endmodule\n",
    );
    let (out, _, analyzed) = lower("m.va", text);
    assert_eq!(
        anchors(&out, &analyzed),
        [(Kind::InvalidContext, 8, 5), (Kind::InvalidContext, 9, 9),]
    );
    let rendered = analyzed.render(&out);
    for line in [
        "m.va:8:5: error: a contribution shall not stand in an `analog initial` block\n",
        "m.va:9:9: error: an access function shall not be used in an `analog initial` block\n",
    ] {
        assert!(rendered.contains(line), "{rendered}");
    }
    // The initial block keeps its assignment and holes where the others
    // stood; both analog blocks are kept, in the order they are written.
    let module = model(&analyzed);
    assert_eq!(module.analog.len(), 3);
    assert_eq!(module.analog().count(), 2);
    let initial = module.analog_initial().next().expect("an initial block");
    assert!(initial.initial);
    let StmtKind::Block(statements) = &initial.statement.kind else {
        panic!("a block: {:?}", initial.statement)
    };
    assert_eq!(statements.len(), 3);
    assert!(matches!(&statements[0].kind, StmtKind::Assignment { .. }));
    assert!(matches!(statements[1].kind, StmtKind::Invalid));
    assert!(
        matches!(&statements[2].kind, StmtKind::Assignment { value, .. } if value.is_invalid())
    );
    // The access in the initial block made no branch; the analog block's did.
    assert_eq!(module.branches.len(), 1);
    let analog = module.analog().next().expect("an analog block");
    assert!(!analog.initial);
    assert_eq!(
        out.source_map().snippet(analog.span),
        Some("analog V(a) <+ x;")
    );
}

/// The initial value of the variable `name` of `module`.
fn declared<'a>(module: &'a Module, name: &str) -> &'a Expr {
    module
        .vars
        .iter()
        .find(|var| var.name.name == name)
        .expect(name)
        .initial
        .as_ref()
        .unwrap_or_else(|| panic!("{name} keeps its initial value"))
}

/// Where a span starts: its one-based line and column.
fn starts(out: &Preprocessed, span: sema::Span) -> (usize, usize) {
    let map = out.source_map();
    let loc = map.lookup(span.lo).expect("the span starts in a file");
    (loc.line, loc.column)
}

#[test]
fn a_variable_declared_with_a_value_keeps_it_typed_and_converted() {
    // The value is typed as an assignment to the variable converts it
    // (5.7): an integer becomes a real, and a real rounds to an integer,
    // ties away from zero; a parameter expression stays over the parameter,
    // and what an assignment of an `analog initial` block may read may be
    // read here too. A variable declared without one keeps none.
    let text = concat!(
        "`include \"disciplines.vams\"\n",
        "module m(a);\n",
        "  inout a;\n",
        "  electrical a;\n",
        "  parameter real p = 2.0;\n",
        "  real g = p * 2.0 + 1.0;\n",
        "  real whole = 3;\n",
        "  integer rounded = 2.5, negative = -2.5, from_real = 7.0;\n",
        "  real thermal = $vt;\n",
        "  real bare, later;\n",
        "  analog V(a) <+ g + whole + rounded + negative + from_real + thermal + bare + later;\n",
        "endmodule\n",
    );
    let (out, _, analyzed) = lower("declared.va", text);
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
    let module = model(&analyzed);
    assert_eq!(module.vars.len(), 8);
    let (names, types): (Vec<&str>, Vec<Type>) = module
        .vars
        .iter()
        .map(|var| (var.name.name.as_str(), var.ty))
        .unzip();
    assert_eq!(
        names,
        [
            "g",
            "whole",
            "rounded",
            "negative",
            "from_real",
            "thermal",
            "bare",
            "later"
        ]
    );
    assert_eq!(
        types,
        [
            Type::Real,
            Type::Real,
            Type::Integer,
            Type::Integer,
            Type::Integer,
            Type::Real,
            Type::Real,
            Type::Real,
        ]
    );

    // The span is the value alone, where it is written.
    let g = declared(module, "g");
    assert_eq!(g.ty, Type::Real);
    assert_eq!(starts(&out, g.span), place(text, "p * 2.0"));
    let sum = binary(g);
    assert_eq!(sum.op, sema::BinaryOp::Add);
    assert_eq!(
        (
            binary(sum.lhs).op,
            reads_parameter(module, binary(sum.lhs).lhs)
        ),
        (sema::BinaryOp::Mul, Some("p"))
    );
    assert!(matches!(sum.rhs.kind, ExprKind::Const(Number::Real(1.0))));

    // An integer value for a real, and a real for an integer: each through
    // a conversion the stage inserted, of the type of the variable.
    let whole = declared(module, "whole");
    assert_eq!(whole.ty, Type::Real);
    let ExprKind::Convert { to, operand } = &whole.kind else {
        panic!("a conversion: {whole:?}")
    };
    assert_eq!(*to, Type::Real);
    assert!(matches!(
        unconverted(operand).kind,
        ExprKind::Const(Number::Int(3))
    ));
    for (name, value) in [("rounded", 2.5), ("from_real", 7.0)] {
        let initial = declared(module, name);
        assert_eq!(initial.ty, Type::Integer, "{name}");
        let ExprKind::Convert { to, operand } = &initial.kind else {
            panic!("a conversion: {initial:?}")
        };
        assert_eq!(*to, Type::Integer, "{name}");
        let ExprKind::Const(Number::Real(found)) = unconverted(operand).kind else {
            panic!("a real: {operand:?}")
        };
        assert_eq!(found, value, "{name}");
    }
    // The rounding is the conversion's, not the stage's: `-2.5` stays the
    // negation of a real under it, and the span covers the minus.
    let negative = declared(module, "negative");
    let ExprKind::Convert { operand, .. } = &negative.kind else {
        panic!("a conversion: {negative:?}")
    };
    assert!(matches!(
        &operand.kind,
        ExprKind::Unary { op: sema::UnaryOp::Minus, operand }
            if matches!(operand.kind, ExprKind::Const(Number::Real(2.5)))
    ));
    assert_eq!(starts(&out, negative.span), place(text, "-2.5"));

    // The thermal voltage, which an instance computes from its temperature
    // when it is set up, as in an `analog initial` block.
    let (function, args) = call(declared(module, "thermal"));
    assert_eq!((function, args.len()), (Function::Vt, 0));
    for bare in ["bare", "later"] {
        assert!(
            module
                .vars
                .iter()
                .find(|var| var.name.name == bare)
                .expect(bare)
                .initial
                .is_none(),
            "{bare}"
        );
    }
}

#[test]
fn an_initial_value_that_reads_what_only_the_solution_or_an_assignment_gives_is_reported() {
    // No access function, no analog operator and no variable stands in the
    // initial value of a declaration: each is reported where it stands and
    // the variable keeps no initial value. The value cannot name the
    // variable it belongs to, as a parameter default cannot.
    for (declaration, needle, kind, message) in [
        (
            "real x = V(a);",
            "V(a)",
            Kind::InvalidContext,
            "an access function shall not be used in the initial value of a variable declaration",
        ),
        (
            "real x = I(a);",
            "I(a)",
            Kind::InvalidContext,
            "an access function shall not be used in the initial value of a variable declaration",
        ),
        (
            "real x = 1.0 + ddt(2.0);",
            "ddt(2.0)",
            Kind::InvalidContext,
            "the analog operator `ddt` shall not be used in the initial value of a variable declaration",
        ),
        (
            "real x = transition(2.0);",
            "transition(2.0)",
            Kind::InvalidContext,
            "the analog operator `transition` shall not be used in the initial value of a variable declaration",
        ),
        (
            "real x = x;",
            "x;",
            Kind::Undeclared,
            "`x` is not a declared parameter or variable",
        ),
    ] {
        let text = format!(
            concat!(
                "`include \"disciplines.vams\"\n",
                "module m(a);\n",
                "  inout a;\n",
                "  electrical a;\n",
                "  {}\n",
                "  analog V(a) <+ x;\n",
                "endmodule\n",
            ),
            declaration
        );
        let (found, at, rendered) = one_diagnostic(&text);
        assert_eq!((found, rendered.as_str()), (kind, message), "{declaration}");
        // The position is the access, the operator or the name alone.
        assert_eq!(at, place(&text, needle), "{declaration}");
        let (out, _, analyzed) = lower("m.va", &text);
        let module = model(&analyzed);
        let [var] = &module.vars[..] else {
            panic!("one variable: {}", analyzed.render(&out))
        };
        assert!(var.initial.is_none(), "{declaration}");
        // The access made no branch of the module.
        assert_eq!(module.branches.len(), 1, "{declaration}");
    }

    // A variable declared before is read in an assignment, and not in the
    // initial value of a declaration: `y` and `x` are reported at their
    // names, and the variables they would give a value keep none.
    let text = concat!(
        "`include \"disciplines.vams\"\n",
        "module m(a);\n",
        "  inout a;\n",
        "  electrical a;\n",
        "  real y = 1.0, x = y + 1.0, z = x;\n",
        "  analog V(a) <+ x + y + z;\n",
        "endmodule\n",
    );
    let (out, _, analyzed) = lower("m.va", text);
    assert_eq!(
        anchors(&out, &analyzed),
        [(Kind::InvalidContext, 5, 21), (Kind::InvalidContext, 5, 34),],
        "{}",
        analyzed.render(&out)
    );
    assert_eq!(
        analyzed.render(&out).lines().filter(|line| line.starts_with("m.va")).collect::<Vec<_>>(),
        [
            "m.va:5:21: error: `y` is a variable and shall not be read in the initial value of a variable declaration: the value is in place before any assignment runs, so it shall be a constant or parameter expression",
            "m.va:5:34: error: `x` is a variable and shall not be read in the initial value of a variable declaration: the value is in place before any assignment runs, so it shall be a constant or parameter expression",
        ]
    );
    let module = model(&analyzed);
    assert_eq!(
        module
            .vars
            .iter()
            .map(|var| var.initial.is_some())
            .collect::<Vec<_>>(),
        [true, false, false]
    );
}

#[test]
fn a_variable_of_a_named_block_keeps_its_declared_value() {
    // A named block declares a variable as the module does (5.3.2): its
    // value is kept with the depth of the block, and the module's
    // variables keep theirs.
    let text = concat!(
        "`include \"disciplines.vams\"\n",
        "module m(a);\n",
        "  inout a;\n",
        "  electrical a;\n",
        "  real g = 1.0;\n",
        "  analog begin : block\n",
        "    real t = 2.0;\n",
        "    I(a) <+ (g + t) * V(a);\n",
        "  end\n",
        "endmodule\n",
    );
    let (out, _, analyzed) = lower("m.va", text);
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
    let module = model(&analyzed);
    assert_eq!(
        module
            .vars
            .iter()
            .map(|var| (var.name.name.as_str(), var.depth))
            .collect::<Vec<_>>(),
        [("g", 0), ("t", 1)]
    );
    for name in ["g", "t"] {
        assert!(
            matches!(declared(module, name).kind, ExprKind::Const(_)),
            "{name}"
        );
    }
}

#[test]
fn natures_disciplines_and_access_functions_resolve() {
    let text = concat!(
        "nature Charge;\n",
        "  units = \"coul\"; abstol = 1e-14;\n",
        "  access = Q;\n",
        "  ddt_nature = Current;\n",
        "endnature\n",
        "nature Current;\n",
        "  units = \"A\"; abstol = 1e-12;\n",
        "  access = I;\n",
        "  idt_nature = Charge;\n",
        "endnature\n",
        "nature MyCurrent : Current;\n",
        "  abstol = 1e-9;\n",
        "endnature\n",
        "nature PortFlow : d.flow;\n",
        "endnature\n",
        "discipline d;\n",
        "  potential Charge;\n",
        "  flow Current;\n",
        "enddiscipline\n",
        "discipline signal_flow;\n",
        "  flow Current;\n",
        "  domain continuous;\n",
        "enddiscipline\n",
        "module m(a, b);\n",
        "  inout a, b;\n",
        "  d a, b;\n",
        "  real x;\n",
        "  analog begin\n",
        "    I(a, b) <+ Q(a, b);\n",
        "    x = I(b, a);\n",
        "  end\n",
        "endmodule\n",
    );
    let (out, _, analyzed) = lower("natures.va", text);
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
    let named: Vec<&str> = analyzed
        .natures()
        .iter()
        .map(|nature| nature.name.name.as_str())
        .collect();
    assert_eq!(named, ["Charge", "Current", "MyCurrent", "PortFlow"]);
    let (charge, current, mine, port_flow) = (
        analyzed.nature("Charge").expect("Charge"),
        analyzed.nature("Current").expect("Current"),
        analyzed.nature("MyCurrent").expect("MyCurrent"),
        analyzed.nature("PortFlow").expect("PortFlow"),
    );
    assert_eq!(
        (
            analyzed[charge].access.as_ref().map(|a| a.name.as_str()),
            analyzed[charge].ddt_nature,
            analyzed[charge].idt_nature,
            analyzed[charge].parent,
        ),
        (Some("Q"), Some(current), None, None)
    );
    assert_eq!(
        (
            analyzed[current].access.as_ref().map(|a| a.name.as_str()),
            analyzed[current].ddt_nature,
            analyzed[current].idt_nature,
        ),
        (Some("I"), None, Some(charge))
    );
    // A derived nature takes the attributes it does not declare.
    assert_eq!(
        (
            analyzed[mine].parent,
            analyzed[mine].access.as_ref().map(|a| a.name.as_str()),
            analyzed[mine].ddt_nature,
            analyzed[mine].idt_nature,
        ),
        (
            Some(sema::NatureParent::Nature(current)),
            Some("I"),
            None,
            Some(charge)
        )
    );
    // A nature may be derived from a side of a discipline.
    let d = analyzed.discipline("d").expect("d");
    assert_eq!(
        (
            analyzed[port_flow].parent,
            analyzed[port_flow].access.as_ref().map(|a| a.name.as_str()),
        ),
        (
            Some(sema::NatureParent::Discipline {
                discipline: d,
                side: Side::Flow,
            }),
            Some("I")
        )
    );
    assert_eq!(
        (analyzed[d].potential, analyzed[d].flow, analyzed[d].domain,),
        (Some(charge), Some(current), sema::Domain::Continuous)
    );
    let signal_flow = analyzed.discipline("signal_flow").expect("signal_flow");
    assert_eq!(
        (
            analyzed[signal_flow].potential,
            analyzed[signal_flow].flow,
            analyzed[signal_flow].domain
        ),
        (None, Some(current), sema::Domain::Continuous)
    );
    // The attributes as written stay for the stages after this one.
    assert_eq!(analyzed[mine].attributes.len(), 1);
    assert_eq!(analyzed[mine].attributes[0].name.name, "abstol");
    assert_eq!(analyzed[d].items.len(), 2);
    // Three natures share the access function I; the one the branch's
    // discipline binds is the one accessed, whichever way round it is
    // written.
    let module = model(&analyzed);
    let [(to_current, contributed), ..] = &contributions(module)[..] else {
        panic!("one contribution")
    };
    let [potential, read] = &probes(module)[..] else {
        panic!("two accesses")
    };
    // The contribution adds the charge between the terminals to the branch.
    assert_eq!(
        (
            probe(contributed).nature,
            probe(contributed).side,
            probe(contributed).orientation,
            potential.span,
        ),
        (
            charge,
            Side::Potential,
            Orientation::Forward,
            contributed.span
        )
    );
    for probe in [to_current, read] {
        assert_eq!(
            (probe.nature, probe.side),
            (current, Side::Flow),
            "{probe:?}"
        );
    }
    assert_eq!(
        (to_current.orientation, read.orientation),
        (Orientation::Forward, Orientation::Reverse)
    );
    assert_eq!(to_current.branch, read.branch);
    assert_eq!(module.branches.len(), 1);
}

#[test]
fn what_is_wrong_with_a_nature_or_a_discipline_is_reported_at_its_name() {
    let text = concat!(
        "nature A;\n",
        "  access = A1; units = \"a\"; abstol = 1;\n",
        "endnature\n",
        "nature A;\n",
        "  access = A2;\n",
        "endnature\n",
        "discipline e;\n",
        "  potential Nothere;\n",
        "enddiscipline\n",
        "nature C : Nothere;\n",
        "  access = C1;\n",
        "endnature\n",
        "nature D : E;\n",
        "  access = D1;\n",
        "endnature\n",
        "nature E : D;\n",
        "  access = E2;\n",
        "endnature\n",
        "nature F;\n",
        "  access = 1; units = \"f\"; abstol = 1;\n",
        "  ddt_nature = Nothere;\n",
        "endnature\n",
        "discipline g;\n",
        "  potential A;\n",
        "  potential A;\n",
        "enddiscipline\n",
        "discipline h;\n",
        "  domain continuous;\n",
        "  domain discrete;\n",
        "enddiscipline\n",
        "discipline e;\n",
        "enddiscipline\n",
        "nature G : e.flow;\n",
        "endnature\n",
    );
    let (out, _, analyzed) = lower("natures.va", text);
    let map = out.source_map();
    let found: Vec<(Kind, &str)> = analyzed
        .diagnostics()
        .iter()
        .map(|diagnostic| {
            let snippet = map
                .snippet(diagnostic.span.expect("a span"))
                .expect("in one file");
            (diagnostic.kind, snippet)
        })
        .collect();
    assert_eq!(
        found,
        [
            (Kind::Redeclared, "A"),
            (Kind::Redeclared, "e"),
            (Kind::Undeclared, "Nothere"),
            (Kind::Redeclared, "potential A;"),
            (Kind::Redeclared, "domain discrete;"),
            (Kind::Undeclared, "Nothere"),
            (Kind::InvalidContext, "D"),
            (Kind::Undeclared, "e"),
            (Kind::TypeMismatch, "1"),
            (Kind::Undeclared, "Nothere"),
        ],
        "{}",
        analyzed.render(&out)
    );
    let messages: Vec<&str> = analyzed
        .diagnostics()
        .iter()
        .map(|diagnostic| diagnostic.message.as_str())
        .collect();
    assert_eq!(
        messages,
        [
            "the nature `A` is declared a second time",
            "the discipline `e` is declared a second time",
            "the nature `Nothere` is not declared",
            "the discipline `g` binds a second nature to its potential",
            "the discipline `h` declares its domain a second time",
            "the nature `Nothere` is not declared",
            "the nature `D` is derived from itself",
            "the discipline `e` binds no nature to its flow",
            "the access attribute of the nature `F` shall name a function, as in `access = V;`",
            "the nature `Nothere` is not declared",
        ]
    );
    // The second nature A is not in the HIR; the cycle is broken at D.
    let named: Vec<&str> = analyzed
        .natures()
        .iter()
        .map(|nature| nature.name.name.as_str())
        .collect();
    assert_eq!(named, ["A", "C", "D", "E", "F", "G"]);
    let (d, e, g) = (
        analyzed.nature("D").expect("D"),
        analyzed.nature("E").expect("E"),
        analyzed.nature("G").expect("G"),
    );
    assert_eq!(
        (analyzed[d].parent, analyzed[e].parent),
        (None, Some(sema::NatureParent::Nature(d)))
    );
    assert_eq!(
        (
            analyzed[g].parent,
            analyzed[g]
                .access
                .as_ref()
                .map(|access| access.name.as_str())
        ),
        (None, None)
    );
}

/// A module with two ports and the declarations `declarations`, which shall
/// each end with a line break, before an analog block that reads the first
/// port.
fn with_declarations(declarations: &str) -> String {
    format!(
        concat!(
            "`include \"disciplines.vams\"\n",
            "module m(a, b);\n",
            "  inout a, b;\n",
            "  electrical a, b;\n",
            "{}",
            "  analog V(a) <+ 0.0;\n",
            "endmodule\n",
        ),
        declarations
    )
}

#[test]
fn terminals_and_branches_are_checked_against_their_declarations() {
    // A declaration that does not hold.
    for (declaration, kind, needle, offset, message) in [
        (
            "  electrical c, c;\n",
            Kind::Redeclared,
            ", c;",
            2,
            "`c` is declared a second time",
        ),
        (
            "  nodecl c;\n",
            Kind::Undeclared,
            "nodecl",
            0,
            "the discipline `nodecl` is not declared",
        ),
        (
            "  thermal b;\n",
            Kind::Redeclared,
            "thermal b;",
            8,
            "`b` is declared with the discipline `thermal` after `electrical`",
        ),
        (
            "  electrical c;\n  thermal c;\n",
            Kind::Redeclared,
            "thermal c;",
            8,
            "`c` is declared a second time",
        ),
        (
            "  input c;\n",
            Kind::Undeclared,
            "input c;",
            6,
            "`c` is not a port of the module header",
        ),
        (
            "  real c;\n  branch (a, c) br;\n",
            Kind::Undeclared,
            "c) br;",
            0,
            "`c` is not a net",
        ),
        (
            "  branch (a, zz) br;\n",
            Kind::Undeclared,
            "zz",
            0,
            "`zz` is not a declared net or port",
        ),
        (
            "  branch (br2) br;\n",
            Kind::Undeclared,
            "br2",
            0,
            "`br2` is not a declared net or port",
        ),
        (
            "  branch (<c>) br;\n  electrical c;\n",
            Kind::Undeclared,
            "<c>",
            1,
            "`c` is not a declared port",
        ),
        (
            "  branch (a, b) br, br;\n",
            Kind::Redeclared,
            ", br;",
            2,
            "`br` is declared a second time in the same scope",
        ),
        (
            "  branch (a, b) b;\n",
            Kind::Redeclared,
            ") b;",
            2,
            "`b` is declared a second time in the same scope",
        ),
    ] {
        let text = with_declarations(declaration);
        let (found, at, found_message) = one_diagnostic(&text);
        assert_eq!(
            (found, found_message.as_str()),
            (kind, message),
            "{declaration}"
        );
        assert_eq!(at, place_after(&text, needle, offset), "{declaration}");
    }

    // A direction declared again, the same, is harmless: the header may
    // give the discipline and the body the direction.
    for declarations in ["  inout a, b;\n", "  electrical a, b;\n"] {
        let (out, _, analyzed) = lower("m.va", &with_declarations(declarations));
        assert!(
            !analyzed.has_errors(),
            "{declarations:?}: {}",
            analyzed.render(&out)
        );
    }

    // A port that ends without a discipline.
    let text = concat!(
        "`include \"disciplines.vams\"\n",
        "module m(a, c);\n",
        "  inout a, c;\n",
        "  electrical a;\n",
        "  analog V(a) <+ 0;\n",
        "endmodule\n",
    );
    let (kind, at, message) = one_diagnostic(text);
    assert_eq!(
        (kind, message.as_str()),
        (
            Kind::DisciplineMismatch,
            "the port `c` has no discipline, and no access function applies to it"
        )
    );
    assert_eq!(at, place_after(text, "(a, c)", 4));
    // Accessed, the port is reported once, by the access.
    let text = format!(
        "{}{}",
        &text[..text
            .find("  analog V(a) <+ 0;\n")
            .expect("the analog block")],
        "  analog V(c) <+ 0;\nendmodule\n"
    );
    let (kind, at, message) = one_diagnostic(&text);
    assert_eq!(
        (kind, message.as_str()),
        (
            Kind::DisciplineMismatch,
            "`c` has no discipline, so no access function applies to it"
        )
    );
    assert_eq!(at, place_after(&text, "(a, c)", 4));

    // A use that does not hold, in the analog block.
    for (body, kind, needle, offset, message) in [
        (
            "V(x) <+ 1.0;",
            Kind::Undeclared,
            "x)",
            0,
            "`x` is not a branch or a net",
        ),
        (
            "x = I(ab);",
            Kind::Undeclared,
            "ab",
            0,
            "`ab` is neither a declared branch nor a net",
        ),
        (
            "V(a, x) <+ 1.0;",
            Kind::Undeclared,
            "x)",
            0,
            "`x` is not a net",
        ),
        (
            "x = I(<n>);",
            Kind::Undeclared,
            "n>",
            0,
            "`n` is not a declared port",
        ),
        (
            "W(a) <+ 1.0;",
            Kind::Undeclared,
            "W",
            0,
            "`W` is not the access function of a declared nature",
        ),
        (
            "x = a;",
            Kind::TypeMismatch,
            "a;",
            0,
            "`a` is a net and not a value: access it through an access function, as in `V(a)`",
        ),
        (
            "x = V;",
            Kind::TypeMismatch,
            "V;",
            0,
            "`V` is an access function: apply it to a branch, as in `V(a, b)`",
        ),
        (
            "x = V(a, b, a);",
            Kind::InvalidCall,
            "V(a, b, a)",
            0,
            "`V` takes the name of a branch, or of one or two nets, found 3 names",
        ),
        (
            "x = V(1.0);",
            Kind::TypeMismatch,
            "V(1.0)",
            2,
            "`V` takes the name of a branch, or of one or two nets, as in `V(a, b)`",
        ),
        (
            "ab = 1.0;",
            Kind::Undeclared,
            "ab",
            0,
            "`ab` is not a declared variable",
        ),
    ] {
        let text = framed(&format!("    {body}\n"));
        let (found, at, found_message) = one_diagnostic(&text);
        assert_eq!((found, found_message.as_str()), (kind, message), "{body}");
        assert_eq!(at, place_after(&text, needle, offset), "{body}");
    }

    // Nets of two disciplines make no branch, and a net without one has no
    // access function: that is reported where the net is declared, as that
    // is where its discipline is missing.
    let text = concat!(
        "`include \"disciplines.vams\"\n",
        "module m(a, g);\n",
        "  inout a, g;\n",
        "  electrical a;\n",
        "  thermal t;\n",
        "  real x;\n",
        "  analog begin\n",
        "    V(a, t) <+ 0;\n",
        "    V(g) <+ 0;\n",
        "  end\n",
        "endmodule\n",
    );
    let (out, _, analyzed) = lower("m.va", text);
    assert_eq!(
        anchors(&out, &analyzed),
        [
            (Kind::DisciplineMismatch, 8, 5),
            (Kind::DisciplineMismatch, 2, 13),
        ]
    );
    let rendered = analyzed.render(&out);
    assert!(
        rendered.contains(
            "m.va:8:5: error: no branch runs between `a` and `t`: they have the disciplines `electrical` and `thermal`\n"
        ),
        "{rendered}"
    );
    assert!(
        rendered.contains(
            "m.va:2:13: error: `g` has no discipline, so no access function applies to it\n"
        ),
        "{rendered}"
    );
}

#[test]
fn ports_nets_grounds_and_port_branches_resolve() {
    let (out, _, analyzed) = lower(
        "terminals.va",
        concat!(
            "`include \"disciplines.vams\"\n",
            "module terminals(p, q);\n",
            "  input q;\n",
            "  electrical p, q, n1, n2;\n",
            "  ground electrical gnd;\n",
            "  branch (<p>) through;\n",
            "  real x;\n",
            "  analog begin\n",
            "    x = I(<p>) + I(through) + I(n1) + I(gnd, n2) + V(p, q) + V(q);\n",
            "  end\n",
            "endmodule\n",
        ),
    );
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
    let module = model(&analyzed);
    let electrical = analyzed.discipline("electrical").expect("electrical");
    let terminals: Vec<(&str, Option<Direction>, sema::NodeKind)> = module
        .nodes
        .iter()
        .map(|node| {
            (
                node.name.name.as_str(),
                match node.kind {
                    NodeKind::Port { direction } => direction,
                    _ => None,
                },
                match node.kind {
                    NodeKind::Port { .. } => NodeKind::Port { direction: None },
                    other => other,
                },
            )
        })
        .collect();
    assert_eq!(
        terminals,
        [
            ("p", None, NodeKind::Port { direction: None }),
            (
                "q",
                Some(Direction::Input),
                NodeKind::Port { direction: None }
            ),
            ("n1", None, NodeKind::Internal),
            ("n2", None, NodeKind::Internal),
            ("gnd", None, NodeKind::Ground),
        ]
    );
    assert!(module
        .nodes
        .iter()
        .all(|node| node.discipline == Some(electrical)));
    // The port branch is one branch, named or written between angle brackets.
    let through = module.branch("through").expect("through");
    assert_eq!(module[through].kind, BranchKind::Port);
    assert_eq!(
        names(module, (module[through].from, module[through].to)),
        ("p", "<ground>")
    );
    let found = probes(module);
    assert_eq!(found.len(), 6);
    let ids: Vec<sema::BranchId> = found.iter().map(|probe| probe.branch).collect();
    let (n1, n2, p, q) = (
        module.node("n1").expect("n1"),
        module.node("n2").expect("n2"),
        module.node("p").expect("p"),
        module.node("q").expect("q"),
    );
    assert_eq!(ids[0], through);
    assert_eq!(ids[1], through);
    assert_eq!(
        (module[ids[2]].kind, module[ids[2]].from, module[ids[2]].to),
        (BranchKind::Unnamed, Terminal::Node(n1), Terminal::Ground)
    );
    assert_eq!(
        (module[ids[3]].from, module[ids[3]].to),
        (Terminal::Ground, Terminal::Node(n2))
    );
    assert_eq!(
        (module[ids[4]].from, module[ids[4]].to),
        (Terminal::Node(p), Terminal::Node(q))
    );
    assert_eq!(
        (module[ids[5]].from, module[ids[5]].to),
        (Terminal::Node(q), Terminal::Ground)
    );
    assert_eq!(module.branches.len(), 5);
    assert!(found
        .iter()
        .all(|probe| probe.orientation == Orientation::Forward));
    assert_eq!(found[0].side, Side::Flow);
    assert_eq!(found[4].side, Side::Potential);
    // The name of a port branch is kept beside the branch it names.
    assert_eq!(
        out.source_map().snippet(module[through].span),
        Some("branch (<p>) through;")
    );
}

#[test]
fn diagnostics_are_bounded_and_the_rest_is_counted() {
    let text = framed(concat!(
        "    x = V(zz);\n",
        "    x = V(yy);\n",
        "    x = V(xx);\n",
        "    x = V(ww);\n",
        "    x = V(vv);\n",
    ));
    let out = preprocess_source("m.va", &text, &SourceOptions::default()).expect("no include");
    let parsed = syntax::parse(&out, &syntax::Options::default());
    assert!(!parsed.has_errors());
    let options = sema::Options { max_diagnostics: 2 };
    let analyzed = sema::analyze(parsed.items(), &options);
    assert_eq!(analyzed.diagnostics().len(), 2);
    assert_eq!(analyzed.diagnostics().suppressed(), 3);
    assert!(analyzed.has_errors());
    let rendered = analyzed.render(&out);
    assert_eq!(rendered.lines().count(), 3, "{rendered}");
    assert!(
        rendered.ends_with("error: 3 further diagnostics were not recorded, the limit being 2\n"),
        "{rendered}"
    );
    assert!(rendered.starts_with("m.va:9:11: error: `zz` is neither a declared branch nor a net\n"));
    // What was recorded lowered all the same.
    let module = model(&analyzed);
    assert_eq!(module.nodes.len(), 2);
    assert_eq!(assignments(module).len(), 5);
    assert_eq!(module.branches.len(), 0);
}

#[test]
fn a_diagnostic_in_an_included_file_names_that_file_and_its_line_and_column() {
    let temp = Scratch::new("sema-included");
    let header = temp.write(
        "dir/sub/parts.vams",
        concat!(
            "// a nature whose derivative names no nature\n",
            "nature Speed;\n",
            "  units = \"m/s\"; abstol = 1;\n",
            "  access = Kmh;\n",
            "  ddt_nature = Acceleration;\n",
            "endnature\n",
        ),
    );
    let root = temp.write(
        "m.va",
        concat!(
            "`include \"disciplines.vams\"\n",
            "`include \"dir/sub/parts.vams\"\n",
            "module m(a);\n",
            "  inout a;\n",
            "  electrical a;\n",
            "  analog V(a) <+ 0;\n",
            "endmodule\n",
        ),
    );
    let out = preprocess(&root, &SourceOptions::default()).expect("the preprocessor succeeds");
    let parsed = syntax::parse(&out, &syntax::Options::default());
    assert!(!parsed.has_errors(), "{}", parsed.render(&out));
    let analyzed = sema::analyze(parsed.items(), &sema::Options::default());
    let (.., line, column) = anchored(&out, analyzed.diagnostics().iter().next().expect("one"));
    assert_eq!((line, column), (5, 16));
    assert_eq!(
        anchored(&out, analyzed.diagnostics().iter().next().expect("one")),
        (shown(&header).as_str(), 5, 16)
    );
    assert_eq!(analyzed.diagnostics().len(), 1);
    let rendered = analyzed.render(&out);
    assert!(
        rendered.contains(&format!(
            "{}:5:16: error: the nature `Acceleration` is not declared\n  included from {}:{}:{}\n",
            shown(&header),
            shown(&root),
            2,
            1
        )),
        "{rendered}"
    );
    // The nature itself is resolved as far as it can be.
    let speed = analyzed.nature("Speed").expect("Speed");
    assert_eq!(
        (
            analyzed[speed]
                .access
                .as_ref()
                .map(|access| access.name.as_str()),
            analyzed[speed].ddt_nature,
        ),
        (Some("Kmh"), None)
    );
    assert_eq!(analyzed.natures().len(), 7);
}

#[test]
fn arbitrary_text_neither_panics_nor_yields_an_unspanned_diagnostic() {
    // Fragments of declarations and statements, put together at random:
    // names declared or not, constructs complete or cut off.
    let fragments = [
        "`include \"disciplines.vams\"\n",
        "module m(a, b);\n",
        "endmodule\n",
        "inout a, b;\n",
        "electrical a, b;\n",
        "thermal t;\n",
        "ground g;\n",
        "ground electrical g;\n",
        "real x;\n",
        "real x = 0;\n",
        "integer i;\n",
        "parameter real r = 1;\n",
        "parameter integer n = 1 from [0:2];\n",
        "parameter real q = x;\n",
        "branch (a, b) ab;\n",
        "branch (<a>) pb;\n",
        "branch (zz) nb;\n",
        "analog ",
        "analog initial ",
        "begin\n",
        "end\n",
        "begin : blk\n",
        "x = 1;\n",
        "i = x;\n",
        "x = y;\n",
        "V(a) <+ 1;\n",
        "I(a, b) <+ x;\n",
        "Temp(a, b) <+ 1;\n",
        "I(<b>) <+ 1;\n",
        "x = V(a, b) + I(ab) * I(<a>) + V(t) + Kmh(a);\n",
        "x = ddt(x) + limexp(r) + ln(1) + laplace_nd(x, x, x);\n",
        "x = $vt + $param_given(r) + $param_given(x);\n",
        "if (x) ",
        "else ",
        "case (n) ",
        "casex (x) ",
        "endcase\n",
        "default: ",
        "1: x = 1;\n",
        "for (i = 0; i < 2; i = i + 1) ",
        "@(cross(V(a))) ",
        ";",
        "nature N;\naccess = A;\nddt_nature = N;\nendnature\n",
        "discipline d;\npotential Voltage;\nenddiscipline\n",
        "discipline d;\nflow Nothere;\nenddiscipline\n",
        "x",
        "a",
        "b",
        "(",
        ")",
        ",",
        "1.5",
        "\"s\"",
        "$vt",
        "zz",
        "\n",
        " ",
    ];
    let mut sequence = Sequence(0x6368_5a6e_89b1_2f4d);
    let (mut clean, mut failed, mut statements, mut modules) = (0, 0, 0, 0);
    for _ in 0..20_000 {
        let mut text = String::new();
        for _ in 0..sequence.next() % 14 {
            text.push_str(fragments[(sequence.next() % fragments.len() as u64) as usize]);
            if sequence.next().is_multiple_of(3) {
                text.push('\n');
            }
        }
        let options = sema::Options {
            max_diagnostics: (sequence.next() % 6) as usize,
        };
        let out = preprocess_source("top.va", &text, &SourceOptions::default())
            .expect("the preprocessor succeeds");
        let parsed = syntax::parse(&out, &syntax::Options::default());
        let analyzed = sema::analyze(parsed.items(), &options);
        let map = out.source_map();
        assert!(
            analyzed.diagnostics().len() <= options.max_diagnostics,
            "{text:?}"
        );
        for diagnostic in analyzed.diagnostics().iter() {
            let span = diagnostic.span.expect("a span");
            assert!(map.lookup(span.lo).is_some(), "{text:?}: {diagnostic}");
            assert!(!diagnostic.message.is_empty());
            assert!(!span.is_empty(), "{text:?}: {diagnostic}");
        }
        let rendered = analyzed.render(&out);
        assert_eq!(
            rendered.lines().count(),
            analyzed.diagnostics().len() + usize::from(analyzed.diagnostics().suppressed() > 0),
            "{text:?}: {rendered}"
        );
        // Every span the HIR keeps starts in a file of the map.
        let located = |span: sema::Span| {
            assert!(map.lookup(span.lo).is_some(), "{text:?}: {span:?}");
        };
        for nature in analyzed.natures() {
            located(nature.span);
            located(nature.name.span);
        }
        for discipline in analyzed.disciplines() {
            located(discipline.span);
            located(discipline.name.span);
        }
        for module in analyzed.modules() {
            modules += 1;
            located(module.span);
            located(module.name.span);
            for node in &module.nodes {
                located(node.span);
            }
            for branch in &module.branches {
                located(branch.span);
            }
            for param in &module.params {
                located(param.span);
            }
            for var in &module.vars {
                located(var.span);
            }
            for block in &module.analog {
                located(block.span);
            }
            let found = all_statements(module);
            statements += found.len();
            for statement in found {
                located(statement.span);
            }
            for expr in all_expressions(module) {
                located(expr.span);
            }
        }
        if analyzed.has_errors() {
            failed += 1;
        } else {
            clean += 1;
        }
    }
    assert!(
        clean > 1000 && failed > 1000 && statements > 100,
        "{clean} clean, {failed} failed, {statements} statements, {modules} modules"
    );
}

#[test]
fn a_case_statement_compares_like_with_like() {
    // A real value compares with no integer expression, as rounding it would
    // change what it is compared with; an integer value compares with a real
    // expression as a real, which loses nothing.
    let text = framed("    case (x) 1: x = 1.0; 2.0: x = 2.0; default: x = 3.0; endcase\n");
    let (out, _, analyzed) = lower("m.va", &text);
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
    let module = model(&analyzed);
    let statements = all_statements(module);
    let StmtKind::Case {
        selector, items, ..
    } = &statements[1].kind
    else {
        panic!("the case statement: {statements:?}")
    };
    assert_eq!(selector.ty, Type::Real);
    assert_eq!(items.len(), 3);
    let CaseItem::Labels { labels, .. } = &items[0] else {
        panic!("a labelled item: {items:?}")
    };
    let CaseItem::Labels { labels: second, .. } = &items[1] else {
        panic!("a labelled item: {items:?}")
    };
    assert_eq!(labels.len(), 1);
    assert!(
        matches!(&labels[0].kind, ExprKind::Convert { to: Type::Real, operand } if matches!(&operand.kind, ExprKind::Const(Number::Int(1)))),
        "{labels:?}"
    );
    assert_eq!(
        (&second[0].kind, second[0].ty),
        (&ExprKind::Const(Number::Real(2.0)), Type::Real)
    );
    assert!(matches!(&items[2], CaseItem::Default(_)));

    // `casex` and `casez` compare bits, so they take integers alone.
    for (body, expected) in [
        (
            "case (i) 1.5: x = 1.0; endcase",
            [Kind::TypeMismatch].as_slice(),
        ),
        (
            "casex (x) 1: x = 1.0; endcase",
            [Kind::TypeMismatch].as_slice(),
        ),
        (
            "casez (i) 1.5, 2.5: x = 1.0; endcase",
            [Kind::TypeMismatch; 2].as_slice(),
        ),
    ] {
        let text = framed(&format!("    {body}\n"));
        let (out, _, analyzed) = lower("m.va", &text);
        assert_eq!(
            kinds(&analyzed),
            expected,
            "{body}: {}",
            analyzed.render(&out)
        );
        for diagnostic in analyzed.diagnostics().iter() {
            assert!(
                diagnostic
                    .message
                    .ends_with("shall be an integer, found a real"),
                "{body}: {}",
                diagnostic.message
            );
        }
    }
    let text = framed("    case (i) 1.5: x = 1.0; endcase\n");
    let (kind, at, message) = one_diagnostic(&text);
    assert_eq!(kind, Kind::TypeMismatch);
    assert_eq!(
        message,
        "a value a `case` compares with shall be an integer, found a real"
    );
    assert_eq!(at, place(&text, "1.5:"));
    let text = framed("    casex (x) 1: x = 1.0; endcase\n");
    let (_, at, message) = one_diagnostic(&text);
    assert_eq!(
        message,
        "the expression a `casex` compares with shall be an integer, found a real"
    );
    assert_eq!(at, place_after(&text, "casex (x)", 7), "at the selector");
}

#[test]
fn a_port_takes_its_discipline_and_its_direction_from_the_header_or_the_body() {
    let text = concat!(
        "`include \"disciplines.vams\"\n",
        "module m(inout electrical a, input b);\n",
        "  electrical b;\n",
        "  analog V(a, b) <+ 0;\n",
        "endmodule\n",
    );
    let (out, _, analyzed) = lower("m.va", text);
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
    let module = model(&analyzed);
    let electrical = analyzed.discipline("electrical").expect("electrical");
    let (a, b) = (module.node("a").expect("a"), module.node("b").expect("b"));
    assert_eq!(
        (
            module[a].kind,
            module[a].discipline,
            module[b].kind,
            module[b].discipline,
        ),
        (
            NodeKind::Port {
                direction: Some(Direction::Inout),
            },
            Some(electrical),
            NodeKind::Port {
                direction: Some(Direction::Input),
            },
            Some(electrical),
        )
    );
    assert_eq!(module.nodes.len(), 2);

    // A discipline the header names and the unit lacks is reported in the
    // header, once, and the port has none where it is accessed.
    let text = concat!(
        "`include \"disciplines.vams\"\n",
        "module m(inout nothere a);\n",
        "  analog V(a) <+ 0;\n",
        "endmodule\n",
    );
    let (out, _, analyzed) = lower("m.va", text);
    assert_eq!(
        anchors(&out, &analyzed),
        [(Kind::Undeclared, 2, 16), (Kind::DisciplineMismatch, 2, 24),],
        "{}",
        analyzed.render(&out)
    );
}

#[test]
fn invalid_calls_in_defaults_and_bounds_are_reported_and_give_no_value() {
    for declaration in [
        "parameter real q = sqrt(4, 9);",
        "parameter real q = sqrt();",
        "parameter real q = 1 from [sqrt():2];",
        "parameter real q = 1 exclude min(1);",
    ] {
        let text = with_parameters(&format!("  {declaration}\n"));
        let (kind, _, message) = one_diagnostic(&text);
        assert_eq!(kind, Kind::InvalidCall, "{declaration}: {message}");
    }
}

#[test]
fn folded_values_have_the_type_and_the_arithmetic_of_the_language() {
    for (declaration, expected) in [
        ("parameter integer q = (3.0 < 4.0) / 2;", Number::Int(0)),
        ("parameter integer q = (1.5 && 2.5) / 2;", Number::Int(0)),
        ("parameter integer q = abs(-5) / 2;", Number::Int(2)),
        (
            "parameter real q = 32'h8000_0000 * 1.0;",
            Number::Real(2147483648.0),
        ),
        (
            "parameter real q = 33'h0_8000_0000;",
            Number::Real(2147483648.0),
        ),
        (
            "parameter real q = 32'sh8000_0000 * 1.0;",
            Number::Real(-2147483648.0),
        ),
        (
            "parameter integer q = 32'h8000_0000;",
            Number::Int(-2147483648),
        ),
        (
            "parameter integer q = 60'h800_0000_0000_0001 & 1;",
            Number::Int(1),
        ),
        (
            "parameter integer q = max(32'h8000_0000, 0);",
            Number::Int(0),
        ),
        (
            "parameter real q = max(32'h8000_0000, 0.0);",
            Number::Real(2147483648.0),
        ),
        (
            "parameter integer q = max(3, min(9, 5)) / 2;",
            Number::Int(2),
        ),
        ("parameter real q = 5.5 % 2.0;", Number::Real(1.5)),
        ("parameter integer q = -2 >> 1;", Number::Int(2147483647)),
        ("parameter integer q = -2 >>> 1;", Number::Int(-1)),
        ("parameter integer q = 0 && (1 / 0);", Number::Int(0)),
        ("parameter integer q = 1 || (1 / 0);", Number::Int(1)),
        // The integer arithmetic wraps where the result does not fit, with
        // the quotient and the remainder truncating toward zero; a quotient
        // by zero is zero, and a remainder by zero under a logical operator
        // that settles without it is never taken.
        (
            "parameter integer q = 2147483647 + 1;",
            Number::Int(-2147483648),
        ),
        (
            "parameter integer q = -2147483648 - 1;",
            Number::Int(2147483647),
        ),
        (
            "parameter integer q = 2147483647 * 2147483647;",
            Number::Int(1),
        ),
        ("parameter integer q = -7 / 3;", Number::Int(-2)),
        ("parameter integer q = -7 % 3;", Number::Int(-1)),
        ("parameter integer q = 1 / 0;", Number::Int(0)),
        (
            "parameter integer q = -2147483648 / -1;",
            Number::Int(-2147483648),
        ),
        ("parameter integer q = -2147483648 % -1;", Number::Int(0)),
        ("parameter integer q = 2 ** 31;", Number::Int(-2147483648)),
        ("parameter integer q = 2 ** 32;", Number::Int(0)),
        (
            "parameter integer q = -(-2147483648);",
            Number::Int(-2147483648),
        ),
        (
            "parameter integer q = -32'sh8000_0000;",
            Number::Int(i32::MIN.into()),
        ),
        (
            "parameter integer m = 32'sh8000_0000; parameter integer q = -m;",
            Number::Int(i32::MIN.into()),
        ),
        ("parameter integer q = 1e10;", Number::Int(i32::MAX.into())),
        ("parameter integer q = -1e10;", Number::Int(i32::MIN.into())),
        ("parameter integer q = 1 << 31;", Number::Int(-2147483648)),
        ("parameter integer q = 0 && (1 % 0);", Number::Int(0)),
        ("parameter integer q = 1 || (1 % 0);", Number::Int(1)),
        ("parameter integer q = 5 === 5;", Number::Int(1)),
        ("parameter integer q = 5 !== 5;", Number::Int(0)),
        ("parameter integer q = ~5 & 15;", Number::Int(10)),
        (
            "parameter real q = 5 from [0:1] from [4:6];",
            Number::Real(5.0),
        ),
    ] {
        let text = with_parameters(&format!("  {declaration}\n"));
        let (out, _, analyzed) = lower("m.va", &text);
        assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
        let found = param_value(model(&analyzed), "q").1;
        assert_eq!(found, Some(expected), "{declaration}");
    }
}

#[test]
fn what_is_no_constant_or_no_range_is_reported() {
    for (declaration, kind) in [
        ("parameter integer q = 1 % 0;", Kind::InvalidParameter),
        ("parameter integer q = 1 % (2 - 2);", Kind::InvalidParameter),
        ("parameter real q = 1 ? 2.0 : V(a);", Kind::InvalidParameter),
        (
            "parameter real q = 1 from [0:V(a)];",
            Kind::InvalidParameter,
        ),
        ("parameter real q = 2 from [2:2];", Kind::InvalidParameter),
        (
            "parameter real q = 3 from [0:1] from [4:6];",
            Kind::OutOfRange,
        ),
    ] {
        let text = with_parameters(&format!("  {declaration}\n"));
        let (found, _, message) = one_diagnostic(&text);
        assert_eq!(found, kind, "{declaration}: {message}");
    }
}

#[test]
fn decimal_literals_must_fit_in_defaults_and_analog_equations() {
    for literal in ["2147483648", "+2147483648", "-2147483649", "4294967296"] {
        for text in [
            with_parameters(&format!("  parameter integer q = {literal};\n")),
            framed(&format!("    i = {literal};\n")),
        ] {
            let (kind, at, message) = one_diagnostic(&text);
            assert_eq!(kind, Kind::MalformedNumber, "{literal}: {message}");
            assert_eq!(at, place(&text, literal.trim_start_matches(['+', '-'])));
            assert!(message.contains("signed 32-bit"), "{message}");
        }
    }
}

#[test]
fn a_remainder_by_zero_is_an_error_where_it_stands() {
    // Accellera Verilog-AMS LRM, 4.2.4: a remainder by zero is an error,
    // reported where the remainder stands, in a default, in a bound and in
    // an exclusion, whether the divisor is a literal or a parameter.
    for (declaration, needle) in [
        ("parameter integer q = 1 % 0;\n", "1 % 0"),
        ("parameter integer q = 7 % (3 - 3);\n", "7 % (3 - 3)"),
        (
            "parameter integer w = 0;\n  parameter integer q = 5 % w;\n",
            "5 % w",
        ),
        ("parameter real q = 1 from [1 % 0:2];\n", "1 % 0"),
        ("parameter real q = 1 exclude 1 % 0;\n", "1 % 0"),
    ] {
        let text = with_parameters(&format!("  {declaration}"));
        let (kind, at, message) = one_diagnostic(&text);
        assert_eq!(kind, Kind::InvalidParameter, "{declaration}");
        assert_eq!(
            message, "an integer remainder is taken by zero",
            "{declaration}"
        );
        assert_eq!(at, place(&text, needle), "{declaration}");
    }
    // A quotient by zero is no error: the language gives it no result, and
    // compactc gives zero.
    let text = with_parameters("  parameter integer q = 1 / 0;\n");
    let (out, _, analyzed) = lower("m.va", &text);
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
    assert_eq!(param_value(model(&analyzed), "q").1, Some(Number::Int(0)));
}

#[test]
fn analog_operators_stand_only_where_they_can_be_evaluated() {
    for body in [
        "if (V(a) > 0) I(b) <+ ddt(V(b));",
        "if (x > 0) x = 1.0; else x = idt(1.0);",
        "case (i) 0: x = ddt(x); endcase",
        "x = V(a) > 0 ? limexp(x) : 0.0;",
    ] {
        let text = framed(&format!("    {body}\n"));
        let (kind, _, message) = one_diagnostic(&text);
        assert_eq!(kind, Kind::InvalidContext, "{body}: {message}");
    }
    let text = framed(concat!(
        "    if (r > 0 && $param_given(r)) I(b) <+ ddt(V(b));\n",
        "    case (r) 1.0: x = ddt(x); default: x = 0.0; endcase\n",
        "    if (V(a) > 0) x = ddx(x, V(a));\n",
    ));
    let (out, _, analyzed) = lower("m.va", &text);
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));

    let text = "module m;\n  real x;\n  analog initial x = ddt(1.0);\nendmodule\n";
    assert_eq!(one_diagnostic(text).0, Kind::InvalidContext);
    let text = framed("    case (i) default: x = 1.0; default: x = 2.0; endcase\n");
    assert_eq!(one_diagnostic(&text).0, Kind::Redeclared);
}

#[test]
fn an_explicit_ground_is_the_reference_node() {
    for ground in [
        "electrical g;\n  ground g;",
        "ground g;\n  electrical g;",
        "ground electrical g;",
    ] {
        let text = format!(
            "`include \"disciplines.vams\"\nmodule m(p);\n  inout p;\n  electrical p;\n  {ground}\n  analog I(p) <+ I(g, p);\nendmodule\n"
        );
        let (out, _, analyzed) = lower("m.va", &text);
        assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
        let found = probes(model(&analyzed));
        assert_eq!(model(&analyzed).branches.len(), 1, "{ground}");
        assert!(found
            .iter()
            .all(|probe| probe.orientation == Orientation::Reverse));
    }
}

#[test]
fn branch_endpoints_access_kinds_and_accessors_are_checked() {
    let module = |declarations: &str, body: &str| {
        format!(
            "`include \"disciplines.vams\"\n{declarations}module m(p, n);\n  inout p, n;\n  electrical p;\n  voltage n;\n  thermal t;\n  analog begin\n    {body}\n  end\nendmodule\n"
        )
    };
    let (out, _, analyzed) = lower("m.va", &module("", "V(p, n) <+ 0.0;"));
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
    for (body, kind) in [
        ("V(p) <+ V(<p>);", Kind::InvalidContext),
        ("V(p) <+ V(p, p);", Kind::InvalidContext),
    ] {
        let (found, _, message) = one_diagnostic(&module("", body));
        assert_eq!(found, kind, "{body}: {message}");
    }
    let through =
        module("", "I(through) <+ 0.0;").replace("  analog", "  branch (<p>) through;\n  analog");
    assert_eq!(one_diagnostic(&through).0, Kind::InvalidContext);
    let named = module("", ";").replace("  analog", "  branch (p, t) pt;\n  analog");
    assert_eq!(one_diagnostic(&named).0, Kind::DisciplineMismatch);
    let shadowed = module("", "V = V(p);").replace("  analog", "  real V;\n  analog");
    assert_eq!(one_diagnostic(&shadowed).0, Kind::InvalidCall);
    for declarations in [
        "nature Other;\n  access = V; units = \"o\"; abstol = 1;\nendnature\n",
        "nature Other : Voltage;\n  access = W;\nendnature\n",
    ] {
        let (found, _, message) = one_diagnostic(&module(declarations, ";"));
        assert_eq!(found, Kind::Redeclared, "{declarations}: {message}");
    }
}

/// A module over the bundled disciplines with nets `p` and `n`, `g` left to
/// the body to declare.
fn two_nets(items: &str) -> String {
    format!(
        "`include \"disciplines.vams\"\nmodule m(p, n);\n  inout p, n;\n  electrical p, n;\n{items}\nendmodule\n"
    )
}

/// The kinds of what is reported about `text`.
fn reported(text: &str) -> Vec<Kind> {
    kinds(&lower_any("m.va", text).2)
}

#[test]
fn a_ground_declared_anywhere_makes_one_branch() {
    for items in [
        "electrical g; analog I(p, g) <+ 1.0; ground g; analog I(p) <+ 2.0;",
        "electrical g; branch (p, g) b; ground g; analog begin I(b) <+ 1.0; end",
        "ground p; analog I(n, p) <+ I(<p>);",
    ] {
        let (out, _, analyzed) = lower("m.va", &two_nets(items));
        assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
        let module = model(&analyzed);
        let grounded = module
            .branches
            .iter()
            .filter(|branch| branch.kind != sema::BranchKind::Port);
        let ends: Vec<Terminal> = grounded.map(|branch| branch.to).collect();
        assert_eq!(ends, [Terminal::Ground], "{items}");
    }
    for items in ["ground g; analog I(p, g) <+ 1.0;", "ground g;"] {
        assert!(
            reported(&two_nets(items)).contains(&Kind::DisciplineMismatch),
            "{items}"
        );
    }
}

#[test]
fn both_ends_of_a_branch_and_each_discipline_are_checked() {
    let mixed = "voltage v; analog I(p, v) <+ 1.0;";
    assert_eq!(reported(&two_nets(mixed)), [Kind::DisciplineMismatch]);
    for discipline in [
        "discipline bad; potential Voltage; flow Voltage; enddiscipline",
        "discipline bad; domain discrete; potential Voltage; enddiscipline",
    ] {
        let text = format!("`include \"disciplines.vams\"\n{discipline}\n");
        assert_eq!(reported(&text), [Kind::DisciplineMismatch], "{discipline}");
    }
    let units = "nature Kelvin : Voltage; units = \"K\"; endnature";
    let text = format!("`include \"disciplines.vams\"\n{units}\n");
    assert_eq!(reported(&text), [Kind::Redeclared]);
    assert_eq!(
        reported("nature Bare;\nendnature\n"),
        [Kind::InvalidContext; 3]
    );
}

#[test]
fn a_branch_nothing_contributes_to_is_probed_one_way() {
    let probed = "real x; analog x = V(p, n) * I(n, p);";
    assert_eq!(reported(&two_nets(probed)), [Kind::InvalidContext]);
    for source in [
        "real x; analog begin x = V(p, n) * I(n, p); I(p, n) <+ x; end",
        "real x; analog x = V(p, n) * I(n, p); analog V(p, n) <+ 0.0;",
    ] {
        assert_eq!(reported(&two_nets(source)), [], "{source}");
    }
}

#[test]
fn intrinsic_arguments_are_what_they_denote() {
    // The second argument of `ddx` names one unknown (4.5.6). A potential
    // across two nets that are not the ground is reported at that access
    // alone, whichever way round it is written.
    for (across, second) in [
        ("real x; analog x = ddx(V(p, n), V(p, n));", "V(p, n));"),
        ("real x; analog x = ddx(V(p), V(n, p));", "V(n, p));"),
    ] {
        let text = two_nets(across);
        let (found, at, message) = one_diagnostic(&text);
        assert_eq!(found, Kind::TypeMismatch, "{second}");
        assert_eq!(at, place(&text, second), "{second}");
        assert!(message.contains("shall be one unknown"), "{message}");
    }

    // A voltage to a net declared as ground is the voltage of the net,
    // whichever way round the branch is written: `V(p, g)` and `V(g, p)`
    // name the one branch `V(p)` does, the first forward and the second
    // reverse, and one unknown. A flow is one unknown too.
    let ground = "electrical g; ground g; real x;\n";
    for (second, side, same, orientation, ends) in [
        (
            "V(p)",
            Side::Potential,
            true,
            Orientation::Forward,
            ("p", "<ground>"),
        ),
        (
            "V(p, g)",
            Side::Potential,
            true,
            Orientation::Forward,
            ("p", "<ground>"),
        ),
        (
            "V(g, p)",
            Side::Potential,
            true,
            Orientation::Reverse,
            ("p", "<ground>"),
        ),
        (
            "I(n)",
            Side::Flow,
            false,
            Orientation::Forward,
            ("n", "<ground>"),
        ),
    ] {
        let items = format!("{ground}  analog x = ddx(V(p) * V(p), {second});\n");
        let (out, _, analyzed) = lower("m.va", &two_nets(&items));
        assert!(
            !analyzed.has_errors(),
            "{second}: {}",
            analyzed.render(&out)
        );
        let module = model(&analyzed);
        let ExprKind::Call {
            function: Function::Operator(AnalogOperator::Ddx),
            args,
        } = &assignments(module)[0].1.kind
        else {
            panic!("a call of `ddx`")
        };
        assert_eq!(args.len(), 2);
        let ExprKind::Probe(variable) = &args[1].kind else {
            panic!("the second argument of `ddx` is an access, {second}")
        };
        let ends_of =
            |probe: &Probe| names(module, (module[probe.branch].from, module[probe.branch].to));
        assert_eq!(
            (variable.side, variable.orientation, ends_of(variable)),
            (side, orientation, ends),
            "{second}"
        );
        // The operand reads the voltage of p, the unknown the variable
        // names: the same branch, or another that ends at the ground.
        let ExprKind::Probe(operand) = &all_expressions(module)[2].kind else {
            panic!("the operand reads a branch, {second}")
        };
        assert_eq!(ends_of(operand), ("p", "<ground>"), "{second}");
        assert_eq!(operand.branch == variable.branch, same, "{second}");
    }

    let fine = "analog I(p) <+ ddx(V(p), V(p)) + ddt(V(p), Voltage) + idt(V(p), 0, 0, Voltage);";
    let (out, _, analyzed) = lower("m.va", &two_nets(fine));
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
    let voltage = analyzed.nature("Voltage").expect("Voltage");
    let natures = all_expressions(model(&analyzed))
        .iter()
        .filter(|expr| expr.kind == ExprKind::Nature(voltage))
        .count();
    assert_eq!(natures, 2);
    for condition in ["$param_given(k) ? k : 1", "abs($param_given(k))"] {
        let items =
            format!("parameter integer k = 1; real x; analog if ({condition}) x = ddt(1.0);");
        assert_eq!(reported(&two_nets(&items)), [], "{condition}");
    }
}

#[test]
fn constant_math_outside_its_domain_is_reported() {
    for default in [
        "asin(2)",
        "atanh(1)",
        "pow(-1, 0.5)",
        "min(sqrt(-1), 2)",
        "(-1.0) ** 0.5",
        "ln(0)",
    ] {
        let items = format!("parameter real q = {default};");
        assert_eq!(
            reported(&two_nets(&items)),
            [Kind::InvalidParameter],
            "{default}"
        );
    }
    let inactive = "parameter real q = 0 ? sqrt(-1) : 1.0;";
    assert_eq!(reported(&two_nets(inactive)), []);
}

#[test]
fn reductions_and_arithmetic_shifts_stay_out_of_the_analog_block() {
    for operator in ["&", "~&", "|", "~|", "^", "~^"] {
        let items = format!("integer i; analog i = {operator}i;");
        assert_eq!(
            reported(&two_nets(&items)),
            [Kind::InvalidContext],
            "{operator}"
        );
    }
    for (expression, expected) in [
        ("&-1", 1),
        ("&1", 0),
        ("~&-1", 0),
        ("~&1", 1),
        ("|2", 1),
        ("|0", 0),
        ("~|0", 1),
        ("~|2", 0),
        ("^3", 0),
        ("^-2147483648", 1),
        ("^-1", 0),
        ("~^3", 1),
        ("^~2", 0),
    ] {
        let items = format!("parameter integer q = {expression};");
        let (out, _, analyzed) = lower("m.va", &two_nets(&items));
        assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
        assert_eq!(
            param_value(model(&analyzed), "q").1,
            Some(Number::Int(expected)),
            "{expression}"
        );
    }
    for operator in ["<<<", ">>>"] {
        let items = format!("integer i; analog i = i {operator} 1;");
        assert_eq!(
            reported(&two_nets(&items)),
            [Kind::InvalidContext],
            "{operator}"
        );
    }
    for shift in ["1 << 32", "1 >> 33", "1 << -1"] {
        let items = format!("parameter integer q = {shift};");
        let (out, _, analyzed) = lower("m.va", &two_nets(&items));
        assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
        assert_eq!(
            param_value(model(&analyzed), "q").1,
            Some(Number::Int(0)),
            "{shift}"
        );
    }
}

#[test]
fn grounding_a_port_is_visible_without_accessing_it() {
    let text = two_nets("ground p; analog I(n) <+ 1;");
    let (out, _, grounded) = lower("m.va", &text);
    let (plain_out, _, plain) = lower("m.va", &text.replace("ground p;", "         "));
    assert!(!grounded.has_errors(), "{}", grounded.render(&out));
    assert!(!plain.has_errors(), "{}", plain.render(&plain_out));
    let (grounded, plain) = (model(&grounded), model(&plain));
    let p = grounded.node("p").unwrap();
    assert_eq!(
        grounded[p].kind,
        NodeKind::Port {
            direction: Some(Direction::Inout)
        }
    );
    let declaration = grounded[p].ground.expect("p is tied to ground");
    assert_eq!(out.source_map().snippet(declaration), Some("p"));
    assert_eq!(plain[p].ground, None);
    assert_eq!(grounded[grounded.node("n").unwrap()].ground, None);
}

#[test]
fn named_branches_check_the_final_disciplines_of_their_endpoints() {
    for declarations in [
        "branch (p,n) b; electrical p; thermal n;",
        "electrical p; thermal n; branch (p,n) b;",
    ] {
        let text = format!("`include \"disciplines.vams\"\nmodule m(p,n); inout p,n; {declarations} analog V(b) <+ 1; endmodule");
        let (out, _, analyzed) = lower("m.va", &text);
        assert_eq!(
            kinds(&analyzed),
            [Kind::DisciplineMismatch],
            "{}",
            analyzed.render(&out)
        );
        assert!(contributions(model(&analyzed)).is_empty());
    }
}

#[test]
fn explicit_ground_supplies_a_discipline_even_on_a_canonical_branch() {
    let ground = "ground voltage g; branch (g,p) b; real x;";
    for access in ["I(p,g)", "I(g,p)", "I(b)"] {
        let items = format!("{ground} analog I(p) <+ 1; analog x = {access};");
        assert_eq!(
            reported(&two_nets(&items)),
            [Kind::DisciplineMismatch],
            "{access}"
        );
    }
    let items = format!("{ground} analog x = V(g,p); analog I(p) <+ 1;");
    let (out, _, analyzed) = lower("m.va", &two_nets(&items));
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
    let module = model(&analyzed);
    assert_eq!(probes(module)[0].branch, contributions(module)[0].0.branch);
    assert_ne!(
        probes(module)[0].orientation,
        contributions(module)[0].0.orientation
    );

    let items = format!("{ground} analog x = V(p) + V(g,p) + V(b);");
    let (out, _, analyzed) = lower("m.va", &two_nets(&items));
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
    let module = model(&analyzed);
    let found = probes(module);
    assert_eq!(found[0].branch, found[1].branch);
    assert_ne!(found[0].orientation, found[1].orientation);
    assert_eq!(Some(found[2].branch), module.branch("b"));
    assert_ne!(found[0].branch, found[2].branch);
}

#[test]
fn all_names_of_a_port_flow_resolve_to_the_same_branch() {
    for items in [
        "analog x = I(<p>); branch (<p>) a,b; analog x = I(a) + I(b);",
        "branch (<p>) a; branch (<p>) b; analog x = I(a) + I(<p>) + I(b);",
    ] {
        let (out, _, analyzed) = lower("m.va", &two_nets(&format!("real x; {items}")));
        assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
        let module = model(&analyzed);
        let id = module.branch("a").unwrap();
        assert_eq!(module.branch("b"), Some(id));
        assert_eq!(module.branches.len(), 1);
        let found = probes(module);
        assert_eq!(found.len(), 3);
        assert!(found
            .iter()
            .all(|p| p.branch == id && p.orientation == Orientation::Forward));
    }
}

#[test]
fn a_later_module_declaration_hides_an_accessor_in_every_access_form() {
    for (body, declaration) in [
        ("x = V(p);", "real V;"),
        ("V(p) <+ 1;", "parameter integer V = 1;"),
        ("x = I(<p>);", "branch (n) I;"),
        ("x = V(p);", "electrical V;"),
        ("x = V(p);", "analog begin : V ; end"),
        ("x = V(p);", "analog repeat (1) begin : V ; end"),
        ("x = V(p);", "analog while (0) begin : V ; end"),
        (
            "x = V(p);",
            "integer i; analog for (i = 0; i < 1; i = i + 1) begin : V ; end",
        ),
    ] {
        let items = format!("real x; analog {body} {declaration}");
        assert_eq!(reported(&two_nets(&items)), [Kind::InvalidCall], "{items}");
    }
}

#[test]
fn nature_attributes_have_typed_values_and_related_overrides() {
    let text = concat!(
        "`include \"disciplines.vams\"\n",
        "nature Quantity; access=ReadQ; units=3; abstol=missing; endnature\n",
        "nature A : Voltage; idt_nature=Power; endnature\n",
        "nature B : Flux; ddt_nature=Power; endnature\n",
    );
    let (out, _, analyzed) = lower("m.va", text);
    let spans: Vec<_> = analyzed
        .diagnostics()
        .iter()
        .map(|d| out.source_map().snippet(d.span.unwrap()).unwrap())
        .collect();
    assert_eq!(
        spans,
        ["3", "missing", "Power", "Power"],
        "{}",
        analyzed.render(&out)
    );
    assert_eq!(
        analyzed[analyzed.nature("A").unwrap()].idt_nature,
        analyzed.nature("Flux")
    );
    assert_eq!(
        analyzed[analyzed.nature("B").unwrap()].ddt_nature,
        analyzed.nature("Voltage")
    );
    let text = concat!(
        "`include \"disciplines.vams\"\n",
        "nature A : Voltage; abstol=abs(-2.0)*1e-6; idt_nature=OtherFlux; endnature\n",
        "nature B : electrical.potential; idt_nature=Flux; endnature\n",
        "nature OtherFlux : Flux; endnature\n",
        "nature Child : A; endnature\n",
    );
    let (out, _, analyzed) = lower("m.va", text);
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
    for name in ["A", "Child"] {
        assert_eq!(analyzed[analyzed.nature(name).unwrap()].abstol, Some(2e-6));
    }
    assert_eq!(
        analyzed[analyzed.nature("A").unwrap()].idt_nature,
        analyzed.nature("OtherFlux")
    );
}

#[test]
fn thermal_voltage_depends_on_its_explicit_temperature() {
    for (guard, expected) in [
        ("$vt(tnom)", None),
        ("$vt(2 * tnom)", None),
        ("$vt(V(n))", Some(Kind::InvalidContext)),
        ("$vt()", Some(Kind::InvalidContext)),
    ] {
        let items =
            format!("parameter real tnom = 300.0; analog if ({guard} > 0.0) I(p) <+ ddt(V(p));");
        assert_eq!(reported(&two_nets(&items)), expected.as_slice(), "{guard}");
    }
}

#[test]
fn infinity_is_only_a_complete_range_endpoint() {
    for item in [
        "parameter real gain = inf - inf;",
        "parameter real gain = 0 exclude inf;",
        "parameter real gain = 0 from (-inf:inf+1);",
        "parameter real gain = 0 from (-inf:abs(inf));",
        "real x; analog x = -inf;",
    ] {
        let (out, _, analyzed) = lower("m.va", &two_nets(item));
        assert!(analyzed.has_errors(), "{item}");
        for d in analyzed.diagnostics().iter() {
            assert_eq!(
                out.source_map().snippet(d.span.unwrap()),
                Some("inf"),
                "{d:?}"
            );
        }
        if item.contains("= inf") {
            assert_eq!(param_value(model(&analyzed), "gain").1, None);
        }
    }
    let (out, _, analyzed) = lower(
        "m.va",
        &two_nets("parameter real gain = 0 from (-inf:inf);"),
    );
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
}

#[test]
fn noise_functions_are_lowered_as_the_sources_a_contribution_adds_to_a_flow() {
    // A sum the Accellera Verilog-AMS LRM gives for a resistor (4.6.4.1),
    // with a flicker source multiplied by factors before and after it.
    let text = framed(concat!(
        "    I(a, b) <+ V(a, b) / r\n",
        "      + white_noise(4.0 * r, \"thermal\")\n",
        "      + r * flicker_noise(r, 2, \"flicker\")\n",
        "      + white_noise(r) * 2;\n",
    ));
    let (out, _, analyzed) = lower("m.va", &text);
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
    let module = model(&analyzed);
    // The value is what the terms without a noise function add, typed as it
    // would be alone: the voltage over the resistance, a real.
    let [(probe, value)] = &contributions(module)[..] else {
        panic!("one contribution with a value")
    };
    assert_eq!(probe.side, Side::Flow);
    assert_eq!(value.ty, Type::Real);
    assert!(matches!(
        &value.kind,
        ExprKind::Binary {
            op: sema::BinaryOp::Div,
            ..
        }
    ));
    let [(Some(_), sources)] = &noise(module)[..] else {
        panic!("one contribution")
    };
    assert_eq!(sources.len(), 3);
    let r = module.param("r").expect("the parameter");
    let is_r = |expr: &Expr| matches!(expr.kind, ExprKind::Param(id) if id == r);
    assert_eq!(sources[0].function, NoiseFunction::White);
    assert_eq!(sources[0].name.as_deref(), Some("thermal"));
    fn power(source: &sema::NoiseSource) -> &Expr {
        source.power.as_ref().expect("a power")
    }
    assert!(matches!(
        &power(&sources[0]).kind,
        ExprKind::Binary {
            op: sema::BinaryOp::Mul,
            ..
        }
    ));
    assert_eq!(sources[0].exponent, None);
    assert_eq!(sources[0].factor, None);
    assert_eq!(sources[1].function, NoiseFunction::Flicker);
    assert_eq!(sources[1].name.as_deref(), Some("flicker"));
    assert!(is_r(power(&sources[1])));
    assert_eq!(sources[1].exponent.as_ref().map(|e| e.ty), Some(Type::Real));
    assert!(sources[1].factor.as_ref().is_some_and(is_r));
    assert_eq!(sources[2].function, NoiseFunction::White);
    assert_eq!(sources[2].name, None);
    assert!(is_r(power(&sources[2])));
    // An integer factor is converted to a real, as the contribution is.
    assert!(matches!(
        &sources[2].factor.as_ref().expect("the factor").kind,
        ExprKind::Convert { to: Type::Real, .. }
    ));
    // Each source keeps the place its call is written in.
    for (source, call) in sources.iter().zip([
        "white_noise(4.0 * r, \"thermal\")",
        "flicker_noise(r, 2, \"flicker\")",
        "white_noise(r)",
    ]) {
        assert_eq!(out.source_map().snippet(source.span), Some(call));
    }
    // Every expression of the sources is written in the model file.
    for expr in all_expressions(module) {
        assert!(out.source_map().lookup(expr.span.lo).is_some(), "{expr:?}");
    }
}

#[test]
fn a_contribution_of_noise_alone_adds_no_value_and_factors_nest() {
    let text = framed(concat!(
        "    I(a, b) <+ white_noise(r);\n",
        "    I(a, b) <+ r * (2.0 * white_noise(r)) + flicker_noise(r, 1.0);\n",
        "    I(a, b) <+ V(a, b) / r;\n",
    ));
    let (out, _, analyzed) = lower("m.va", &text);
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
    let module = model(&analyzed);
    let found = noise(module);
    assert_eq!(found.len(), 3);
    // A contribution that holds noise alone has no value.
    assert_eq!(found[0].0, None);
    assert_eq!(found[0].1.len(), 1);
    // The factors of a source written through parentheses multiply; a sum
    // of noise sources alone has no value either.
    assert_eq!(found[1].0, None);
    let (_, sources) = &found[1];
    assert_eq!(sources.len(), 2);
    let factor = sources[0].factor.as_ref().expect("the factor");
    let ExprKind::Binary { op, lhs, rhs } = &factor.kind else {
        panic!("a product of the factors: {factor:?}")
    };
    assert_eq!((*op, factor.ty), (sema::BinaryOp::Mul, Type::Real));
    // The parameter outside the parentheses, and the factor within it.
    let operands = [lhs, rhs];
    assert_eq!(
        operands
            .iter()
            .filter(|expr| matches!(expr.kind, ExprKind::Param(_)))
            .count(),
        1,
        "{factor:?}"
    );
    assert!(
        operands
            .iter()
            .any(|expr| matches!(expr.kind, ExprKind::Const(Number::Real(2.0)))),
        "{factor:?}"
    );
    assert_eq!(sources[1].factor, None);
    // A contribution without a noise function is as it was: a value, and
    // no source.
    let (Some(value), sources) = &found[2] else {
        panic!("a value")
    };
    assert!(matches!(
        &value.kind,
        ExprKind::Binary {
            op: sema::BinaryOp::Div,
            ..
        }
    ));
    assert!(sources.is_empty());
    assert_eq!(contributions(module).len(), 1);
}

#[test]
fn a_noise_function_outside_a_contribution_to_a_flow_is_reported_where_it_stands() {
    for (body, needle, kind, message) in [
        // Assigned to a variable, or an operand of another expression.
        (
            "x = white_noise(r);",
            "white_noise(r)",
            Kind::InvalidContext,
            "`white_noise` is a noise function",
        ),
        // A table function too, with its pattern left unread.
        (
            "x = noise_table_log('{1.0, 1e-20}, \"fn\");",
            "noise_table_log('{1.0, 1e-20}, \"fn\")",
            Kind::InvalidContext,
            "`noise_table_log` is a noise function",
        ),
        (
            "I(a, b) <+ ddt(white_noise(r));",
            "white_noise(r)",
            Kind::InvalidContext,
            "`white_noise` is a noise function",
        ),
        (
            "I(a, b) <+ (V(a, b) > 0.0) ? white_noise(r) : 0.0;",
            "white_noise(r)",
            Kind::InvalidContext,
            "`white_noise` is a noise function",
        ),
        (
            "I(a, b) <+ V(a, b) / r + (1.0 + white_noise(r)) * 2.0;",
            "white_noise(r)",
            Kind::InvalidContext,
            "`white_noise` is a noise function",
        ),
        (
            "if (white_noise(r) > 0.0) I(a, b) <+ V(a, b) / r;",
            "white_noise(r)",
            Kind::InvalidContext,
            "`white_noise` is a noise function",
        ),
        // Multiplied by another noise function, subtracted, negated, divided.
        (
            "I(a, b) <+ white_noise(r) * flicker_noise(r, 1.0);",
            "white_noise(r) * flicker_noise(r, 1.0)",
            Kind::InvalidContext,
            "two noise functions are multiplied",
        ),
        (
            "I(a, b) <+ V(a, b) / r - white_noise(r);",
            "white_noise(r)",
            Kind::InvalidContext,
            "a noise function is added to the flow of a branch and is not subtracted",
        ),
        (
            "I(a, b) <+ -white_noise(r);",
            "-white_noise(r)",
            Kind::InvalidContext,
            "a noise function is negated",
        ),
        (
            "I(a, b) <+ white_noise(r) / 2.0;",
            "white_noise(r) / 2.0",
            Kind::InvalidContext,
            "a noise function is divided by an expression",
        ),
        (
            "I(a, b) <+ 2.0 / white_noise(r);",
            "2.0 / white_noise(r)",
            Kind::InvalidContext,
            "a noise function stands in a denominator",
        ),
        // Contributed to a potential.
        (
            "V(a, b) <+ r * I(a, b) + white_noise(r);",
            "white_noise(r)",
            Kind::InvalidContext,
            "a noise source is contributed to the flow of a branch, not to its potential",
        ),
        // Another number of arguments, or a name that is no string.
        (
            "I(a, b) <+ white_noise();",
            "white_noise()",
            Kind::InvalidCall,
            "`white_noise` takes from 1 to 2 arguments, found 0",
        ),
        (
            "I(a, b) <+ white_noise(r, \"a\", \"b\");",
            "white_noise(r, \"a\", \"b\")",
            Kind::InvalidCall,
            "`white_noise` takes from 1 to 2 arguments, found 3",
        ),
        (
            "I(a, b) <+ flicker_noise(r);",
            "flicker_noise(r)",
            Kind::InvalidCall,
            "`flicker_noise` takes from 2 to 3 arguments, found 1",
        ),
        (
            "I(a, b) <+ white_noise(r, r);",
            "r);",
            Kind::TypeMismatch,
            "the last argument of `white_noise` is the name of the noise source, a string",
        ),
    ] {
        let text = framed(&format!("    {body}\n"));
        let (found, at, reported) = one_diagnostic(&text);
        assert_eq!(found, kind, "{body}: {reported}");
        assert_eq!(at, place(&text, needle), "{body}: {reported}");
        assert!(reported.starts_with(message), "{body}: {reported}");
    }
}

const SMOOTH_ABS: &str = include_str!("fixtures/analog/smooth_abs.va");
const HORNER: &str = include_str!("fixtures/analog/horner.va");
const SOFT_STEP: &str = include_str!("fixtures/analog/soft_step.va");
const FOR_SERIES: &str = include_str!("fixtures/analog/for_series.va");
const REPEAT_SERIES: &str = include_str!("fixtures/analog/repeat_series.va");
const WHILE_SERIES: &str = include_str!("fixtures/analog/while_series.va");

/// A module with the analog functions `functions` before an analog block
/// that holds `body`.
fn with_functions(functions: &str, body: &str) -> String {
    format!(
        concat!(
            "`include \"disciplines.vams\"\n",
            "module m(a, b);\n",
            "  inout a, b;\n",
            "  electrical a, b;\n",
            "  parameter real r = 1.0;\n",
            "  real x, y, z;\n",
            "  integer i, n;\n",
            "{}",
            "  analog begin\n",
            "{}",
            "  end\n",
            "endmodule\n",
        ),
        functions, body
    )
}

/// The one-based line and column of the first place `needle` is in `text`
/// after the analog block begins.
fn place_in_body(text: &str, needle: &str) -> (usize, usize) {
    let at = text.find("analog begin\n").expect("the analog block") + "analog begin\n".len();
    let at = at
        + text[at..]
            .find(needle)
            .unwrap_or_else(|| panic!("{needle:?} is in the analog block"));
    let before = &text[..at];
    (
        before.matches('\n').count() + 1,
        before.rsplit('\n').next().unwrap_or("").chars().count() + 1,
    )
}

/// Whether the module still holds a call of one of its analog functions.
fn calls_user_function(module: &Module) -> bool {
    all_expressions(module).iter().any(|expr| {
        matches!(
            &expr.kind,
            ExprKind::Call {
                function: Function::User(_),
                ..
            }
        )
    })
}

/// The names of the variables a statement assigns to, and the variable each
/// value reads, for the assignments of the analog blocks: `(target, read)`.
fn assigned_names<'a>(module: &'a Module, statement: &Stmt) -> Vec<(&'a str, Option<&'a str>)> {
    let mut found = Vec::new();
    let mut all = Vec::new();
    statements(statement, &mut all);
    for statement in all {
        if let StmtKind::Assignment { target, value } = &statement.kind {
            let read = match &value.kind {
                ExprKind::Var(variable) => Some(module[*variable].name.name.as_str()),
                _ => None,
            };
            found.push((module[*target].name.name.as_str(), read));
        }
    }
    found
}

#[test]
fn the_function_and_loop_fixtures_lower_to_the_hir_with_no_diagnostic() {
    for (file, text, functions) in [
        ("smooth_abs.va", SMOOTH_ABS, 1),
        ("horner.va", HORNER, 1),
        ("soft_step.va", SOFT_STEP, 2),
        ("for_series.va", FOR_SERIES, 0),
        ("repeat_series.va", REPEAT_SERIES, 0),
        ("while_series.va", WHILE_SERIES, 0),
    ] {
        let (out, _, analyzed) = lower(file, text);
        assert!(!analyzed.has_errors(), "{file}: {}", analyzed.render(&out));
        let module = model(&analyzed);
        assert_eq!(module.functions.len(), functions, "{file}");
        assert_eq!(module.analog.len(), 1, "{file}");
        // Every call is inlined: the HIR hands on none.
        assert!(!calls_user_function(module), "{file}");
        for function in &module.functions {
            let loc = out.source_map().lookup(function.span.lo).expect("located");
            assert_eq!(out.source_map().file(loc.file).name(), file);
            assert_eq!(module[function.result].name.name, function.name.name);
            assert_eq!(module[function.result].ty, function.returns);
        }
        let map = out.source_map();
        for var in &module.vars {
            assert!(
                map.lookup(var.span.lo).is_some(),
                "{file}: {}",
                var.name.name
            );
        }
    }

    // The output argument: its copy starts at zero, the body writes it, and
    // its last value goes to the variable of the module.
    let (out, _, analyzed) = lower("smooth_abs.va", SMOOTH_ABS);
    let module = model(&analyzed);
    let [function] = &module.functions[..] else {
        panic!("one function")
    };
    assert_eq!(function.name.name, "smooth_abs");
    assert_eq!(function.returns, Type::Real);
    let directions: Vec<(&str, Direction)> = function
        .arguments
        .iter()
        .map(|argument| (argument.name.name.as_str(), argument.direction))
        .collect();
    assert_eq!(
        directions,
        [
            ("x", Direction::Input),
            ("width", Direction::Input),
            ("slope", Direction::Output)
        ]
    );
    assert!(function.locals.is_empty());
    let StmtKind::Block(block) = &module.analog[0].statement.kind else {
        panic!("a block")
    };
    let assigned = assigned_names(module, &module.analog[0].statement);
    let slopes: Vec<&(&str, Option<&str>)> = assigned
        .iter()
        .filter(|(name, _)| *name == "slope")
        .collect();
    // The copy at zero, the three the body writes, and the one written back.
    assert_eq!(slopes.len(), 5, "{assigned:?}");
    // The copy of the argument starts at zero, and the module's slope is
    // the copy, written back after the body.
    let zero = assigned
        .iter()
        .position(|(name, _)| *name == "slope")
        .expect("the copy of the output argument");
    assert!(
        matches!(&block[zero].kind, StmtKind::Assignment { value, .. } if value.kind == ExprKind::Const(Number::Real(0.0))),
        "{:?}",
        block[zero]
    );
    let last = slopes.last().expect("the copy back");
    assert_eq!(last.1, Some("slope"));
    // The if of the body stands in the analog block with its three paths,
    // after the three arguments are bound.
    let index = block
        .iter()
        .position(|statement| matches!(statement.kind, StmtKind::If { .. }))
        .expect("the if of the body");
    assert!(
        index > zero,
        "the output argument is initialized before the body"
    );
    assert!(
        matches!(&block[index].kind, StmtKind::If { arms, otherwise: Some(_) } if arms.len() == 2),
        "{:?}",
        block[index]
    );
    let loc = out
        .source_map()
        .lookup(block[index].span.lo)
        .expect("located");
    assert_eq!((loc.line, loc.column), place(SMOOTH_ABS, "if (x > width)"));

    // The inout argument: its copy starts at the variable of the module,
    // and goes back to it.
    let (_, _, analyzed) = lower("horner.va", HORNER);
    let module = model(&analyzed);
    let [function] = &module.functions[..] else {
        panic!("one function")
    };
    assert_eq!(
        module[function.locals[0]].name.name, "t",
        "the local variable of the body"
    );
    let assigned = assigned_names(module, &module.analog[0].statement);
    let totals: Vec<&(&str, Option<&str>)> = assigned
        .iter()
        .filter(|(name, _)| *name == "total")
        .collect();
    assert_eq!(totals.len(), 2, "{assigned:?}");
    assert_eq!(totals[0].1, Some("travel"), "the copy carries the value in");
    assert_eq!(
        totals[1].1, None,
        "the body adds to the copy: {:?}",
        assigned
    );
    let travel: Vec<&(&str, Option<&str>)> = assigned
        .iter()
        .filter(|(name, _)| *name == "travel")
        .collect();
    assert_eq!(travel.len(), 2, "{assigned:?}");
    assert_eq!(
        travel[1].1,
        Some("total"),
        "the copy goes back to the variable"
    );
    // The module's variable keeps its own identity, and the copies are
    // apart from the variables of the function.
    let module_travel = module.var("travel").expect("travel");
    assert_eq!(module[module_travel].depth, 0);
    let function_total = function.arguments[5].variable;
    assert_eq!(module[function_total].depth, 1);

    // Nested calls, and one function at two places: four bodies in all.
    let (out, _, analyzed) = lower("soft_step.va", SOFT_STEP);
    let module = model(&analyzed);
    assert_eq!(
        module
            .functions
            .iter()
            .map(|f| f.name.name.as_str())
            .collect::<Vec<_>>(),
        ["softplus", "step"]
    );
    let assigned = assigned_names(module, &module.analog[0].statement);
    let steps = assigned.iter().filter(|(name, _)| *name == "step").count();
    let softpluses = assigned
        .iter()
        .filter(|(name, _)| *name == "softplus")
        .count();
    // Both calls of step contain two calls of softplus. Each initializes
    // its return variable and then writes the return value.
    assert_eq!((steps, softpluses), (4, 8), "{assigned:?}");
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));

    // The loops, as the stage typed them.
    for (file, text, kind, initial, step) in [
        ("for_series.va", FOR_SERIES, LoopKind::For, true, true),
        (
            "repeat_series.va",
            REPEAT_SERIES,
            LoopKind::Repeat,
            false,
            false,
        ),
        (
            "while_series.va",
            WHILE_SERIES,
            LoopKind::While,
            false,
            false,
        ),
    ] {
        let (out, _, analyzed) = lower(file, text);
        let module = model(&analyzed);
        let loops: Vec<&sema::LoopStmt> = all_statements(module)
            .into_iter()
            .filter_map(|statement| match &statement.kind {
                StmtKind::Loop(loop_stmt) => Some(loop_stmt),
                _ => None,
            })
            .collect();
        let [loop_stmt] = &loops[..] else {
            panic!("{file}: one loop")
        };
        assert_eq!(loop_stmt.kind, kind, "{file}");
        assert_eq!(loop_stmt.initial.is_some(), initial, "{file}");
        assert_eq!(loop_stmt.step.is_some(), step, "{file}");
        for part in [loop_stmt.initial.as_deref(), loop_stmt.step.as_deref()]
            .into_iter()
            .flatten()
        {
            assert!(matches!(part.kind, StmtKind::Assignment { .. }), "{file}");
        }
        let loc = out
            .source_map()
            .lookup(loop_stmt.condition.span.lo)
            .expect("located");
        let (line, column) = place(
            text,
            match kind {
                LoopKind::For => "i < 5",
                LoopKind::Repeat => "(4)",
                LoopKind::While => "i < terms",
            },
        );
        assert_eq!(
            (loc.line, loc.column),
            (line, column + usize::from(kind == LoopKind::Repeat)),
            "{file}"
        );
    }
}

#[test]
fn a_call_is_inlined_with_its_own_copy_of_the_arguments_the_locals_and_the_result() {
    let text = with_functions(
        concat!(
            "  analog function real f;\n",
            "    input x;\n",
            "    real x;\n",
            "    real t;\n",
            "    begin\n",
            "      t = 3.0;\n",
            "      f = t * x + 1.0;\n",
            "    end\n",
            "  endfunction\n",
            "  analog function integer g;\n",
            "    input x;\n",
            "    integer x;\n",
            "    begin g = x + 1; end\n",
            "  endfunction\n",
        ),
        "    y = f(r) + f(2.0 * r);\n    z = g(2.6) + i;\n    I(a, b) <+ y * z;\n",
    );
    let (out, _, analyzed) = lower("m.va", &text);
    let module = model(&analyzed);
    assert_eq!(module.functions.len(), 2);
    let f = module.function("f").expect("f");
    let g = module.function("g").expect("g");
    assert_eq!(module[f].returns, Type::Real);
    assert_eq!(module[g].returns, Type::Integer);
    assert_eq!(
        module[f]
            .locals
            .iter()
            .map(|id| module[*id].name.name.as_str())
            .collect::<Vec<_>>(),
        vec!["t"]
    );
    // The analog block, as inlined: two copies of f, one of g.
    let writes = assignments(module);
    let writes_to = |name: &str| {
        writes
            .iter()
            .copied()
            .filter(|(id, _)| module[*id].name.name == name)
            .collect::<Vec<_>>()
    };
    let args = writes_to("x");
    let [(x1, first), (x2, second), (_, integer_arg)] = args.as_slice() else {
        panic!("three input arguments: {args:?}")
    };
    assert_ne!(x1, x2);
    assert!(matches!(first.kind, ExprKind::Param(id) if module[id].name.name == "r"));
    assert!(matches!(
        second.kind,
        ExprKind::Binary {
            op: BinaryOp::Mul,
            ..
        }
    ));
    assert!(
        matches!(&integer_arg.kind, ExprKind::Convert { to: Type::Integer, operand } if operand.kind == ExprKind::Const(Number::Real(2.6)))
    );

    let locals = writes_to("t");
    let [(t1, _), (t2, _)] = locals.as_slice() else {
        panic!("two local variables: {locals:?}")
    };
    assert_ne!(t1, t2);
    let returns = writes_to("f");
    let [(f1, zero1), (ret1, _), (f2, zero2), (ret2, _)] = returns.as_slice() else {
        panic!("two return variables: {returns:?}")
    };
    assert_eq!((f1, f2), (ret1, ret2));
    assert_ne!(f1, f2);
    for value in [zero1, zero2] {
        assert_eq!(value.kind, ExprKind::Const(Number::Real(0.0)));
    }
    for copy in [x1, t1, f1, x2, t2, f2] {
        assert_eq!(module[*copy].depth, 1);
        assert!(out.source_map().lookup(module[*copy].span.lo).is_some());
    }
    let integer_returns = writes_to("g");
    let [(g, zero), (returned, _)] = integer_returns.as_slice() else {
        panic!("one integer return variable")
    };
    assert_eq!(g, returned);
    assert_eq!(zero.kind, ExprKind::Const(Number::Int(0)));
    let all = all_expressions(module);
    for result in [f1, f2, g] {
        assert!(all.iter().any(|expr| expr.kind == ExprKind::Var(*result)));
    }
}

/// A chain of individually small function bodies. The caller chooses
/// the statement enclosing each assignment to test different nesting forms.
fn function_chain(count: usize, open: &str, close: &str) -> String {
    (0..count)
        .map(|index| {
            let rhs = if index + 1 == count {
                "t".to_owned()
            } else {
                format!("f{}(t)", index + 1)
            };
            format!("analog function real f{index}; input t; real t;\n{open} f{index} = {rhs}; {close}\nendfunction\n")
        })
        .collect()
}

#[test]
fn inlining_bounds_the_combined_nesting_at_the_call_site() {
    for (open, close) in [
        ("begin ".repeat(15), "end ".repeat(15)),
        ("if (t) ".repeat(8), String::new()),
        ("repeat (1) ".repeat(8), String::new()),
        ("case (t) default: ".repeat(8), "endcase ".repeat(8)),
    ] {
        let accepted = with_functions(&function_chain(3, &open, &close), "I(a,b) <+ f0(V(a,b));");
        let (out, _, analyzed) = lower("inside.va", &accepted);
        assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
        let lowered = compactc::ad::lower(model(&analyzed), &compactc::ad::Options::default());
        assert!(!lowered.has_errors(), "{}", lowered.render(&out));

        let text = with_functions(&function_chain(10, &open, &close), "I(a,b) <+ f0(V(a,b));");
        let (out, _, analyzed) = lower("outside.va", &text);
        let diagnostics: Vec<_> = analyzed.diagnostics().iter().collect();
        let [diag] = diagnostics.as_slice() else {
            panic!("{}", analyzed.render(&out))
        };
        let (_, line, column) = anchored(&out, diag);
        let site = &text.lines().nth(line - 1).unwrap()[column - 1..];
        let name = site.split_once("(t)").expect("a nested call").0;
        assert_eq!(diag.kind, Kind::Unsupported);
        assert_eq!(
            diag.message,
            format!("inlining `{name}` here would exceed the combined nesting limit of 128 levels")
        );
    }
}

#[test]
fn independent_deep_statements_do_not_use_each_others_nesting_budget() {
    let (open, close) = ("begin ".repeat(65), "end ".repeat(65));
    let functions = format!(
        "{}analog function real outer; input t; real t;
           begin {open} outer = t; {close} outer = f0(t); end endfunction\n",
        function_chain(1, &open, &close),
    );
    let text = with_functions(&functions, "I(a,b) <+ outer(V(a,b));");
    let (out, _, analyzed) = lower("sibling.va", &text);
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
    assert!(assignments(model(&analyzed))
        .iter()
        .any(|(id, _)| model(&analyzed)[*id].name.name == "f0"));
}

#[test]
fn calls_in_later_guards_account_for_the_generated_else_blocks() {
    let function = function_chain(1, "begin", "end");
    let body = format!("if (x) y=1;\n{}", "else if (f0(x)) y=2;\n".repeat(64));
    let (out, _, analyzed) = lower("guards.va", &with_functions(&function, &body));
    assert!(analyzed.has_errors());
    for diag in analyzed.diagnostics().iter() {
        assert_eq!(diag.kind, Kind::Unsupported);
        assert!(diag.message.contains("inlining `f0`"), "{}", diag.message);
        let (_, _, column) = anchored(&out, diag);
        assert_eq!(column, "else if (".len() + 1);
    }
}

#[test]
fn shallow_calls_reach_the_call_depth_and_module_body_limits() {
    let call = "x = f0(x);\n";
    for (count, sites, error) in [
        (32, 1, None),
        (33, 1, Some("nest more than 32 levels")),
        (1, 1024, None),
        (1, 1025, Some("expand to more than 1024 bodies")),
    ] {
        let text = with_functions(&function_chain(count, "begin", "end"), &call.repeat(sites));
        let (out, _, analyzed) = lower("calls.va", &text);
        let messages: Vec<_> = analyzed
            .diagnostics()
            .iter()
            .map(|diag| &diag.message)
            .collect();
        match error {
            None => assert!(messages.is_empty(), "{}", analyzed.render(&out)),
            Some(expected) => {
                assert_eq!(messages.len(), 1, "{}", analyzed.render(&out));
                assert!(messages[0].contains(expected), "{}", messages[0]);
            }
        }
    }
}

#[test]
fn refusing_a_deep_body_keeps_the_side_effects_of_its_arguments() {
    let functions = format!(
        "{}analog function real bump; inout t; real t; begin t=t+1; bump=t; end endfunction\n",
        function_chain(1, &"begin ".repeat(67), &"end ".repeat(67))
    );
    let body = format!(
        "{} y = f0(bump(x)); {}",
        "begin ".repeat(62),
        "end ".repeat(62)
    );
    let text = with_functions(&functions, &body);
    let (out, _, analyzed) = lower("arguments.va", &text);
    let diagnostics: Vec<_> = analyzed.diagnostics().iter().collect();
    let [diag] = diagnostics.as_slice() else {
        panic!("{}", analyzed.render(&out))
    };
    assert!(diag.message.contains("inlining `f0`"), "{}", diag.message);
    let (_, line, column) = anchored(&out, diag);
    assert_eq!((line, column), place(&text, "f0(bump(x))"));
    let module = model(&analyzed);
    let writes = assignments(module);
    assert!(
        writes.iter().any(|(id, _)| module[*id].name.name == "x"),
        "bump copies back"
    );
    assert!(
        writes.iter().all(|(id, _)| module[*id].name.name != "f0"),
        "the outer body was omitted"
    );
}

#[test]
fn a_call_is_reported_where_it_is_written_when_it_cannot_be_typed() {
    let functions = concat!(
        "  analog function real f;\n",
        "    input x;\n",
        "    real x;\n",
        "    begin f = x; end\n",
        "  endfunction\n",
        "  analog function real g;\n",
        "    input x;\n",
        "    output y;\n",
        "    real x, y;\n",
        "    begin g = x; y = 2.0 * x; end\n",
        "  endfunction\n",
    );
    for (body, needle, kind, message) in [
        (
            "x = f(1.0, 2.0);\n",
            "f(1.0, 2.0)",
            Kind::InvalidCall,
            "`f` takes 1 argument, found 2",
        ),
        (
            "x = f();\n",
            "f()",
            Kind::InvalidCall,
            "`f` takes 1 argument, found 0",
        ),
        (
            "x = g(1.0, 2.0);\n",
            "2.0",
            Kind::TypeMismatch,
            "argument 2 of `g` is its output argument `y`, which takes a variable alone, as the function assigns to it",
        ),
        (
            "x = g(1.0, r);\n",
            "r",
            Kind::TypeMismatch,
            "argument 2 of `g` is its output argument `y`, which takes a variable alone, as the function assigns to it",
        ),
        (
            "x = g(1.0, a);\n",
            "a",
            Kind::TypeMismatch,
            "argument 2 of `g` is its output argument `y`, which takes a variable alone, as the function assigns to it",
        ),
        (
            "x = g(1.0, nosuch);\n",
            "nosuch",
            Kind::TypeMismatch,
            "argument 2 of `g` is its output argument `y`, which takes a variable alone, as the function assigns to it",
        ),
        (
            "x = f;\n",
            "f",
            Kind::InvalidCall,
            "`f` is an analog function: call it, as in `f(x)`",
        ),
        (
            "f = 1.0;\n",
            "f",
            Kind::InvalidAssignment,
            "`f` is an analog function: assign to a variable, and give `f` its value inside the function",
        ),
    ] {
        let text = with_functions(functions, &format!("    {body}"));
        let (found, at, found_message) = one_diagnostic(&text);
        let (line, column) = place_in_body(&text, needle);
        assert_eq!((found, at), (kind, (line, column)), "{body}: {found_message}");
        assert_eq!(found_message, message, "{body}");
    }
}

#[test]
fn a_loop_is_typed_with_its_assignments_its_condition_and_its_body() {
    let text = framed(concat!(
        "    i = 0;\n",
        "    for (i = 0; i < 3; i = i + 1) begin x = x + V(a, b); end\n",
        "    while (i > 0) i = i - 1;\n",
        "    repeat (2) ;\n",
        "    I(a, b) <+ x;\n",
    ));
    let (out, _, analyzed) = lower("m.va", &text);
    let module = model(&analyzed);
    let loops: Vec<&sema::LoopStmt> = all_statements(module)
        .into_iter()
        .filter_map(|statement| match &statement.kind {
            StmtKind::Loop(loop_stmt) => Some(loop_stmt),
            _ => None,
        })
        .collect();
    assert_eq!(loops.len(), 3);
    let [for_loop, while_loop, repeat_loop] = &loops[..] else {
        panic!("three loops")
    };
    assert_eq!(
        (for_loop.kind, while_loop.kind, repeat_loop.kind),
        (LoopKind::For, LoopKind::While, LoopKind::Repeat)
    );
    // The first assignment of the for loop is a statement of its own, at
    // its place in the header.
    let initial = for_loop.initial.as_deref().expect("the first assignment");
    let loc = out.source_map().lookup(initial.span.lo).expect("located");
    let (line, column) = place_after(&text, "for (i = 0;", "for (".chars().count());
    assert_eq!((loc.line, loc.column), (line, column));
    let StmtKind::Assignment { target, value } = &initial.kind else {
        panic!("an assignment")
    };
    assert_eq!(*target, module.var("i").expect("i"));
    assert_eq!(value.kind, ExprKind::Const(Number::Int(0)));
    let step = for_loop.step.as_deref().expect("the last assignment");
    let StmtKind::Assignment { value, .. } = &step.kind else {
        panic!("an assignment")
    };
    assert!(matches!(
        &value.kind,
        ExprKind::Binary {
            op: BinaryOp::Add,
            ..
        }
    ));
    assert_eq!(for_loop.condition.ty, Type::Integer);
    assert!(matches!(repeat_loop.body.kind, StmtKind::Null));
    assert_eq!(repeat_loop.condition.ty, Type::Integer);
    // The statements of the loops are part of the analog block: the block,
    // its five statements, the three bodies, and the two assignments of the
    // header of the for loop.
    assert_eq!(all_statements(module).len(), 12);
}

#[test]
fn what_the_analog_functions_shall_not_hold_is_reported_in_them() {
    for (body, needle, kind, message) in [
        (
            "f = V(a);\n",
            "V(a)",
            Kind::InvalidContext,
            "an access function shall not be used in an analog function (4.7.1)",
        ),
        (
            "f = ddt(x);\n",
            "ddt(x)",
            Kind::InvalidContext,
            "the analog operator `ddt` shall not be used in an analog function",
        ),
        (
            "f = limexp(x);\n",
            "limexp(x)",
            Kind::InvalidContext,
            "the analog operator `limexp` shall not be used in an analog function",
        ),
        (
            "I(a, b) <+ x;\n",
            "I(a, b) <+ x;",
            Kind::InvalidContext,
            "a contribution shall not stand in an analog function",
        ),
        (
            "begin : named f = x; end\n",
            "named",
            Kind::InvalidContext,
            "an analog function shall not use a named block, and `named` is one (4.7.1)",
        ),
        (
            "f = y + 1.0;\n",
            "y + 1.0",
            Kind::Undeclared,
            "`y` is not a declared parameter or variable: an analog function reads its arguments, its own variables and the parameters of the module alone (4.7.1)",
        ),
        (
            "f = white_noise(1.0);\n",
            "white_noise(1.0)",
            Kind::InvalidContext,
            "`white_noise` is a noise function, which stands in a contribution to a flow alone, added to it or multiplied by factors, as in `I(a, b) <+ k * white_noise(p)`",
        ),
    ] {
        let text = with_functions(
            &format!(
                concat!(
                    "  analog function real f;\n",
                    "    input x;\n",
                    "    real x;\n",
                    "    begin\n",
                    "      {}\n",
                    "    end\n",
                    "  endfunction\n",
                ),
                body.trim_end()
            ),
            "    y = f(r);\n",
        );
        let (found, at, found_message) = one_diagnostic(&text);
        let (line, column) = place(&text, needle);
        assert_eq!((found, at), (kind, (line, column)), "{body}: {found_message}");
        assert_eq!(found_message, message, "{body}");
        // The call of the function is inlined all the same, with what was
        // left out of the body.
        let (out, _, analyzed) = lower_any("m.va", &text);
        assert!(analyzed.has_errors());
        assert!(!model(&analyzed).analog.is_empty(), "{body}: {}", analyzed.render(&out));
    }
}

#[test]
fn an_analog_function_is_declared_with_arguments_typed_in_its_body() {
    for (functions, needle, kind, message) in [
        (
            "  analog function real f; input r; f=1; endfunction\n",
            "input r;",
            Kind::Undeclared,
            "the argument `r` of the analog function `f` has no declaration in the body giving its type: declare it there, as in `real r` (4.7.1)",
        ),
        (
            "  analog function real f; input f; f=f+1; endfunction\n",
            "input f;",
            Kind::Redeclared,
            "the argument `f` has the same name as the result of the analog function (4.7.1)",
        ),
        (
            concat!(
                "  analog function real f;\n",
                "    input x;\n",
                "    begin f = 1.0; end\n",
                "  endfunction\n",
            ),
            "input x;",
            Kind::Undeclared,
            "the argument `x` of the analog function `f` has no declaration in the body giving its type: declare it there, as in `real x` (4.7.1)",
        ),
        (
            concat!(
                "  analog function real f;\n",
                "    input x;\n",
                "    parameter real x = 1.0;\n",
                "    begin f = x; end\n",
                "  endfunction\n",
            ),
            "input x;",
            Kind::InvalidAssignment,
            "the argument `x` of the analog function `f` is assigned by a call, and shall be declared as a variable, not as a parameter",
        ),
        (
            concat!(
                "  analog function real f;\n",
                "    input x, x;\n",
                "    real x;\n",
                "    begin f = x; end\n",
                "  endfunction\n",
            ),
            "input x, x;",
            Kind::Redeclared,
            "`x` is declared a second time in the same scope",
        ),
        (
            concat!(
                "  analog function real f;\n",
                "    begin f = 1.0; end\n",
                "  endfunction\n",
            ),
            "f;",
            Kind::InvalidCall,
            "the analog function `f` shall have at least one argument, as in `input x;` (4.7.1)",
        ),
        (
            concat!(
                "  analog function real f;\n",
                "    input x;\n",
                "    real x;\n",
                "    real f;\n",
                "    begin f = x; end\n",
                "  endfunction\n",
            ),
            "real f;",
            Kind::Redeclared,
            "`f` is declared a second time in the same scope",
        ),
    ] {
        let call = if message.contains("at least one argument") {
            "    y = f();\n"
        } else {
            "    y = f(r);\n"
        };
        let text = with_functions(functions, call);
        let (found, at, found_message) = one_diagnostic(&text);
        // The second of two names of one declaration, and a function
        // without arguments, are reported at the name itself.
        let (line, column) = match needle {
            "input x, x;" => place_after(&text, needle, "input x, ".chars().count()),
            "f;" => place_after(&text, "real f;", "real ".chars().count()),
            "real f;" => place_after(&text, "    real f;", "    real ".chars().count()),
            "input x;" | "input f;" | "input r;" => place_after(&text, needle, "input ".chars().count()),
            _ => place(&text, needle),
        };
        assert_eq!((found, at), (kind, (line, column)), "{found_message}");
        assert_eq!(found_message, message);
    }
    // A parameter of the module is read in a function wherever it is
    // declared, and a parameter of the function shadows it.
    let text = with_functions(
        concat!(
            "  analog function real f;\n",
            "    input x;\n",
            "    real x;\n",
            "    parameter real r = 2.0;\n",
            "    begin f = r * x; end\n",
            "  endfunction\n",
        ),
        "    y = f(r);\n",
    );
    let (out, _, analyzed) = lower("m.va", &text);
    let module = model(&analyzed);
    let local = module
        .params
        .iter()
        .find(|param| param.name.name == "r" && param.depth == 1)
        .expect("the parameter of the function");
    assert_eq!(
        (local.ty, local.value),
        (Type::Real, Some(Number::Real(2.0))),
        "{}",
        analyzed.render(&out)
    );
    assert_eq!(
        module.params.iter().filter(|p| p.name.name == "r").count(),
        2
    );
    let f = module.function("f").expect("f");
    let StmtKind::Block(block) = &module[f].statement.kind else {
        panic!("a block")
    };
    let StmtKind::Assignment { value, .. } = &block[0].kind else {
        panic!("an assignment")
    };
    let ExprKind::Binary { lhs, .. } = &value.kind else {
        panic!("a product")
    };
    assert!(matches!(&lhs.kind, ExprKind::Param(id) if module[*id].depth == 1));
}

#[test]
fn a_function_that_calls_itself_directly_or_indirectly_is_reported_at_the_call() {
    let (out, _, analyzed) = lower_any(
        "m.va",
        &with_functions(
            concat!(
                "  analog function real f;\n",
                "    input x;\n",
                "    real x;\n",
                "    begin f = x * f(x - 1.0); end\n",
                "  endfunction\n",
            ),
            "    y = f(r);\n",
        ),
    );
    let [(kind, line, column)] = anchors(&out, &analyzed)[..] else {
        panic!("one diagnostic: {}", analyzed.render(&out))
    };
    let text = with_functions(
        concat!(
            "  analog function real f;\n",
            "    input x;\n",
            "    real x;\n",
            "    begin f = x * f(x - 1.0); end\n",
            "  endfunction\n",
        ),
        "    y = f(r);\n",
    );
    assert_eq!(kind, Kind::InvalidCall);
    assert_eq!((line, column), place(&text, "f(x - 1.0)"));
    assert_eq!(
        analyzed.diagnostics().iter().map(|d| d.message.as_str()).collect::<Vec<_>>(),
        ["the analog function `f` calls itself: an analog function shall not call itself, directly or indirectly (4.7.3)"]
    );

    let text = with_functions(
        concat!(
            "  analog function real even;\n",
            "    input x;\n",
            "    real x;\n",
            "    begin even = x < 1.0 ? 1.0 : odd(x - 1.0); end\n",
            "  endfunction\n",
            "  analog function real odd;\n",
            "    input x;\n",
            "    real x;\n",
            "    begin odd = x < 1.0 ? 0.0 : even(x - 1.0); end\n",
            "  endfunction\n",
        ),
        "    y = even(i);\n",
    );
    let (out, parsed, analyzed) = lower_any("m.va", &text);
    assert!(!parsed.has_errors(), "{}", parsed.render(&out));
    let found = anchors(&out, &analyzed);
    assert_eq!(found.len(), 2, "{}", analyzed.render(&out));
    assert_eq!(found[0].0, Kind::InvalidCall);
    assert_eq!((found[0].1, found[0].2), place(&text, "odd(x - 1.0)"));
    assert_eq!((found[1].1, found[1].2), place(&text, "even(x - 1.0)"));
    assert_eq!(
        analyzed.diagnostics().iter().map(|d| d.message.as_str()).collect::<Vec<_>>(),
        [
            "the analog function `even` calls `odd`, which calls `even` again, directly or through other analog functions: an analog function shall not call itself, directly or indirectly (4.7.3)",
            "the analog function `odd` calls `even`, which calls `odd` again, directly or through other analog functions: an analog function shall not call itself, directly or indirectly (4.7.3)",
        ]
    );
}

#[test]
fn a_cycle_of_calls_that_are_all_in_arguments_is_reported_as_recursion() {
    let text = with_functions(
        concat!(
            "  analog function real h;\n",
            "    input x;\n",
            "    real x;\n",
            "    begin h = x + 1.0; end\n",
            "  endfunction\n",
            "  analog function real aa;\n",
            "    input x;\n",
            "    real x;\n",
            "    begin aa = h(bb(x - 1.0)); end\n",
            "  endfunction\n",
            "  analog function real bb;\n",
            "    input x;\n",
            "    real x;\n",
            "    begin bb = h(aa(x - 1.0)); end\n",
            "  endfunction\n",
        ),
        "    y = aa(r);\n",
    );
    let (out, parsed, analyzed) = lower_any("m.va", &text);
    assert!(!parsed.has_errors(), "{}", parsed.render(&out));
    let found = anchors(&out, &analyzed);
    assert_eq!(found.len(), 2, "{}", analyzed.render(&out));
    for ((kind, line, column), call) in found.into_iter().zip(["bb(x - 1.0)", "aa(x - 1.0)"]) {
        assert_eq!(kind, Kind::InvalidCall);
        assert_eq!((line, column), place(&text, call));
    }
    assert!(
        analyzed
            .diagnostics()
            .iter()
            .all(|d| d.message.ends_with("(4.7.3)")),
        "{}",
        analyzed.render(&out)
    );
}

#[test]
fn recursion_in_a_message_or_finish_number_is_reported_at_the_call() {
    for task in [
        r#"$display("%d", f(x));"#,
        "$finish(f(x));",
        "$fatal(f(x));",
    ] {
        let text = with_functions(
            &format!("  analog function integer f; input x; integer x;\n    begin {task} f = x; end\n  endfunction\n"),
            "    y = f(1);\n",
        );
        let (out, parsed, analyzed) = lower_any("recursive_task.va", &text);
        assert!(!parsed.has_errors(), "{}", parsed.render(&out));
        let (line, column) = place(&text, "f(x)");
        assert_eq!(
            anchors(&out, &analyzed),
            [(Kind::InvalidCall, line, column)],
            "{task}"
        );
    }
}

#[test]
fn a_loop_shall_hold_no_contribution_and_no_analog_operator() {
    for (body, needle, kind, message) in [
        (
            "for (i = 0; i < 2; i = i + 1) I(a, b) <+ x;\n",
            "I(a, b) <+ x;",
            Kind::InvalidContext,
            "a contribution shall not stand in a loop",
        ),
        (
            "while (i > 0) begin I(a, b) <+ x; end\n",
            "I(a, b) <+ x;",
            Kind::InvalidContext,
            "a contribution shall not stand in a loop",
        ),
        (
            "repeat (2) begin if (x > 0.0) I(a, b) <+ x; end\n",
            "I(a, b) <+ x;",
            Kind::InvalidContext,
            "a contribution shall not stand in a loop",
        ),
        (
            "repeat (2) x = ddt(V(a, b));\n",
            "ddt(V(a, b))",
            Kind::InvalidContext,
            "the analog operator `ddt` shall not be used in a loop",
        ),
        (
            "for (i = 0; i < 2; i = i + 1) x = ddx(V(a, b), V(a));\n",
            "ddx(",
            Kind::InvalidContext,
            "the analog operator `ddx` shall not be used in a loop",
        ),
        (
            "for (i = limexp(0.0); i < 2; i = i + 1) x = i;\n",
            "limexp(0.0)",
            Kind::InvalidContext,
            "the analog operator `limexp` shall not be used in a loop",
        ),
        (
            "while (limexp(0.0)) x = i;\n",
            "limexp(0.0)",
            Kind::InvalidContext,
            "the analog operator `limexp` shall not be used in a loop",
        ),
        (
            "for (i = 0; i < 2; i = i + limexp(0.0)) x = i;\n",
            "limexp(0.0)",
            Kind::InvalidContext,
            "the analog operator `limexp` shall not be used in a loop",
        ),
        (
            "repeat (limexp(0.0)) x = i;\n",
            "limexp(0.0)",
            Kind::InvalidContext,
            "the analog operator `limexp` shall not be used in a loop",
        ),
        (
            "while (i > 0) x = limexp(x);\n",
            "limexp(x)",
            Kind::InvalidContext,
            "the analog operator `limexp` shall not be used in a loop",
        ),
    ] {
        let text = framed(&format!("    {body}"));
        let (found, at, found_message) = one_diagnostic(&text);
        let (line, column) = place(&text, needle);
        assert_eq!(
            (found, at),
            (kind, (line, column)),
            "{body}: {found_message}"
        );
        assert_eq!(found_message, message, "{body}");
    }
}

#[test]
fn a_call_stands_in_no_parameter_expression() {
    let text = with_functions(
        concat!(
            "  analog function real f;\n",
            "    input x;\n",
            "    real x;\n",
            "    begin f = x; end\n",
            "  endfunction\n",
        ),
        "",
    )
    .replace(
        "  real x, y, z;",
        "  real x, y, z;\n  parameter real k = f(1.0);",
    );
    let (found, at, message) = one_diagnostic(&text);
    assert_eq!(found, Kind::InvalidParameter);
    assert_eq!(at, place(&text, "f(1.0)"));
    assert_eq!(
        message,
        "the default of the parameter `k` is not a constant expression"
    );
}

#[test]
fn a_call_in_the_condition_or_the_step_of_a_loop_is_read_at_every_iteration() {
    let functions = concat!(
        "  analog function real f;\n",
        "    input x;\n",
        "    real x;\n",
        "    begin f = x + 1.0; end\n",
        "  endfunction\n",
    );
    let text = with_functions(
        functions,
        concat!(
            "    for (i = 0; i < f(n); i = f(i)) begin x = x + V(a, b); end\n",
            "    while (f(i) < 3.0) i = i - 1;\n",
            "    repeat (f(2)) x = 1.0;\n",
        ),
    );
    let (out, _, analyzed) = lower("m.va", &text);
    let module = model(&analyzed);
    let loops: Vec<&sema::LoopStmt> = all_statements(module)
        .into_iter()
        .filter_map(|statement| match &statement.kind {
            StmtKind::Loop(loop_stmt) => Some(loop_stmt),
            _ => None,
        })
        .collect();
    assert_eq!(loops.len(), 3, "{}", analyzed.render(&out));
    let [for_loop, while_loop, repeat_loop] = &loops[..] else {
        panic!("three loops")
    };
    assert_eq!(
        (for_loop.kind, while_loop.kind, repeat_loop.kind),
        (LoopKind::For, LoopKind::While, LoopKind::Repeat)
    );
    for loop_stmt in [for_loop, while_loop, repeat_loop] {
        assert!(!loop_stmt.condition_steps.is_empty());
    }
    assert!(for_loop.initial.is_some() && for_loop.step.is_some());
    // Four sites (three tests and a step), each with one inlined body.
    let names = assigned_names(module, &module.analog[0].statement);
    assert_eq!(names.iter().filter(|(name, _)| *name == "f").count(), 8);
}

#[test]
fn a_second_function_definition_is_reported_at_its_name() {
    let text = with_functions(
        "  analog function real twice; input x; real x; begin twice = 2*x; end endfunction\n\
           analog function integer twice; input x; integer x; begin twice = 9*x; end endfunction\n",
        "    y = twice(1);\n",
    );
    let (kind, at, message) = one_diagnostic(&text);
    assert_eq!(kind, Kind::Redeclared);
    assert_eq!(at, place_after(&text, "integer twice;", "integer ".len()));
    assert_eq!(
        message,
        "`twice` is declared a second time in the same scope"
    );
}

#[test]
fn analog_operator_guards_follow_dependencies_through_function_calls() {
    let functions = "analog function integer outer; input a; real a;
        begin outer=positive(a); end endfunction
      analog function integer positive; input a; real a;
        begin positive=a>0; end endfunction
      analog function real ambient; input a; real a;
        begin ambient=inner_temp(a); end endfunction
      analog function real inner_temp; input a; real a;
        begin inner_temp=a+$vt(); end endfunction\n";
    for (guard, valid) in [
        ("positive(3.0)", true),
        ("outer(r)", true),
        ("outer(V(a,b))", false),
        ("ambient(3)", false),
    ] {
        let text = with_functions(functions, &format!("if ({guard}) I(a,b) <+ ddt(V(a,b));"));
        let (out, _, analyzed) = lower("guard.va", &text);
        assert_eq!(
            !analyzed.has_errors(),
            valid,
            "{guard}: {}",
            analyzed.render(&out)
        );
        if !valid {
            let diagnostics: Vec<_> = analyzed.diagnostics().iter().collect();
            let [diagnostic] = diagnostics.as_slice() else {
                panic!("{}", analyzed.render(&out))
            };
            assert_eq!(diagnostic.kind, Kind::InvalidContext);
            assert!(diagnostic.message.contains("under a condition"), "{guard}");
        }
    }
}

#[test]
fn nested_calls_in_loop_conditions_expand_one_body_per_call_site() {
    let mut functions = String::from(
        "analog function integer f0; input v; integer v; begin f0=0; end endfunction\n",
    );
    for level in 1..=7 {
        let inner = level - 1;
        functions.push_str(&format!(
            "analog function integer f{level}; input v; integer v;
             begin while(f{inner}(v)) v=0; f{level}=0; end endfunction\n"
        ));
    }
    let text = with_functions(&functions, "while(f7(1)) x=0;");
    let (out, _, analyzed) = lower("nested.va", &text);
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
    let count = all_statements(model(&analyzed))
        .iter()
        .filter(|s| matches!(s.kind, StmtKind::Loop(_)))
        .count();
    assert_eq!(count, 8);
}

#[test]
fn noise_tables_are_lowered_with_their_pairs_sorted_by_frequency() {
    // The pairs need not be written in order (Accellera Verilog-AMS LRM,
    // 4.6.4.3): the HIR holds them sorted by frequency. A source is scaled
    // by the factors around its call, and its name may be given or left
    // out. An entry may be an expression of numbers alone.
    let text = framed(concat!(
        "    I(a, b) <+ V(a, b) / r\n",
        "      + noise_table('{1e3, 2e-22, 1.0, 2e-20, 10, 2e-21, 100.0, 2e-21 + 1e-22}, \"linear\")\n",
        "      + 2.0 * noise_table_log('{100, 1e-21, 1.0, 1e-20}) * r;\n",
        "    I(a, b) <+ noise_table('{0, 1e-20});\n",
    ));
    let (out, _, analyzed) = lower("m.va", &text);
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
    let module = model(&analyzed);
    let found = noise(module);
    let point = |frequency, power| NoisePoint { frequency, power };
    let [(Some(value), sources), (None, single)] = &found[..] else {
        panic!("two contributions: {found:?}")
    };
    assert_eq!(found.len(), 2);
    // The value is the term without a noise function, as before.
    assert!(matches!(
        &value.kind,
        ExprKind::Binary {
            op: sema::BinaryOp::Div,
            ..
        }
    ));
    assert_eq!(sources.len(), 2);
    assert_eq!(sources[0].function, NoiseFunction::Table);
    assert_eq!(sources[0].name.as_deref(), Some("linear"));
    assert_eq!(sources[0].power, None);
    assert_eq!(sources[0].exponent, None);
    assert_eq!(sources[0].factor, None);
    assert_eq!(
        sources[0].table,
        [
            point(1.0, 2e-20),
            point(10.0, 2e-21),
            point(100.0, 2e-21 + 1e-22),
            point(1e3, 2e-22),
        ]
    );
    assert_eq!(sources[1].function, NoiseFunction::TableLog);
    assert_eq!(sources[1].name, None);
    assert_eq!(sources[1].table, [point(1.0, 1e-20), point(100.0, 1e-21)]);
    // The factors before and after the call multiply, the number and the
    // parameter.
    let factor = sources[1].factor.as_ref().expect("the factor");
    let ExprKind::Binary { op, lhs, rhs } = &factor.kind else {
        panic!("a product of the factors: {factor:?}")
    };
    assert_eq!((*op, factor.ty), (sema::BinaryOp::Mul, Type::Real));
    assert!(matches!(lhs.kind, ExprKind::Const(Number::Real(2.0))));
    assert!(matches!(rhs.kind, ExprKind::Param(_)));
    // Each source keeps the place its call is written in, from the name of
    // the function to the closing parenthesis.
    for (source, call) in sources.iter().zip([
        "noise_table('{1e3, 2e-22, 1.0, 2e-20, 10, 2e-21, 100.0, 2e-21 + 1e-22}, \"linear\")",
        "noise_table_log('{100, 1e-21, 1.0, 1e-20})",
    ]) {
        assert_eq!(out.source_map().snippet(source.span), Some(call));
    }
    // A zero frequency is a point of a linear table, and one pair alone is
    // a table whose power is the same at every frequency.
    assert_eq!(single.len(), 1);
    assert_eq!(single[0].table, [point(0.0, 1e-20)]);
    // Every expression of the sources is written in the model file.
    for expr in all_expressions(module) {
        assert!(out.source_map().lookup(expr.span.lo).is_some(), "{expr:?}");
    }
}

#[test]
fn a_noise_table_is_checked_and_what_is_wrong_with_it_is_reported_where_it_stands() {
    let inline = "the input of `noise_table` shall be a table of frequencies and powers written inline, as in `noise_table('{1.0, 1e-20, 1e3, 1e-22})` (Accellera Verilog-AMS LRM, 4.6.4.3): the compiler does not support";
    let entry = "an entry of the table of `noise_table` shall be a number, or an expression of numbers alone, as the compiler evaluates the table when it compiles the model (Accellera Verilog-AMS LRM, 4.6.4.3): this one";
    for (body, needle, kind, message) in [
        // A file, an array or another expression as the input.
        (
            "I(a, b) <+ noise_table(\"table.dat\");",
            "\"table.dat\"",
            Kind::Unsupported,
            format!("{inline} a file as the input"),
        ),
        (
            "I(a, b) <+ noise_table(r);",
            "r);",
            Kind::Unsupported,
            format!("{inline} an array or another expression as the input"),
        ),
        (
            "I(a, b) <+ noise_table_log(2 * r);",
            "2 * r);",
            Kind::Unsupported,
            "the input of `noise_table_log` shall be a table of frequencies and powers written inline, as in `noise_table_log('{1.0, 1e-20, 1e3, 1e-22})` (Accellera Verilog-AMS LRM, 4.6.4.3): the compiler does not support an array or another expression as the input".to_owned(),
        ),
        // The shape of the table.
        (
            "I(a, b) <+ noise_table('{});",
            "'{}",
            Kind::InvalidCall,
            "the table of `noise_table` is empty: it shall hold a frequency and the power at it, at the least".to_owned(),
        ),
        (
            "I(a, b) <+ noise_table_log('{1.0, 1e-20, 1e3});",
            "'{1.0, 1e-20, 1e3}",
            Kind::InvalidCall,
            "the table of `noise_table_log` holds 3 entries, an odd number: each frequency is followed by the power at it".to_owned(),
        ),
        (
            "I(a, b) <+ noise_table('{1.0, 1e-20, 10, 1e-21, 1.0, 1e-22});",
            "1.0, 1e-22}",
            Kind::InvalidCall,
            "the table of `noise_table` gives the frequency 1.0 twice: each frequency shall be given once".to_owned(),
        ),
        // The values: negative, not finite, and zero where a logarithm is taken.
        (
            "I(a, b) <+ noise_table('{-1.0, 1e-20});",
            "-1.0",
            Kind::InvalidCall,
            "the frequency -1.0 of the table of `noise_table` is negative: a frequency and a power shall not be (Accellera Verilog-AMS LRM, 4.6.4.3)".to_owned(),
        ),
        (
            "I(a, b) <+ noise_table('{1.0, -1e-20});",
            "-1e-20",
            Kind::InvalidCall,
            "the power -1e-20 of the table of `noise_table` is negative: a frequency and a power shall not be (Accellera Verilog-AMS LRM, 4.6.4.3)".to_owned(),
        ),
        (
            "I(a, b) <+ noise_table('{1.0, 1e308 * 10});",
            "1e308 * 10",
            Kind::InvalidCall,
            "the power inf of the table of `noise_table` is not a finite number (Accellera Verilog-AMS LRM, 4.6.4.3)".to_owned(),
        ),
        (
            "I(a, b) <+ noise_table_log('{0, 1e-20});",
            "0, 1e-20}",
            Kind::InvalidCall,
            "the frequency 0.0 of the table of `noise_table_log` is zero: the logarithm the table interpolates in is undefined there (Accellera Verilog-AMS LRM, 4.6.4.4)".to_owned(),
        ),
        (
            "I(a, b) <+ noise_table_log('{1.0, 0});",
            "0}",
            Kind::InvalidCall,
            "the power 0.0 of the table of `noise_table_log` is zero: the logarithm the table interpolates in is undefined there (Accellera Verilog-AMS LRM, 4.6.4.4)".to_owned(),
        ),
        // An entry the compiler cannot evaluate when it compiles the model:
        // a parameter, a variable, a signal, or a value outside its domain.
        (
            "I(a, b) <+ noise_table('{r, 1e-20});",
            "r, 1e-20}",
            Kind::Unsupported,
            format!("{entry} reads a parameter, a variable or a signal, whose value an instance or a solution gives"),
        ),
        (
            "I(a, b) <+ noise_table('{1.0, x});",
            "x}",
            Kind::Unsupported,
            format!("{entry} reads a parameter, a variable or a signal, whose value an instance or a solution gives"),
        ),
        (
            "I(a, b) <+ noise_table('{1.0, V(a, b)});",
            "V(a, b)}",
            Kind::Unsupported,
            format!("{entry} reads a parameter, a variable or a signal, whose value an instance or a solution gives"),
        ),
        (
            "I(a, b) <+ noise_table('{1.0, ln(-1.0)});",
            "ln(-1.0)",
            Kind::Unsupported,
            format!("{entry} a constant function or power is evaluated outside its domain"),
        ),
        // The same call as any noise function: another number of arguments,
        // a name that is no string, and a contribution to a potential.
        (
            "I(a, b) <+ noise_table();",
            "noise_table()",
            Kind::InvalidCall,
            "`noise_table` takes from 1 to 2 arguments, found 0".to_owned(),
        ),
        (
            "I(a, b) <+ noise_table('{1, 1}, \"a\", \"b\");",
            "noise_table('{1, 1}, \"a\", \"b\")",
            Kind::InvalidCall,
            "`noise_table` takes from 1 to 2 arguments, found 3".to_owned(),
        ),
        (
            "I(a, b) <+ noise_table_log('{1, 1}, 1.0);",
            "1.0);",
            Kind::TypeMismatch,
            "the last argument of `noise_table_log` is the name of the noise source, a string".to_owned(),
        ),
        (
            "V(a, b) <+ r * I(a, b) + noise_table('{1, 1e-20});",
            "noise_table('{1, 1e-20})",
            Kind::InvalidContext,
            "a noise source is contributed to the flow of a branch, not to its potential".to_owned(),
        ),
        // An assignment pattern where no table function reads it.
        (
            "x = '{1.0, r};",
            "'{1.0, r}",
            Kind::Unsupported,
            "an assignment pattern stands as the input of `noise_table` and `noise_table_log` alone (Accellera Verilog-AMS LRM, 4.6.4.3)".to_owned(),
        ),
        (
            "I(a, b) <+ white_noise('{1.0});",
            "'{1.0}",
            Kind::Unsupported,
            "an assignment pattern stands as the input of `noise_table` and `noise_table_log` alone (Accellera Verilog-AMS LRM, 4.6.4.3)".to_owned(),
        ),
    ] {
        let text = framed(&format!("    {body}\n"));
        let (found, at, reported) = one_diagnostic(&text);
        assert_eq!(found, kind, "{body}: {reported}");
        assert_eq!(at, place(&text, needle), "{body}: {reported}");
        assert!(reported.starts_with(&message), "{body}: {reported}");
    }
    // What the parser left out is reported by the parser alone: an entry
    // it could not read, and an element of an array, which it does not read
    // yet. The semantic stage reports nothing more, and the source is left
    // out.
    for body in [
        "I(a, b) <+ noise_table('{1.0,);",
        "I(a, b) <+ noise_table(tbl[0]);",
    ] {
        let text = framed(&format!("    {body}\n"));
        let (out, parsed, analyzed) = lower_any("m.va", &text);
        assert!(parsed.has_errors(), "{body}");
        assert!(!analyzed.has_errors(), "{body}: {}", analyzed.render(&out));
        let [(None, sources)] = noise(model(&analyzed))[..] else {
            panic!("{body}: one contribution of noise alone")
        };
        assert!(sources.is_empty(), "{body}");
    }
}

#[test]
fn system_tasks_are_lowered_with_their_message_and_its_formats() {
    let text = framed(concat!(
        "    $strobe(\"v=%g id=%e\", V(a), r);\n",
        "    $display(\"a\", r, \"b\", 2.5, \"%d%%\", 3, \"%5.1f\", r);\n",
        "    $write(\"no newline\");\n",
        "    $warning;\n",
        "    $error(1, \"x\");\n",
        "    $fatal(2, \"bad %d\", 7);\n",
        "    $fatal(\"no number %g\", r);\n",
        "    $finish;\n",
        "    $stop(2);\n",
    ));
    let (out, _, analyzed) = lower("m.va", &text);
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
    let module = model(&analyzed);
    let r = module.param("r").expect("r");
    let tasks: Vec<&Task> = all_statements(module)
        .into_iter()
        .filter_map(|statement| match &statement.kind {
            StmtKind::Task(task) => Some(task),
            _ => None,
        })
        .collect();
    assert_eq!(tasks.len(), 9);
    let [strobe, display, write, warning, error, fatal, bare_fatal, finish, stop] =
        tasks.as_slice()
    else {
        panic!("nine tasks")
    };
    fn argument(part: &Part) -> (&Expr, &Format) {
        match part {
            Part::Argument { value, format } => (value, format),
            other => panic!("an argument, found {other:?}"),
        }
    }
    fn text_of(part: &Part) -> &str {
        match part {
            Part::Text(text) => text.as_str(),
            _ => panic!("text"),
        }
    }
    assert_eq!(strobe.kind, TaskKind::Strobe);
    assert!(strobe.newline);
    assert_eq!(strobe.parts.len(), 4);
    assert_eq!(text_of(&strobe.parts[0]), "v=");
    let (value, format) = argument(&strobe.parts[1]);
    assert!(matches!(value.kind, ExprKind::Probe(_)));
    assert_eq!(
        (value.ty, format),
        (Type::Real, &Format::Real("%g".to_owned()))
    );
    assert_eq!(text_of(&strobe.parts[2]), " id=");
    let (value, format) = argument(&strobe.parts[3]);
    assert!(matches!(value.kind, ExprKind::Param(id) if id == r));
    assert_eq!(format, &Format::Real("%e".to_owned()));

    // The text and the arguments in their order, each argument with the
    // format before it or none: `%d` takes the literal `3`, `%%` is a
    // percent sign, and the width and precision of C pass through.
    assert_eq!(display.kind, TaskKind::Display);
    assert_eq!(text_of(&display.parts[0]), "a");
    let (value, format) = argument(&display.parts[1]);
    assert!(matches!(value.kind, ExprKind::Param(id) if id == r));
    assert_eq!(format, &Format::Default);
    assert_eq!(text_of(&display.parts[2]), "b");
    let (value, format) = argument(&display.parts[3]);
    assert!(matches!(value.kind, ExprKind::Const(Number::Real(_))));
    assert_eq!(format, &Format::Default);
    let (value, format) = argument(&display.parts[4]);
    assert!(matches!(value.kind, ExprKind::Const(Number::Int(3))));
    assert_eq!(format, &Format::Integer("%lld".to_owned()));
    assert_eq!(text_of(&display.parts[5]), "%");
    let (value, format) = argument(&display.parts[6]);
    assert_eq!(
        (value.ty, format),
        (Type::Real, &Format::Real("%5.1f".to_owned()))
    );
    assert_eq!(display.parts.len(), 7);

    assert_eq!((write.kind, write.newline), (TaskKind::Write, false));
    assert_eq!(text_of(&write.parts[0]), "no newline");
    assert_eq!(
        (warning.kind, warning.parts.len(), warning.newline),
        (TaskKind::Warning, 0, true)
    );
    // A severity task other than `$fatal` takes no finish number.
    let (value, _) = argument(&error.parts[0]);
    assert!(matches!(value.kind, ExprKind::Const(Number::Int(1))));
    assert_eq!(text_of(&error.parts[1]), "x");
    // The finish number is separate from the message. A message that
    // starts with a string has none.
    assert!(fatal.finish_number.is_some());
    assert!(bare_fatal.finish_number.is_none());
    assert_eq!(fatal.parts.len(), 2);
    assert_eq!(text_of(&fatal.parts[0]), "bad ");
    let (value, format) = argument(&fatal.parts[1]);
    assert!(matches!(value.kind, ExprKind::Const(Number::Int(7))));
    assert_eq!(format, &Format::Integer("%lld".to_owned()));
    assert_eq!(text_of(&bare_fatal.parts[0]), "no number ");
    let (value, _) = argument(&bare_fatal.parts[1]);
    assert!(matches!(value.kind, ExprKind::Param(id) if id == r));
    // The finish and stop tasks have no message arguments.
    assert_eq!((finish.kind, finish.parts.len()), (TaskKind::Finish, 0));
    assert_eq!((stop.kind, stop.parts.len()), (TaskKind::Stop, 0));

    // A real format displays an integer as a real, and `%d` keeps a real,
    // which the library rounds when it displays it.
    let text = framed("    $display(\"%g %d\", 3, 2.5);\n");
    let (out, _, analyzed) = lower("m.va", &text);
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
    let [.., statement] = all_statements(model(&analyzed))[..] else {
        panic!("the task")
    };
    let StmtKind::Task(task) = &statement.kind else {
        panic!("a task")
    };
    assert_eq!(text_of(&task.parts[1]), " ");
    let (value, _) = argument(&task.parts[0]);
    assert!(matches!(
        value.kind,
        ExprKind::Convert { to: Type::Real, .. }
    ));
    let (value, format) = argument(&task.parts[2]);
    assert_eq!(
        (value.ty, format),
        (Type::Real, &Format::Integer("%lld".to_owned()))
    );
}

#[test]
fn message_format_width_and_precision_are_bounded_before_codegen() {
    let valid = framed(r#"    $display("%4096.4096f %.f %.000000000000000000001f", r, r, r);"#);
    let (out, _, analyzed) = lower("m.va", &valid);
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));

    for spec in ["%4097d", "%#.4097g", "%999999999999999999999999d"] {
        let literal = format!(r#""{spec}""#);
        let text = framed(&format!("    $display({literal}, r);"));
        let (kind, at, message) = one_diagnostic(&text);
        assert_eq!(kind, Kind::Unsupported);
        assert_eq!(at, place(&text, &literal));
        assert!(message.contains("at most 4096"), "{message}");
    }
}

#[test]
fn a_system_task_the_stage_does_not_lower_or_a_format_it_does_not_write_is_reported() {
    for (body, kind, needle, message) in [
        (
            "$monitor(\"x\", r);",
            Kind::Unsupported,
            "$monitor",
            "the semantic stage does not lower a call of `$monitor` yet",
        ),
        (
            "$debug(\"x %b\", i);",
            Kind::Unsupported,
            "$debug",
            "the semantic stage does not lower a call of `$debug` yet",
        ),
        (
            "$display(\"%b\", i);",
            Kind::Unsupported,
            "\"%b\"",
            "the semantic stage does not write the format specification `%b` yet",
        ),
        (
            "$display(\"%s\", i);",
            Kind::Unsupported,
            "\"%s\"",
            "the semantic stage does not write the format specification `%s` yet",
        ),
        (
            "$display(\"%5m\");",
            Kind::Unsupported,
            "\"%5m\"",
            "the semantic stage does not write the format specification `%m` yet",
        ),
        (
            "$display(\"x %g\");",
            Kind::InvalidCall,
            "\"x %g\"",
            "a format specification has no argument",
        ),
        (
            "$display(\"%g\", \"a string is no argument\");",
            Kind::InvalidCall,
            "\"%g\"",
            "a format specification has no argument",
        ),
        (
            "$display(\"a dangling %\");",
            Kind::InvalidCall,
            "\"a dangling %\"",
            "a `%` ends the string, and no format specification follows it",
        ),
        (
            "$fatal(2.5, \"x\");",
            Kind::TypeMismatch,
            "2.5",
            "the finish number",
        ),
        (
            "$finish(1, 2);",
            Kind::InvalidCall,
            "$finish(1, 2)",
            "at most 1 argument",
        ),
        (
            "$stop(\"x\");",
            Kind::TypeMismatch,
            "\"x\"",
            "the number of the diagnostics",
        ),
    ] {
        let text = framed(&format!("    {body}\n"));
        let (found, at, reported) = one_diagnostic(&text);
        assert_eq!(found, kind, "{body}: {reported}");
        assert_eq!(at, place(&text, needle), "{body}: {reported}");
        assert!(
            reported.contains(message),
            "{body}: {reported:?} does not contain {message:?}"
        );
        // The statement is left out of the HIR, with its span.
        let (_, _, analyzed) = lower("m.va", &text);
        let module = model(&analyzed);
        let [.., statement] = all_statements(module)[..] else {
            panic!("the statement")
        };
        assert_eq!(statement.kind, StmtKind::Invalid);
    }
}

#[test]
fn simparam_and_mfactor_are_lowered_as_the_simulator_supplies_them() {
    let text = framed(concat!(
        "    x = $simparam(\"gmin\");\n",
        "    x = $simparam(\"gmin\", 1e-12);\n",
        "    i = $simparam(\"iteration\", 3);\n",
        "    x = $mfactor + $mfactor();\n",
    ));
    let (out, _, analyzed) = lower("m.va", &text);
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
    let module = model(&analyzed);
    // One entry per name, in order of the first call, and a default in a
    // later call does not make a required parameter optional.
    assert_eq!(module.sim_params.len(), 2);
    let gmin = module.sim_param("gmin").expect("gmin");
    assert_eq!(
        (
            module.sim_params[gmin.0].param.as_str(),
            module.sim_params[gmin.0].required
        ),
        ("gmin", true)
    );
    let iteration = module.sim_param("iteration").expect("iteration");
    assert_eq!(
        (
            module.sim_params[iteration.0].param.as_str(),
            module.sim_params[iteration.0].required
        ),
        ("iteration", false)
    );
    let calls: Vec<(Function, usize, Type)> = all_expressions(module)
        .into_iter()
        .filter_map(|expr| match &expr.kind {
            ExprKind::Call { function, args } => Some((*function, args.len(), expr.ty)),
            _ => None,
        })
        .collect();
    assert_eq!(
        calls,
        [
            (Function::SimParam(gmin), 0, Type::Real),
            (Function::SimParam(gmin), 1, Type::Real),
            (Function::SimParam(iteration), 1, Type::Real),
            (Function::Mfactor, 0, Type::Real),
            (Function::Mfactor, 0, Type::Real),
        ]
    );
    // An integer default becomes a real, as the function gives a real.
    let defaulted = all_expressions(module)
        .into_iter()
        .find_map(|expr| match &expr.kind {
            ExprKind::Call {
                function: Function::SimParam(id),
                args,
            } if *id == iteration && !args.is_empty() => Some(args[0].clone()),
            _ => None,
        });
    let ExprKind::Convert { to, .. } = defaulted.expect("the defaulted call").kind else {
        panic!("the default is converted")
    };
    assert_eq!(to, Type::Real);

    for (body, kind, needle, message) in [
        (
            "x = $simparam();",
            Kind::InvalidCall,
            "$simparam()",
            "1 or 2 arguments",
        ),
        (
            "x = $simparam(\"a\", 1.0, 2.0);",
            Kind::InvalidCall,
            "$simparam(\"a\", 1.0, 2.0)",
            "1 or 2 arguments",
        ),
        ("x = $simparam(r);", Kind::TypeMismatch, "r)", "a string"),
        (
            "x = $simparam;",
            Kind::InvalidCall,
            "$simparam",
            "the name of a simulation parameter",
        ),
        (
            "x = $mfactor(1.0);",
            Kind::InvalidCall,
            "$mfactor(1.0)",
            "0 arguments",
        ),
    ] {
        let text = framed(&format!("    {body}\n"));
        let (found, at, reported) = one_diagnostic(&text);
        assert_eq!(found, kind, "{body}: {reported}");
        assert_eq!(at, place(&text, needle), "{body}: {reported}");
        assert!(reported.contains(message), "{body}: {reported}");
    }
    // `$mfactor` is the multiplier of one instance, constant through the
    // simulation, so an analog operator may stand under it; a simulation
    // parameter may change as the simulator iterates, so not under it.
    let text = framed("    if ($mfactor > 1.0) x = ddt(V(a));\n");
    let (out, _, analyzed) = lower("m.va", &text);
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
    let text = framed("    if ($simparam(\"gmin\", 1e-12) > 0.0) x = ddt(V(a));\n");
    let (_, _, analyzed) = lower("m.va", &text);
    assert_eq!(
        analyzed
            .diagnostics()
            .iter()
            .map(|diagnostic| diagnostic.kind)
            .collect::<Vec<_>>(),
        [Kind::InvalidContext]
    );
}

#[test]
fn port_connected_takes_the_name_of_a_port_of_the_module() {
    let text = framed(concat!(
        "    i = $port_connected(a) + $port_connected(b);\n",
        "    if ($port_connected(b)) x = ddt(V(a, b));\n",
    ));
    let (out, _, analyzed) = lower("m.va", &text);
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
    let module = model(&analyzed);
    let (a, b) = (module.node("a").unwrap(), module.node("b").unwrap());
    let calls: Vec<(Function, Type)> = all_expressions(module)
        .into_iter()
        .filter_map(|expr| match &expr.kind {
            ExprKind::Call {
                function: function @ Function::PortConnected(_),
                args,
            } => {
                assert!(args.is_empty());
                Some((*function, expr.ty))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        calls,
        [
            (Function::PortConnected(a), Type::Integer),
            (Function::PortConnected(b), Type::Integer),
            (Function::PortConnected(b), Type::Integer),
        ]
    );
    assert_eq!(Function::PortConnected(a).as_str(), "$port_connected");

    // A net of the body, a ground, a parameter, a variable, an expression, a
    // string or another count of arguments is not a port of the header.
    let full = |body: &str| {
        format!(
            concat!(
                "`include \"disciplines.vams\"\n",
                "module m(a, b);\n",
                "  inout a, b;\n",
                "  electrical a, b, n;\n",
                "  ground electrical g;\n",
                "  parameter real r = 1.0;\n",
                "  real x;\n",
                "  integer i;\n",
                "  analog begin\n",
                "{}",
                "  end\n",
                "endmodule\n",
            ),
            body
        )
    };
    for (body, kind, needle, message) in [
        (
            "i = $port_connected();",
            Kind::InvalidCall,
            "$port_connected()",
            "`$port_connected` takes 1 argument, the name of a port, found 0",
        ),
        (
            "i = $port_connected(a, b);",
            Kind::InvalidCall,
            "$port_connected(a, b)",
            "`$port_connected` takes 1 argument, the name of a port, found 2",
        ),
        (
            "i = $port_connected(n);",
            Kind::Undeclared,
            "n)",
            "`n` is not a port: `$port_connected` names a port of the module header",
        ),
        (
            "i = $port_connected(g);",
            Kind::Undeclared,
            "g)",
            "`g` is not a port",
        ),
        (
            "i = $port_connected(r);",
            Kind::Undeclared,
            "r)",
            "`r` is not a port",
        ),
        (
            "i = $port_connected(x);",
            Kind::Undeclared,
            "x)",
            "`x` is not a port",
        ),
        (
            "i = $port_connected(zz);",
            Kind::Undeclared,
            "zz)",
            "`zz` is not a declared port",
        ),
        (
            "i = $port_connected(1);",
            Kind::TypeMismatch,
            "1)",
            "`$port_connected` takes the name of a port, as in `$port_connected(p)`",
        ),
        (
            "i = $port_connected(V(a));",
            Kind::TypeMismatch,
            "V(a))",
            "`$port_connected` takes the name of a port",
        ),
        (
            "i = $port_connected(\"a\");",
            Kind::TypeMismatch,
            "\"a\")",
            "`$port_connected` takes the name of a port",
        ),
        (
            "i = $port_connected;",
            Kind::InvalidCall,
            "$port_connected",
            "`$port_connected` takes the name of a port in parentheses, as in `$port_connected(p)`",
        ),
    ] {
        let text = full(&format!("    {body}\n"));
        let (found, at, reported) = one_diagnostic(&text);
        assert_eq!(found, kind, "{body}: {reported}");
        assert_eq!(at, place(&text, needle), "{body}: {reported}");
        assert!(reported.contains(message), "{body}: {reported}");
    }
    // The call is left out of the HIR, and the statement it stands in.
    let (_, _, analyzed) = lower("m.va", &full("    i = $port_connected(n);\n"));
    let [.., statement] = all_statements(model(&analyzed))[..] else {
        panic!("the statement")
    };
    let StmtKind::Assignment { value, .. } = &statement.kind else {
        panic!("the assignment: {:?}", statement.kind)
    };
    assert!(value.is_invalid());
}

#[test]
fn log_has_no_dollar_spelling_but_log10() {
    let text = framed("    x = $log(100.0);\n");
    let (_, at, reported) = one_diagnostic(&text);
    assert_eq!(at, place(&text, "$log"), "{reported}");
    assert!(reported.contains("$log"), "{reported}");
}

#[test]
fn a_dollar_spelled_mathematical_function_is_its_keyword() {
    use MathFunction::*;
    // Every function the language pairs with a `$` spelling (4.3): `$log10`
    // for `log`, and `$` before the keyword of each other one.
    let unary = [
        ("$ln", Ln),
        ("$log10", Log),
        ("$ln1p", Ln1p),
        ("$exp", Exp),
        ("$expm1", Expm1),
        ("$sqrt", Sqrt),
        ("$floor", Floor),
        ("$ceil", Ceil),
        ("$sin", Sin),
        ("$cos", Cos),
        ("$tan", Tan),
        ("$asin", Asin),
        ("$acos", Acos),
        ("$atan", Atan),
        ("$sinh", Sinh),
        ("$cosh", Cosh),
        ("$tanh", Tanh),
        ("$asinh", Asinh),
        ("$acosh", Acosh),
        ("$atanh", Atanh),
    ];
    let binary = [
        ("$pow", Pow),
        ("$atan2", Atan2),
        ("$hypot", Hypot),
        ("$min", Min),
        ("$max", Max),
    ];
    let mut body = String::new();
    let mut expected: Vec<(MathFunction, usize, Type)> = Vec::new();
    for (written, function) in unary {
        body.push_str(&format!("    x = {written}(x);\n"));
        expected.push((function, 1, Type::Real));
    }
    for (written, function) in binary {
        body.push_str(&format!("    x = {written}(x, r);\n"));
        expected.push((function, 2, Type::Real));
    }
    // The overloads of integers are those of the keyword too.
    body.push_str("    i = $abs(i);\n");
    expected.push((Abs, 1, Type::Integer));
    body.push_str("    i = $min(i, $max(i, 1));\n");
    expected.push((Min, 2, Type::Integer));
    expected.push((Max, 2, Type::Integer));
    let text = framed(&body);
    let (out, _, analyzed) = lower("m.va", &text);
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
    let module = model(&analyzed);
    let found: Vec<(MathFunction, usize, Type)> = all_expressions(module)
        .into_iter()
        .filter_map(|expr| match &expr.kind {
            ExprKind::Call {
                function: Function::Math(function),
                args,
            } => Some((*function, args.len(), expr.ty)),
            _ => None,
        })
        .collect();
    assert_eq!(found, expected);
    // Every function is written as its keyword in the HIR.
    assert!(all_expressions(module).iter().all(|expr| match &expr.kind {
        ExprKind::Call { function, .. } => !function.as_str().starts_with('$'),
        _ => true,
    }));

    // In a parameter default, the call gives the value the keyword gives.
    let text = with_parameters(concat!(
        "  parameter real q = 1.0;\n",
        "  parameter real d = $sqrt(2.0) + $log10(100.0) + $exp(0.0);\n",
    ));
    let (out, _, analyzed) = lower("m.va", &text);
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
    let module = model(&analyzed);
    let (ty, value) = param_value(module, "d");
    assert_eq!(ty, Type::Real);
    let Some(Number::Real(value)) = value else {
        panic!("a real value: {value:?}")
    };
    near(value, 2.0_f64.sqrt() + 2.0 + 1.0, "the default");
    let default = &module[module.param("d").unwrap()].default;
    assert_eq!(
        all_functions(default),
        [
            Function::Math(Sqrt),
            Function::Math(Log),
            Function::Math(Exp)
        ]
    );

    // A `$` function without its argument list, with another count of
    // arguments than it takes, or one the language does not pair with a
    // keyword, is reported where it stands, by the name it is written with.
    for (body, kind, needle, message) in [
        (
            "x = $ln;",
            Kind::InvalidCall,
            "$ln",
            "`$ln` takes its argument in parentheses, as in `$ln(x)`",
        ),
        (
            "x = $min;",
            Kind::InvalidCall,
            "$min",
            "`$min` takes its arguments in parentheses, as in `$min(x, y)`",
        ),
        (
            "x = $ln(x, x);",
            Kind::InvalidCall,
            "$ln(x, x)",
            "`$ln` takes 1 argument, found 2",
        ),
        (
            "x = $sqrt();",
            Kind::InvalidCall,
            "$sqrt()",
            "`$sqrt` takes 1 argument, found 0",
        ),
        (
            "x = $pow(x);",
            Kind::InvalidCall,
            "$pow(x)",
            "`$pow` takes 2 arguments, found 1",
        ),
        (
            "x = $sqrt(\"s\");",
            Kind::TypeMismatch,
            "\"s\"",
            "a string is not an operand",
        ),
        (
            "x = $clog2(x);",
            Kind::Unsupported,
            "$clog2",
            "the semantic stage does not lower a call of `$clog2` yet",
        ),
    ] {
        let text = framed(&format!("    {body}\n"));
        let (found, at, reported) = one_diagnostic(&text);
        assert_eq!(found, kind, "{body}: {reported}");
        assert_eq!(at, place(&text, needle), "{body}: {reported}");
        assert!(reported.contains(message), "{body}: {reported}");
    }
    // A default with a `$` function outside its domain is reported as the
    // keyword's is.
    let text = with_parameters(concat!(
        "  parameter real q = 1.0;\n",
        "  parameter real d = $ln(0.0);\n",
    ));
    let (found, at, _) = one_diagnostic(&text);
    assert_eq!(found, Kind::InvalidParameter);
    assert_eq!(at, place(&text, "$ln(0.0)"));

    fn near(actual: f64, expected: f64, what: &str) {
        assert!(
            (actual - expected).abs() <= 1e-15 * expected.abs(),
            "{what}: {actual} vs {expected}"
        );
    }
}

#[test]
fn discontinuity_and_bound_step_are_lowered_with_their_argument_rules() {
    // A module with an integer parameter for a constant hint.
    let full = |body: &str| {
        format!(
            concat!(
                "`include \"disciplines.vams\"\n",
                "module m(a, b);\n",
                "  inout a, b;\n",
                "  electrical a, b;\n",
                "  parameter real r = 1.0;\n",
                "  parameter integer k = 1;\n",
                "  real x;\n",
                "  integer i;\n",
                "  analog begin\n",
                "{}",
                "  end\n",
                "endmodule\n",
            ),
            body
        )
    };
    // `$discontinuity` stands alone or with a constant integer, which is
    // typed and not kept.
    let text = full(concat!(
        "    $discontinuity;\n",
        "    $discontinuity(3);\n",
        "    $discontinuity(k);\n",
        "    $discontinuity(k + 1);\n",
    ));
    let (out, _, analyzed) = lower("m.va", &text);
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
    let tasks: Vec<&Task> = all_statements(model(&analyzed))
        .into_iter()
        .filter_map(|statement| match &statement.kind {
            StmtKind::Task(task) => Some(task),
            _ => None,
        })
        .collect();
    assert_eq!(tasks.len(), 4);
    for task in tasks {
        assert_eq!(task.kind, TaskKind::Discontinuity);
        assert!(task.parts.is_empty());
    }

    for (body, kind, needle, message) in [
        (
            "$discontinuity(1, 2);",
            Kind::InvalidCall,
            "$discontinuity(1, 2)",
            "`$discontinuity` takes at most 1 argument, a constant integer, found 2",
        ),
        (
            "$discontinuity(2.5);",
            Kind::TypeMismatch,
            "2.5",
            "the argument of `$discontinuity` is a constant integer, found a real",
        ),
        (
            "$discontinuity(r);",
            Kind::TypeMismatch,
            "r)",
            "is a constant integer, found a real",
        ),
        (
            "$discontinuity(x);",
            Kind::InvalidCall,
            "x)",
            "shall be a constant integer expression",
        ),
        (
            "$discontinuity(V(a));",
            Kind::InvalidCall,
            "V(a))",
            "shall be a constant integer expression",
        ),
        (
            "$discontinuity(i);",
            Kind::InvalidCall,
            "i)",
            "shall be a constant integer expression",
        ),
        (
            "$discontinuity(\"s\");",
            Kind::TypeMismatch,
            "\"s\"",
            "a string is not an operand",
        ),
        (
            "$discontinuity(-2);",
            Kind::InvalidCall,
            "-2",
            "is a non-negative integer or -1, found -2",
        ),
        (
            "$discontinuity(1 % 0);",
            Kind::InvalidCall,
            "1 % 0",
            "an integer remainder is taken by zero",
        ),
        (
            "x = $discontinuity;",
            Kind::InvalidCall,
            "$discontinuity",
            "`$discontinuity` is a system task and stands as a statement",
        ),
    ] {
        let text = full(&format!("    {body}\n"));
        let (found, at, reported) = one_diagnostic(&text);
        assert_eq!(found, kind, "{body}: {reported}");
        assert_eq!(at, place(&text, needle), "{body}: {reported}");
        assert!(reported.contains(message), "{body}: {reported}");
    }

    // `$bound_step` takes one real expression, an integer converted.
    let text = full(concat!(
        "    $bound_step(1e-6);\n",
        "    $bound_step(abs(V(a, b)) * 1e-6);\n",
        "    $bound_step(1);\n",
        "    $bound_step(x);\n",
    ));
    let (out, _, analyzed) = lower("m.va", &text);
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
    let module = model(&analyzed);
    let steps: Vec<&Expr> = all_statements(module)
        .into_iter()
        .filter_map(|statement| match &statement.kind {
            StmtKind::BoundStep { value, .. } => Some(value),
            _ => None,
        })
        .collect();
    assert_eq!(steps.len(), 4);
    assert!(matches!(steps[0].kind, ExprKind::Const(Number::Real(_))));
    assert_eq!(steps[0].ty, Type::Real);
    assert!(matches!(
        steps[1].kind,
        ExprKind::Binary {
            op: sema::BinaryOp::Mul,
            ..
        }
    ));
    assert!(matches!(
        steps[2].kind,
        ExprKind::Convert { to: Type::Real, .. }
    ));
    assert!(matches!(steps[3].kind, ExprKind::Var(_)));
    assert_eq!(steps[3].ty, Type::Real);

    // The orders the language names, and a step of zero, stand.
    let (out, _, analyzed) = lower(
        "m.va",
        &full("    $discontinuity(-1);\n    $discontinuity(0);\n    $bound_step(0);\n"),
    );
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));

    for (body, kind, needle, message) in [
        (
            "$bound_step(-1e-9);",
            Kind::InvalidCall,
            "-1e-9",
            "the argument of `$bound_step` shall not be negative",
        ),
        (
            "$bound_step;",
            Kind::InvalidCall,
            "$bound_step",
            "`$bound_step` takes 1 argument, the largest time step, found 0",
        ),
        (
            "$bound_step(1e-6, 2e-6);",
            Kind::InvalidCall,
            "$bound_step(1e-6, 2e-6)",
            "`$bound_step` takes 1 argument, the largest time step, found 2",
        ),
        (
            "$bound_step(\"x\");",
            Kind::TypeMismatch,
            "\"x\"",
            "a string is not an operand",
        ),
        (
            "x = $bound_step;",
            Kind::InvalidCall,
            "$bound_step",
            "`$bound_step` is a system task and stands as a statement",
        ),
    ] {
        let text = full(&format!("    {body}\n"));
        let (found, at, reported) = one_diagnostic(&text);
        assert_eq!(found, kind, "{body}: {reported}");
        assert_eq!(at, place(&text, needle), "{body}: {reported}");
        assert!(reported.contains(message), "{body}: {reported}");
    }
    let (_, _, analyzed) = lower("m.va", &full("    $bound_step;\n"));
    let [.., statement] = all_statements(model(&analyzed))[..] else {
        panic!("the statement")
    };
    assert_eq!(statement.kind, StmtKind::Invalid);
}

#[test]
fn limit_lowers_its_access_function_its_function_and_its_arguments() {
    // Each call keeps the access function as it is written, the limiting
    // function the string names, and the arguments that function takes,
    // converted to reals (9.17.3).
    let text = framed(concat!(
        "    x = $limit(V(a, b), \"pnjlim\", $vt, 0.7);\n",
        "    x = $limit(V(b, a), \"fetlim\", r);\n",
        "    x = $limit(V(a), \"fetlim\", 1);\n",
        "    x = $limit(V(a, b), \"pnjlim\", r, x) + $limit(V(a, b), \"fetlim\", 0.5);\n",
    ));
    let (out, _, analyzed) = lower("m.va", &text);
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
    let module = model(&analyzed);
    let limits: Vec<&Limit> = all_expressions(module)
        .into_iter()
        .filter_map(|expr| match &expr.kind {
            ExprKind::Limit(limit) => {
                assert_eq!(expr.ty, Type::Real);
                Some(limit)
            }
            _ => None,
        })
        .collect();
    assert_eq!(limits.len(), 5);
    assert_eq!(
        limits
            .iter()
            .map(|limit| limit.function)
            .collect::<Vec<_>>(),
        [
            LimitFunction::Pnjlim,
            LimitFunction::Fetlim,
            LimitFunction::Fetlim,
            LimitFunction::Pnjlim,
            LimitFunction::Fetlim,
        ]
    );
    assert_eq!(
        limits
            .iter()
            .map(|limit| limit.args.len())
            .collect::<Vec<_>>(),
        [2, 1, 1, 2, 1]
    );
    assert_eq!(LimitFunction::Pnjlim.as_str(), "pnjlim");
    assert_eq!(LimitFunction::Fetlim.as_str(), "fetlim");
    assert_eq!(
        LimitFunction::Pnjlim.arity(),
        (2, "the step size vte and the critical voltage vcrit")
    );
    assert_eq!(LimitFunction::Fetlim.arity(), (1, "the threshold voltage"));
    // The access keeps its side and the orientation it is written in, and
    // the branch of a later call is the one the first access declared.
    assert_eq!(limits[0].probe.side, Side::Potential);
    assert_eq!(limits[0].probe.orientation, Orientation::Forward);
    assert_eq!(limits[1].probe.orientation, Orientation::Reverse);
    assert_eq!(limits[1].probe.branch, limits[0].probe.branch);
    assert_eq!(limits[2].probe.side, Side::Potential);
    assert_eq!(limits[3].probe.branch, limits[0].probe.branch);
    // The arguments are typed as any expression: `$vt`, a parameter, an
    // integer converted to a real, and a variable.
    assert!(matches!(
        &limits[0].args[0].kind,
        ExprKind::Call {
            function: Function::Vt,
            args
        } if args.is_empty()
    ));
    assert!(matches!(&limits[1].args[0].kind, ExprKind::Param(_)));
    assert!(matches!(
        &limits[2].args[0].kind,
        ExprKind::Convert { to: Type::Real, .. }
    ));
    assert!(matches!(&limits[3].args[1].kind, ExprKind::Var(_)));
    for limit in limits {
        assert!(limit.args.iter().all(|arg| arg.ty == Type::Real));
    }

    // Everything else a `$limit` could be written as is reported where it
    // stands: an access function that is not one, a user-defined analog
    // function or a name the compiler does not write, another count of
    // arguments, no name at all, and the call as a statement or bare.
    for (body, kind, needle, message) in [
        (
            "x = $limit(x, \"pnjlim\", $vt, 0.7);",
            Kind::TypeMismatch,
            "x, \"pnjlim\"",
            "the first argument of `$limit` shall be an access function applied to a branch",
        ),
        (
            "x = $limit(2.5, \"fetlim\", r);",
            Kind::TypeMismatch,
            "2.5, \"fetlim\"",
            "the first argument of `$limit` shall be an access function",
        ),
        (
            "x = $limit(-V(a, b), \"fetlim\", r);",
            Kind::TypeMismatch,
            "-V(a, b)",
            "the first argument of `$limit` shall be an access function",
        ),
        (
            "x = $limit(V(a, b), mylim, $vt, 0.7);",
            Kind::Unsupported,
            "mylim",
            "`$limit` names a built-in limiting function of the simulator as a string, `\"pnjlim\"` or `\"fetlim\"`; a user-defined analog function as the limiting function is not compiled",
        ),
        (
            "x = $limit(V(a, b), \"xyzlim\", $vt, 0.7);",
            Kind::Unsupported,
            "\"xyzlim\"",
            "`$limit` names the limiting function `xyzlim` of the simulator, which the compiler does not write: `\"pnjlim\"` and `\"fetlim\"` are the ones it names",
        ),
        (
            "x = $limit(V(a, b), \"pnjlim\", $vt);",
            Kind::InvalidCall,
            "$limit(V(a, b)",
            "`$limit` with `\"pnjlim\"` takes 2 arguments after the name, the step size vte and the critical voltage vcrit, found 1",
        ),
        (
            "x = $limit(V(a, b), \"fetlim\", r, 0.5);",
            Kind::InvalidCall,
            "$limit(V(a, b)",
            "`$limit` with `\"fetlim\"` takes 1 argument after the name, the threshold voltage, found 2",
        ),
        (
            "x = $limit(V(a, b), \"pnjlim\", $vt, 0.7, r);",
            Kind::InvalidCall,
            "$limit(V(a, b)",
            "`$limit` with `\"pnjlim\"` takes 2 arguments after the name",
        ),
        (
            "x = $limit(V(a, b), 2.5, $vt);",
            Kind::TypeMismatch,
            "2.5, $vt",
            "`$limit` names a built-in limiting function of the simulator as a string",
        ),
        (
            "x = $limit(V(a, b));",
            Kind::InvalidCall,
            "$limit(V(a, b))",
            "`$limit` names the limiting function of the simulator as a string after the access function",
        ),
        (
            "x = $limit();",
            Kind::InvalidCall,
            "$limit()",
            "`$limit` takes an access function, the name of a limiting function of the simulator and its arguments",
        ),
        (
            "x = $limit;",
            Kind::InvalidCall,
            "$limit",
            "`$limit` takes its arguments in parentheses, as in `$limit(V(a, c), \"pnjlim\", vte, vcrit)`",
        ),
        (
            "$limit(V(a, b), \"pnjlim\", $vt, 0.7);",
            Kind::InvalidCall,
            "$limit",
            "`$limit` is a system function and stands in an expression",
        ),
    ] {
        let text = framed(&format!("    {body}\n"));
        let (found, at, reported) = one_diagnostic(&text);
        assert_eq!(found, kind, "{body}: {reported}");
        assert_eq!(at, place(&text, needle), "{body}: {reported}");
        assert!(reported.contains(message), "{body}: {reported}");
    }
    // The access function is what an `analog initial` block cannot hold.
    let text = concat!(
        "`include \"disciplines.vams\"\n",
        "module m(a, b);\n",
        "  inout a, b;\n",
        "  electrical a, b;\n",
        "  parameter real r = 1.0;\n",
        "  real x;\n",
        "  analog initial begin\n",
        "    x = $limit(V(a, b), \"fetlim\", r);\n",
        "  end\n",
        "  analog begin\n",
        "  end\n",
        "endmodule\n",
    );
    let (found, at, reported) = one_diagnostic(text);
    assert_eq!(found, Kind::InvalidContext, "{reported}");
    assert_eq!(at, place(text, "V(a, b)"), "{reported}");
    assert!(reported.contains("an access function"), "{reported}");
}

#[test]
fn an_initial_value_is_refused_in_a_function_and_holds_no_call() {
    for text in [
        "analog function real f; input x; real x; real t = 1.0; f = x*t; endfunction
         analog I(p,n) <+ f(V(p,n));",
        "analog function real f; input x; real x; f = 2*x; endfunction
         real g = f(1.0);
         analog I(p,n) <+ g*V(p,n);",
    ] {
        let (_, _, analyzed) = lower(
            "m.va",
            &format!(
                "`include \"disciplines.vams\"\nmodule m(p,n); inout p,n; electrical p,n;\n{text}\nendmodule"
            ),
        );
        assert!(analyzed.has_errors(), "{text}");
    }
}
