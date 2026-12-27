//! `compactc::ad` through its public interface: the fixtures lowered to a
//! static expression and a charge per branch; accumulation and the sign of a
//! reversed access; what can and cannot pass through `ddt`; the sharing of
//! equivalent subexpressions; the values of variables after conditional
//! statements; the alternative an arm that does not run never evaluates; and
//! what is reported of what the lowering does not take.

use std::collections::HashSet;

use compactc::ad::{self, Input, Inputs, NodeId, NodeKind};
use compactc::preproc::{preprocess_source, BytePos, Options as SourceOptions, Preprocessed, Span};
use compactc::sema::{
    self, Analog, AnalogOperator, BinaryOp, Branch, BranchId, BranchKind, Direction, Expr,
    ExprKind, Function, Ident, IfArm, Kind, MathFunction, Module, NatureId, Node, Number,
    Orientation, Param, Probe, Side, Stmt, StmtKind, Terminal, Type, UnaryOp, Var,
};
use compactc::syntax;

const RESISTOR: &str = include_str!("fixtures/analog/resistor.va");
const PARALLEL_RC: &str = include_str!("fixtures/analog/parallel_rc.va");
const DIODE: &str = include_str!("fixtures/analog/diode.va");
const VCCS: &str = include_str!("fixtures/analog/vccs.va");
const CAPACITOR: &str = include_str!("fixtures/analog/capacitor.va");

const FIXTURES: [(&str, &str); 5] = [
    ("resistor.va", RESISTOR),
    ("parallel_rc.va", PARALLEL_RC),
    ("diode.va", DIODE),
    ("vccs.va", VCCS),
    ("capacitor.va", CAPACITOR),
];

/// The Boltzmann constant and the elementary charge, as `constants.vams`
/// gives them: `$vt` divides their product with a temperature by the charge.
const P_K: f64 = 1.380649e-23;
const P_Q: f64 = 1.602176634e-19;

/// A module `m` over the ports `a` and `b`, with the declarations
/// `declarations` and the statements `body` in one analog block.
fn framed(declarations: &str, body: &str) -> String {
    format!(
        concat!(
            "`include \"disciplines.vams\"\n",
            "module m(a, b);\n",
            "  inout a, b;\n",
            "  electrical a, b;\n",
            "{}",
            "  analog begin\n{}  end\nendmodule\n"
        ),
        declarations, body
    )
}

/// The model `name`, read from `text`: what the three stages before the
/// lowering make of it, and what the lowering makes of that.
fn lower(name: &str, text: &str) -> (Preprocessed, sema::Analyzed, ad::Lowered) {
    let (out, analyzed, lowered) = lower_any(name, text, &ad::Options::default());
    assert!(
        !analyzed.has_errors(),
        "the semantic stage succeeds: {}",
        analyzed.render(&out)
    );
    (out, analyzed, lowered)
}

/// Like [`lower`], for a text the earlier stages may report: the lowering
/// has to stand whatever they hand on.
fn lower_any(
    name: &str,
    text: &str,
    options: &ad::Options,
) -> (Preprocessed, sema::Analyzed, ad::Lowered) {
    let out = preprocess_source(name, text, &SourceOptions::default())
        .expect("the preprocessor succeeds");
    let parsed = syntax::parse(&out, &syntax::Options::default());
    let analyzed = sema::analyze(parsed.items(), &sema::Options::default());
    let lowered = ad::lower(last_module(&analyzed), options);
    (out, analyzed, lowered)
}

/// The last module of a pass, the one a model defines after the header.
fn last_module(analyzed: &sema::Analyzed) -> &Module {
    let [.., module] = analyzed.modules() else {
        panic!("a module comes last: {} modules", analyzed.modules().len())
    };
    module
}

/// The unnamed branch from the terminal `from` to the terminal `to`.
fn between(module: &Module, from: &str, to: &str) -> BranchId {
    let from = module.node(from).expect("a terminal");
    let to = module.node(to).expect("a terminal");
    module
        .branches
        .iter()
        .position(|branch| {
            branch.kind == BranchKind::Unnamed
                && branch.from == Terminal::Node(from)
                && branch.to == Terminal::Node(to)
        })
        .map(BranchId)
        .unwrap_or_else(|| panic!("the unnamed branch between the terminals"))
}

fn named(module: &Module, name: &str) -> BranchId {
    module
        .branch(name)
        .unwrap_or_else(|| panic!("the branch {name}"))
}

fn potential(branch: BranchId) -> Input {
    Input::Probe {
        branch,
        side: Side::Potential,
    }
}

fn flow(branch: BranchId) -> Input {
    Input::Probe {
        branch,
        side: Side::Flow,
    }
}

fn parameter(module: &Module, name: &str) -> Input {
    Input::Param(
        module
            .param(name)
            .unwrap_or_else(|| panic!("the parameter {name}")),
    )
}

fn kind(lowered: &ad::Lowered, node: NodeId) -> &NodeKind {
    &lowered[node].kind
}

fn binary(lowered: &ad::Lowered, node: NodeId) -> (BinaryOp, NodeId, NodeId) {
    let NodeKind::Binary { op, lhs, rhs } = kind(lowered, node) else {
        panic!("a binary operation, found {:?}", kind(lowered, node))
    };
    (*op, *lhs, *rhs)
}

fn selection(lowered: &ad::Lowered, node: NodeId) -> (NodeId, NodeId, NodeId) {
    let NodeKind::Select {
        condition,
        then,
        otherwise,
    } = kind(lowered, node)
    else {
        panic!("a selection, found {:?}", kind(lowered, node))
    };
    (*condition, *then, *otherwise)
}

fn input(lowered: &ad::Lowered, node: NodeId) -> Input {
    let NodeKind::Input(input) = kind(lowered, node) else {
        panic!("an input, found {:?}", kind(lowered, node))
    };
    *input
}

/// Two operands in the order of their ids: what a commutative operation
/// makes of the order they are written in.
fn sorted(operands: [NodeId; 2]) -> [NodeId; 2] {
    let mut operands = operands;
    operands.sort();
    operands
}

/// Of two nodes, the one the predicate accepts and the other.
fn split(
    lowered: &ad::Lowered,
    pair: (NodeId, NodeId),
    predicate: impl Fn(&NodeKind) -> bool,
) -> (NodeId, NodeId) {
    let (a, b) = pair;
    if predicate(kind(lowered, a)) {
        (a, b)
    } else {
        assert!(predicate(kind(lowered, b)), "one of the two nodes");
        (b, a)
    }
}

/// Whether a node is an input that is a parameter.
fn is_parameter(kind: &NodeKind) -> bool {
    matches!(kind, NodeKind::Input(Input::Param(_)))
}

/// The one node of the DAG the predicate accepts.
fn find(lowered: &ad::Lowered, predicate: impl Fn(&NodeKind) -> bool) -> NodeId {
    let mut found = lowered
        .nodes()
        .iter()
        .enumerate()
        .filter(|(_, node)| predicate(&node.kind));
    let (index, _) = found
        .next()
        .unwrap_or_else(|| panic!("one node of the kind sought"));
    assert!(found.next().is_none(), "one node of the kind sought");
    NodeId(index)
}

/// How many nodes the predicate accepts.
fn count(lowered: &ad::Lowered, predicate: impl Fn(&NodeKind) -> bool) -> usize {
    lowered
        .nodes()
        .iter()
        .filter(|node| predicate(&node.kind))
        .count()
}

/// The one product of `a` and `b`, whichever way round it is written.
fn product_of(lowered: &ad::Lowered, a: NodeId, b: NodeId) -> NodeId {
    find(
        lowered,
        |kind| matches!(kind, NodeKind::Binary { op: BinaryOp::Mul, lhs, rhs } if sorted([*lhs, *rhs]) == sorted([a, b])),
    )
}

/// Every node a node reads, itself included.
fn reachable(lowered: &ad::Lowered, root: NodeId) -> HashSet<NodeId> {
    let mut seen = HashSet::new();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if seen.insert(node) {
            stack.extend(lowered[node].kind.operands());
        }
    }
    seen
}

/// The inputs the diode reads, at the bias `vd` and at 300.15 kelvin.
fn diode_inputs(module: &Module, vd: f64) -> Inputs {
    let mut inputs = Inputs::new();
    inputs.set(Input::Temperature, 300.15);
    inputs.set(potential(between(module, "a", "c")), vd);
    for (name, value) in [
        ("is", 1e-14),
        ("n", 1.0),
        ("cjo", 1e-12),
        ("phi", 0.7),
        ("tt", 1e-9),
    ] {
        inputs.set(parameter(module, name), value);
    }
    inputs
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
fn anchored<'a>(out: &'a Preprocessed, diagnostic: &ad::Diagnostic) -> (&'a str, usize, usize) {
    let map = out.source_map();
    let span = diagnostic.span.expect("every diagnostic has a span");
    let loc = map.lookup(span.lo).expect("the span starts in a file");
    (map.file(loc.file).name(), loc.line, loc.column)
}

/// The one diagnostic of a pass: an unsupported construct, anchored where
/// `needle` is in the model `name`.
fn only_diagnostic<'a>(
    out: &'a Preprocessed,
    lowered: &'a ad::Lowered,
    name: &str,
    text: &str,
    needle: &str,
) -> &'a ad::Diagnostic {
    let [diagnostic] = lowered.diagnostics().iter().collect::<Vec<_>>()[..] else {
        panic!(
            "one diagnostic, found {}:\n{}",
            lowered.diagnostics().len(),
            lowered.render(out)
        )
    };
    assert_eq!(diagnostic.kind, Kind::Unsupported, "{}", diagnostic.message);
    let (line, column) = place(text, needle);
    assert_eq!(anchored(out, diagnostic), (name, line, column));
    diagnostic
}

fn kinds(lowered: &ad::Lowered) -> Vec<Kind> {
    lowered.diagnostics().iter().map(|d| d.kind).collect()
}

/// Whether `actual` is `expected` to within a relative error of 1e-12.
fn close(actual: Option<f64>, expected: f64) {
    let actual = actual.unwrap_or_else(|| panic!("a value, expected {expected}"));
    let scale = actual.abs().max(expected.abs());
    assert!(
        (actual - expected).abs() <= 1e-12 * scale,
        "{actual:e} is not {expected:e}"
    );
}

#[test]
fn every_analog_fixture_lowers_with_no_diagnostic() {
    for (file, text) in FIXTURES {
        let (out, _, lowered) = lower(file, text);
        let lowered = &lowered;
        assert!(!lowered.has_errors(), "{file}: {}", lowered.render(&out));
        assert!(
            lowered
                .contributions()
                .any(|(_, c)| c.static_part.is_some() || c.charge.is_some()),
            "{file}: one contribution"
        );
        // Every node reads the nodes before it.
        for (index, node) in lowered.nodes().iter().enumerate() {
            assert!(
                node.kind.operands().iter().all(|operand| operand.0 < index),
                "{file}: node {index} reads {:?}",
                node.kind.operands()
            );
        }
        // No two nodes are the same operation over the same nodes.
        for (index, node) in lowered.nodes().iter().enumerate() {
            assert!(
                lowered.nodes()[index + 1..]
                    .iter()
                    .all(|other| other.kind != node.kind),
                "{file}: node {index} is repeated"
            );
        }
        let mut seen = HashSet::new();
        assert!(
            lowered.inputs().iter().all(|input| seen.insert(*input)),
            "{file}: an input is listed twice"
        );
    }
}

#[test]
fn the_resistor_keeps_its_potential_contribution_and_its_flow_input() {
    let (out, analyzed, lowered) = lower("resistor.va", RESISTOR);
    let lowered = &lowered;
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    let module = last_module(&analyzed);
    let ab = named(module, "ab");
    assert_eq!(
        lowered
            .contributions()
            .map(|(branch, _)| branch)
            .collect::<Vec<_>>(),
        [ab]
    );
    let contribution = lowered
        .contribution(ab)
        .expect("the branch is contributed to");
    assert_eq!(
        (contribution.side, contribution.charge),
        (Side::Potential, None)
    );

    // r * I(ab), with the flow of the branch as an input.
    let product = contribution.static_part.expect("a static part");
    let (op, lhs, rhs) = binary(lowered, product);
    assert_eq!(op, BinaryOp::Mul);
    let (r, current) = split(lowered, (lhs, rhs), is_parameter);
    assert_eq!(input(lowered, r), parameter(module, "r"));
    assert_eq!(input(lowered, current), flow(ab));
    assert_eq!(
        lowered.inputs(),
        [parameter(module, "r"), flow(ab)].as_slice()
    );
    assert!(lowered[r].time_invariant);
    assert!(!lowered[current].time_invariant);
    assert!(!lowered[product].time_invariant);

    let mut inputs = Inputs::new();
    inputs.set(parameter(module, "r"), 1.0e3);
    inputs.set(flow(ab), 2e-3);
    assert_eq!(
        lowered.evaluate(&inputs).contribution(lowered, ab),
        Some((Some(2.0), None))
    );
}

#[test]
fn an_original_capacitor_lowers_to_a_charge_and_nothing_static() {
    let (out, analyzed, lowered) = lower("capacitor.va", CAPACITOR);
    let lowered = &lowered;
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    let module = last_module(&analyzed);
    let pn = between(module, "p", "n");
    let contribution = lowered
        .contribution(pn)
        .expect("the branch is contributed to");
    assert_eq!(
        (contribution.side, contribution.static_part),
        (Side::Flow, None)
    );

    // c * ddt(V(p, n)): the charge is c * V, as c stays constant in time.
    let (op, lhs, rhs) = binary(lowered, contribution.charge.expect("a charge"));
    assert_eq!(op, BinaryOp::Mul);
    let (c, v) = split(lowered, (lhs, rhs), is_parameter);
    assert_eq!(input(lowered, c), parameter(module, "c"));
    assert_eq!(input(lowered, v), potential(pn));
    assert!(lowered[c].time_invariant && !lowered[v].time_invariant);

    let mut inputs = Inputs::new();
    inputs.set(parameter(module, "c"), 2.0);
    inputs.set(potential(pn), 1.5);
    assert_eq!(
        lowered.evaluate(&inputs).contribution(lowered, pn),
        Some((None, Some(3.0)))
    );
}

#[test]
fn contributions_to_one_branch_accumulate_a_static_part_and_a_charge() {
    let (out, analyzed, lowered) = lower("parallel_rc.va", PARALLEL_RC);
    let lowered = &lowered;
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    let module = last_module(&analyzed);
    let pn = between(module, "p", "n");
    let contribution = lowered
        .contribution(pn)
        .expect("the branch is contributed to");
    assert_eq!(contribution.side, Side::Flow);

    // v / r is static...
    let (op, lhs, rhs) = binary(lowered, contribution.static_part.expect("a static part"));
    assert_eq!(op, BinaryOp::Div);
    assert_eq!(input(lowered, lhs), potential(pn));
    assert_eq!(input(lowered, rhs), parameter(module, "r"));
    // ...and c * ddt(v) is the derivative of c * V(p, n).
    let (op, lhs, rhs) = binary(lowered, contribution.charge.expect("a charge"));
    assert_eq!(op, BinaryOp::Mul);
    let (c, v) = split(lowered, (lhs, rhs), is_parameter);
    assert_eq!(input(lowered, c), parameter(module, "c"));
    assert_eq!(input(lowered, v), potential(pn));
    // The variable `v` is read once, however many times it is named.
    assert_eq!(
        count(lowered, |kind| matches!(
            kind,
            NodeKind::Input(Input::Probe { .. })
        )),
        1
    );
    assert_eq!(lowered.inputs().len(), 3);

    let mut inputs = Inputs::new();
    inputs.set(potential(pn), 2.0);
    inputs.set(parameter(module, "r"), 4.0);
    inputs.set(parameter(module, "c"), 0.5);
    let (steady, charge) = lowered
        .evaluate(&inputs)
        .contribution(lowered, pn)
        .expect("the branch is contributed to");
    close(steady, 0.5);
    close(charge, 1.0);
}

#[test]
fn a_reversed_contribution_or_access_has_the_opposite_sign_and_a_named_branch_stays_apart() {
    let text = framed(
        "  branch (a, b) ab;\n  parameter real g = 2.0;\n  parameter real s = 3.0;\n",
        concat!(
            "    I(a, b) <+ g * V(b, a);\n",
            "    I(b, a) <+ s;\n",
            "    I(ab) <+ 1.0;\n",
        ),
    );
    let (out, analyzed, lowered) = lower("reversed.va", &text);
    let lowered = &lowered;
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    let module = last_module(&analyzed);
    let ab = named(module, "ab");
    let unnamed = between(module, "a", "b");
    assert_ne!(ab, unnamed);
    let mut ids: Vec<BranchId> = lowered.contributions().map(|(id, _)| id).collect();
    ids.sort();
    let mut both = [ab, unnamed];
    both.sort();
    assert_eq!(ids, both);

    // g * V(b, a) is -g * V(a, b), and I(b, a) <+ s is -s: the sum of the two.
    let static_part = lowered.contribution(unnamed).unwrap().static_part.unwrap();
    let (op, a, b) = binary(lowered, static_part);
    assert_eq!(op, BinaryOp::Add);
    let (product, negated) = split(lowered, (a, b), |kind| {
        matches!(
            kind,
            NodeKind::Binary {
                op: BinaryOp::Mul,
                ..
            }
        )
    });
    let (op, lhs, rhs) = binary(lowered, product);
    assert_eq!(op, BinaryOp::Mul);
    let (g, reversed) = split(lowered, (lhs, rhs), is_parameter);
    assert_eq!(input(lowered, g), parameter(module, "g"));
    assert_eq!(
        kind(lowered, reversed),
        &NodeKind::Unary {
            op: UnaryOp::Minus,
            operand: find(lowered, |kind| *kind == NodeKind::Input(potential(unnamed))),
        }
    );
    assert_eq!(
        kind(lowered, negated),
        &NodeKind::Unary {
            op: UnaryOp::Minus,
            operand: find(lowered, |kind| *kind
                == NodeKind::Input(parameter(module, "s"))),
        }
    );
    // The named branch takes the third contribution alone.
    let own = lowered.contribution(ab).unwrap();
    assert_eq!(
        (own.side, kind(lowered, own.static_part.unwrap())),
        (Side::Flow, &NodeKind::Const(1.0))
    );

    let mut inputs = Inputs::new();
    inputs.set(potential(unnamed), 1.0);
    inputs.set(parameter(module, "g"), 2.0);
    inputs.set(parameter(module, "s"), 3.0);
    let evaluated = lowered.evaluate(&inputs);
    close(evaluated.contribution(lowered, unnamed).unwrap().0, -5.0);
    close(evaluated.contribution(lowered, ab).unwrap().0, 1.0);
}

#[test]
fn a_branch_between_an_internal_node_and_a_port_lowers_like_any_other() {
    let text = concat!(
        "`include \"disciplines.vams\"\n",
        "module m(a, b);\n",
        "  inout a, b;\n",
        "  electrical a, b;\n",
        "  electrical int;\n",
        "  parameter real g = 2.0;\n",
        "  parameter real s = 3.0;\n",
        "  analog begin\n",
        "    I(int, b) <+ g * V(a, int);\n",
        "    I(a, int) <+ s;\n",
        "  end\n",
        "endmodule\n",
    );
    let (out, analyzed, lowered) = lower("internal.va", text);
    let lowered = &lowered;
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    let module = last_module(&analyzed);
    let int = module.node("int").expect("the internal node");
    assert_eq!(module[int].kind, sema::NodeKind::Internal);
    let ib = between(module, "int", "b");
    let ai = between(module, "a", "int");
    assert_ne!(ib, ai);

    let (op, lhs, rhs) = binary(
        lowered,
        lowered.contribution(ib).unwrap().static_part.unwrap(),
    );
    assert_eq!(op, BinaryOp::Mul);
    let (g, v) = split(lowered, (lhs, rhs), is_parameter);
    assert_eq!(input(lowered, g), parameter(module, "g"));
    assert_eq!(input(lowered, v), potential(ai));
    assert_eq!(
        input(
            lowered,
            lowered.contribution(ai).unwrap().static_part.unwrap()
        ),
        parameter(module, "s")
    );

    let mut inputs = Inputs::new();
    inputs.set(potential(ai), 0.5);
    inputs.set(parameter(module, "g"), 2.0);
    inputs.set(parameter(module, "s"), 3.0);
    let evaluated = lowered.evaluate(&inputs);
    close(evaluated.contribution(lowered, ib).unwrap().0, 1.0);
    close(evaluated.contribution(lowered, ai).unwrap().0, 3.0);
}

#[test]
fn the_diode_keeps_its_branches_apart_and_its_predicate_conditional() {
    let (out, analyzed, lowered) = lower("diode.va", DIODE);
    let lowered = &lowered;
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    let module = last_module(&analyzed);
    let junction = named(module, "junction");
    let capacitance = named(module, "capacitance");
    let ac = between(module, "a", "c");
    assert_ne!(junction, capacitance);
    assert_eq!(
        (module[junction].from, module[junction].to),
        (module[capacitance].from, module[capacitance].to)
    );
    let mut ids: Vec<BranchId> = lowered.contributions().map(|(id, _)| id).collect();
    ids.sort();
    let mut both = [junction, capacitance];
    both.sort();
    assert_eq!(ids, both);

    // I(junction) <+ id, all static: is * (limexp(vd / (n * $vt)) - 1.0).
    let current = lowered.contribution(junction).unwrap();
    assert_eq!((current.side, current.charge), (Side::Flow, None));
    let (_, lhs, rhs) = binary(lowered, current.static_part.unwrap());
    let (is, difference) = split(lowered, (lhs, rhs), is_parameter);
    assert_eq!(input(lowered, is), parameter(module, "is"));
    let (op, limited, one) = binary(lowered, difference);
    assert_eq!(
        (op, kind(lowered, one)),
        (BinaryOp::Sub, &NodeKind::Const(1.0))
    );
    let NodeKind::Limexp(argument) = kind(lowered, limited) else {
        panic!("limexp, found {:?}", kind(lowered, limited))
    };
    let (op, vd, thermal) = binary(lowered, *argument);
    assert_eq!(op, BinaryOp::Div);
    assert_eq!(input(lowered, vd), potential(ac));
    let (op, lhs, rhs) = binary(lowered, thermal);
    assert_eq!(op, BinaryOp::Mul);
    let (n, vt) = split(lowered, (lhs, rhs), is_parameter);
    assert_eq!(input(lowered, n), parameter(module, "n"));
    assert_eq!(kind(lowered, vt), &NodeKind::Vt { temp: None });

    // I(capacitance) <+ ddt(qd): the charge is the whole of qd, whichever
    // arm of the `if` ran.
    let stored = lowered.contribution(capacitance).unwrap();
    assert_eq!((stored.side, stored.static_part), (Side::Flow, None));
    let (condition, then, otherwise) = selection(lowered, stored.charge.unwrap());
    let (op, lhs, rhs) = binary(lowered, condition);
    assert_eq!(op, BinaryOp::Lt);
    let (probe, phi) = split(lowered, (lhs, rhs), |kind| {
        matches!(kind, NodeKind::Input(Input::Probe { .. }))
    });
    assert_eq!(input(lowered, probe), potential(ac));
    assert_eq!(input(lowered, phi), parameter(module, "phi"));

    // The one `sqrt` of the model hangs under the arm that runs below phi,
    // and under nothing else.
    let sqrt = find(lowered, |kind| {
        matches!(
            kind,
            NodeKind::Function {
                function: MathFunction::Sqrt,
                ..
            }
        )
    });
    assert!(reachable(lowered, then).contains(&sqrt));
    assert!(!reachable(lowered, otherwise).contains(&sqrt));

    // On either side of the barrier the arm that does not run is not
    // evaluated, and the values are what the model says, computed here.
    for (vd, below) in [(0.3, true), (0.8, false)] {
        let evaluated = lowered.evaluate(&diode_inputs(module, vd));
        assert_eq!(evaluated.value(then).is_some(), below);
        assert_eq!(evaluated.value(otherwise).is_some(), !below);
        assert_eq!(evaluated.value(sqrt).is_some(), below);
        let vt = P_K * 300.15 / P_Q;
        // limexp is the exponential as far as this bias goes.
        let id = 1e-14 * ((vd / (1.0 * vt)).exp() - 1.0);
        let qd = 1e-9 * id
            + if below {
                2.0 * 1e-12 * 0.7 * (1.0 - (1.0 - vd / 0.7).sqrt())
            } else {
                2.0 * 1e-12 * 0.7
            };
        let (steady, charge) = evaluated.contribution(lowered, junction).unwrap();
        assert!(charge.is_none());
        close(steady, id);
        let (steady, charge) = evaluated.contribution(lowered, capacitance).unwrap();
        assert!(steady.is_none());
        close(charge, qd);
    }
}

#[test]
fn a_ddt_that_cannot_be_a_charge_is_reported_and_never_moved_into_one() {
    let declarations = "  branch (a, b) ab;\n  parameter real c = 1.0;\n  real x;\n";
    let cases = [
        // What is written, where it is reported, and what is said of it.
        (
            "I(a, b) <+ V(a, b) * ddt(V(a, b));",
            "V(a, b) * ddt",
            "multiplied by an expression that depends on the bias",
        ),
        (
            "I(a, b) <+ ddt(V(a, b)) / V(a, b);",
            "ddt(V(a, b)) / V(a, b)",
            "divided by an expression that depends on the bias",
        ),
        (
            "I(a, b) <+ ddt(ddt(V(a, b)));",
            "ddt(ddt(V(a, b)))",
            "applied to an expression that holds `ddt`",
        ),
        (
            "I(a, b) <+ ddt(V(a, b) + ddt(V(a, b)));",
            "ddt(V(a, b) + ddt(V(a, b)))",
            "applied to an expression that holds `ddt`",
        ),
        (
            "I(a, b) <+ ddt(V(a, b)) / ddt(V(a, b));",
            "ddt(V(a, b)) / ddt(V(a, b))",
            "stands in a denominator",
        ),
        (
            "I(a, b) <+ ddt(V(a, b)) * ddt(V(a, b));",
            "ddt(V(a, b)) * ddt(V(a, b))",
            "two `ddt` are multiplied",
        ),
        (
            "x = ddt(V(a, b));\n    I(a, b) <+ V(a, b) * x;",
            "V(a, b) * x",
            "multiplied by an expression that depends on the bias",
        ),
        (
            "x = c * ddt(V(a, b));\n    I(a, b) <+ x / V(a, b);",
            "x / V(a, b)",
            "divided by an expression that depends on the bias",
        ),
        (
            "I(a, b) <+ sqrt(ddt(V(a, b)));",
            "ddt(V(a, b))",
            "is an argument of `sqrt`",
        ),
        (
            "I(a, b) <+ pow(ddt(V(a, b)), 2.0);",
            "ddt(V(a, b))",
            "is an argument of `pow`",
        ),
        (
            "I(a, b) <+ ddt(V(a, b)) > 0.0 ? 1.0 : 2.0;",
            "ddt(V(a, b)) > 0.0",
            "is the operand of `>`",
        ),
        (
            "I(a, b) <+ ddt(V(a, b)) ? 1.0 : 2.0;",
            "ddt(V(a, b)) ?",
            "is the condition of `? :`",
        ),
        (
            "if (ddt(V(a, b)) > 0.0) I(a, b) <+ 1.0;",
            "ddt(V(a, b)) > 0.0",
            "is the operand of `>`",
        ),
    ];
    for (index, (body, needle, said)) in cases.into_iter().enumerate() {
        let name = format!("case{index}.va");
        let text = framed(declarations, &format!("    {body}\n"));
        let (out, _, lowered) = lower(&name, &text);
        let lowered = &lowered;
        let diagnostic = only_diagnostic(&out, lowered, &name, &text, needle);
        assert!(
            diagnostic.message.contains(said),
            "{body}: {}",
            diagnostic.message
        );
        // Nothing stood for the derivative: no charge was made of it.
        for (branch, contribution) in lowered.contributions() {
            assert!(contribution.charge.is_none(), "{body}: branch {branch:?}");
        }
    }
}

#[test]
fn a_ddt_whose_factor_stays_constant_in_time_becomes_a_charge() {
    let text = framed(
        "  parameter real c = 2.0;\n  real x, y, z, w, u;\n",
        concat!(
            "    x = c * ddt(V(a, b));\n",
            "    y = ddt(V(a, b) / c);\n",
            "    z = $temperature * ddt(V(a, b));\n",
            "    w = $vt(350.0) * ddt(V(a, b));\n",
            "    u = $vt * ddt(V(a, b));\n",
            "    I(a, b) <+ x + y + z + w + u - ddt(3.0) + ddt(V(a, b), 1e-6);\n",
        ),
    );
    let (out, analyzed, lowered) = lower("factors.va", &text);
    let lowered = &lowered;
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    let module = last_module(&analyzed);
    let ab = between(module, "a", "b");
    let contribution = lowered.contribution(ab).unwrap();
    assert_eq!(
        (contribution.side, contribution.static_part),
        (Side::Flow, None)
    );

    // The inputs of the charge: the potential, c, the circuit temperature
    // and the two forms of $vt.
    let charge = contribution.charge.expect("a charge");
    let reached = reachable(lowered, charge);
    assert!(reached.contains(&find(lowered, |kind| *kind == NodeKind::Input(potential(ab)))));
    assert!(reached.contains(&find(lowered, |kind| *kind
        == NodeKind::Input(parameter(module, "c")))));
    assert!(reached.contains(&find(lowered, |kind| *kind == NodeKind::Input(Input::Temperature))));
    assert!(reached.contains(&find(lowered, |kind| matches!(
        kind,
        NodeKind::Vt { temp: Some(_) }
    ))));
    assert!(reached.contains(&find(lowered, |kind| matches!(
        kind,
        NodeKind::Vt { temp: None }
    ))));

    let mut inputs = Inputs::new();
    inputs.set(potential(ab), 1.0);
    inputs.set(parameter(module, "c"), 2.0);
    inputs.set(Input::Temperature, 300.15);
    let vt = |t: f64| P_K * t / P_Q;
    let expected = 2.0 * 1.0 + 1.0 / 2.0 + 300.15 * 1.0 + vt(350.0) + vt(300.15) - 3.0 + 1.0;
    close(
        lowered
            .evaluate(&inputs)
            .contribution(lowered, ab)
            .unwrap()
            .1,
        expected,
    );
}

#[test]
fn equivalent_subexpressions_share_one_node() {
    let text = framed(
        "  branch (a, b) ab;\n  parameter real g = 2.0;\n  parameter real r = 3.0;\n  real x;\n",
        concat!(
            "    x = V(a, b) * g;\n",
            "    I(a, b) <+ g * V(a, b) * r + x * r;\n",
            "    I(ab) <+ pow(V(a, b), 2.0) + V(a, b) ** 2 + exp(x) + limexp(x) + (2.0 * r) + (r * 2.0);\n",
        ),
    );
    let (out, analyzed, lowered) = lower("shared.va", &text);
    let lowered = &lowered;
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    let module = last_module(&analyzed);
    let ab = named(module, "ab");
    let unnamed = between(module, "a", "b");
    let v = find(lowered, |kind| *kind == NodeKind::Input(potential(unnamed)));
    let g = find(lowered, |kind| {
        *kind == NodeKind::Input(parameter(module, "g"))
    });
    let r = find(lowered, |kind| {
        *kind == NodeKind::Input(parameter(module, "r"))
    });

    // One product g * V, written both ways round, and one (g * V) * r,
    // written as g * V * r and as x * r with x = V * g.
    let gv = product_of(lowered, g, v);
    let gvr = product_of(lowered, gv, r);
    let (op, lhs, rhs) = binary(
        lowered,
        lowered.contribution(unnamed).unwrap().static_part.unwrap(),
    );
    assert_eq!((op, lhs, rhs), (BinaryOp::Add, gvr, gvr));
    // pow(V, 2) and V ** 2 are one node...
    let power = find(lowered, |kind| {
        matches!(
            kind,
            NodeKind::Function {
                function: MathFunction::Pow,
                ..
            }
        )
    });
    let NodeKind::Function { function, args } = kind(lowered, power) else {
        panic!("pow, found {:?}", kind(lowered, power))
    };
    assert_eq!(
        (*function, args.as_slice()),
        (
            MathFunction::Pow,
            [v, find(lowered, |kind| *kind == NodeKind::Const(2.0))].as_slice()
        )
    );
    // ...exp and limexp are two nodes over the same operand...
    let exponential = find(lowered, |kind| {
        matches!(
            kind,
            NodeKind::Function {
                function: MathFunction::Exp,
                ..
            }
        )
    });
    let limited = find(lowered, |kind| matches!(kind, NodeKind::Limexp(_)));
    assert_ne!(exponential, limited);
    assert_eq!(lowered[exponential].kind.operands(), [gv].as_slice());
    assert_eq!(lowered[limited].kind.operands(), [gv].as_slice());
    // ...and 2.0 * r and r * 2.0 are one.
    product_of(
        lowered,
        find(lowered, |kind| *kind == NodeKind::Const(2.0)),
        r,
    );
    // Two products for the first branch, one for the second and five sums.
    assert_eq!(
        count(lowered, |kind| matches!(kind, NodeKind::Binary { .. })),
        9
    );

    let mut inputs = Inputs::new();
    inputs.set(potential(unnamed), 1.5);
    inputs.set(parameter(module, "g"), 2.0);
    inputs.set(parameter(module, "r"), 3.0);
    let evaluated = lowered.evaluate(&inputs);
    close(evaluated.contribution(lowered, unnamed).unwrap().0, 18.0);
    let x: f64 = 2.0 * 1.5;
    close(
        evaluated.contribution(lowered, ab).unwrap().0,
        1.5f64.powf(2.0) * 2.0 + x.exp() + x.exp() + 2.0 * 3.0 + 3.0 * 2.0,
    );
}

#[test]
fn nothing_gives_way_to_an_algebraic_identity() {
    let text = framed(
        "  parameter real g = 1.0;\n  real x;\n",
        concat!(
            "    x = g - g;\n",
            "    I(a, b) <+ x * V(a, b) + V(a, b) * 0.0 + V(a, b) + 0.0 + V(a, b) / 1.0;\n",
        ),
    );
    let (out, analyzed, lowered) = lower("identity.va", &text);
    let lowered = &lowered;
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    let module = last_module(&analyzed);
    let ab = between(module, "a", "b");
    let v = find(lowered, |kind| *kind == NodeKind::Input(potential(ab)));
    let g = find(lowered, |kind| {
        *kind == NodeKind::Input(parameter(module, "g"))
    });
    let zero = find(lowered, |kind| *kind == NodeKind::Const(0.0));
    let one = find(lowered, |kind| *kind == NodeKind::Const(1.0));

    // g - g, x * V, V * 0.0, V + 0.0 and V / 1.0 all stand as written: a
    // difference, two products, a quotient and four sums.
    assert_eq!(
        count(lowered, |kind| matches!(kind, NodeKind::Binary { .. })),
        8
    );
    let difference = find(lowered, |kind| {
        matches!(
            kind,
            NodeKind::Binary {
                op: BinaryOp::Sub,
                ..
            }
        )
    });
    assert_eq!(binary(lowered, difference), (BinaryOp::Sub, g, g));
    product_of(lowered, difference, v);
    product_of(lowered, v, zero);
    assert_eq!(
        count(
            lowered,
            |kind| matches!(kind, NodeKind::Binary { op: BinaryOp::Add, lhs, rhs } if *lhs == zero || *rhs == zero)
        ),
        1
    );
    assert_eq!(
        count(
            lowered,
            |kind| matches!(kind, NodeKind::Binary { op: BinaryOp::Div, lhs, rhs } if sorted([*lhs, *rhs]) == sorted([v, one]))
        ),
        1
    );

    // At a finite bias the value is what the identity would give...
    let mut inputs = Inputs::new();
    inputs.set(potential(ab), 2.0);
    inputs.set(parameter(module, "g"), 1.0);
    close(
        lowered
            .evaluate(&inputs)
            .contribution(lowered, ab)
            .unwrap()
            .0,
        4.0,
    );
    // ...and where the identity would not tell the terms apart, it is what
    // the source says.
    inputs.set(potential(ab), f64::INFINITY);
    assert!(lowered
        .evaluate(&inputs)
        .contribution(lowered, ab)
        .unwrap()
        .0
        .unwrap()
        .is_nan());
}

#[test]
fn variables_merge_after_if_and_else_over_the_value_of_the_arm_that_ran() {
    let text = framed(
        "  branch (a, b) ab;\n  real x, y, z, w;\n",
        concat!(
            "    x = 1.0;\n",
            "    y = 2.0;\n",
            "    if (V(a, b) > 0.5) begin\n",
            "      x = 3.0;\n",
            "      y = V(a, b);\n",
            "    end else begin\n",
            "      y = 9.0;\n",
            "      z = 7.0;\n",
            "    end\n",
            "    if (V(a, b) > 0.5) w = 5.0; else w = 5.0;\n",
            "    I(a, b) <+ x;\n",
            "    I(ab) <+ y + z + w;\n",
        ),
    );
    let (out, analyzed, lowered) = lower("merge.va", &text);
    let lowered = &lowered;
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    let module = last_module(&analyzed);
    let ab = named(module, "ab");
    let unnamed = between(module, "a", "b");
    let v = find(lowered, |kind| *kind == NodeKind::Input(potential(unnamed)));

    // One condition, written twice, is one node.
    let condition = find(lowered, |kind| {
        matches!(
            kind,
            NodeKind::Binary {
                op: BinaryOp::Gt,
                ..
            }
        )
    });
    assert_eq!(
        lowered[condition].kind.operands(),
        [v, find(lowered, |kind| *kind == NodeKind::Const(0.5))].as_slice()
    );
    // x: 1.0 before, 3.0 in the first arm, nothing in the second.
    let (_, then, otherwise) = selection(
        lowered,
        lowered.contribution(unnamed).unwrap().static_part.unwrap(),
    );
    assert_eq!(
        (kind(lowered, then), kind(lowered, otherwise)),
        (&NodeKind::Const(3.0), &NodeKind::Const(1.0))
    );
    // y: 2.0 before, V(a, b) in the first arm and 9.0 in the second. z:
    // nothing before, 7.0 in the second arm alone. w: 5.0 either way, which
    // is no selection at all.
    assert_eq!(
        count(lowered, |kind| matches!(kind, NodeKind::Select { .. })),
        3
    );
    let (op, a, b) = binary(
        lowered,
        lowered.contribution(ab).unwrap().static_part.unwrap(),
    );
    assert_eq!(op, BinaryOp::Add);
    let (sum, w) = split(lowered, (a, b), |kind| {
        matches!(
            kind,
            NodeKind::Binary {
                op: BinaryOp::Add,
                ..
            }
        )
    });
    assert_eq!(kind(lowered, w), &NodeKind::Const(5.0));
    let (op, a, b) = binary(lowered, sum);
    assert_eq!(op, BinaryOp::Add);
    let (y, z) = split(
        lowered,
        (a, b),
        |kind| matches!(kind, NodeKind::Select { then, .. } if *then == v),
    );
    assert_eq!(
        selection(lowered, y),
        (
            condition,
            v,
            find(lowered, |kind| *kind == NodeKind::Const(9.0))
        )
    );
    assert_eq!(
        selection(lowered, z),
        (
            condition,
            find(lowered, |kind| *kind == NodeKind::Const(0.0)),
            find(lowered, |kind| *kind == NodeKind::Const(7.0))
        )
    );

    for (vd, expected_x, expected_rest) in [
        (1.0, 3.0, 1.0 + 0.0 + 5.0),
        (0.5, 1.0, 9.0 + 7.0 + 5.0),
        (0.1, 1.0, 9.0 + 7.0 + 5.0),
    ] {
        let mut inputs = Inputs::new();
        inputs.set(potential(unnamed), vd);
        let evaluated = lowered.evaluate(&inputs);
        close(
            evaluated.contribution(lowered, unnamed).unwrap().0,
            expected_x,
        );
        close(
            evaluated.contribution(lowered, ab).unwrap().0,
            expected_rest,
        );
    }
}

#[test]
fn a_contribution_inside_an_arm_contributes_where_the_arm_runs() {
    let text = framed(
        "  parameter real s = 2.0;\n  parameter real c = 0.5;\n",
        concat!(
            "    I(a, b) <+ 1.0;\n",
            "    if (V(a, b) > 0.5) I(a, b) <+ 7.0;\n",
            "    if (V(a, b) < 0.25) begin end else I(a, b) <+ s;\n",
            "    if (V(a, b) > 0.5) begin if (V(a, b) > 1.5) I(a, b) <+ 4.0; end\n",
            "    if (c > 0.25) I(a, b) <+ c * ddt(V(a, b));\n",
        ),
    );
    let (out, analyzed, lowered) = lower("arms.va", &text);
    let lowered = &lowered;
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    let module = last_module(&analyzed);
    let ab = between(module, "a", "b");
    assert!(lowered.contribution(ab).is_some());

    // Five selections, each with nothing as the alternative where its arm
    // does not run: four over the static part and one over the charge.
    let zero = find(lowered, |kind| *kind == NodeKind::Const(0.0));
    let selections: Vec<(NodeId, NodeId, NodeId)> = lowered
        .nodes()
        .iter()
        .enumerate()
        .filter(|(_, node)| matches!(node.kind, NodeKind::Select { .. }))
        .map(|(index, _)| selection(lowered, NodeId(index)))
        .collect();
    assert_eq!(selections.len(), 5);
    for (_, then, otherwise) in selections {
        assert!(then == zero || otherwise == zero, "{then:?} {otherwise:?}");
    }

    for (vd, expected) in [(2.0, 14.0), (1.0, 10.0), (0.5, 3.0), (0.1, 1.0)] {
        let mut inputs = Inputs::new();
        inputs.set(potential(ab), vd);
        inputs.set(parameter(module, "s"), 2.0);
        inputs.set(parameter(module, "c"), 0.5);
        let (steady, charge) = lowered.evaluate(&inputs).contribution(lowered, ab).unwrap();
        close(steady, expected);
        close(charge, 0.5 * vd);
    }
}

#[test]
fn else_if_chains_merge_in_the_order_they_are_written() {
    let text = framed(
        "  branch (a, b) ab;\n  real x, y;\n",
        concat!(
            "    if (V(a, b) < 0.0) x = 1.0;\n",
            "    else if (V(a, b) < 1.0) x = 2.0;\n",
            "    else x = 3.0;\n",
            "    if (V(a, b) < 0.0) y = 1.0;\n",
            "    else if (V(a, b) < 1.0) y = 2.0;\n",
            "    I(a, b) <+ x;\n",
            "    I(ab) <+ y;\n",
        ),
    );
    let (out, analyzed, lowered) = lower("chain.va", &text);
    let lowered = &lowered;
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    let module = last_module(&analyzed);
    let ab = named(module, "ab");
    let unnamed = between(module, "a", "b");
    let v = find(lowered, |kind| *kind == NodeKind::Input(potential(unnamed)));
    let zero = find(lowered, |kind| *kind == NodeKind::Const(0.0));
    let one = find(lowered, |kind| *kind == NodeKind::Const(1.0));

    // x is V < 0 ? 1 : V < 1 ? 2 : 3...
    let (first, taken, rest) = selection(
        lowered,
        lowered.contribution(unnamed).unwrap().static_part.unwrap(),
    );
    assert_eq!(lowered[first].kind.operands(), [v, zero].as_slice());
    assert_eq!(kind(lowered, taken), &NodeKind::Const(1.0));
    let (second, taken, fallback) = selection(lowered, rest);
    assert_eq!(lowered[second].kind.operands(), [v, one].as_slice());
    assert_eq!(
        (kind(lowered, taken), kind(lowered, fallback)),
        (&NodeKind::Const(2.0), &NodeKind::Const(3.0))
    );
    // ...and y, with nothing before it and no `else`, is zero where no arm
    // runs.
    let (again, _, rest) = selection(
        lowered,
        lowered.contribution(ab).unwrap().static_part.unwrap(),
    );
    assert_eq!(again, first);
    let (again, taken, fallback) = selection(lowered, rest);
    assert_eq!(again, second);
    assert_eq!(
        (kind(lowered, taken), kind(lowered, fallback)),
        (&NodeKind::Const(2.0), &NodeKind::Const(0.0))
    );

    // The second condition is evaluated only when the first does not settle
    // the chain.
    for (vd, expected_x, expected_y, reaches_second) in [
        (-1.0, 1.0, 1.0, false),
        (0.5, 2.0, 2.0, true),
        (2.0, 3.0, 0.0, true),
    ] {
        let mut inputs = Inputs::new();
        inputs.set(potential(unnamed), vd);
        let evaluated = lowered.evaluate(&inputs);
        close(
            evaluated.contribution(lowered, unnamed).unwrap().0,
            expected_x,
        );
        close(evaluated.contribution(lowered, ab).unwrap().0, expected_y);
        assert!(evaluated.value(first).is_some());
        assert_eq!(evaluated.value(second).is_some(), reaches_second);
    }
}

/// The comparison of the potential with a constant, written `op`.
fn comparison(lowered: &ad::Lowered, op: BinaryOp, value: f64) -> NodeId {
    let constant = find(lowered, |kind| *kind == NodeKind::Const(value));
    find(lowered, |kind| {
        matches!(
            kind,
            NodeKind::Binary { op: found, lhs, rhs, .. }
                if *found == op && (*lhs == constant || *rhs == constant)
        )
    })
}

#[test]
fn the_logical_operators_stop_at_the_operand_that_settles_them() {
    let text = framed(
        "  real x, y, z;\n",
        concat!(
            "    if (V(a, b) > 0.5 && V(a, b) < 1.5) x = 1.0; else x = 0.0;\n",
            "    if (V(a, b) < 0.0 || V(a, b) > 2.0) y = 1.0; else y = 0.0;\n",
            "    if (!(V(a, b) > 0.5)) z = 1.0; else z = 0.0;\n",
            "    I(a, b) <+ x + 10.0 * y + 100.0 * z;\n",
        ),
    );
    let (out, analyzed, lowered) = lower("logic.va", &text);
    let lowered = &lowered;
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    let module = last_module(&analyzed);
    let ab = between(module, "a", "b");
    let zero = find(lowered, |kind| *kind == NodeKind::Const(0.0));
    let one = find(lowered, |kind| *kind == NodeKind::Const(1.0));

    // a && b is a selection over the truth of a that yields the truth of b
    // or 0, and a || b a selection that yields 1 or the truth of b. The
    // comparison with 0.5 is written twice and is one node, which `!` reads.
    let above = comparison(lowered, BinaryOp::Gt, 0.5);
    let and_rhs = comparison(lowered, BinaryOp::Lt, 1.5);
    let below = comparison(lowered, BinaryOp::Lt, 0.0);
    let or_rhs = comparison(lowered, BinaryOp::Gt, 2.0);
    let truth = |node: NodeId| {
        find(
            lowered,
            |kind| matches!(kind, NodeKind::Binary { op: BinaryOp::Ne, lhs, rhs } if sorted([*lhs, *rhs]) == sorted([node, zero])),
        )
    };
    let conjunction = find(
        lowered,
        |kind| matches!(kind, NodeKind::Select { then, .. } if *then == truth(and_rhs)),
    );
    assert_eq!(
        selection(lowered, conjunction),
        (truth(above), truth(and_rhs), zero)
    );
    let disjunction = find(
        lowered,
        |kind| matches!(kind, NodeKind::Select { otherwise, .. } if *otherwise == truth(or_rhs)),
    );
    assert_eq!(
        selection(lowered, disjunction),
        (truth(below), one, truth(or_rhs))
    );
    assert_eq!(
        kind(
            lowered,
            find(lowered, |kind| {
                matches!(
                    kind,
                    NodeKind::Unary {
                        op: UnaryOp::LogicalNot,
                        ..
                    }
                )
            })
        ),
        &NodeKind::Unary {
            op: UnaryOp::LogicalNot,
            operand: above,
        }
    );

    // The operand that does not settle the operator is not evaluated.
    for (vd, expected, reaches_and_rhs, reaches_or_rhs) in [
        (1.0, 1.0, true, true),
        (2.5, 10.0, true, true),
        (0.2, 100.0, false, true),
        (-1.0, 110.0, false, false),
    ] {
        let mut inputs = Inputs::new();
        inputs.set(potential(ab), vd);
        let evaluated = lowered.evaluate(&inputs);
        close(evaluated.contribution(lowered, ab).unwrap().0, expected);
        assert_eq!(evaluated.value(and_rhs).is_some(), reaches_and_rhs, "{vd}");
        assert_eq!(evaluated.value(or_rhs).is_some(), reaches_or_rhs, "{vd}");
    }
}

#[test]
fn a_long_chain_of_else_if_arms_is_followed() {
    // A chain of arms is one conditional statement in the HIR, and nothing
    // bounds its length: the lowering follows it without a recursion.
    let arms = 2000;
    let mut body = String::from("    x = -1.0;\n");
    for index in 0..arms {
        let keyword = if index == 0 { "if" } else { "else if" };
        body.push_str(&format!(
            "    {keyword} (V(a, b) < {}.0) x = {}.0;\n",
            index + 1,
            f64::from(index as u16) + 10.0
        ));
    }
    body.push_str("    I(a, b) <+ x;\n");
    let text = framed("  real x;\n", &body);
    let (out, analyzed, lowered) = lower("long.va", &text);
    let lowered = &lowered;
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    let module = last_module(&analyzed);
    let ab = between(module, "a", "b");
    assert_eq!(
        count(lowered, |kind| matches!(kind, NodeKind::Select { .. })),
        arms
    );
    for (vd, expected) in [(0.5, 10.0), (1500.5, 1510.0), (5000.0, -1.0)] {
        let mut inputs = Inputs::new();
        inputs.set(potential(ab), vd);
        close(
            lowered
                .evaluate(&inputs)
                .contribution(lowered, ab)
                .unwrap()
                .0,
            expected,
        );
    }
}

#[test]
fn the_vccs_case_lowers_to_a_chain_of_selections_over_the_selector() {
    let (out, analyzed, lowered) = lower("vccs.va", VCCS);
    let lowered = &lowered;
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    let module = last_module(&analyzed);
    let pn = between(module, "p", "n");
    let control = between(module, "cp", "cn");
    let vc = find(lowered, |kind| *kind == NodeKind::Input(potential(control)));
    let gm = find(lowered, |kind| {
        *kind == NodeKind::Input(parameter(module, "gm"))
    });
    let law = find(lowered, |kind| {
        *kind == NodeKind::Input(parameter(module, "law"))
    });
    let contribution = lowered.contribution(pn).unwrap();
    assert_eq!((contribution.side, contribution.charge), (Side::Flow, None));

    // law == 1 ? gm * vc : law == 2 ? ... : law == 3 ? ... : the default.
    let (first, linear, rest) = selection(lowered, contribution.static_part.unwrap());
    let (second, saturating, rest) = selection(lowered, rest);
    let (third, softplus, fallback) = selection(lowered, rest);
    for (index, condition) in [first, second, third].into_iter().enumerate() {
        let (op, a, b) = binary(lowered, condition);
        assert_eq!(op, BinaryOp::Eq);
        let (selector, label) = split(lowered, (a, b), is_parameter);
        assert_eq!(selector, law);
        assert_eq!(
            kind(lowered, label),
            &NodeKind::Const(f64::from(index as u8 + 1))
        );
    }
    assert_eq!(product_of(lowered, gm, vc), linear);
    for (node, function) in [
        (saturating, MathFunction::Tanh),
        (softplus, MathFunction::Ln),
        (fallback, MathFunction::Hypot),
    ] {
        let with = |node: &&NodeId| matches!(kind(lowered, **node), NodeKind::Function { function: f, .. } if *f == function);
        assert_eq!(reachable(lowered, node).iter().filter(with).count(), 1);
    }

    for (chosen, expected) in [
        (1.0, 1e-3 * 0.7),
        (2.0, 1e-3 * 0.7f64.tanh()),
        (3.0, 1e-3 * (1.0 + 0.7f64.exp()).ln()),
        (4.0, 1e-3 * (0.7f64.hypot(1.0) - 1.0)),
    ] {
        let mut inputs = Inputs::new();
        inputs.set(potential(control), 0.7);
        inputs.set(parameter(module, "gm"), 1e-3);
        inputs.set(parameter(module, "law"), chosen);
        close(
            lowered
                .evaluate(&inputs)
                .contribution(lowered, pn)
                .unwrap()
                .0,
            expected,
        );
    }

    // Several labels on one item are one condition, and with no `default`
    // item nothing is selected where no label matches.
    let text = framed(
        "  parameter integer k = 1;\n  real out;\n",
        concat!(
            "    case (k)\n",
            "      1, 2: out = 10.0;\n",
            "      3: out = 20.0;\n",
            "    endcase\n",
            "    I(a, b) <+ out;\n",
        ),
    );
    let (out, analyzed, lowered) = lower("labels.va", &text);
    let lowered = &lowered;
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    let module = last_module(&analyzed);
    let ab = between(module, "a", "b");
    let k = find(lowered, |kind| {
        *kind == NodeKind::Input(parameter(module, "k"))
    });
    let one = find(lowered, |kind| *kind == NodeKind::Const(1.0));
    let (either, ten, rest) = selection(
        lowered,
        lowered.contribution(ab).unwrap().static_part.unwrap(),
    );
    assert_eq!(kind(lowered, ten), &NodeKind::Const(10.0));
    let (first, yes, second) = selection(lowered, either);
    assert_eq!(kind(lowered, yes), &NodeKind::Const(1.0));
    let commutative = |node: NodeId| {
        let (_, a, b) = binary(lowered, node);
        sorted([a, b])
    };
    assert_eq!(commutative(first), sorted([k, one]));
    assert_eq!(
        commutative(second),
        sorted([k, find(lowered, |kind| *kind == NodeKind::Const(2.0))])
    );
    let (third, twenty, nothing) = selection(lowered, rest);
    assert_eq!(
        (kind(lowered, twenty), kind(lowered, nothing)),
        (&NodeKind::Const(20.0), &NodeKind::Const(0.0))
    );
    assert_eq!(
        commutative(third),
        sorted([k, find(lowered, |kind| *kind == NodeKind::Const(3.0))])
    );
    for (value, expected) in [(1.0, 10.0), (2.0, 10.0), (3.0, 20.0), (5.0, 0.0)] {
        let mut inputs = Inputs::new();
        inputs.set(parameter(module, "k"), value);
        close(
            lowered
                .evaluate(&inputs)
                .contribution(lowered, ab)
                .unwrap()
                .0,
            expected,
        );
    }
}

#[test]
fn what_the_lowering_does_not_take_is_reported_where_it_stands() {
    let cases = [
        // The declarations, what is written, where it is reported and what
        // is said of it.
        (
            "  parameter integer k = 1;\n  real x;\n",
            "casex (k) 1: x = 1.0; endcase",
            "casex",
            "does not support a `casex` statement",
        ),
        (
            "  parameter integer k = 1;\n  real x;\n",
            "casez (k) 1: x = 1.0; endcase",
            "casez",
            "does not support a `casez` statement",
        ),
        (
            "",
            "I(a, b) <+ idt(V(a, b));",
            "idt(",
            "the analog operator `idt`",
        ),
        (
            "",
            "I(a, b) <+ absdelay(V(a, b), 1n);",
            "absdelay(",
            "the analog operator `absdelay`",
        ),
        (
            "",
            "I(a, b) <+ ddx(V(a, b), V(a));",
            "ddx(",
            "the analog operator `ddx`",
        ),
        (
            "  parameter integer k = 1;\n",
            "I(a, b) <+ k << 2;",
            "k << 2",
            "the binary `<<` operator",
        ),
        (
            "  parameter integer k = 1;\n",
            "I(a, b) <+ k & 3;",
            "k & 3",
            "the binary `&` operator",
        ),
        (
            "",
            "V(a, b) <+ 1.0;\n    I(a, b) <+ 2.0;",
            "I(a, b) <+ 2.0",
            "to its potential and to its flow",
        ),
        (
            "  branch (a, b) ab;\n  real x;\n",
            "I(a, b) <+ 1.0;\n    x = I(a, b) * 2.0;\n    I(ab) <+ x;",
            "I(a, b) * 2.0",
            "contributed to and read back as its flow",
        ),
    ];
    for (index, (declarations, body, needle, said)) in cases.into_iter().enumerate() {
        let name = format!("unsupported{index}.va");
        let text = framed(declarations, &format!("    {body}\n"));
        let (out, _, lowered) = lower(&name, &text);
        let lowered = &lowered;
        let diagnostic = only_diagnostic(&out, lowered, &name, &text, needle);
        assert!(
            diagnostic.message.contains(said),
            "{body}: {}",
            diagnostic.message
        );
    }
}

#[test]
fn an_analog_initial_block_is_reported_unless_it_holds_nothing() {
    let header = concat!(
        "`include \"disciplines.vams\"\n",
        "module m(a, b);\n",
        "  inout a, b;\n",
        "  electrical a, b;\n",
        "  real x;\n",
    );
    let footer = "  analog I(a, b) <+ 1.0;\nendmodule\n";

    let text = format!("{header}  analog initial x = 0.0;\n{footer}");
    let (out, _, lowered) = lower("initial.va", &text);
    let lowered = &lowered;
    let diagnostic = only_diagnostic(&out, lowered, "initial.va", &text, "analog initial");
    assert!(diagnostic.message.contains("`analog initial`"));
    // The analog block is lowered all the same.
    assert_eq!(lowered.contributions().count(), 1);

    let text = format!("{header}  analog initial ;\n{footer}");
    let (out, _, lowered) = lower("empty.va", &text);
    let lowered = &lowered;
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    assert_eq!(lowered.contributions().count(), 1);
}

#[test]
fn what_the_semantic_stage_left_out_is_reported_again() {
    let text = framed(
        "  real x;\n",
        concat!(
            "    x = no_such_variable;\n",
            "    for (x = 0.0; x < 3.0; x = x + 1.0) begin end\n",
            "    I(a, b) <+ 1.0;\n",
        ),
    );
    let (out, analyzed, lowered) = lower_any("left_out.va", &text, &ad::Options::default());
    let lowered = &lowered;
    assert!(analyzed.has_errors());
    assert_eq!(kinds(lowered), [Kind::Unsupported, Kind::Unsupported]);
    let found: Vec<(usize, usize, &str)> = lowered
        .diagnostics()
        .iter()
        .map(|diagnostic| {
            let (_, line, column) = anchored(&out, diagnostic);
            (line, column, diagnostic.message.as_str())
        })
        .collect();
    assert_eq!((found[0].0, found[0].1), place(&text, "no_such_variable"));
    assert!(found[0]
        .2
        .contains("an expression the semantic stage left out"));
    assert_eq!((found[1].0, found[1].1), place(&text, "for ("));
    assert!(found[1]
        .2
        .contains("a statement the semantic stage left out"));
    // The statement that is well formed is lowered all the same.
    assert_eq!(lowered.contributions().count(), 1);
}

#[test]
fn the_diagnostic_list_is_bounded() {
    let body = "    I(a, b) <+ idt(V(a, b));\n".repeat(5);
    let text = framed("", &body);
    let (_, _, lowered) = lower_any("bounded.va", &text, &ad::Options { max_diagnostics: 2 });
    assert!(lowered.has_errors());
    assert_eq!(lowered.diagnostics().len(), 2);
    assert_eq!(lowered.diagnostics().suppressed(), 3);
    assert_eq!(kinds(&lowered), [Kind::Unsupported; 2]);
}

#[test]
fn integer_expressions_keep_their_division_and_conversion() {
    let text = framed(
        "  integer i;\n  branch (a, b) ab;\n",
        concat!(
            "    i = -2.5;\n",
            "    I(a, b) <+ (7 / 2) + i;\n",
            "    I(ab) <+ 2 ** 3 + i * 0.5;\n",
        ),
    );
    let (out, analyzed, lowered) = lower("integers.va", &text);
    let lowered = &lowered;
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    let module = last_module(&analyzed);
    let ab = named(module, "ab");
    let unnamed = between(module, "a", "b");

    // 7 / 2 is an integer division: the real quotient, truncated toward zero.
    let truncated = find(lowered, |kind| matches!(kind, NodeKind::Trunc(_)));
    let NodeKind::Trunc(quotient) = kind(lowered, truncated) else {
        panic!("a truncation")
    };
    let (op, lhs, rhs) = binary(lowered, *quotient);
    assert_eq!(
        (op, kind(lowered, lhs), kind(lowered, rhs)),
        (BinaryOp::Div, &NodeKind::Const(7.0), &NodeKind::Const(2.0))
    );
    // i = -2.5 rounds away from zero, and 2 ** 3 is an integer power.
    assert_eq!(count(lowered, |kind| matches!(kind, NodeKind::Round(_))), 2);
    let evaluated = lowered.evaluate(&Inputs::new());
    close(evaluated.contribution(lowered, unnamed).unwrap().0, 0.0);
    close(evaluated.contribution(lowered, ab).unwrap().0, 6.5);
}

#[test]
fn temperature_vt_and_param_given_are_inputs_and_nodes_of_the_dag() {
    let text = framed(
        "  parameter real g = 2.0;\n",
        "    I(a, b) <+ $vt * $temperature / 2.0 + ($param_given(g) ? g : 1.0) * $vt(350.0) + $vt();\n",
    );
    let (out, analyzed, lowered) = lower("thermal.va", &text);
    let lowered = &lowered;
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    let module = last_module(&analyzed);
    let ab = between(module, "a", "b");
    let g = find(lowered, |kind| {
        *kind == NodeKind::Input(parameter(module, "g"))
    });
    let one = find(lowered, |kind| *kind == NodeKind::Const(1.0));

    // $vt and $vt() are one node over the circuit temperature, and $vt(350.0)
    // is a node over the constant.
    assert_eq!(
        count(lowered, |kind| matches!(kind, NodeKind::Vt { temp: None })),
        1
    );
    let warm = find(lowered, |kind| {
        matches!(kind, NodeKind::Vt { temp: Some(_) })
    });
    let NodeKind::Vt { temp: Some(t) } = kind(lowered, warm) else {
        panic!("$vt over a temperature")
    };
    assert_eq!(kind(lowered, *t), &NodeKind::Const(350.0));
    // $param_given(g) ? g : 1.0 selects over one input.
    let given = find(lowered, |kind| {
        matches!(kind, NodeKind::Input(Input::Given(_)))
    });
    assert_eq!(
        selection(
            lowered,
            find(lowered, |kind| matches!(kind, NodeKind::Select { .. }))
        ),
        (given, g, one)
    );
    // The inputs: the temperature, the parameter and its presence, and no
    // branch signal, so that every node stays constant in time.
    let listed: HashSet<Input> = lowered.inputs().iter().copied().collect();
    let expected: HashSet<Input> = [
        Input::Temperature,
        parameter(module, "g"),
        Input::Given(module.param("g").unwrap()),
    ]
    .into_iter()
    .collect();
    assert_eq!(listed, expected);
    assert!(lowered.nodes().iter().all(|node| node.time_invariant));

    let vt = |temperature: f64| P_K * temperature / P_Q;
    for (presence, factor) in [(1.0, 2.0), (0.0, 1.0)] {
        let mut inputs = Inputs::new();
        inputs.set(Input::Temperature, 300.15);
        inputs.set(parameter(module, "g"), 2.0);
        inputs.set(Input::Given(module.param("g").unwrap()), presence);
        close(
            lowered
                .evaluate(&inputs)
                .contribution(lowered, ab)
                .unwrap()
                .0,
            vt(300.15) * 300.15 / 2.0 + factor * vt(350.0) + vt(300.15),
        );
    }
}

#[test]
fn the_analog_blocks_of_a_module_act_as_one() {
    let text = concat!(
        "`include \"disciplines.vams\"\n",
        "module m(a, b);\n",
        "  inout a, b;\n",
        "  electrical a, b;\n",
        "  real x;\n",
        "  analog begin x = 1.0; end\n",
        "  analog I(a, b) <+ x;\n",
        "  analog I(a, b) <+ 2.0;\n",
        "endmodule\n",
    );
    let (out, analyzed, lowered) = lower("blocks.va", text);
    let lowered = &lowered;
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    let module = last_module(&analyzed);
    let ab = between(module, "a", "b");
    let (op, lhs, rhs) = binary(
        lowered,
        lowered.contribution(ab).unwrap().static_part.unwrap(),
    );
    assert_eq!(op, BinaryOp::Add);
    assert_eq!(
        sorted([lhs, rhs]),
        sorted([
            find(lowered, |kind| *kind == NodeKind::Const(1.0)),
            find(lowered, |kind| *kind == NodeKind::Const(2.0))
        ])
    );
    close(
        lowered
            .evaluate(&Inputs::new())
            .contribution(lowered, ab)
            .unwrap()
            .0,
        3.0,
    );
}

fn at_origin() -> Span {
    Span::new(BytePos(0), BytePos(0))
}

fn ident(name: &str) -> Ident {
    Ident {
        name: name.to_owned(),
        span: at_origin(),
    }
}

fn real(value: f64) -> Expr {
    Expr {
        kind: ExprKind::Const(Number::Real(value)),
        ty: Type::Real,
        span: at_origin(),
    }
}

/// The potential of the one branch, as an expression.
fn voltage() -> Expr {
    Expr {
        kind: ExprKind::Probe(Probe {
            branch: BranchId(0),
            nature: NatureId(0),
            side: Side::Potential,
            orientation: Orientation::Forward,
            span: at_origin(),
        }),
        ty: Type::Real,
        span: at_origin(),
    }
}

/// The flow of the one branch, as the target of a contribution.
fn current() -> Probe {
    Probe {
        branch: BranchId(0),
        nature: NatureId(0),
        side: Side::Flow,
        orientation: Orientation::Forward,
        span: at_origin(),
    }
}

fn the_parameter() -> Expr {
    Expr {
        kind: ExprKind::Param(sema::ParamId(0)),
        ty: Type::Real,
        span: at_origin(),
    }
}

fn variable() -> Expr {
    Expr {
        kind: ExprKind::Var(sema::VarId(0)),
        ty: Type::Real,
        span: at_origin(),
    }
}

fn product(lhs: Expr, rhs: Expr) -> Expr {
    Expr {
        kind: ExprKind::Binary {
            op: BinaryOp::Mul,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
        },
        ty: Type::Real,
        span: at_origin(),
    }
}

fn ddt(args: Vec<Expr>) -> Expr {
    Expr {
        kind: ExprKind::Call {
            function: Function::Operator(AnalogOperator::Ddt),
            args,
        },
        ty: Type::Real,
        span: at_origin(),
    }
}

fn contributes(value: Expr) -> Stmt {
    Stmt {
        kind: StmtKind::Contribution {
            target: current(),
            value,
        },
        span: at_origin(),
    }
}

fn assigns(value: Expr) -> Stmt {
    Stmt {
        kind: StmtKind::Assignment {
            target: sema::VarId(0),
            value,
        },
        span: at_origin(),
    }
}

fn conditional(arms: Vec<IfArm>, otherwise: Option<Stmt>) -> Stmt {
    Stmt {
        kind: StmtKind::If {
            arms,
            otherwise: otherwise.map(Box::new),
        },
        span: at_origin(),
    }
}

/// A module with one branch from its first terminal to its second, one
/// parameter, one variable and the analog block `statements`, built without
/// the stages before the lowering.
fn hand_made(statements: Vec<Stmt>) -> Module {
    Module {
        name: ident("m"),
        span: at_origin(),
        nodes: ["a", "b"]
            .map(|name| Node {
                name: ident(name),
                span: at_origin(),
                kind: sema::NodeKind::Port {
                    direction: Some(Direction::Inout),
                },
                ground: None,
                discipline: None,
            })
            .to_vec(),
        branches: vec![Branch {
            name: None,
            aliases: Vec::new(),
            span: at_origin(),
            kind: BranchKind::Unnamed,
            from: Terminal::Node(sema::NodeId(0)),
            to: Terminal::Node(sema::NodeId(1)),
        }],
        params: vec![Param {
            name: ident("c"),
            span: at_origin(),
            ty: Type::Real,
            depth: 0,
            default: real(1.0),
            value: Some(Number::Real(1.0)),
            ranges: Vec::new(),
        }],
        vars: vec![Var {
            name: ident("x"),
            span: at_origin(),
            ty: Type::Real,
            depth: 0,
        }],
        analog: vec![Analog {
            initial: false,
            span: at_origin(),
            statement: Stmt {
                kind: StmtKind::Block(statements),
                span: at_origin(),
            },
        }],
    }
}

#[test]
fn a_hir_built_by_hand_is_lowered_or_reported_without_a_panic() {
    let options = ad::Options::default();
    let branch = BranchId(0);

    // A ddt under a condition that stays constant in time is a charge the
    // condition selects.
    let module = hand_made(vec![conditional(
        vec![IfArm {
            condition: the_parameter(),
            statement: contributes(product(the_parameter(), ddt(vec![voltage()]))),
        }],
        None,
    )]);
    let lowered = ad::lower(&module, &options);
    assert!(!lowered.has_errors());
    let charge = lowered.contribution(branch).unwrap().charge.unwrap();
    let (condition, then, otherwise) = selection(&lowered, charge);
    assert_eq!(input(&lowered, condition), Input::Param(sema::ParamId(0)));
    assert_eq!(kind(&lowered, otherwise), &NodeKind::Const(0.0));
    assert_eq!(binary(&lowered, then).0, BinaryOp::Mul);

    // A ddt under a condition that depends on the bias is reported and left
    // out of the charge.
    let module = hand_made(vec![conditional(
        vec![IfArm {
            condition: voltage(),
            statement: contributes(ddt(vec![real(1.0)])),
        }],
        None,
    )]);
    let lowered = ad::lower(&module, &options);
    let [diagnostic] = lowered.diagnostics().iter().collect::<Vec<_>>()[..] else {
        panic!("one diagnostic")
    };
    assert!(diagnostic
        .message
        .contains("stands under a condition that depends on the bias"));
    assert!(lowered.contribution(branch).unwrap().charge.is_none());

    // So is a variable that holds a ddt, assigned under such a condition.
    let module = hand_made(vec![
        conditional(
            vec![IfArm {
                condition: voltage(),
                statement: assigns(ddt(vec![real(1.0)])),
            }],
            Some(assigns(ddt(vec![real(2.0)]))),
        ),
        contributes(variable()),
    ]);
    let lowered = ad::lower(&module, &options);
    let [diagnostic] = lowered.diagnostics().iter().collect::<Vec<_>>()[..] else {
        panic!("one diagnostic")
    };
    assert!(diagnostic
        .message
        .contains("assigned under a condition that depends on the bias"));

    // The tolerance a ddt is given does not enter the charge.
    let module = hand_made(vec![contributes(ddt(vec![
        voltage(),
        Expr {
            kind: ExprKind::Nature(NatureId(1)),
            ty: Type::Real,
            span: at_origin(),
        },
    ]))]);
    let lowered = ad::lower(&module, &options);
    assert!(!lowered.has_errors());
    assert_eq!(
        kind(
            &lowered,
            lowered.contribution(branch).unwrap().charge.unwrap()
        ),
        &NodeKind::Input(potential(branch))
    );

    // A ddt of nothing, and a statement left out, are reported.
    let module = hand_made(vec![contributes(ddt(Vec::new()))]);
    let lowered = ad::lower(&module, &options);
    assert_eq!(kinds(&lowered), [Kind::Unsupported]);
    let module = hand_made(vec![
        Stmt {
            kind: StmtKind::Invalid,
            span: at_origin(),
        },
        Stmt {
            kind: StmtKind::Null,
            span: at_origin(),
        },
    ]);
    let lowered = ad::lower(&module, &options);
    assert_eq!(kinds(&lowered), [Kind::Unsupported]);
    assert_eq!(lowered.contributions().count(), 0);
}
