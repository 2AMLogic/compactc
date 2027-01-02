//! `compactc::ad` through its public interface: the fixtures lowered to a
//! static expression and a charge per branch; accumulation and the sign of a
//! reversed access; what can and cannot pass through `ddt`; the sharing of
//! equivalent subexpressions; the values of variables after conditional
//! statements; the alternative an arm that does not run never evaluates; the
//! values the declarations and the `analog initial` blocks give the analog
//! block, computed once at setup; and what is reported of what the lowering
//! does not take. The
//! Jacobian tests differentiate the same DAGs: the stamps of linear, grounded,
//! shared-node, internal-node and control branches with the signs of the
//! incidence; the closed form of the derivative of every function; the arm a
//! selection runs and never the other; the sharing of the derivative nodes; a
//! dual-number oracle at seeded random biases and a central-difference
//! cross-check; and what the stamp extraction does not take.

mod common;

use std::collections::HashSet;
use std::ops::{Add, Div, Mul, Neg, Sub};

use common::place;
use compactc::ad::{self, Input, Inputs, NodeId, NodeKind};
use compactc::preproc::{preprocess_source, BytePos, Options as SourceOptions, Preprocessed, Span};
use compactc::sema::{
    self, Analog, AnalogOperator, BinaryOp, Branch, BranchId, BranchKind, Direction, Expr,
    ExprKind, Function, Ident, IfArm, Kind, LimitFunction, MathFunction, Module, NatureId, Node,
    NoiseFunction, NoisePoint, Number, Orientation, Param, ParamId, Probe, Side, Stmt, StmtKind,
    Terminal, Type, UnaryOp, Var,
};
use compactc::syntax;

const RESISTOR: &str = include_str!("fixtures/analog/resistor.va");
const PARALLEL_RC: &str = include_str!("fixtures/analog/parallel_rc.va");
const DIODE: &str = include_str!("fixtures/analog/diode.va");
const VCCS: &str = include_str!("fixtures/analog/vccs.va");
const CAPACITOR: &str = include_str!("fixtures/analog/capacitor.va");
const DDX_DIODE: &str = include_str!("fixtures/osdi/ddx_diode.va");
const DDX_PROBES: &str = include_str!("fixtures/osdi/ddx_probes.va");
const INITIALIZED_RESISTOR: &str = include_str!("fixtures/osdi/initialized_resistor.va");
const DECLARED_RESISTOR: &str = include_str!("fixtures/osdi/declared_resistor.va");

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
fn message_text(part: &compactc::ad::MessagePart) -> &str {
    match part {
        compactc::ad::MessagePart::Text(text) => text.as_str(),
        _ => panic!("text"),
    }
}

fn argument(part: &compactc::ad::MessagePart) -> (NodeId, &compactc::sema::Format, bool) {
    match part {
        compactc::ad::MessagePart::Argument {
            node,
            format,
            integer,
        } => (*node, format, *integer),
        _ => panic!("an argument"),
    }
}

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
            "I(a, b) <+ slew(V(a, b), 1.0);",
            "slew(",
            "the analog operator `slew`",
        ),
        (
            "",
            "I(a, b) <+ absdelay(V(a, b), 1n);",
            "absdelay(",
            "the analog operator `absdelay`",
        ),
        (
            "",
            "I(a, b) <+ ddx(V(a, b) * V(a, b), I(a));",
            "ddx(",
            "`ddx` with respect to the flow of a branch",
        ),
        (
            "",
            "I(a, b) <+ ddx(ddt(V(a, b)), V(a));",
            "ddt(V(a, b))",
            "an expression that holds `ddt` is an argument of `ddx`",
        ),
        (
            "",
            "if (V(a) > 0) V(a, b) <+ 1.0; else I(a, b) <+ 2.0;",
            "V(a, b) <+ 1.0",
            "under a bias-dependent condition",
        ),
        (
            "  parameter integer k = 1;\n",
            "if (k) begin if (V(a) > 0) V(a, b) <+ 1.0; end else V(a, b) <+ 2.0;",
            "V(a, b) <+ 1.0",
            "under a bias-dependent condition",
        ),
        (
            "",
            "I(a, b) <+ I(<a>);",
            "I(<a>)",
            "flow probe through a port",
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

/// A module `m` over the ports `a` and `b` with the parameter `p` and the
/// variables `x` and `g`, with `setup` in its `analog initial` blocks and
/// `body` in its analog block.
fn initialized(setup: &str, body: &str) -> String {
    format!(
        concat!(
            "`include \"disciplines.vams\"\n",
            "module m(a, b);\n",
            "  inout a, b;\n",
            "  electrical a, b;\n",
            "  parameter real p = 2.0;\n",
            "  real x, g;\n",
            "{}",
            "  analog begin\n{}  end\nendmodule\n"
        ),
        setup, body
    )
}

#[test]
fn an_analog_initial_block_gives_the_analog_block_values_computed_once_at_setup() {
    // Two initial blocks act as one, in the order they are written: the
    // second reads what the first gave x.
    let text = initialized(
        "  analog initial x = p * $temperature;\n  analog initial g = x + 1.0;\n",
        "    I(a, b) <+ g * V(a, b);\n",
    );
    let (out, analyzed, lowered) = lower("initial.va", &text);
    let lowered = &lowered;
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    let module = last_module(&analyzed);
    let (x, g) = (module.var("x").unwrap(), module.var("g").unwrap());
    let ab = between(module, "a", "b");

    // The blocks act as one, in the order they are written: the value of g
    // is x + 1, with x the expression the first block gave it, p * the
    // temperature, over the inputs of the instance alone.
    let [(var, value_of_g)] = lowered.setup_values().collect::<Vec<_>>()[..] else {
        panic!("one value to set up")
    };
    assert_eq!(var, g);
    let (op, lhs, rhs) = binary(lowered, value_of_g);
    assert_eq!(op, BinaryOp::Add);
    let (value_of_x, one) = split(lowered, (lhs, rhs), |kind| {
        matches!(
            kind,
            NodeKind::Binary {
                op: BinaryOp::Mul,
                ..
            }
        )
    });
    assert_eq!(kind(lowered, one), &NodeKind::Const(1.0));
    assert_eq!(
        sorted([binary(lowered, value_of_x).1, binary(lowered, value_of_x).2]),
        sorted([
            find(lowered, |kind| *kind
                == NodeKind::Input(parameter(module, "p"))),
            find(lowered, |kind| *kind == NodeKind::Input(Input::Temperature))
        ])
    );
    assert!(lowered[value_of_g].time_invariant);

    // The analog block reads the value of g as an input, constant in time
    // as a parameter is: the only value to set up, as the analog block
    // never names x.
    let contribution = lowered
        .contribution(ab)
        .expect("the branch is contributed to");
    let (op, lhs, rhs) = binary(lowered, contribution.static_part.unwrap());
    assert_eq!(op, BinaryOp::Mul);
    let (setup_g, probe) = split(lowered, (lhs, rhs), |kind| {
        matches!(kind, NodeKind::Input(Input::Setup(_)))
    });
    assert_eq!(input(lowered, setup_g), Input::Setup(g));
    assert_eq!(input(lowered, probe), potential(ab));
    assert!(lowered[setup_g].time_invariant);
    assert!(lowered.inputs().contains(&Input::Setup(g)));
    assert!(!lowered.inputs().contains(&Input::Setup(x)));

    // Evaluated, the blocks run first and the analog block reads what they
    // gave: at two temperatures.
    let mut inputs = Inputs::new();
    inputs.set(parameter(module, "p"), 2e-3);
    inputs.set(potential(ab), 0.5);
    for temperature in [300.15, 273.15] {
        inputs.set(Input::Temperature, temperature);
        let expected = 2e-3 * temperature + 1.0;
        let evaluated = lowered.evaluate(&inputs);
        close(evaluated.value(value_of_x), 2e-3 * temperature);
        close(evaluated.value(value_of_g), expected);
        close(
            evaluated.contribution(lowered, ab).unwrap().0,
            expected * 0.5,
        );
    }

    // A variable the analog block never reads is no value to set up, and an
    // empty initial block gives none.
    let text = initialized("  analog initial x = 1.0;\n", "    I(a, b) <+ 1.0;\n");
    let (out, _, lowered) = lower("unread.va", &text);
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    assert!(lowered.setup_values().next().is_none());
    assert!(lowered.inputs().is_empty());
    let text = initialized(
        "  analog initial ;\n  analog initial begin end\n",
        "    I(a, b) <+ 1.0;\n",
    );
    let (out, _, lowered) = lower("empty.va", &text);
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    assert!(lowered.setup_values().next().is_none());
    assert_eq!(lowered.contributions().count(), 1);
}

#[test]
fn a_variable_keeps_its_setup_value_until_the_analog_block_assigns_it() {
    // Before the `if`, x is the setup value; an arm that assigns it gives
    // its value where it runs and the setup value elsewhere; an assignment
    // after that replaces it.
    let text = initialized(
        "  analog initial x = 1.0;\n",
        concat!(
            "    I(a, b) <+ x * V(a, b);\n",
            "    if (p > 1.0) x = 2.0;\n",
            "    I(a, b) <+ x * V(a, b);\n",
            "    x = 3.0;\n",
            "    I(a, b) <+ x * V(a, b);\n",
        ),
    );
    let (out, analyzed, lowered) = lower("kept.va", &text);
    let lowered = &lowered;
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    let module = last_module(&analyzed);
    let ab = between(module, "a", "b");
    let mut inputs = Inputs::new();
    inputs.set(potential(ab), 0.25);
    // The arm runs: 1 + 2 + 3; it does not: 1 + 1 + 3.
    for (p, expected) in [(2.0, 6.0), (0.5, 5.0)] {
        inputs.set(parameter(module, "p"), p);
        close(
            lowered
                .evaluate(&inputs)
                .contribution(lowered, ab)
                .unwrap()
                .0,
            expected * 0.25,
        );
    }
    // The selection reads the setup value on the arm that does not assign.
    let selected = find(lowered, |kind| matches!(kind, NodeKind::Select { .. }));
    let (condition, then, otherwise) = selection(lowered, selected);
    assert_eq!(
        binary(lowered, condition).0,
        BinaryOp::Gt,
        "the condition of the `if`"
    );
    assert_eq!(
        (kind(lowered, then), kind(lowered, otherwise)),
        (
            &NodeKind::Const(2.0),
            &NodeKind::Input(Input::Setup(module.var("x").unwrap()))
        )
    );
}

#[test]
fn one_sided_charge_assignments_have_no_static_part() {
    for assignment in [
        "if (p) x = ddt(V(a, b));",
        "if (p) ; else x = ddt(V(a, b));",
    ] {
        let text = initialized("", &format!("    {assignment} I(a, b) <+ x;\n"));
        let (out, _, lowered) = lower("charge_only.va", &text);
        assert!(!lowered.has_errors(), "{}", lowered.render(&out));
        let (_, contribution) = lowered.contributions().next().unwrap();
        assert!(contribution.charge.is_some(), "{assignment}");
        assert_eq!(contribution.static_part, None, "{assignment}");
    }
}

#[test]
fn an_overwritten_branch_merge_needs_no_setup_value() {
    let text = initialized(
        "  analog initial g = sqrt(p);\n",
        "    if (V(a, b) > 0.0) g = 5.0; g = 2.0; I(a, b) <+ g * V(a, b);\n",
    );
    let (out, analyzed, lowered) = lower("overwritten.va", &text);
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    assert!(lowered.setup_values().next().is_none());

    let module = last_module(&analyzed);
    let ab = between(module, "a", "b");
    let mut inputs = Inputs::new();
    inputs.set(potential(ab), -3.0);
    let evaluated = lowered.evaluate(&inputs);
    close(evaluated.contribution(&lowered, ab).unwrap().0, -6.0);
}

#[test]
fn setup_values_used_only_by_noise_reach_both_flicker_arguments() {
    let text = initialized(
        "  analog initial begin x = p * p; g = p + 1.0; end\n",
        "    I(a, b) <+ flicker_noise(x, g);\n",
    );
    let (out, analyzed, lowered) = lower("setup_noise.va", &text);
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    let module = last_module(&analyzed);
    assert_eq!(
        lowered
            .setup_values()
            .map(|(var, _)| var)
            .collect::<Vec<_>>(),
        [module.var("x").unwrap(), module.var("g").unwrap()]
    );
    let mut inputs = Inputs::new();
    inputs.set(parameter(module, "p"), 2.0);
    close(
        lowered.evaluate(&inputs).noise_density(&lowered, 0, 2.0),
        4.0 / 8.0,
    );
}

#[test]
fn a_setup_value_passes_through_ddt_as_a_parameter_does() {
    let text = initialized(
        "  analog initial g = 2.0;\n",
        "    I(a, b) <+ g * ddt(V(a, b));\n",
    );
    let (out, _, lowered) = lower("charge.va", &text);
    let lowered = &lowered;
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    let contribution = lowered.contributions().next().unwrap().1;
    assert_eq!(contribution.static_part, None);
    let (op, lhs, rhs) = binary(lowered, contribution.charge.unwrap());
    assert_eq!(op, BinaryOp::Mul);
    let (setup_g, _) = split(lowered, (lhs, rhs), |kind| {
        matches!(kind, NodeKind::Input(Input::Setup(_)))
    });
    assert!(lowered[setup_g].time_invariant);
}

#[test]
fn an_analog_initial_block_reads_param_given_and_branches_as_the_analog_block_does() {
    let text = initialized(
        concat!(
            "  analog initial begin\n",
            "    if ($param_given(p)) x = p; else x = 0.0;\n",
            "    g = x + 1.0;\n",
            "  end\n",
        ),
        "    I(a, b) <+ g * V(a, b);\n",
    );
    let (out, analyzed, lowered) = lower("given.va", &text);
    let lowered = &lowered;
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    let module = last_module(&analyzed);
    let ab = between(module, "a", "b");
    let mut inputs = Inputs::new();
    inputs.set(potential(ab), 1.0);
    inputs.set(parameter(module, "p"), 3.0);
    for (given, expected) in [(1.0, 4.0), (0.0, 1.0)] {
        inputs.set(Input::Given(module.param("p").unwrap()), given);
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
fn a_value_declared_with_a_variable_is_in_place_before_the_analog_initial_blocks_run() {
    // `x` is declared with a parameter expression and read by an initial
    // block; `g` is declared with a value the initial block replaces; `h`
    // is declared with a value no block touches. The analog block reads
    // all three through setup inputs.
    let text = concat!(
        "`include \"disciplines.vams\"\n",
        "module m(a, b);\n",
        "  inout a, b;\n",
        "  electrical a, b;\n",
        "  parameter real p = 2.0;\n",
        "  real x = p * 2.0, g = 1.0, h = 5.0;\n",
        "  analog initial g = x + 1.0;\n",
        "  analog begin\n",
        "    I(a, b) <+ (g + x + h) * V(a, b);\n",
        "  end\n",
        "endmodule\n",
    );
    let (out, analyzed, lowered) = lower("declared.va", text);
    let lowered = &lowered;
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    let module = last_module(&analyzed);
    let (x, g, h) = (
        module.var("x").unwrap(),
        module.var("g").unwrap(),
        module.var("h").unwrap(),
    );
    let ab = between(module, "a", "b");

    // The declared value of x is the value the initial block reads: g is
    // left with x + 1 over that expression, and h with its declared value.
    let setup: Vec<(sema::VarId, NodeId)> = lowered.setup_values().collect();
    assert_eq!(
        setup.iter().map(|(var, _)| *var).collect::<Vec<_>>(),
        [x, g, h]
    );
    let [(_, value_of_x), (_, value_of_g), (_, value_of_h)] = &setup[..] else {
        panic!("three values to set up")
    };
    assert_eq!(kind(lowered, *value_of_h), &NodeKind::Const(5.0));
    assert_eq!(binary(lowered, *value_of_x).0, BinaryOp::Mul);
    assert_eq!(
        input(lowered, binary(lowered, *value_of_x).1),
        parameter(module, "p")
    );
    let (op, lhs, rhs) = binary(lowered, *value_of_g);
    assert_eq!(op, BinaryOp::Add);
    let (product, one) = split(lowered, (lhs, rhs), |kind| {
        matches!(kind, NodeKind::Binary { .. })
    });
    assert_eq!(
        product, *value_of_x,
        "the initial block read the declared value"
    );
    assert_eq!(kind(lowered, one), &NodeKind::Const(1.0));
    assert!(lowered[*value_of_g].time_invariant);

    // The analog block reads each variable as an input the instance set up.
    let contribution = lowered.contribution(ab).unwrap();
    let static_part = contribution.static_part.unwrap();
    let reads = reachable(lowered, static_part);
    for var in [x, g, h] {
        let node = find(lowered, |kind| *kind == NodeKind::Input(Input::Setup(var)));
        assert!(reads.contains(&node), "the contribution reads {var:?}");
        assert!(lowered[node].time_invariant);
    }

    // The value of the parameter is the instance's: each evaluation gives
    // what its own p asks for. (p*2) + (p*2 + 1) + 5 = 4p + 6, times V.
    let mut inputs = Inputs::new();
    inputs.set(potential(ab), 0.5);
    for (p, expected) in [(3.0, 18.0), (0.5, 8.0)] {
        inputs.set(parameter(module, "p"), p);
        let evaluated = lowered.evaluate(&inputs);
        close(evaluated.value(*value_of_x), 2.0 * p);
        close(evaluated.value(*value_of_g), 2.0 * p + 1.0);
        close(evaluated.value(*value_of_h), 5.0);
        close(
            evaluated.contribution(lowered, ab).unwrap().0,
            expected * 0.5,
        );
    }
}

#[test]
fn a_declared_value_is_converted_as_an_assignment_converts_it() {
    // A real declared as an integer rounds to the nearest integer, ties
    // away from zero; an integer declared as a real is a real.
    let text = concat!(
        "`include \"disciplines.vams\"\n",
        "module m(a, b);\n",
        "  inout a, b;\n",
        "  electrical a, b;\n",
        "  integer up = 2.5, down = -2.5, below = 7;\n",
        "  real whole = 3;\n",
        "  analog I(a, b) <+ (up * 100.0 + down * 10.0 + below + whole) * V(a, b);\n",
        "endmodule\n",
    );
    let (out, analyzed, lowered) = lower("rounded.va", text);
    let lowered = &lowered;
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    let module = last_module(&analyzed);
    let ab = between(module, "a", "b");
    let setup: Vec<(sema::VarId, NodeId)> = lowered.setup_values().collect();
    assert_eq!(setup.len(), 4);
    // A real rounds through a node of the DAG where an integer is declared;
    // an integer needs no node, and the real takes the integer as it is.
    for (name, expected_kind) in [
        ("up", true),
        ("down", true),
        ("below", false),
        ("whole", false),
    ] {
        let (var, node) = setup
            .iter()
            .find(|(var, _)| module[*var].name.name == name)
            .unwrap();
        assert_eq!(
            matches!(kind(lowered, *node), NodeKind::ToInteger(_)),
            expected_kind,
            "{name}"
        );
        assert_eq!(module[*var].ty == Type::Integer, name != "whole", "{name}");
    }
    let mut inputs = Inputs::new();
    inputs.set(potential(ab), 1.0);
    let evaluated = lowered.evaluate(&inputs);
    for (name, expected) in [("up", 3.0), ("down", -3.0), ("below", 7.0), ("whole", 3.0)] {
        let (_, node) = setup
            .iter()
            .find(|(var, _)| module[*var].name.name == name)
            .unwrap();
        close(evaluated.value(*node), expected);
    }
    // 300 - 30 + 7 + 3 = 280.
    close(evaluated.contribution(lowered, ab).unwrap().0, 280.0);

    // A named block declares a variable as the module does: its value is
    // set up once, and the analog block reads it there on every entry.
    let text = concat!(
        "`include \"disciplines.vams\"\n",
        "module m(a, b);\n",
        "  inout a, b;\n",
        "  electrical a, b;\n",
        "  analog begin : scope\n",
        "    real t = 4.0;\n",
        "    I(a, b) <+ t * V(a, b);\n",
        "  end\n",
        "endmodule\n",
    );
    let (out, analyzed, lowered) = lower("scoped.va", text);
    let lowered = &lowered;
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    let module = last_module(&analyzed);
    let t = module.var("t").unwrap();
    assert_eq!(module[t].depth, 1);
    let [(var, value)] = lowered.setup_values().collect::<Vec<_>>()[..] else {
        panic!("one value to set up")
    };
    assert_eq!(var, t);
    assert_eq!(kind(lowered, value), &NodeKind::Const(4.0));
    let mut inputs = Inputs::new();
    let ab = between(module, "a", "b");
    inputs.set(potential(ab), 2.0);
    close(
        lowered
            .evaluate(&inputs)
            .contribution(lowered, ab)
            .unwrap()
            .0,
        8.0,
    );
}

#[test]
fn the_declared_resistor_is_the_initialized_resistor() {
    // The fixture that declares its values and the fixture whose `analog
    // initial` blocks assign them are the same device: the in-process
    // evaluation of each gives the closed form of the conductance
    // g = p * T + 1 in its residuals and its Jacobian, at every bias,
    // temperature and instance parameter tried.
    let (declared_out, declared_analyzed, declared) = lower("declared.va", DECLARED_RESISTOR);
    let (initialized_out, initialized_analyzed, initialized) =
        lower("initialized.va", INITIALIZED_RESISTOR);
    assert!(!declared.has_errors(), "{}", declared.render(&declared_out));
    assert!(
        !initialized.has_errors(),
        "{}",
        initialized.render(&initialized_out)
    );
    let (declared_module, initialized_module) = (
        last_module(&declared_analyzed),
        last_module(&initialized_analyzed),
    );
    // The only value the analog block reads is g, over p and the
    // temperature, in both.
    for (lowered, module) in [
        (&declared, declared_module),
        (&initialized, initialized_module),
    ] {
        let setup: Vec<(sema::VarId, NodeId)> = lowered.setup_values().collect();
        assert_eq!(
            setup.iter().map(|(var, _)| *var).collect::<Vec<_>>(),
            [module.var("g").unwrap()]
        );
        let (op, lhs, rhs) = binary(lowered, setup[0].1);
        assert_eq!(op, BinaryOp::Add);
        let (product, one) = split(lowered, (lhs, rhs), |kind| {
            matches!(
                kind,
                NodeKind::Binary {
                    op: BinaryOp::Mul,
                    ..
                }
            )
        });
        assert_eq!(kind(lowered, one), &NodeKind::Const(1.0));
        assert_eq!(
            sorted([binary(lowered, product).1, binary(lowered, product).2]),
            sorted([
                find(lowered, |kind| *kind
                    == NodeKind::Input(parameter(module, "p"))),
                find(lowered, |kind| *kind == NodeKind::Input(Input::Temperature))
            ])
        );
    }
    let options = ad::Options::default();
    let devices = [
        (
            declared.differentiate(declared_module, &options),
            declared_module,
        ),
        (
            initialized.differentiate(initialized_module, &options),
            initialized_module,
        ),
    ];
    for (device, _) in &devices {
        assert!(!device.jacobian().has_errors());
    }
    let nodes = [
        circuit_node(declared_module, "a"),
        circuit_node(declared_module, "b"),
    ];
    for (temperature, p) in [(300.15, 2e-3), (273.15, 1e-3), (400.0, 4e-3)] {
        let conductance = p * temperature + 1.0;
        for bias in [[1.0, 0.0], [-0.3, 0.9], [0.5, 0.5]] {
            let v = bias[0] - bias[1];
            for (device, module) in &devices {
                let mut inputs = Inputs::new();
                inputs.set(Input::Temperature, temperature);
                inputs.set(parameter(module, "p"), p);
                inputs.set(potential(between(module, "a", "b")), v);
                let evaluated = device.lowered().evaluate(&inputs);
                let stamp = dense(device.jacobian(), &evaluated, &nodes);
                for (row, col) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
                    near(
                        Some(stamp[row][col].0),
                        if row == col {
                            conductance
                        } else {
                            -conductance
                        },
                        "the Jacobian",
                    );
                    near(Some(stamp[row][col].1), 0.0, "no charge");
                }
                let found = residuals(device.jacobian(), &evaluated, &nodes);
                near(Some(found[0].0), conductance * v, "the residual at a");
                near(Some(found[1].0), -conductance * v, "the residual at b");
                near(Some(found[0].1), 0.0, "no charge in the residual");
            }
        }
    }
}

#[test]
fn what_an_analog_initial_block_cannot_run_without_is_reported_where_it_stands() {
    // The semantic stage leaves out an access function, an analog operator
    // and a contribution there, and the lowering reports each again where it
    // stands.
    for (body, needle) in [
        ("analog initial x = V(a, b);", "V(a, b)"),
        ("analog initial x = ddt(1.0);", "ddt(1.0)"),
        ("analog initial I(a, b) <+ 1.0;", "I(a, b) <+ 1.0;"),
    ] {
        let text = initialized(&format!("  {body}\n"), "    I(a, b) <+ 1.0;\n");
        let (out, analyzed, lowered) = lower_any("left_out.va", &text, &ad::Options::default());
        assert!(analyzed.has_errors(), "{body}");
        let lowered = &lowered;
        let diagnostic = only_diagnostic(&out, lowered, "left_out.va", &text, needle);
        assert!(diagnostic.message.contains("the semantic stage left out"));
    }

    // A HIR that keeps them is reported too: each needs the solution, which
    // does not exist when the block runs.
    let options = ad::Options::default();
    let with_initial = |setup: Stmt| {
        let mut module = hand_made(vec![contributes(variable())]);
        module.analog.insert(
            0,
            Analog {
                initial: true,
                span: at_origin(),
                statement: setup,
            },
        );
        module
    };
    for (setup, said) in [
        (assigns(voltage()), "an access function reads the solution"),
        (
            assigns(ddt(vec![real(1.0)])),
            "the analog operator `ddt` reads the solution",
        ),
        (
            contributes(real(1.0)),
            "a contribution stands in an `analog initial` block",
        ),
    ] {
        let lowered = ad::lower(&with_initial(setup), &options);
        let [diagnostic] = lowered.diagnostics().iter().collect::<Vec<_>>()[..] else {
            panic!("one diagnostic:\n{}", lowered.diagnostics().len())
        };
        assert_eq!(diagnostic.kind, Kind::Unsupported);
        assert!(diagnostic.message.contains(said), "{}", diagnostic.message);
    }
}

#[test]
fn what_the_semantic_stage_left_out_is_reported_again() {
    let text = framed(
        "  real x;\n",
        concat!(
            "    x = no_such_variable;\n",
            "    @(cross(V(a, b))) x = 1.0;\n",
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
    assert_eq!((found[1].0, found[1].1), place(&text, "@("));
    assert!(found[1]
        .2
        .contains("a statement the semantic stage left out"));
    // The statement that is well formed is lowered all the same.
    assert_eq!(lowered.contributions().count(), 1);
}

#[test]
fn the_diagnostic_list_is_bounded() {
    let body = "    I(a, b) <+ slew(V(a, b), 1.0);\n".repeat(5);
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

    // 7 / 2 is an integer division: an integer operator over the two
    // integers, which truncates toward zero, and no real quotient.
    let NodeKind::IntBinary { lhs, rhs, .. } = kind(
        lowered,
        find(lowered, |kind| is_int_op(kind, BinaryOp::Div)),
    ) else {
        panic!("an integer division")
    };
    assert_eq!(
        (kind(lowered, *lhs), kind(lowered, *rhs)),
        (&NodeKind::Const(7.0), &NodeKind::Const(2.0))
    );
    // The sum (7 / 2) + i is an integer sum, and 2 ** 3 an integer power.
    assert_eq!(count(lowered, |kind| is_int_op(kind, BinaryOp::Add)), 1);
    assert_eq!(count(lowered, |kind| is_int_op(kind, BinaryOp::Pow)), 1);
    // i = -2.5 rounds away from zero: the only rounding is the one the
    // assignment makes. i * 0.5 is real, as the integer variable is
    // converted: a real product, and no integer one.
    assert_eq!(
        count(lowered, |kind| matches!(kind, NodeKind::ToInteger(_))),
        1
    );
    assert_eq!(count(lowered, |kind| is_int_op(kind, BinaryOp::Mul)), 0);
    assert_eq!(
        count(lowered, |kind| matches!(
            kind,
            NodeKind::Binary {
                op: BinaryOp::Mul,
                ..
            }
        )),
        1
    );
    let evaluated = lowered.evaluate(&Inputs::new());
    close(evaluated.contribution(lowered, unnamed).unwrap().0, 0.0);
    close(evaluated.contribution(lowered, ab).unwrap().0, 6.5);
}

/// Whether `kind` is the integer operator `op`.
fn is_int_op(kind: &NodeKind, op: BinaryOp) -> bool {
    matches!(kind, NodeKind::IntBinary { op: found, .. } if *found == op)
}

/// The integer parameters the models of the integer operator tests
/// declare, with the values their inputs are given: the greatest integer,
/// a small one, a negative one, the count of a shift and a divisor.
const INTEGER_PARAMETERS: [(&str, i32); 5] =
    [("k", i32::MAX), ("m", 3), ("n", -7), ("s", 1), ("d", 2)];

/// A module `m` over the ports `a` and `b` with the integer parameters of
/// [`INTEGER_PARAMETERS`], which contributes `expression` to the flow from
/// `a` to `b`.
fn integer_model(expression: &str) -> String {
    framed(
        "  parameter integer k = 1;\n  parameter integer m = 3;\n  parameter integer n = -7;\n  parameter integer s = 1;\n  parameter integer d = 2;\n",
        &format!("    I(a, b) <+ {expression};\n"),
    )
}

/// The inputs of an [`integer_model`], with the parameters set to the values
/// of `overrides` and the rest to those of [`INTEGER_PARAMETERS`].
fn integer_inputs(module: &Module, overrides: &[(&str, i32)]) -> Inputs {
    let mut inputs = Inputs::new();
    inputs.set(Input::Temperature, TEMPERATURE);
    for (name, value) in INTEGER_PARAMETERS {
        let value = overrides
            .iter()
            .find(|(found, _)| *found == name)
            .map_or(value, |(_, value)| *value);
        inputs.set(parameter(module, name), f64::from(value));
    }
    inputs
}

/// An [`integer_model`] lowered, with its module.
fn integer_lowered(text: &str) -> (sema::Analyzed, ad::Lowered) {
    let (out, analyzed, lowered) = lower("integers.va", text);
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    (analyzed, lowered)
}

/// The flow from `a` to `b` of an [`integer_model`] as the in-process
/// evaluator gives it, with the parameters of `overrides`: whether the
/// evaluation reached an integer operator without a value, and its value.
fn integer_value(text: &str, overrides: &[(&str, i32)]) -> (bool, Option<f64>) {
    let (analyzed, lowered) = integer_lowered(text);
    let lowered = &lowered;
    let module = last_module(&analyzed);
    let evaluated = lowered.evaluate(&integer_inputs(module, overrides));
    let (value, charge) = evaluated
        .contribution(lowered, between(module, "a", "b"))
        .expect("the branch is contributed to");
    assert_eq!(charge, None, "an integer is no charge");
    (evaluated.failed(), value)
}

/// The contribution of an [`integer_model`] over `expression` is exactly
/// the integer `expected`, which the lowering gives in-process.
fn integer_result(expression: &str, overrides: &[(&str, i32)], expected: i32) {
    let (failed, value) = integer_value(&integer_model(expression), overrides);
    assert!(!failed, "{expression}: no operator without a value");
    assert_eq!(value, Some(f64::from(expected)), "{expression}");
}

#[test]
fn integer_operators_are_taken_over_32_bits_and_wrap() {
    // Over the parameters k = 2147483647, m = 3 and n = -7: the results the
    // integers of the language give, each exact.
    for (expression, expected) in [
        // The unary operators.
        ("-n", 7),
        ("-m", -3),
        ("~m", -4),
        ("!m", 0),
        ("!0", 1),
        // The sum, the difference and the product wrap where the result
        // does not fit, and the wrapped intermediate compares less than
        // zero: a product that would lose its low bits as a real keeps them.
        ("k + 1", i32::MIN),
        ("(k + 1) < 0", 1),
        ("k + m", -2147483646),
        ("k - m", i32::MAX - 3),
        ("m - k", -2147483644),
        ("k * k", 1),
        ("k * 2", -2),
        ("n * m", -21),
        // The quotient and the remainder truncate toward zero.
        ("n / m", -2),
        ("n % m", -1),
        ("7 / 3", 2),
        ("7 % 3", 1),
        ("-7 / -3", 2),
        ("-7 % -3", -1),
        // The one quotient that does not fit wraps, with a remainder of
        // zero; a quotient by zero is zero.
        ("-2147483648 / -1", i32::MIN),
        ("-2147483648 % -1", 0),
        ("1 / 0", 0),
        // The power, with the product wrapping.
        ("2 ** m", 8),
        ("2 ** 31", i32::MIN),
        ("2 ** 32", 0),
        ("3 ** 21", 3i64.pow(21) as i32),
        ("(-2) ** 31", i32::MIN),
        ("(-2) ** 32", 0),
        ("0 ** 0", 1),
        // The logical shifts: the count is unsigned, and a count at or
        // above the width shifts every bit out.
        ("1 << 31", i32::MIN),
        ("1 << 32", 0),
        ("1 << -1", 0),
        ("-1 >> 1", i32::MAX),
        ("-1 >> 31", 1),
        ("-1 >> 32", 0),
        ("-1 >> -1", 0),
        ("5 >> 1", 2),
        // The one negative integer whose magnitude is not one, and the
        // negation that wraps.
        ("-2147483648", i32::MIN),
        ("-(-2147483648)", i32::MIN),
        ("-k", -2147483647),
        // The comparisons, over the signed values.
        ("k < 0", 0),
        ("n < 0", 1),
        ("n <= -7", 1),
        ("n <= -8", 0),
        ("m > k", 0),
        ("k > m", 1),
        ("m >= 3", 1),
        ("m >= 4", 0),
        ("k == m", 0),
        ("k != m", 1),
        ("-1 < 1", 1),
        // The case equality and inequality: exact, over the integers.
        ("k === m", 0),
        ("k !== m", 1),
        ("m === 3", 1),
        ("m !== 3", 0),
        ("-2147483648 === -2147483648", 1),
        // The logical operators.
        ("k && m", 1),
        ("k && 0", 0),
        ("0 || m", 1),
        ("0 || 0", 0),
        ("!k", 0),
        // The bit-wise operators.
        ("k & m", 3),
        ("k | m", i32::MAX),
        ("k ^ m", i32::MAX - 3),
        ("k ~^ m", -2147483645),
        ("k ^~ m", -2147483645),
        ("-2147483648 & m", 0),
        ("~0", -1),
        // Operators of equal precedence associate to the left.
        ("7 - 2 - 1", 4),
        ("2 * 3 ** 2", 18),
        ("1 | 6 ^ 5", 3),
        ("k & m ^ m", 0),
    ] {
        integer_result(expression, &[], expected);
    }
    // Mixed with a real, the integer is converted: the real value of the
    // wrapped integer, and no real arithmetic before the wrap.
    for (expression, expected) in [
        ("(k + 1) + 0.5", -2147483647.5),
        ("(k * k) + 0.5", 1.5),
        ("(k * 2) * 1.0", -2.0),
        ("(k + 1) * 1.0 == -2147483648.0", 1.0),
        ("(k + 1) < 0.0", 1.0),
        ("n / 2.0", -3.5),
        ("7 / 2 * 1.0", 3.0),
        ("(2 ** 31) * 1.0 == -2147483648.0", 1.0),
        ("k * 1.0", 2147483647.0),
    ] {
        let (failed, value) = integer_value(&integer_model(expression), &[]);
        assert!(!failed, "{expression}: no operator without a value");
        assert_eq!(value, Some(expected), "{expression}");
    }
}

#[test]
fn conversion_into_an_integer_variable_sets_the_value_for_every_use() {
    for (real, expected) in [(1e10, i32::MAX), (-1e10, i32::MIN)] {
        for (expr, value) in [
            ("+x".to_owned(), f64::from(expected)),
            ("x + 0.25".to_owned(), f64::from(expected) + 0.25),
            (format!("x == {expected}"), 1.0),
            (format!("x === {expected}"), 1.0),
            (format!("x > {expected}"), 0.0),
            (format!("x < {expected}"), 0.0),
        ] {
            let text = framed(
                "  integer x;\n",
                &format!("    x = {real:e}; I(a, b) <+ {expr};\n"),
            );
            let (out, analyzed, lowered) = lower("saturate.va", &text);
            assert!(!lowered.has_errors(), "{}", lowered.render(&out));
            let evaluated = lowered.evaluate(&Inputs::new());
            let branch = between(last_module(&analyzed), "a", "b");
            assert_eq!(
                evaluated.contribution(&lowered, branch),
                Some((Some(value), None)),
                "x = {real}, {expr}"
            );
            assert!(!evaluated.failed());
        }
    }
}

#[test]
fn the_count_of_a_shift_is_read_at_evaluation() {
    // The counts 0, 31, 32 and -1, and more: the shift reads its count
    // where it is evaluated, from the parameter given.
    for (count, left, right) in [
        (0, 1, -1),
        (1, 2, i32::MAX),
        (30, 0x4000_0000, 3),
        (31, i32::MIN, 1),
        (32, 0, 0),
        (33, 0, 0),
        (-1, 0, 0),
        (-32, 0, 0),
        (i32::MAX, 0, 0),
        (i32::MIN, 0, 0),
    ] {
        let overrides = [("s", count)];
        integer_result("1 << s", &overrides, left);
        integer_result("-1 >> s", &overrides, right);
    }
}

#[test]
fn an_integer_operator_without_a_value_fails_only_where_it_is_reached() {
    // A remainder by zero, and a power by a negative exponent, have no
    // value: the node holds `nan`, and the evaluation says it failed, where
    // an integer operator reads it or not.
    for (expression, overrides) in [
        ("7 % 0", vec![]),
        ("k % d", vec![("d", 0)]),
        ("-2147483648 % 0", vec![]),
        ("2 ** -1", vec![]),
        ("k ** d", vec![("d", -2)]),
        ("-k % (d - 2)", vec![]),
    ] {
        let (failed, value) = integer_value(&integer_model(expression), &overrides);
        assert!(failed, "{expression}: the evaluation failed");
        assert!(value.unwrap_or(0.0).is_nan(), "{expression}: {value:?}");
    }
    for (expression, overrides) in [
        ("(7 % 0) + 1", vec![]),
        ("(0 && 0) + (7 % 0)", vec![]),
        ("1 * (k % d)", vec![("d", 0)]),
    ] {
        let (failed, _) = integer_value(&integer_model(expression), &overrides);
        assert!(failed, "{expression}: the evaluation failed");
    }
    // The divisor that is not zero gives a value, and so does a quotient by
    // zero and a power by an exponent that is not negative.
    for (expression, overrides, expected) in [
        ("k % d", vec![("d", -1)], 0),
        ("k % d", vec![("d", 2)], 1),
        ("2 ** d", vec![("d", 0)], 1),
        ("2 ** d", vec![("d", 31)], i32::MIN),
        ("-2147483648 / d", vec![("d", -1)], i32::MIN),
        ("-2147483648 / d", vec![("d", 0)], 0),
    ] {
        integer_result(expression, &overrides, expected);
    }
    // Under a logical operator that settles without it, the operand is not
    // evaluated, and nothing is reported.
    for (expression, overrides, expected) in [
        ("0 && (7 % 0)", vec![], 0),
        ("1 || (7 % 0)", vec![], 1),
        ("0 && (k % d)", vec![("d", 0)], 0),
        ("1 || (k % d)", vec![("d", 0)], 1),
        ("(k == 0) && (k % d)", vec![("d", 0)], 0),
        ("(k != 0) || (k % d)", vec![("d", 0)], 1),
    ] {
        integer_result(expression, &overrides, expected);
    }
    // Nor is the alternative a selection does not take.
    integer_result("1 ? 5 : 7 % 0", &[], 5);
    integer_result("0 ? 7 % 0 : 5", &[], 5);
    integer_result("(m == 3) ? 5 : 7 % 0", &[], 5);
}

#[test]
fn an_integer_expression_over_the_bias_jumps_and_has_no_slope_inside_its_intervals() {
    // A bias-dependent integer expression: the comparison of the voltage
    // with a constant chooses the arm, and the bit-wise operator takes the
    // value of the arm that runs. Alone, and added to a real term whose
    // slope the stamp keeps.
    for (tail, slope) in [("", 0.0), (" + 2.0 * V(a, b)", 2.0)] {
        let text = over_voltage(&format!("(((v > 0.5) ? 3 : 7) & 5){tail}"));
        let (out, analyzed, differentiated) = differentiate("jump.va", &text);
        assert!(
            !differentiated.jacobian().has_errors(),
            "{}",
            differentiated.jacobian().render(&out)
        );
        let module = last_module(&analyzed);
        let lowered = differentiated.lowered();
        assert_eq!(count(lowered, |kind| is_int_op(kind, BinaryOp::BitAnd)), 1);
        let (a, b) = (circuit_node(module, "a"), circuit_node(module, "b"));
        let nodes = [a, b];
        let entries = differentiated.jacobian().entries().len();
        assert_eq!(entries, if slope == 0.0 { 0 } else { 4 });
        for (v, chosen) in [(0.2, 5.0), (0.8, 1.0)] {
            let evaluated = lowered.evaluate(&voltage_inputs(module, v));
            let residuals = residuals(differentiated.jacobian(), &evaluated, &nodes);
            near(
                Some(residuals[0].0),
                chosen + slope * v,
                "the residual of a",
            );
            near(
                Some(residuals[1].0),
                -(chosen + slope * v),
                "the residual of b",
            );
            assert_eq!((residuals[0].1, residuals[1].1), (0.0, 0.0));
            // The stamp: the slope of the real term alone, the same on
            // both sides of the jump, and zero inside the interval of the
            // integer expression.
            let stamp = dense(differentiated.jacobian(), &evaluated, &nodes);
            for (row, col) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
                let sign = if row == col { 1.0 } else { -1.0 };
                near(Some(stamp[row][col].0), sign * slope, "the entry");
                assert_eq!(stamp[row][col].1, 0.0);
            }
        }
    }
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

// ---- The Jacobian ----

/// The model `name` lowered and differentiated: what the stages before the
/// lowering make of it, and the DAG with its derivative nodes and its node
/// Jacobian.
fn differentiate(name: &str, text: &str) -> (Preprocessed, sema::Analyzed, ad::Differentiated) {
    let out = preprocess_source(name, text, &SourceOptions::default())
        .expect("the preprocessor succeeds");
    let parsed = syntax::parse(&out, &syntax::Options::default());
    let analyzed = sema::analyze(parsed.items(), &sema::Options::default());
    let lowered = ad::lower(last_module(&analyzed), &ad::Options::default());
    assert!(
        !lowered.has_errors(),
        "the lowering succeeds: {}",
        lowered.render(&out)
    );
    let differentiated = lowered.differentiate(last_module(&analyzed), &ad::Options::default());
    (out, analyzed, differentiated)
}

fn circuit_node(module: &Module, name: &str) -> sema::NodeId {
    module
        .node(name)
        .unwrap_or_else(|| panic!("the terminal {name}"))
}

/// The negation of `node`: the one node `-x` over it.
fn negation(lowered: &ad::Lowered, node: NodeId) -> NodeId {
    find(
        lowered,
        |kind| matches!(kind, NodeKind::Unary { op: UnaryOp::Minus, operand } if *operand == node),
    )
}

type Stamp = Vec<Vec<(f64, f64)>>;

/// A dense matrix of static and reactive parts, for a stamp to be compared
/// with.
fn matrix<const M: usize, const N: usize>(rows: [[(f64, f64); N]; M]) -> Stamp {
    rows.into_iter().map(|row| row.to_vec()).collect()
}

/// The value of a node of the stamp at `evaluated`, zero where there is
/// none.
fn stamped(evaluated: &ad::Evaluated, part: Option<NodeId>) -> f64 {
    part.and_then(|node| evaluated.value(node)).unwrap_or(0.0)
}

/// The stamp as a dense matrix over `nodes`, in their order: the derivative
/// of the static part and of the charge of each row with respect to each
/// column, zero where there is no entry.
fn dense(jacobian: &ad::Jacobian, evaluated: &ad::Evaluated, nodes: &[sema::NodeId]) -> Stamp {
    nodes
        .iter()
        .map(|row| {
            nodes
                .iter()
                .map(|col| {
                    let entry = jacobian.entry(*row, *col);
                    (
                        stamped(evaluated, entry.and_then(|entry| entry.static_part)),
                        stamped(evaluated, entry.and_then(|entry| entry.charge)),
                    )
                })
                .collect()
        })
        .collect()
}

/// The residuals over `nodes`, in their order: the static part and the
/// charge of each, zero where a node has no residual.
fn residuals(
    jacobian: &ad::Jacobian,
    evaluated: &ad::Evaluated,
    nodes: &[sema::NodeId],
) -> Vec<(f64, f64)> {
    nodes
        .iter()
        .map(|node| {
            let residual = jacobian.residual(*node);
            (
                stamped(
                    evaluated,
                    residual.and_then(|residual| residual.static_part),
                ),
                stamped(evaluated, residual.and_then(|residual| residual.charge)),
            )
        })
        .collect()
}

/// Whether `actual` is `expected` to within 1e-11: relative when `expected`
/// is not zero, and absolute when it is. No entry is zero.
fn near(actual: Option<f64>, expected: f64, what: &str) {
    let actual = actual.unwrap_or(0.0);
    let error = (actual - expected).abs();
    let bound = if expected == 0.0 {
        1e-11
    } else {
        1e-11 * expected.abs()
    };
    assert!(
        error <= bound,
        "{what}: {actual:e} is not {expected:e}, by {error:e} over {bound:e}"
    );
}

/// A closed form: an expression over `v`, its value and its derivative.
type ClosedForm = (&'static str, fn(f64) -> f64, fn(f64) -> f64);

/// The parameters the Jacobian tests give their models.
const G: f64 = 2.0;
const K: f64 = 0.7;
const TEMPERATURE: f64 = 300.15;

/// The model `I(a, b) <+ expression` over `v = V(a, b)`, with the
/// parameters `g` and `k`.
fn over_voltage(expression: &str) -> String {
    framed(
        "  parameter real g = 2.0;\n  parameter real k = 0.7;\n  real v;\n",
        &format!("    v = V(a, b);\n    I(a, b) <+ {expression};\n"),
    )
}

/// The inputs of a model over `v = V(a, b)` at the voltage `v`, with the
/// parameters `g` and `k` where it declares them.
fn voltage_inputs(module: &Module, v: f64) -> Inputs {
    let mut inputs = Inputs::new();
    inputs.set(Input::Temperature, TEMPERATURE);
    inputs.set(potential(between(module, "a", "b")), v);
    for (name, value) in [("g", G), ("k", K)] {
        if let Some(id) = module.param(name) {
            inputs.set(Input::Param(id), value);
        }
    }
    inputs
}

/// The static part of the `(a, a)` entry at the voltage `v`, zero where
/// there is no entry, and the static residual of `a` there.
fn slope_at(differentiated: &ad::Differentiated, module: &Module, v: f64) -> (f64, f64) {
    let evaluated = differentiated
        .lowered()
        .evaluate(&voltage_inputs(module, v));
    let a = circuit_node(module, "a");
    let entry = differentiated
        .jacobian()
        .entry(a, a)
        .and_then(|entry| entry.static_part);
    let residual = differentiated
        .jacobian()
        .residual(a)
        .and_then(|residual| residual.static_part);
    (stamped(&evaluated, entry), stamped(&evaluated, residual))
}

/// The three-node model, with `c` an internal node: `v = V(a, b)`,
/// `w = V(c, b)`, a current from a to b that reads both, and one from c to
/// b, each with a charge.
fn three_node_text() -> String {
    concat!(
        "`include \"disciplines.vams\"\n",
        "module m(a, b);\n",
        "  inout a, b;\n",
        "  electrical a, b, c;\n",
        "  parameter real g = 2.0;\n",
        "  parameter real k = 0.7;\n",
        "  real v, w, out, q;\n",
        "  analog begin\n",
        "    v = V(a, b);\n",
        "    w = V(c, b);\n",
        "    out = g * v + k * w * w + sqrt(1.0 + v) + ln(2.0 + w) + limexp(v) + pow(w, 3.0)",
        " + exp(v * w) * k + tanh(v) + hypot(w, 1.0) + abs(w) + $vt * v + w / (2.0 + v * v);\n",
        "    q = k * v * w + w / (1.0 + v * v) + atan(v) + sinh(w) * 0.1 + v * v * v;\n",
        "    I(a, b) <+ out + 2.0 * ddt(q);\n",
        "    I(c, b) <+ w / (2.0 + v * v) + ddt(v * v * k);\n",
        "  end\n",
        "endmodule\n",
    )
    .to_owned()
}

/// The inputs of the three-node model at the node voltages `[a, b, c]` and
/// the temperature `temperature`.
fn three_node_inputs(module: &Module, volts: [f64; 3], temperature: f64) -> Inputs {
    let mut inputs = Inputs::new();
    inputs.set(Input::Temperature, temperature);
    inputs.set(potential(between(module, "a", "b")), volts[0] - volts[1]);
    inputs.set(potential(between(module, "c", "b")), volts[2] - volts[1]);
    inputs.set(parameter(module, "g"), G);
    inputs.set(parameter(module, "k"), K);
    inputs
}

#[test]
fn a_linear_conductance_and_a_linear_capacitance_stamp_four_entries_with_the_signs_of_the_incidence(
) {
    let text = framed(
        "  parameter real g = 2.0;\n  parameter real c = 0.5;\n",
        "    I(a, b) <+ g * V(a, b) + c * ddt(V(a, b));\n",
    );
    let (out, analyzed, differentiated) = differentiate("linear.va", &text);
    let (_, _, plain) = lower("linear.va", &text);
    let (lowered, jacobian) = (differentiated.lowered(), differentiated.jacobian());
    assert!(!jacobian.has_errors(), "{}", jacobian.render(&out));
    let module = last_module(&analyzed);
    let (a, b) = (circuit_node(module, "a"), circuit_node(module, "b"));
    let g = find(lowered, |kind| {
        *kind == NodeKind::Input(parameter(module, "g"))
    });
    let c = find(lowered, |kind| {
        *kind == NodeKind::Input(parameter(module, "c"))
    });

    // [[g, -g], [-g, g]] for the current and [[c, -c], [-c, c]] for the
    // charge: the parameter where the row and the column agree in sign, and
    // one negation of it where they do not.
    assert_eq!(jacobian.entries().len(), 4);
    for (row, col, positive) in [(a, a, true), (a, b, false), (b, a, false), (b, b, true)] {
        let entry = jacobian.entry(row, col).expect("the entry");
        assert_eq!(
            (entry.static_part, entry.charge),
            (
                Some(if positive { g } else { negation(lowered, g) }),
                Some(if positive { c } else { negation(lowered, c) }),
            )
        );
    }
    assert_eq!(
        jacobian
            .entries()
            .iter()
            .map(|entry| (entry.row, entry.col))
            .collect::<Vec<_>>(),
        [(a, a), (a, b), (b, a), (b, b)].map(|(r, c)| (r.into(), c.into()))
    );
    // The current leaves a and enters b: the residual of b is the negation
    // of what the branch accumulates.
    let contribution = lowered.contribution(between(module, "a", "b")).unwrap();
    assert_eq!(
        jacobian.residual(a),
        Some(&ad::Residual {
            static_part: contribution.static_part,
            charge: contribution.charge,
        })
    );
    let at_b = jacobian.residual(b).unwrap();
    assert_eq!(
        (
            kind(lowered, at_b.static_part.unwrap()).clone(),
            kind(lowered, at_b.charge.unwrap()).clone(),
        ),
        (
            NodeKind::Unary {
                op: UnaryOp::Minus,
                operand: contribution.static_part.unwrap(),
            },
            NodeKind::Unary {
                op: UnaryOp::Minus,
                operand: contribution.charge.unwrap(),
            },
        )
    );
    // The derivatives of g * V and c * V are g and c, which the DAG holds
    // already: the stamp adds the negation of each for the entries, the
    // negation of each contribution for the residual of b, and nothing else.
    assert_eq!(lowered.nodes().len(), plain.nodes().len() + 4);

    let mut inputs = Inputs::new();
    inputs.set(potential(between(module, "a", "b")), 1.5);
    inputs.set(parameter(module, "g"), G);
    inputs.set(parameter(module, "c"), 0.5);
    let evaluated = lowered.evaluate(&inputs);
    assert_eq!(
        dense(jacobian, &evaluated, &[a, b]),
        matrix([[(G, 0.5), (-G, -0.5)], [(-G, -0.5), (G, 0.5)]])
    );
    // I = g v and Q = c v, and their negatives at b.
    assert_eq!(
        residuals(jacobian, &evaluated, &[a, b]),
        [(3.0, 0.75), (-3.0, -0.75)]
    );

    // The same through the fixture, with the conductance written v / r.
    let (out, analyzed, differentiated) = differentiate("parallel_rc.va", PARALLEL_RC);
    let (lowered, jacobian) = (differentiated.lowered(), differentiated.jacobian());
    assert!(!jacobian.has_errors(), "{}", jacobian.render(&out));
    let module = last_module(&analyzed);
    let (p, n) = (circuit_node(module, "p"), circuit_node(module, "n"));
    let mut inputs = Inputs::new();
    inputs.set(potential(between(module, "p", "n")), 2.0);
    inputs.set(parameter(module, "r"), 4.0);
    inputs.set(parameter(module, "c"), 0.5);
    let evaluated = lowered.evaluate(&inputs);
    assert_eq!(
        dense(jacobian, &evaluated, &[p, n]),
        matrix([[(0.25, 0.5), (-0.25, -0.5)], [(-0.25, -0.5), (0.25, 0.5)]])
    );
    assert_eq!(
        residuals(jacobian, &evaluated, &[p, n]),
        [(0.5, 1.0), (-0.5, -1.0)]
    );
}

#[test]
fn grounding_the_second_terminal_leaves_the_one_entry_of_the_first() {
    let declarations = "  parameter real g = 2.0;\n  parameter real c = 0.5;\n";
    let body = "    I(a, b) <+ g * V(a, b) + c * ddt(V(a, b));\n";
    let (_, _, floating) = differentiate("floating.va", &framed(declarations, body));
    assert_eq!(floating.jacobian().entries().len(), 4);

    // With b grounded the branch runs from a to the ground: the ground has
    // no residual, and is neither a row nor a column.
    let text = framed(&format!("{declarations}  ground b;\n"), body);
    let (_, analyzed, grounded) = differentiate("grounded.va", &text);
    assert!(!grounded.jacobian().has_errors());
    let module = last_module(&analyzed);
    let (a, b) = (circuit_node(module, "a"), circuit_node(module, "b"));
    let to_ground = module
        .branches
        .iter()
        .position(|branch| branch.from == Terminal::Node(a) && branch.to == Terminal::Ground)
        .map(BranchId)
        .expect("the branch from a to the ground");
    let (lowered, jacobian) = (grounded.lowered(), grounded.jacobian());
    assert_eq!(jacobian.entries().len(), 1);
    assert!(jacobian.residual(b).is_none());
    let entry = jacobian.entry(a, a).expect("the entry");
    assert_eq!(
        (
            jacobian.entry(a, b),
            jacobian.entry(b, a),
            jacobian.entry(b, b)
        ),
        (None, None, None)
    );
    // The one entry is the conductance and the capacitance, as they were.
    assert_eq!(
        (entry.static_part, entry.charge),
        (
            Some(find(lowered, |kind| {
                *kind == NodeKind::Input(parameter(module, "g"))
            })),
            Some(find(lowered, |kind| {
                *kind == NodeKind::Input(parameter(module, "c"))
            })),
        )
    );
    let mut inputs = Inputs::new();
    inputs.set(potential(to_ground), 1.5);
    inputs.set(parameter(module, "g"), G);
    inputs.set(parameter(module, "c"), 0.5);
    let evaluated = lowered.evaluate(&inputs);
    assert_eq!(dense(jacobian, &evaluated, &[a]), matrix([[(G, 0.5)]]));
    assert_eq!(
        residuals(jacobian, &evaluated, &[a, b]),
        [(3.0, 0.75), (0.0, 0.0)]
    );
}

#[test]
fn branches_that_share_a_node_add_their_derivatives_to_its_entry() {
    let text = framed(
        "  electrical c;\n  parameter real g = 2.0;\n  parameter real k = 3.0;\n",
        concat!(
            "    I(a, b) <+ g * V(a, b);\n",
            "    I(b, c) <+ k * V(b, c);\n",
        ),
    );
    let (out, analyzed, differentiated) = differentiate("shared_node.va", &text);
    let (lowered, jacobian) = (differentiated.lowered(), differentiated.jacobian());
    assert!(!jacobian.has_errors(), "{}", jacobian.render(&out));
    let module = last_module(&analyzed);
    let nodes = [
        circuit_node(module, "a"),
        circuit_node(module, "b"),
        circuit_node(module, "c"),
    ];
    let g = find(lowered, |kind| {
        *kind == NodeKind::Input(parameter(module, "g"))
    });
    let k = find(lowered, |kind| {
        *kind == NodeKind::Input(parameter(module, "k"))
    });

    // Two conductances in series: seven entries, none between a and c, and
    // the entry of b with itself the sum of what each branch adds to it.
    assert_eq!(jacobian.entries().len(), 7);
    let static_part = |row, col| jacobian.entry(row, col).and_then(|entry| entry.static_part);
    assert_eq!(static_part(nodes[0], nodes[0]), Some(g));
    assert_eq!(static_part(nodes[0], nodes[1]), Some(negation(lowered, g)));
    assert_eq!(static_part(nodes[1], nodes[0]), Some(negation(lowered, g)));
    assert_eq!(static_part(nodes[1], nodes[2]), Some(negation(lowered, k)));
    assert_eq!(static_part(nodes[2], nodes[1]), Some(negation(lowered, k)));
    assert_eq!(static_part(nodes[2], nodes[2]), Some(k));
    assert_eq!(
        static_part(nodes[1], nodes[1]),
        Some(find(lowered, |kind| matches!(
            kind,
            NodeKind::Binary { op: BinaryOp::Add, lhs, rhs } if sorted([*lhs, *rhs]) == sorted([g, k])
        )))
    );
    for (row, col) in [(nodes[0], nodes[2]), (nodes[2], nodes[0])] {
        assert!(jacobian.entry(row, col).is_none());
    }
    assert_eq!(jacobian.residuals().count(), 3);

    let mut inputs = Inputs::new();
    inputs.set(potential(between(module, "a", "b")), 1.0);
    inputs.set(potential(between(module, "b", "c")), 1.0);
    inputs.set(parameter(module, "g"), G);
    inputs.set(parameter(module, "k"), 3.0);
    let evaluated = lowered.evaluate(&inputs);
    assert_eq!(
        dense(jacobian, &evaluated, &nodes),
        matrix([
            [(G, 0.0), (-G, 0.0), (0.0, 0.0)],
            [(-G, 0.0), (5.0, 0.0), (-3.0, 0.0)],
            [(0.0, 0.0), (-3.0, 0.0), (3.0, 0.0)]
        ])
    );
    assert_eq!(
        residuals(jacobian, &evaluated, &nodes),
        [(G, 0.0), (1.0, 0.0), (-3.0, 0.0)]
    );
}

#[test]
fn an_internal_node_is_a_row_and_a_column_as_a_port_is() {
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
    let (out, analyzed, differentiated) = differentiate("internal.va", text);
    let (lowered, jacobian) = (differentiated.lowered(), differentiated.jacobian());
    assert!(!jacobian.has_errors(), "{}", jacobian.render(&out));
    let module = last_module(&analyzed);
    let nodes = [
        circuit_node(module, "a"),
        circuit_node(module, "b"),
        circuit_node(module, "int"),
    ];
    let g = find(lowered, |kind| {
        *kind == NodeKind::Input(parameter(module, "g"))
    });

    // g * V(a, int) reads a potential from a to int, +1 at a and -1 at int,
    // and its current leaves int and enters b. The constant current of the
    // second branch gives a its residual and no entry.
    assert_eq!(jacobian.entries().len(), 4);
    let static_part = |row, col| jacobian.entry(row, col).and_then(|entry| entry.static_part);
    assert_eq!(static_part(nodes[2], nodes[0]), Some(g));
    assert_eq!(static_part(nodes[2], nodes[2]), Some(negation(lowered, g)));
    assert_eq!(static_part(nodes[1], nodes[0]), Some(negation(lowered, g)));
    assert_eq!(static_part(nodes[1], nodes[2]), Some(g));
    assert_eq!(
        jacobian
            .entries()
            .iter()
            .map(|entry| (entry.row, entry.col))
            .collect::<Vec<_>>(),
        [
            (nodes[1], nodes[0]),
            (nodes[1], nodes[2]),
            (nodes[2], nodes[0]),
            (nodes[2], nodes[2])
        ]
        .map(|(r, c)| (r.into(), c.into()))
    );
    assert_eq!(
        jacobian.residual(nodes[0]).unwrap().static_part,
        Some(find(lowered, |kind| {
            *kind == NodeKind::Input(parameter(module, "s"))
        }))
    );

    let mut inputs = Inputs::new();
    inputs.set(potential(between(module, "a", "int")), 0.5);
    inputs.set(parameter(module, "g"), G);
    inputs.set(parameter(module, "s"), 3.0);
    let evaluated = lowered.evaluate(&inputs);
    assert_eq!(
        dense(jacobian, &evaluated, &nodes),
        matrix([
            [(0.0, 0.0), (0.0, 0.0), (0.0, 0.0)],
            [(-G, 0.0), (0.0, 0.0), (G, 0.0)],
            [(G, 0.0), (0.0, 0.0), (-G, 0.0)]
        ])
    );
    assert_eq!(
        residuals(jacobian, &evaluated, &nodes),
        [(3.0, 0.0), (-1.0, 0.0), (-2.0, 0.0)]
    );
}

#[test]
fn a_control_potential_stamps_columns_its_own_nodes_never_do_and_no_residual() {
    let text = framed(
        "  electrical cp, cn;\n  parameter real gm = 1m;\n",
        "    I(a, b) <+ gm * V(cp, cn);\n",
    );
    let (out, analyzed, differentiated) = differentiate("control.va", &text);
    let (lowered, jacobian) = (differentiated.lowered(), differentiated.jacobian());
    assert!(!jacobian.has_errors(), "{}", jacobian.render(&out));
    let module = last_module(&analyzed);
    let (a, b) = (circuit_node(module, "a"), circuit_node(module, "b"));
    let (cp, cn) = (circuit_node(module, "cp"), circuit_node(module, "cn"));
    let nodes = [cp, cn, a, b];
    let gm = find(lowered, |kind| {
        *kind == NodeKind::Input(parameter(module, "gm"))
    });

    // The current leaves a and enters b, and follows the control potential,
    // +1 at cp and -1 at cn: four entries, and none in the rows or the
    // columns of the output nodes themselves.
    assert_eq!(jacobian.entries().len(), 4);
    for (row, col, positive) in [(a, cp, true), (a, cn, false), (b, cp, false), (b, cn, true)] {
        let entry = jacobian.entry(row, col).expect("the entry");
        assert_eq!(
            (entry.static_part, entry.charge),
            (
                Some(if positive { gm } else { negation(lowered, gm) }),
                None,
            )
        );
    }
    for (row, col) in [
        (a, a),
        (a, b),
        (b, a),
        (b, b),
        (cp, cp),
        (cp, a),
        (cn, a),
        (cn, cp),
    ] {
        assert!(jacobian.entry(row, col).is_none(), "{row:?} {col:?}");
    }
    assert!(jacobian.residual(cp).is_none() && jacobian.residual(cn).is_none());
    assert!(jacobian.residual(a).is_some() && jacobian.residual(b).is_some());

    let mut inputs = Inputs::new();
    inputs.set(potential(between(module, "cp", "cn")), 0.7);
    inputs.set(parameter(module, "gm"), 1e-3);
    let evaluated = lowered.evaluate(&inputs);
    assert_eq!(
        dense(jacobian, &evaluated, &nodes),
        matrix([
            [(0.0, 0.0), (0.0, 0.0), (0.0, 0.0), (0.0, 0.0)],
            [(0.0, 0.0), (0.0, 0.0), (0.0, 0.0), (0.0, 0.0)],
            [(1e-3, 0.0), (-1e-3, 0.0), (0.0, 0.0), (0.0, 0.0)],
            [(-1e-3, 0.0), (1e-3, 0.0), (0.0, 0.0), (0.0, 0.0)]
        ])
    );
    assert_eq!(
        residuals(jacobian, &evaluated, &nodes),
        [(0.0, 0.0), (0.0, 0.0), (7e-4, 0.0), (-7e-4, 0.0)]
    );
}

#[test]
fn the_vccs_keeps_its_law_in_one_selection_whose_derivative_is_that_of_the_law_chosen() {
    let (out, analyzed, differentiated) = differentiate("vccs.va", VCCS);
    let (lowered, jacobian) = (differentiated.lowered(), differentiated.jacobian());
    assert!(!jacobian.has_errors(), "{}", jacobian.render(&out));
    let module = last_module(&analyzed);
    let (p, n) = (circuit_node(module, "p"), circuit_node(module, "n"));
    let (cp, cn) = (circuit_node(module, "cp"), circuit_node(module, "cn"));
    let (pn, control) = (between(module, "p", "n"), between(module, "cp", "cn"));
    let gm = 1e-3;

    // Four entries whatever the law, the same derivative with the signs of
    // the incidence, each a chain of selections over the law as the current
    // is: the first condition is the current's own.
    assert_eq!(jacobian.entries().len(), 4);
    let slope = jacobian.entry(p, cp).unwrap().static_part.unwrap();
    let (first, _, _) = selection(lowered, slope);
    let (of_current, _, _) = selection(
        lowered,
        lowered.contribution(pn).unwrap().static_part.unwrap(),
    );
    assert_eq!(first, of_current);
    for (row, col, positive) in [(p, cn, false), (n, cp, false), (n, cn, true)] {
        assert_eq!(
            jacobian.entry(row, col).unwrap().static_part,
            Some(if positive {
                slope
            } else {
                negation(lowered, slope)
            })
        );
    }

    // The derivative of each law at vc = 0.7, computed here.
    let vc = 0.7f64;
    for (law, derivative) in [
        (1.0, gm),
        (2.0, gm / vc.cosh().powi(2)),
        (3.0, gm * vc.exp() / (1.0 + vc.exp())),
        (4.0, gm * vc / vc.hypot(1.0)),
    ] {
        let mut inputs = Inputs::new();
        inputs.set(potential(control), vc);
        inputs.set(parameter(module, "gm"), gm);
        inputs.set(parameter(module, "law"), law);
        let evaluated = lowered.evaluate(&inputs);
        close(evaluated.value(slope), derivative);
        for (row, col, positive) in [(p, cp, true), (p, cn, false), (n, cp, false), (n, cn, true)] {
            let entry = jacobian.entry(row, col).unwrap().static_part;
            close(
                entry.and_then(|node| evaluated.value(node)),
                if positive { derivative } else { -derivative },
            );
        }
    }
}

#[test]
fn the_derivative_of_every_function_matches_its_closed_form() {
    const VT: f64 = P_K * TEMPERATURE / P_Q;
    const VT350: f64 = P_K * 350.0 / P_Q;
    // The expression over v, its value, and its derivative: the known
    // analytical results of the arithmetic and of each mathematical
    // function, of limexp and of the three forms of $vt.
    let cases: Vec<ClosedForm> = vec![
        ("g * v + k", |v| G * v + K, |_| G),
        ("-v", |v| -v, |_| -1.0),
        ("3.0 - v", |v| 3.0 - v, |_| -1.0),
        ("v / k", |v| v / K, |_| 1.0 / K),
        ("k / v", |v| K / v, |v| -K / (v * v)),
        (
            "(g * v) / (k + v)",
            |v| G * v / (K + v),
            |v| G * K / ((K + v) * (K + v)),
        ),
        ("v * v * k", |v| v * v * K, |v| 2.0 * K * v),
        (
            "sqrt(1.0 + v)",
            |v| (1.0 + v).sqrt(),
            |v| 1.0 / (2.0 * (1.0 + v).sqrt()),
        ),
        ("ln(2.0 + v)", |v| (2.0 + v).ln(), |v| 1.0 / (2.0 + v)),
        ("ln1p(v)", |v| v.ln_1p(), |v| 1.0 / (1.0 + v)),
        (
            "log(2.0 + v)",
            |v| (2.0 + v).log10(),
            |v| 1.0 / ((2.0 + v) * 10.0f64.ln()),
        ),
        ("exp(v)", |v| v.exp(), |v| v.exp()),
        ("expm1(v)", |v| v.exp_m1(), |v| v.exp()),
        ("limexp(v)", |v| v.exp(), |v| v.exp()),
        ("pow(v, 3.0)", |v| v.powf(3.0), |v| 3.0 * v * v),
        ("v ** 2", |v| v * v, |v| 2.0 * v),
        ("pow(v, k)", |v| v.powf(K), |v| K * v.powf(K - 1.0)),
        ("pow(v, 1.0)", |v| v, |_| 1.0),
        ("pow(v, 0.0)", |_| 1.0, |_| 0.0),
        ("pow(v, v)", |v| v.powf(v), |v| v.powf(v) * (v.ln() + 1.0)),
        ("abs(v)", |v| v.abs(), |_| 1.0),
        (
            "abs(v - 0.5)",
            |v| (v - 0.5).abs(),
            |v| if v < 0.5 { -1.0 } else { 1.0 },
        ),
        ("floor(v)", |v| v.floor(), |_| 0.0),
        ("ceil(v)", |v| v.ceil(), |_| 0.0),
        (
            "min(v, k)",
            |v| v.min(K),
            |v| if v <= K { 1.0 } else { 0.0 },
        ),
        (
            "max(v, k)",
            |v| v.max(K),
            |v| if v >= K { 1.0 } else { 0.0 },
        ),
        ("sin(v)", |v| v.sin(), |v| v.cos()),
        ("cos(v)", |v| v.cos(), |v| -v.sin()),
        ("tan(v)", |v| v.tan(), |v| 1.0 / (v.cos() * v.cos())),
        (
            "asin(0.5 * v)",
            |v| (0.5 * v).asin(),
            |v| 0.5 / (1.0 - 0.25 * v * v).sqrt(),
        ),
        (
            "acos(0.5 * v)",
            |v| (0.5 * v).acos(),
            |v| -0.5 / (1.0 - 0.25 * v * v).sqrt(),
        ),
        ("atan(v)", |v| v.atan(), |v| 1.0 / (1.0 + v * v)),
        ("atan2(v, 2.0)", |v| v.atan2(2.0), |v| 2.0 / (4.0 + v * v)),
        ("hypot(v, 2.0)", |v| v.hypot(2.0), |v| v / v.hypot(2.0)),
        ("sinh(v)", |v| v.sinh(), |v| v.cosh()),
        ("cosh(v)", |v| v.cosh(), |v| v.sinh()),
        ("tanh(v)", |v| v.tanh(), |v| 1.0 / (v.cosh() * v.cosh())),
        ("asinh(v)", |v| v.asinh(), |v| 1.0 / (v * v + 1.0).sqrt()),
        (
            "acosh(1.0 + v)",
            |v| (1.0 + v).acosh(),
            |v| 1.0 / ((1.0 + v) * (1.0 + v) - 1.0).sqrt(),
        ),
        (
            "atanh(0.5 * v)",
            |v| (0.5 * v).atanh(),
            |v| 0.5 / (1.0 - 0.25 * v * v),
        ),
        ("$vt * v", |v| VT * v, |_| VT),
        ("$vt(350.0) * v", |v| VT350 * v, |_| VT350),
        ("$vt(v)", |v| P_K * v / P_Q, |_| P_K / P_Q),
        (
            "(v > 0.5) * v",
            |v| if v > 0.5 { v } else { 0.0 },
            |v| if v > 0.5 { 1.0 } else { 0.0 },
        ),
        ("v % 2.0", |v| v % 2.0, |_| 1.0),
        ("(-v) % 0.25", |v| (-v) % 0.25, |_| -1.0),
        ("k % v", |v| K % v, |v| -(K / v).trunc()),
        (
            "v % (0.1 + 0.25 * v)",
            |v| v % (0.1 + 0.25 * v),
            |v| 1.0 - 0.25 * (v / (0.1 + 0.25 * v)).trunc(),
        ),
        // The divisor is exactly 0.1 at v = 0.3, where the whole quotient
        // is 9 although 1.0 / 0.1 rounds to 10.
        (
            "1.0 % (0.1 + (v - 0.3))",
            |v| 1.0 % (0.1 + (v - 0.3)),
            |v| if v < 0.5 { -9.0 } else { -1.0 },
        ),
    ];
    for (index, (expression, value, derivative)) in cases.into_iter().enumerate() {
        let name = format!("closed{index}.va");
        let (out, analyzed, differentiated) = differentiate(&name, &over_voltage(expression));
        assert!(
            !differentiated.jacobian().has_errors(),
            "{expression}: {}",
            differentiated.jacobian().render(&out)
        );
        let module = last_module(&analyzed);
        for v in [0.3, 1.1] {
            let (slope, residual) = slope_at(&differentiated, module, v);
            near(
                Some(slope),
                derivative(v),
                &format!("{expression} at v = {v}: the derivative"),
            );
            close(Some(residual), value(v));
        }
    }
}

#[test]
fn a_selection_gives_the_derivative_of_the_arm_that_runs_and_never_evaluates_the_other() {
    let text = framed(
        "  parameter real k = 3.0;\n  real v, x;\n",
        concat!(
            "    v = V(a, b);\n",
            "    if (v < 0.0) x = sqrt(-v); else x = k * v * v;\n",
            "    I(a, b) <+ x;\n",
        ),
    );
    let (out, analyzed, differentiated) = differentiate("arm_derivative.va", &text);
    let (lowered, jacobian) = (differentiated.lowered(), differentiated.jacobian());
    assert!(!jacobian.has_errors(), "{}", jacobian.render(&out));
    let module = last_module(&analyzed);
    let (a, b) = (circuit_node(module, "a"), circuit_node(module, "b"));
    let ab = between(module, "a", "b");

    // One entry over both arms, whatever the bias: the selection of the
    // current, over the derivatives of the two arms.
    assert_eq!(jacobian.entries().len(), 4);
    let entry = jacobian.entry(a, a).unwrap();
    assert_eq!(entry.charge, None);
    let (condition, then, otherwise) = selection(lowered, entry.static_part.unwrap());
    let (of_current, current_then, _) = selection(
        lowered,
        lowered.contribution(ab).unwrap().static_part.unwrap(),
    );
    assert_eq!(condition, of_current);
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
    assert!(reachable(lowered, current_then).contains(&sqrt));

    // The arm that runs gives the derivative: -1 / (2 sqrt(-v)) below zero
    // and 2 k v from zero on, where the condition is false. Above zero the
    // sqrt of a negative number is never evaluated, and the derivative
    // stays finite and right.
    let k = 3.0;
    for (v, expected, below) in [
        (-0.5, -1.0 / (2.0 * 0.5f64.sqrt()), true),
        (0.5, 2.0 * k * 0.5, false),
        (0.0, 0.0, false),
    ] {
        let mut inputs = Inputs::new();
        inputs.set(potential(ab), v);
        inputs.set(parameter(module, "k"), k);
        let evaluated = lowered.evaluate(&inputs);
        assert_eq!(evaluated.value(then).is_some(), below, "v = {v}");
        assert_eq!(evaluated.value(otherwise).is_some(), !below, "v = {v}");
        assert_eq!(evaluated.value(sqrt).is_some(), below, "v = {v}");
        let part = |entry: &ad::Entry| entry.static_part.and_then(|node| evaluated.value(node));
        near(part(entry), expected, &format!("v = {v}: the entry at a"));
        near(
            part(jacobian.entry(b, a).unwrap()),
            -expected,
            &format!("v = {v}: the entry at b"),
        );
        if below {
            assert!(evaluated.value(current_then).unwrap().is_finite());
        } else {
            assert!(evaluated.value(current_then).is_none());
        }
    }
}

#[test]
fn at_a_switching_boundary_the_derivative_is_that_of_the_arm_the_condition_chooses() {
    // A condition is true when it is not zero, so at the boundary itself
    // the arm that runs is the one the comparison selects there, and the
    // derivative is its arm's.
    let truth = |comparison: &str, v: f64| match comparison {
        "<" => v < 0.0,
        "<=" => v <= 0.0,
        ">" => v > 0.0,
        ">=" => v >= 0.0,
        "==" => v == 0.0,
        _ => v != 0.0,
    };
    for comparison in ["<", "<=", ">", ">=", "==", "!="] {
        let body = format!(
            concat!(
                "    v = V(a, b);\n",
                "    if (v {comparison} 0.0) I(a, b) <+ k * v; else I(a, b) <+ -k * v;\n",
            ),
            comparison = comparison,
        );
        let text = framed(
            "  parameter real g = 2.0;\n  parameter real k = 0.7;\n  real v;\n",
            &body,
        );
        let (out, analyzed, differentiated) = differentiate("boundary.va", &text);
        assert!(
            !differentiated.jacobian().has_errors(),
            "{comparison}: {}",
            differentiated.jacobian().render(&out)
        );
        let module = last_module(&analyzed);
        // The same four entries on both sides of the boundary and at it.
        assert_eq!(differentiated.jacobian().entries().len(), 4, "{comparison}");
        for v in [-0.5, 0.0, 0.5] {
            let (slope, residual) = slope_at(&differentiated, module, v);
            near(
                Some(slope),
                if truth(comparison, v) { K } else { -K },
                &format!("{comparison} at v = {v}"),
            );
            close(
                Some(residual),
                if truth(comparison, v) { K * v } else { -K * v },
            );
        }
    }
}

#[test]
fn the_stamp_holds_the_entries_of_both_arms_of_a_conditional_whichever_runs() {
    let text = framed(
        "  electrical c, d;\n  parameter real g = 2.0;\n  parameter real k = 3.0;\n",
        "    if (V(a, b) > 0.5) I(a, b) <+ g * V(a, b); else I(a, b) <+ k * V(c, d);\n",
    );
    let (out, analyzed, differentiated) = differentiate("both_arms.va", &text);
    let (lowered, jacobian) = (differentiated.lowered(), differentiated.jacobian());
    assert!(!jacobian.has_errors(), "{}", jacobian.render(&out));
    let module = last_module(&analyzed);
    let nodes = [
        circuit_node(module, "a"),
        circuit_node(module, "b"),
        circuit_node(module, "c"),
        circuit_node(module, "d"),
    ];
    let g = find(lowered, |kind| {
        *kind == NodeKind::Input(parameter(module, "g"))
    });
    let k = find(lowered, |kind| {
        *kind == NodeKind::Input(parameter(module, "k"))
    });
    let zero = find(lowered, |kind| *kind == NodeKind::Const(0.0));

    // Eight entries, four from each arm, at every bias: each is a selection
    // over the condition, with nothing where its arm does not run.
    assert_eq!(jacobian.entries().len(), 8);
    let condition = comparison(lowered, BinaryOp::Gt, 0.5);
    let first = jacobian
        .entry(nodes[0], nodes[0])
        .unwrap()
        .static_part
        .unwrap();
    let (chosen, taken, skipped) = selection(lowered, first);
    assert_eq!(chosen, condition);
    assert_eq!((taken, skipped), (g, zero));
    let second = jacobian
        .entry(nodes[0], nodes[2])
        .unwrap()
        .static_part
        .unwrap();
    let (chosen, skipped, taken) = selection(lowered, second);
    assert_eq!(chosen, condition);
    assert_eq!((skipped, taken), (zero, k));
    for (row, col, positive) in [
        (nodes[0], nodes[0], true),
        (nodes[0], nodes[1], false),
        (nodes[1], nodes[0], false),
        (nodes[1], nodes[1], true),
    ] {
        assert_eq!(
            jacobian.entry(row, col).unwrap().static_part,
            Some(if positive {
                first
            } else {
                negation(lowered, first)
            })
        );
    }
    for (row, col, positive) in [
        (nodes[0], nodes[2], true),
        (nodes[0], nodes[3], false),
        (nodes[1], nodes[2], false),
        (nodes[1], nodes[3], true),
    ] {
        assert_eq!(
            jacobian.entry(row, col).unwrap().static_part,
            Some(if positive {
                second
            } else {
                negation(lowered, second)
            })
        );
    }

    // Above the boundary the first arm runs and the second's entries are
    // zero; at it and below, the other way round.
    for (v, takes_first) in [(1.0, true), (0.5, false), (0.0, false)] {
        let mut inputs = Inputs::new();
        inputs.set(potential(between(module, "a", "b")), v);
        inputs.set(potential(between(module, "c", "d")), 0.25);
        inputs.set(parameter(module, "g"), G);
        inputs.set(parameter(module, "k"), 3.0);
        let evaluated = lowered.evaluate(&inputs);
        let (first, second) = if takes_first { (G, 0.0) } else { (0.0, 3.0) };
        let current = if takes_first { G * v } else { 3.0 * 0.25 };
        assert_eq!(
            dense(jacobian, &evaluated, &nodes),
            matrix([
                [(first, 0.0), (-first, 0.0), (second, 0.0), (-second, 0.0)],
                [(-first, 0.0), (first, 0.0), (-second, 0.0), (second, 0.0)],
                [(0.0, 0.0), (0.0, 0.0), (0.0, 0.0), (0.0, 0.0)],
                [(0.0, 0.0), (0.0, 0.0), (0.0, 0.0), (0.0, 0.0)]
            ]),
            "v = {v}"
        );
        assert_eq!(
            residuals(jacobian, &evaluated, &nodes),
            [(current, 0.0), (-current, 0.0), (0.0, 0.0), (0.0, 0.0)],
            "v = {v}"
        );
    }
}

#[test]
fn the_diode_stamps_its_conductance_and_its_junction_capacitance_on_both_sides_of_the_barrier() {
    let (out, analyzed, differentiated) = differentiate("diode.va", DIODE);
    let (lowered, jacobian) = (differentiated.lowered(), differentiated.jacobian());
    assert!(!jacobian.has_errors(), "{}", jacobian.render(&out));
    let module = last_module(&analyzed);
    let a = circuit_node(module, "a");
    let c = circuit_node(module, "c");
    let (is, n, cjo, phi, tt) = (1e-14, 1.0, 1e-12, 0.7, 1e-9);
    let vt = P_K * TEMPERATURE / P_Q;

    // Both named branches run from a to c: four entries, the conductance
    // and the capacitance with the signs of the incidence.
    assert_eq!(jacobian.entries().len(), 4);
    let (conductance, capacitance) = (jacobian.entry(a, a).unwrap(), jacobian.entry(a, c).unwrap());
    assert_eq!(
        (
            kind(lowered, capacitance.static_part.unwrap()).clone(),
            kind(lowered, capacitance.charge.unwrap()).clone(),
        ),
        (
            NodeKind::Unary {
                op: UnaryOp::Minus,
                operand: conductance.static_part.unwrap(),
            },
            NodeKind::Unary {
                op: UnaryOp::Minus,
                operand: conductance.charge.unwrap(),
            },
        )
    );
    assert_eq!(
        jacobian.entry(c, a).unwrap().static_part,
        capacitance.static_part
    );
    assert_eq!(
        jacobian.entry(c, c).unwrap().static_part,
        conductance.static_part
    );
    assert_eq!(jacobian.entry(c, c).unwrap().charge, conductance.charge);
    // The derivative of the charge selects over the barrier, as the charge
    // does: the depletion term, and its sqrt, hang under the arm below it.
    let (condition, then, otherwise) = selection(lowered, conductance.charge.unwrap());
    let _ = otherwise;
    let (of_charge, charge_then, _) = selection(
        lowered,
        lowered
            .contribution(named(module, "capacitance"))
            .unwrap()
            .charge
            .unwrap(),
    );
    assert_eq!(condition, of_charge);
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
    assert!(reachable(lowered, charge_then).contains(&sqrt));

    // is * (limexp(vd / (n vt)) - 1) differentiates to is exp(vd / n vt) /
    // (n vt), and the charge adds the depletion capacitance
    // cjo / sqrt(1 - vd / phi) below the barrier and nothing above it. At
    // the barrier itself the arm that runs is the one above it.
    for (vd, below) in [(0.3, true), (0.65, true), (0.7, false), (0.8, false)] {
        let evaluated = lowered.evaluate(&diode_inputs(module, vd));
        // Above the barrier the arm below it is not evaluated, which the
        // sqrt shows: it hangs under that arm alone.
        assert_eq!(evaluated.value(then).is_some(), below, "vd = {vd}");
        assert_eq!(evaluated.value(sqrt).is_some(), below, "vd = {vd}");
        let slope = is * (vd / (n * vt)).exp() / (n * vt);
        let stored = tt * slope
            + if below {
                cjo / (1.0 - vd / phi).sqrt()
            } else {
                0.0
            };
        for (entry, at) in [(&conductance, "a"), (&capacitance, "c")] {
            let sign = if at == "a" { 1.0 } else { -1.0 };
            let value = |part: Option<NodeId>| part.and_then(|node| evaluated.value(node));
            near(
                value(entry.static_part),
                sign * slope,
                &format!("vd = {vd}: the conductance at {at}"),
            );
            near(
                value(entry.charge),
                sign * stored,
                &format!("vd = {vd}: the capacitance at {at}"),
            );
        }
    }
}

#[test]
fn the_derivatives_share_subexpressions_with_the_expressions_and_with_one_another() {
    // d(exp(v))/dv is exp(v) itself, and d(exp(v) * 2)/dv is exp(v) * 2, the
    // node the model already has: over eight entries and four residuals,
    // the stamp adds the two negations the incidence asks for and nothing
    // else.
    let text = framed(
        "  electrical c, d;\n  real v;\n",
        concat!(
            "    v = V(a, b);\n",
            "    I(a, b) <+ exp(v);\n",
            "    I(c, d) <+ exp(v) * 2.0;\n",
        ),
    );
    let (out, analyzed, differentiated) = differentiate("shared.va", &text);
    let (_, _, plain) = lower("shared.va", &text);
    let (lowered, jacobian) = (differentiated.lowered(), differentiated.jacobian());
    assert!(!jacobian.has_errors(), "{}", jacobian.render(&out));
    let exponential = find(lowered, |kind| {
        matches!(
            kind,
            NodeKind::Function {
                function: MathFunction::Exp,
                ..
            }
        )
    });
    let twice = product_of(
        lowered,
        exponential,
        find(lowered, |kind| *kind == NodeKind::Const(2.0)),
    );
    let module = last_module(&analyzed);
    let nodes = [
        circuit_node(module, "a"),
        circuit_node(module, "b"),
        circuit_node(module, "c"),
        circuit_node(module, "d"),
    ];
    assert_eq!(jacobian.entries().len(), 8);
    let static_part = |row, col| jacobian.entry(row, col).and_then(|entry| entry.static_part);
    // Both currents read V(a, b), so both are stamped in the columns of a
    // and b: the first in the rows of a and b, the second in those of c and d.
    let (a, b, c, d) = (nodes[0], nodes[1], nodes[2], nodes[3]);
    assert_eq!(static_part(a, a), Some(exponential));
    assert_eq!(static_part(b, b), Some(exponential));
    assert_eq!(static_part(a, b), Some(negation(lowered, exponential)));
    assert_eq!(static_part(b, a), Some(negation(lowered, exponential)));
    assert_eq!(static_part(c, a), Some(twice));
    assert_eq!(static_part(d, b), Some(twice));
    assert_eq!(static_part(c, b), Some(negation(lowered, twice)));
    assert_eq!(static_part(d, a), Some(negation(lowered, twice)));
    for (row, col) in [(c, c), (c, d), (d, c), (d, d), (a, c), (b, d), (c, c)] {
        assert!(jacobian.entry(row, col).is_none());
    }
    assert_eq!(lowered.nodes().len(), plain.nodes().len() + 2);

    // The derivative of w * v over w = exp(v) is w * v + w, which is the
    // current I = w + w * v itself; so the slope of I is w + I, one new sum,
    // shared by the four entries and negated once, and the residual of b
    // negates the current once more.
    let text = framed(
        "  real v, w;\n",
        concat!(
            "    v = V(a, b);\n",
            "    w = exp(v);\n",
            "    I(a, b) <+ w + w * v;\n",
        ),
    );
    let (out, analyzed, differentiated) = differentiate("sums.va", &text);
    let (_, _, plain) = lower("sums.va", &text);
    let (lowered, jacobian) = (differentiated.lowered(), differentiated.jacobian());
    assert!(!jacobian.has_errors(), "{}", jacobian.render(&out));
    let module = last_module(&analyzed);
    let (a, b) = (circuit_node(module, "a"), circuit_node(module, "b"));
    let ab = between(module, "a", "b");
    let w = find(lowered, |kind| {
        matches!(
            kind,
            NodeKind::Function {
                function: MathFunction::Exp,
                ..
            }
        )
    });
    let current = lowered.contribution(ab).unwrap().static_part.unwrap();
    let slope = jacobian.entry(a, a).unwrap().static_part.unwrap();
    assert_eq!(binary(lowered, slope), (BinaryOp::Add, w, current));
    let negated = negation(lowered, slope);
    assert_eq!(jacobian.entry(a, b).unwrap().static_part, Some(negated));
    assert_eq!(jacobian.entry(b, a).unwrap().static_part, Some(negated));
    assert_eq!(jacobian.entry(b, b).unwrap().static_part, Some(slope));
    assert_eq!(
        jacobian.residual(b).unwrap().static_part,
        Some(negation(lowered, current))
    );
    assert_eq!(lowered.nodes().len(), plain.nodes().len() + 3);

    let mut inputs = Inputs::new();
    inputs.set(potential(between(module, "a", "b")), 0.7);
    let evaluated = lowered.evaluate(&inputs);
    close(evaluated.value(slope), 0.7f64.exp() * (2.0 + 0.7));
    close(evaluated.value(negated), -0.7f64.exp() * (2.0 + 0.7));
}

#[test]
fn the_slope_of_limexp_is_the_exponential_below_the_limit_and_a_constant_above_it() {
    let text = framed(
        "  real x;\n",
        concat!("    x = 700.0 + V(a, b);\n", "    I(a, b) <+ limexp(x);\n",),
    );
    let (out, analyzed, differentiated) = differentiate("slope.va", &text);
    let (lowered, jacobian) = (differentiated.lowered(), differentiated.jacobian());
    assert!(!jacobian.has_errors(), "{}", jacobian.render(&out));
    let module = last_module(&analyzed);
    let a = circuit_node(module, "a");
    let limit = f64::MAX.ln();

    // The entry is the selection over x < ln(max) that limexp is, with the
    // exponential in one arm and the constant slope of the line in the
    // other: the derivative of x itself is one.
    let slope = jacobian.entry(a, a).unwrap().static_part.unwrap();
    let (condition, then, otherwise) = selection(lowered, slope);
    let x = lowered[then].kind.operands().into_iter().next().unwrap();
    assert_eq!(
        binary(lowered, condition),
        (
            BinaryOp::Lt,
            x,
            find(lowered, |kind| *kind == NodeKind::Const(limit))
        )
    );
    assert!(matches!(
        kind(lowered, then),
        NodeKind::Function {
            function: MathFunction::Exp,
            args
        } if args.as_slice() == [x].as_slice()
    ));
    assert_eq!(kind(lowered, otherwise), &NodeKind::Const(limit.exp()));
    for (v, below) in [(5.0, true), (10.5, false)] {
        let evaluated = lowered.evaluate(&voltage_inputs(module, v));
        assert_eq!(evaluated.value(then).is_some(), below);
        assert_eq!(evaluated.value(otherwise).is_some(), !below);
        near(
            evaluated.value(slope),
            if below {
                (700.0 + v).exp()
            } else {
                limit.exp()
            },
            &format!("x = {}", 700.0 + v),
        );
    }
}

#[test]
fn a_change_of_source_type_discards_the_previously_retained_value() {
    let text = framed(
        "  branch (a,b) x;\n  parameter real k = 0;\n",
        concat!(
            "    V(x) <+ 40 + ddt(I(x));\n",
            "    I(x) <+ 5;\n",
            "    if (k > 0) V(x) <+ 3;\n",
            "    if (k > 1) V(x) <+ 2 + ddt(I(x));\n",
            "    if (k > 2) I(x) <+ 1;\n",
            "    if (k > 3) I(x) <+ 4;\n",
        ),
    );
    let (out, analyzed, differentiated) = differentiate("retention.va", &text);
    let module = last_module(&analyzed);
    let x = named(module, "x");
    let jacobian = differentiated.jacobian();
    assert!(!jacobian.has_errors(), "{}", jacobian.render(&out));
    let row = jacobian.residual(ad::Unknown::Current(x)).unwrap();
    // V=12, i=7. A switch discards both the resistive and reactive part,
    // including for unconditional writes. Successive writes on one side add.
    for (k, r, q) in [
        (0., 2., 0.),
        (1., 9., 0.),
        (2., 7., -7.),
        (3., 6., 0.),
        (4., 2., 0.),
    ] {
        let mut inputs = Inputs::new();
        inputs.set(parameter(module, "k"), k);
        inputs.set(potential(x), 12.);
        inputs.set(flow(x), 7.);
        let evaluated = differentiated.lowered().evaluate(&inputs);
        assert_eq!(
            (
                stamped(&evaluated, row.static_part),
                stamped(&evaluated, row.charge)
            ),
            (r, q),
            "k={k}"
        );
    }
}

#[test]
fn a_conditional_potential_with_no_else_defaults_to_an_open_branch() {
    let text = framed(
        "  parameter real k = 0;\n",
        "    if (k > 0) V(a, b) <+ 2;\n",
    );
    let (_, analyzed, differentiated) = differentiate("implicit_else.va", &text);
    let module = last_module(&analyzed);
    let branch = between(module, "a", "b");
    let row = differentiated
        .jacobian()
        .residual(ad::Unknown::Current(branch))
        .unwrap();
    for (k, expected) in [(0., -0.25), (1., 3.)] {
        let mut inputs = Inputs::new();
        inputs.set(parameter(module, "k"), k);
        inputs.set(potential(branch), 5.);
        inputs.set(flow(branch), -0.25);
        let evaluated = differentiated.lowered().evaluate(&inputs);
        assert_eq!(evaluated.value(row.static_part.unwrap()), Some(expected));
    }
}

#[test]
fn ddx_with_respect_to_either_terminal_of_a_branch_gives_the_opposite_sign() {
    // k V(a, b)^2 differentiated with respect to V(a) is 2kV, and with
    // respect to V(b) its negative: the second argument names one unknown
    // and adds no input, so the DAG reads the one potential and `k`.
    let text = framed(
        "  parameter real k = 2.0;\n  electrical c, d;\n",
        concat!(
            "    I(a, b) <+ ddx(k * V(a, b) * V(a, b), V(a));\n",
            "    I(c, d) <+ ddx(k * V(a, b) * V(a, b), V(b));\n",
        ),
    );
    let (out, analyzed, differentiated) = differentiate("signs.va", &text);
    let (lowered, jacobian) = (differentiated.lowered(), differentiated.jacobian());
    assert!(!jacobian.has_errors(), "{}", jacobian.render(&out));
    let module = last_module(&analyzed);
    let [a, b, c, d] = ["a", "b", "c", "d"].map(|name| circuit_node(module, name));
    assert_eq!(
        lowered.inputs(),
        [parameter(module, "k"), potential(between(module, "a", "b"))]
    );
    // The one derivative and its negative: the current of the second
    // branch is the current of the first reversed.
    let of_a = jacobian.residual(a).unwrap().static_part;
    let of_b = jacobian.residual(c).unwrap().static_part;
    assert_eq!(of_b, Some(negation(lowered, of_a.unwrap())));

    let mut inputs = Inputs::new();
    inputs.set(potential(between(module, "a", "b")), 1.5);
    inputs.set(parameter(module, "k"), 2.0);
    let evaluated = lowered.evaluate(&inputs);
    // 2kV = 6 leaves a, and -6 leaves c, which is 6 entering d; the stamp
    // is 2k = 4 with the signs of the incidence, and -2k for the branch
    // whose derivative reads the potential the other way round.
    assert_eq!(
        residuals(jacobian, &evaluated, &[a, b, c, d]),
        [(6.0, 0.0), (-6.0, 0.0), (-6.0, 0.0), (6.0, 0.0)]
    );
    assert_eq!(
        dense(jacobian, &evaluated, &[a, b, c, d]),
        matrix([
            [(4.0, 0.0), (-4.0, 0.0), (0.0, 0.0), (0.0, 0.0)],
            [(-4.0, 0.0), (4.0, 0.0), (0.0, 0.0), (0.0, 0.0)],
            [(-4.0, 0.0), (4.0, 0.0), (0.0, 0.0), (0.0, 0.0)],
            [(4.0, 0.0), (-4.0, 0.0), (0.0, 0.0), (0.0, 0.0)]
        ])
    );
    assert_eq!(jacobian.entries().len(), 8);
}

#[test]
fn ddx_differentiates_the_result_of_an_unrolled_function() {
    let text = framed(
        concat!(
            "  analog function real cube;\n",
            "    input x;\n",
            "    real x, product;\n",
            "    begin\n",
            "      product = 1.0;\n",
            "      repeat (3) product = product * x;\n",
            "      cube = product;\n",
            "    end\n",
            "  endfunction\n",
        ),
        "    I(a, b) <+ ddx(cube(V(a, b)), V(a));\n",
    );
    let (out, analyzed, differentiated) = differentiate("ddx_cube.va", &text);
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
    let (lowered, jacobian) = (differentiated.lowered(), differentiated.jacobian());
    assert!(!jacobian.has_errors(), "{}", jacobian.render(&out));
    let module = last_module(&analyzed);
    let terminals = ["a", "b"].map(|name| circuit_node(module, name));
    let voltage = potential(between(module, "a", "b"));
    for v in [-2.0, 0.0, 0.5] {
        let mut inputs = Inputs::new();
        inputs.set(voltage, v);
        let evaluated = lowered.evaluate(&inputs);
        let current = 3.0 * v * v;
        let slope = 6.0 * v;
        assert_eq!(
            residuals(jacobian, &evaluated, &terminals),
            [(current, 0.0), (-current, 0.0)],
            "at {v}"
        );
        assert_eq!(
            dense(jacobian, &evaluated, &terminals),
            matrix([[(slope, 0.0), (-slope, 0.0)], [(-slope, 0.0), (slope, 0.0)]]),
            "at {v}"
        );
    }
}

#[test]
fn ddx_shares_its_derivative_nodes_with_the_stamp() {
    // The derivative of e with respect to V(a), where e reads V(a, b)
    // alone, is the node the stamp gives the (a, a) entry of e, and what
    // the stamp makes of that entry it makes of the `ddx`.
    let text = framed(
        "  parameter real k = 2.0;\n  electrical c;\n  real e;\n",
        concat!(
            "    e = k * V(a, b) * V(a, b) + limexp(V(a, b));\n",
            "    I(a, b) <+ e;\n",
            "    I(c) <+ ddx(e, V(a));\n",
        ),
    );
    let (out, analyzed, differentiated) = differentiate("shared.va", &text);
    let (lowered, jacobian) = (differentiated.lowered(), differentiated.jacobian());
    assert!(!jacobian.has_errors(), "{}", jacobian.render(&out));
    let module = last_module(&analyzed);
    let [a, b, c] = ["a", "b", "c"].map(|name| circuit_node(module, name));
    let static_part = |row, col| jacobian.entry(row, col).and_then(|entry| entry.static_part);
    assert_eq!(jacobian.entries().len(), 6);
    let of_e = static_part(a, a);
    let twice = static_part(c, a);
    assert_eq!(jacobian.residual(c).unwrap().static_part, of_e);
    assert_eq!(static_part(a, b), Some(negation(lowered, of_e.unwrap())));
    assert_eq!(static_part(c, b), Some(negation(lowered, twice.unwrap())));
    assert_eq!((static_part(c, c), static_part(b, c)), (None, None));

    let mut inputs = Inputs::new();
    inputs.set(Input::Temperature, TEMPERATURE);
    inputs.set(potential(between(module, "a", "b")), 0.8);
    inputs.set(parameter(module, "k"), 2.0);
    let evaluated = lowered.evaluate(&inputs);
    let (e, de, dde) = (
        2.0 * 0.8 * 0.8 + 0.8f64.exp(),
        4.0 * 0.8 + 0.8f64.exp(),
        4.0 + 0.8f64.exp(),
    );
    assert_eq!(
        residuals(jacobian, &evaluated, &[a, b, c]),
        [(e, 0.0), (-e, 0.0), (de, 0.0)]
    );
    assert_eq!(
        dense(jacobian, &evaluated, &[a, b, c]),
        matrix([
            [(de, 0.0), (-de, 0.0), (0.0, 0.0)],
            [(-de, 0.0), (de, 0.0), (0.0, 0.0)],
            [(dde, 0.0), (-dde, 0.0), (0.0, 0.0)]
        ])
    );
}

#[test]
fn ddx_gathers_every_probe_that_reads_the_terminal_with_its_sign() {
    // e = k V(a, b) V(a, c) reads the voltage of a through two branches,
    // and the derivative with respect to it adds what each contributes.
    // With respect to b or c, one branch contributes with a minus; with
    // respect to a net nothing reads, nothing does.
    let text = framed(
        "  parameter real k = 2.0;\n  electrical c, s1, s2, s3, s4;\n  real e;\n",
        concat!(
            "    e = k * V(a, b) * V(a, c);\n",
            "    I(s1) <+ ddx(e, V(a));\n",
            "    I(s2) <+ ddx(e, V(b));\n",
            "    I(s3) <+ ddx(e, V(c));\n",
            "    I(s4) <+ ddx(e, V(s4));\n",
        ),
    );
    let (out, analyzed, differentiated) = differentiate("gathers.va", &text);
    let (lowered, jacobian) = (differentiated.lowered(), differentiated.jacobian());
    assert!(!jacobian.has_errors(), "{}", jacobian.render(&out));
    let module = last_module(&analyzed);
    let [a, b, c, s1, s2, s3, s4] =
        ["a", "b", "c", "s1", "s2", "s3", "s4"].map(|name| circuit_node(module, name));
    assert_eq!(
        lowered.inputs(),
        [
            parameter(module, "k"),
            potential(between(module, "a", "b")),
            potential(between(module, "a", "c"))
        ]
    );
    assert_eq!(jacobian.entries().len(), 7);
    for (row, col) in [(s4, a), (s4, b), (s4, c), (a, a), (s1, s1)] {
        assert!(jacobian.entry(row, col).is_none(), "{row:?} {col:?}");
    }
    for node in [a, b, c] {
        assert!(jacobian.residual(node).is_none());
    }

    let mut inputs = Inputs::new();
    inputs.set(potential(between(module, "a", "b")), 2.0);
    inputs.set(potential(between(module, "a", "c")), 1.0);
    inputs.set(parameter(module, "k"), 2.0);
    let evaluated = lowered.evaluate(&inputs);
    // k (V(a, c) + V(a, b)) = 6, -k V(a, c) = -2, -k V(a, b) = -4, 0.
    assert_eq!(
        residuals(jacobian, &evaluated, &[a, b, c, s1, s2, s3, s4]),
        [
            (0.0, 0.0),
            (0.0, 0.0),
            (0.0, 0.0),
            (6.0, 0.0),
            (-2.0, 0.0),
            (-4.0, 0.0),
            (0.0, 0.0)
        ]
    );
    let value = |row, col| {
        let entry = jacobian.entry(row, col);
        (
            stamped(&evaluated, entry.and_then(|entry| entry.static_part)),
            stamped(&evaluated, entry.and_then(|entry| entry.charge)),
        )
    };
    for (row, expected) in [
        (s1, [4.0, -2.0, -2.0]),
        (s2, [-2.0, 0.0, 2.0]),
        (s3, [-2.0, 2.0, 0.0]),
        (s4, [0.0, 0.0, 0.0]),
    ] {
        for (col, expected) in [a, b, c].into_iter().zip(expected) {
            assert_eq!(value(row, col), (expected, 0.0), "{row:?} {col:?}");
        }
    }
}

#[test]
fn ddx_with_respect_to_an_explicit_ground_is_the_voltage_of_its_net() {
    // With g declared as the ground, V(p, g) is V(p) and V(g, p) its
    // negative: the same unknown, with the orientation of the access.
    let text = framed(
        "  parameter real k = 2.0;\n  electrical g, s1, s2, s3;\n  ground g;\n",
        concat!(
            "    I(s1) <+ ddx(k * V(a) * V(a), V(a));\n",
            "    I(s2) <+ ddx(k * V(a, g) * V(a, g), V(a, g));\n",
            "    I(s3) <+ ddx(k * V(g, a) * V(g, a), V(g, a));\n",
        ),
    );
    let (out, analyzed, differentiated) = differentiate("ground.va", &text);
    let (lowered, jacobian) = (differentiated.lowered(), differentiated.jacobian());
    assert!(!jacobian.has_errors(), "{}", jacobian.render(&out));
    let module = last_module(&analyzed);
    let [a, s1, s2, s3] = ["a", "s1", "s2", "s3"].map(|name| circuit_node(module, name));
    let to_ground = module
        .branches
        .iter()
        .position(|branch| branch.from == Terminal::Node(a) && branch.to == Terminal::Ground)
        .map(BranchId)
        .expect("the branch from a to the ground");
    assert_eq!(
        lowered.inputs(),
        [parameter(module, "k"), potential(to_ground)]
    );
    assert_eq!(jacobian.entries().len(), 3);
    // The first two residuals are the one derivative of the one node, and
    // the third that derivative with the orientation of V(g, a): negated.
    let of_a = jacobian.residual(s1).unwrap().static_part;
    assert_eq!(jacobian.residual(s2).unwrap().static_part, of_a);
    let of_reverse = jacobian.residual(s3).unwrap().static_part;
    assert!(matches!(
        lowered[of_reverse.unwrap()].kind,
        NodeKind::Unary {
            op: UnaryOp::Minus,
            ..
        }
    ));
    assert_ne!(of_reverse, of_a);
    // The entries are the slope of each: one node for the first two.
    let slope = jacobian.entry(s1, a).unwrap().static_part;
    assert_eq!(jacobian.entry(s2, a).unwrap().static_part, slope);

    let mut inputs = Inputs::new();
    inputs.set(potential(to_ground), 1.5);
    inputs.set(parameter(module, "k"), 2.0);
    let evaluated = lowered.evaluate(&inputs);
    // 2kV = 6, 6 and -6.
    assert_eq!(
        residuals(jacobian, &evaluated, &[a, s1, s2, s3]),
        [(0.0, 0.0), (6.0, 0.0), (6.0, 0.0), (-6.0, 0.0)]
    );
    let value = |row| {
        jacobian
            .entry(row, a)
            .and_then(|entry| entry.static_part)
            .and_then(|node| evaluated.value(node))
    };
    assert_eq!(
        (value(s1), value(s2), value(s3)),
        (Some(4.0), Some(4.0), Some(-4.0))
    );
    assert!(jacobian.residual(a).is_none());
}

#[test]
fn a_ddx_under_a_condition_gives_the_derivative_of_the_arm_that_runs() {
    // `ddx` may stand under a condition that depends on the bias (4.5.15):
    // the result is the derivative of the arm that runs, and its stamp
    // that of the same arm.
    let text = framed(
        "  parameter real k = 2.0;\n",
        concat!(
            "    if (V(a, b) > 1.0) I(a, b) <+ ddx(k * V(a, b) * V(a, b), V(a));\n",
            "    else I(a, b) <+ ddx(k * V(a, b), V(b));\n",
        ),
    );
    let (out, analyzed, differentiated) = differentiate("arms.va", &text);
    let (lowered, jacobian) = (differentiated.lowered(), differentiated.jacobian());
    assert!(!jacobian.has_errors(), "{}", jacobian.render(&out));
    let module = last_module(&analyzed);
    let (a, b) = (circuit_node(module, "a"), circuit_node(module, "b"));
    for (v, current, slope) in [(1.5, 6.0, 4.0), (0.5, -2.0, 0.0)] {
        let mut inputs = Inputs::new();
        inputs.set(potential(between(module, "a", "b")), v);
        inputs.set(parameter(module, "k"), 2.0);
        let evaluated = lowered.evaluate(&inputs);
        assert_eq!(
            residuals(jacobian, &evaluated, &[a, b]),
            [(current, 0.0), (-current, 0.0)],
            "at {v}"
        );
        assert_eq!(
            dense(jacobian, &evaluated, &[a, b]),
            matrix([[(slope, 0.0), (-slope, 0.0)], [(-slope, 0.0), (slope, 0.0)]]),
            "at {v}"
        );
    }
}

#[test]
fn the_ddx_fixtures_lower_and_stamp_what_their_closed_forms_give() {
    for (file, text) in [("ddx_diode.va", DDX_DIODE), ("ddx_probes.va", DDX_PROBES)] {
        let (out, _, lowered) = lower(file, text);
        assert!(!lowered.has_errors(), "{file}: {}", lowered.render(&out));
        // Every node reads the nodes before it, and no two are the same
        // operation: the derivative nodes the lowering makes are interned
        // as those of the stamp are.
        for (index, node) in lowered.nodes().iter().enumerate() {
            assert!(
                node.kind.operands().iter().all(|operand| operand.0 < index),
                "{file}: node {index} reads {:?}",
                node.kind.operands()
            );
            assert!(
                !lowered.nodes()[index + 1..].contains(node),
                "{file}: node {index} is repeated"
            );
        }
        let mut seen = HashSet::new();
        assert!(
            lowered.inputs().iter().all(|input| seen.insert(*input)),
            "{file}: an input is listed twice"
        );
    }

    // The conductance of the diode, is exp(v / (n vt)) / (n vt), as the
    // residual of the anode, and its slope with respect to the voltage,
    // g / (n vt), as the entries with the signs of the terminals.
    let (out, analyzed, differentiated) = differentiate("ddx_diode.va", DDX_DIODE);
    let (lowered, jacobian) = (differentiated.lowered(), differentiated.jacobian());
    assert!(!jacobian.has_errors(), "{}", jacobian.render(&out));
    let module = last_module(&analyzed);
    let (a, c) = (circuit_node(module, "a"), circuit_node(module, "c"));
    // The second argument adds no input: the parameters and the potential
    // the equation reads, in the order it reads them.
    assert_eq!(
        lowered.inputs(),
        [
            parameter(module, "is"),
            potential(between(module, "a", "c")),
            parameter(module, "n")
        ]
    );
    for (v, temperature) in [(0.1, TEMPERATURE), (0.45, 350.0), (0.7, 273.15)] {
        let vt = P_K * temperature / P_Q;
        let conductance = 1e-14 * (v / (1.2 * vt)).exp() / (1.2 * vt);
        let slope = conductance / (1.2 * vt);
        let mut inputs = Inputs::new();
        inputs.set(Input::Temperature, temperature);
        inputs.set(potential(between(module, "a", "c")), v);
        inputs.set(parameter(module, "is"), 1e-14);
        inputs.set(parameter(module, "n"), 1.2);
        let evaluated = lowered.evaluate(&inputs);
        near(
            evaluated.value(jacobian.residual(a).unwrap().static_part.unwrap()),
            conductance,
            &format!("at {v} V, {temperature} K: the conductance"),
        );
        for (row, col, sign) in [(a, a, 1.0), (a, c, -1.0), (c, a, -1.0), (c, c, 1.0)] {
            near(
                jacobian
                    .entry(row, col)
                    .and_then(|entry| entry.static_part)
                    .and_then(|node| evaluated.value(node)),
                sign * slope,
                &format!("at {v} V, {temperature} K: the slope of the conductance"),
            );
        }
    }
    assert_eq!(jacobian.entries().len(), 4);
}

#[test]
fn a_deep_dag_is_differentiated_without_a_recursion() {
    // A chain of sums 2000 deep: the differentiation follows it without a
    // recursion, and so does the evaluation.
    let depth = 2000;
    let mut body = String::from("    x = V(a, b);\n");
    for _ in 0..depth {
        body.push_str("    x = x + V(a, b) * 1.0;\n");
    }
    body.push_str("    I(a, b) <+ x;\n");
    let text = framed("  real x;\n", &body);
    let (out, analyzed, differentiated) = differentiate("deep.va", &text);
    let (lowered, jacobian) = (differentiated.lowered(), differentiated.jacobian());
    assert!(!jacobian.has_errors(), "{}", jacobian.render(&out));
    let module = last_module(&analyzed);
    let a = circuit_node(module, "a");
    let b = circuit_node(module, "b");
    // Each of the 2001 terms reads V(a, b) once: the derivative is 2001.
    assert_eq!(jacobian.entries().len(), 4);
    let entry = jacobian.entry(a, a).expect("the entry");
    let negated = jacobian.entry(a, b).unwrap();
    assert_eq!(
        negated.static_part,
        Some(negation(lowered, entry.static_part.unwrap()))
    );
    for v in [0.5, -2.0, 1e3] {
        let evaluated = lowered.evaluate(&voltage_inputs(module, v));
        assert_eq!(
            entry.static_part.and_then(|node| evaluated.value(node)),
            Some((depth + 1) as f64),
            "v = {v}"
        );
        close(
            jacobian
                .residual(a)
                .and_then(|residual| residual.static_part)
                .and_then(|node| evaluated.value(node)),
            (depth + 1) as f64 * v,
        );
    }

    // A chain of 2000 arms over constants differentiates to no entry at
    // all, as no arm reads the bias in its value.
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
    let (out, _, differentiated) = differentiate("chain.va", &text);
    assert!(
        !differentiated.jacobian().has_errors(),
        "{}",
        differentiated.jacobian().render(&out)
    );
    assert!(differentiated.jacobian().entries().is_empty());
    assert_eq!(differentiated.jacobian().residuals().count(), 2);
}

// ---- Dual numbers ----

/// A dual number, `value + slope ε`: the oracle of a derivative, written
/// from the formulas of the model and the chain rule alone, and sharing
/// nothing with the DAG.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Dual {
    value: f64,
    slope: f64,
}

impl Dual {
    const fn constant(value: f64) -> Self {
        Self { value, slope: 0.0 }
    }

    fn variable(value: f64) -> Self {
        Self { value, slope: 1.0 }
    }
}

impl Add for Dual {
    type Output = Self;

    fn add(self, rhs: Self) -> Self {
        Self {
            value: self.value + rhs.value,
            slope: self.slope + rhs.slope,
        }
    }
}

impl Sub for Dual {
    type Output = Self;

    fn sub(self, rhs: Self) -> Self {
        Self {
            value: self.value - rhs.value,
            slope: self.slope - rhs.slope,
        }
    }
}

impl Mul for Dual {
    type Output = Self;

    fn mul(self, rhs: Self) -> Self {
        Self {
            value: self.value * rhs.value,
            slope: self.slope * rhs.value + self.value * rhs.slope,
        }
    }
}

impl Mul<f64> for Dual {
    type Output = Self;

    fn mul(self, rhs: f64) -> Self {
        Self {
            value: self.value * rhs,
            slope: self.slope * rhs,
        }
    }
}

impl Div for Dual {
    type Output = Self;

    fn div(self, rhs: Self) -> Self {
        let value = self.value / rhs.value;
        Self {
            value,
            slope: (self.slope - value * rhs.slope) / rhs.value,
        }
    }
}

impl Neg for Dual {
    type Output = Self;

    fn neg(self) -> Self {
        Self {
            value: -self.value,
            slope: -self.slope,
        }
    }
}

fn d_sqrt(x: Dual) -> Dual {
    let root = x.value.sqrt();
    Dual {
        value: root,
        slope: x.slope / (2.0 * root),
    }
}

fn d_exp(x: Dual) -> Dual {
    let exponential = x.value.exp();
    Dual {
        value: exponential,
        slope: exponential * x.slope,
    }
}

fn d_ln(x: Dual) -> Dual {
    Dual {
        value: x.value.ln(),
        slope: x.slope / x.value,
    }
}

fn d_powf(x: Dual, exponent: f64) -> Dual {
    Dual {
        value: x.value.powf(exponent),
        slope: exponent * x.value.powf(exponent - 1.0) * x.slope,
    }
}

fn d_limexp(x: Dual) -> Dual {
    let limit = f64::MAX.ln();
    if x.value < limit {
        d_exp(x)
    } else {
        Dual {
            value: (x.value - limit + 1.0) * limit.exp(),
            slope: limit.exp() * x.slope,
        }
    }
}

fn d_abs(x: Dual) -> Dual {
    Dual {
        value: x.value.abs(),
        slope: if x.value >= 0.0 { x.slope } else { -x.slope },
    }
}

fn d_tanh(x: Dual) -> Dual {
    let cosine = x.value.cosh();
    Dual {
        value: x.value.tanh(),
        slope: x.slope / (cosine * cosine),
    }
}

fn d_hypot(x: Dual, y: Dual) -> Dual {
    let value = x.value.hypot(y.value);
    Dual {
        value,
        slope: (x.value * x.slope + y.value * y.slope) / value,
    }
}

fn d_atan(x: Dual) -> Dual {
    Dual {
        value: x.value.atan(),
        slope: x.slope / (1.0 + x.value * x.value),
    }
}

fn d_sinh(x: Dual) -> Dual {
    Dual {
        value: x.value.sinh(),
        slope: x.value.cosh() * x.slope,
    }
}

/// A seeded generator of uniform reals, a splitmix64 step, so that the
/// biases are random and the test repeats exactly.
struct Rng(u64);

impl Rng {
    fn uniform(&mut self, lo: f64, hi: f64) -> f64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        lo + (hi - lo) * (z >> 11) as f64 / (1_u64 << 53) as f64
    }

    /// A magnitude in `[lo, hi)` with a random sign.
    fn signed(&mut self, lo: f64, hi: f64) -> f64 {
        let magnitude = self.uniform(lo, hi);
        if self.uniform(0.0, 1.0) < 0.5 {
            -magnitude
        } else {
            magnitude
        }
    }
}

/// The static part and the charge of the three-node model's two branches,
/// from the formulas of the model, at `v = V(a, b)` and `w = V(c, b)`.
fn three_node_oracle(v: Dual, w: Dual, temperature: f64) -> [(Dual, Dual); 2] {
    let (g, k, one) = (Dual::constant(G), Dual::constant(K), Dual::constant(1.0));
    let out = g * v
        + k * w * w
        + d_sqrt(one + v)
        + d_ln(Dual::constant(2.0) + w)
        + d_limexp(v)
        + d_powf(w, 3.0)
        + d_exp(v * w) * k
        + d_tanh(v)
        + d_hypot(w, one)
        + d_abs(w)
        + Dual::constant(P_K * temperature / P_Q) * v
        + w / (Dual::constant(2.0) + v * v);
    let q = k * v * w + w / (one + v * v) + d_atan(v) + d_sinh(w) * 0.1 + v * v * v;
    [
        (out, q * 2.0),
        (w / (Dual::constant(2.0) + v * v), v * v * k),
    ]
}

/// The residual of each node of the three-node model, `[a, b, c]`, from the
/// currents of its branches: the current of a branch leaves the node it
/// starts from and enters the one it ends at.
fn three_node_residuals(v: Dual, w: Dual, temperature: f64) -> [(Dual, Dual); 3] {
    let [ab, cb] = three_node_oracle(v, w, temperature);
    [(ab.0, ab.1), (-ab.0 - cb.0, -ab.1 - cb.1), (cb.0, cb.1)]
}

/// The fourth-order central difference of `f` around zero with the step
/// `h`.
fn central(f: impl Fn(f64) -> f64, h: f64) -> f64 {
    (f(-2.0 * h) - 8.0 * f(-h) + 8.0 * f(h) - f(2.0 * h)) / (12.0 * h)
}

#[test]
fn a_dual_number_oracle_agrees_with_the_stamp_at_seeded_random_biases() {
    let text = three_node_text();
    let (out, analyzed, differentiated) = differentiate("three_node.va", &text);
    let (lowered, jacobian) = (differentiated.lowered(), differentiated.jacobian());
    assert!(!jacobian.has_errors(), "{}", jacobian.render(&out));
    let module = last_module(&analyzed);
    let nodes = [
        circuit_node(module, "a"),
        circuit_node(module, "b"),
        circuit_node(module, "c"),
    ];
    let mut rng = Rng(0x5EED_C0FFEE);
    // Smooth operating regions: away from the kink of abs at zero, and of
    // the singularity of sqrt at -1.
    for sample in 0..256 {
        let b = rng.uniform(-0.3, 0.3);
        let v = rng.signed(0.05, 0.8);
        let w = rng.signed(0.05, 0.8);
        let temperature = rng.uniform(250.0, 400.0);
        let volts = [b + v, b, b + w];
        let evaluated = lowered.evaluate(&three_node_inputs(module, volts, temperature));
        let what = format!("sample {sample}: volts {volts:?}");
        // The residuals are the oracle's values.
        for (row, residual) in
            three_node_residuals(Dual::constant(v), Dual::constant(w), temperature)
                .into_iter()
                .enumerate()
        {
            let node = jacobian.residual(nodes[row]);
            near(
                node.and_then(|residual| residual.static_part)
                    .and_then(|node| evaluated.value(node)),
                residual.0.value,
                &format!("{what}: the static residual of node {row}"),
            );
            near(
                node.and_then(|residual| residual.charge)
                    .and_then(|node| evaluated.value(node)),
                residual.1.value,
                &format!("{what}: the charge of node {row}"),
            );
        }
        // Each column: the oracle makes one node voltage the variable, and
        // the slope of each residual is the entry of that column.
        for column in 0..3 {
            let voltage = |node: usize| {
                if node == column {
                    Dual::variable(volts[node])
                } else {
                    Dual::constant(volts[node])
                }
            };
            let (of_v, of_w) = (voltage(0) - voltage(1), voltage(2) - voltage(1));
            let residuals = three_node_residuals(of_v, of_w, temperature);
            for (row, residual) in residuals.into_iter().enumerate() {
                let entry = jacobian.entry(nodes[row], nodes[column]);
                near(
                    entry
                        .and_then(|entry| entry.static_part)
                        .and_then(|node| evaluated.value(node)),
                    residual.0.slope,
                    &format!("{what}: d(static {row})/d(v{column})"),
                );
                near(
                    entry
                        .and_then(|entry| entry.charge)
                        .and_then(|node| evaluated.value(node)),
                    residual.1.slope,
                    &format!("{what}: d(charge {row})/d(v{column})"),
                );
            }
        }
    }
}

#[test]
fn a_dual_number_oracle_agrees_with_the_diode_stamp_below_the_barrier_at_seeded_random_biases() {
    let (out, analyzed, differentiated) = differentiate("diode.va", DIODE);
    let (lowered, jacobian) = (differentiated.lowered(), differentiated.jacobian());
    assert!(!jacobian.has_errors(), "{}", jacobian.render(&out));
    let module = last_module(&analyzed);
    let a = circuit_node(module, "a");
    let c = circuit_node(module, "c");
    let (is, n, cjo, phi, tt) = (1e-14, 1.0, 1e-12, 0.7, 1e-9);
    let vt = P_K * 300.15 / P_Q;
    let mut rng = Rng(0xD10DE5EE);
    for sample in 0..256 {
        // Below the barrier, where the depletion arm runs and is smooth.
        let vd = rng.uniform(0.01, 0.6);
        let d = Dual::variable(vd);
        let id = Dual::constant(is) * (d_limexp(d / Dual::constant(n * vt)) - Dual::constant(1.0));
        let qd = Dual::constant(tt) * id
            + Dual::constant(2.0 * cjo * phi)
                * (Dual::constant(1.0) - d_sqrt(Dual::constant(1.0) - d / Dual::constant(phi)));
        let evaluated = lowered.evaluate(&diode_inputs(module, vd));
        for (row, col, sign) in [(a, a, 1.0), (a, c, -1.0), (c, a, -1.0), (c, c, 1.0)] {
            let entry = jacobian.entry(row, col).expect("the entry");
            let what = format!("sample {sample}: vd = {vd:e}, ({row:?}, {col:?})");
            near(
                entry.static_part.and_then(|node| evaluated.value(node)),
                sign * id.slope,
                &format!("{what}: dI/dV"),
            );
            near(
                entry.charge.and_then(|node| evaluated.value(node)),
                sign * qd.slope,
                &format!("{what}: dQ/dV"),
            );
        }
    }
}

#[test]
fn a_fourth_order_central_difference_of_the_residuals_cross_checks_the_stamp() {
    let text = three_node_text();
    let (out, analyzed, differentiated) = differentiate("central.va", &text);
    let (lowered, jacobian) = (differentiated.lowered(), differentiated.jacobian());
    assert!(!jacobian.has_errors(), "{}", jacobian.render(&out));
    let module = last_module(&analyzed);
    let nodes = [
        circuit_node(module, "a"),
        circuit_node(module, "b"),
        circuit_node(module, "c"),
    ];
    // The step balances the truncation of the fourth-order difference
    // against the rounding of the residuals, which are of order one.
    let (h, tolerance) = (1e-3, 1e-8);
    for volts in [[0.3, -0.1, 0.2], [-0.4, 0.25, 0.6], [0.1, 0.0, 0.3]] {
        let evaluated = lowered.evaluate(&three_node_inputs(module, volts, TEMPERATURE));
        let residual = |delta: [f64; 3]| -> [(f64, f64); 3] {
            let volts = [
                volts[0] + delta[0],
                volts[1] + delta[1],
                volts[2] + delta[2],
            ];
            let evaluated = lowered.evaluate(&three_node_inputs(module, volts, TEMPERATURE));
            std::array::from_fn(|row| {
                let residual = jacobian.residual(nodes[row]);
                (
                    stamped(
                        &evaluated,
                        residual.and_then(|residual| residual.static_part),
                    ),
                    stamped(&evaluated, residual.and_then(|residual| residual.charge)),
                )
            })
        };
        for column in 0..3 {
            let part = |delta: f64, row: usize, charge: bool| {
                let mut step = [0.0; 3];
                step[column] = delta;
                let residual = residual(step);
                if charge {
                    residual[row].1
                } else {
                    residual[row].0
                }
            };
            for row in 0..3 {
                for charge in [false, true] {
                    let difference = central(|delta| part(delta, row, charge), h);
                    let entry = jacobian.entry(nodes[row], nodes[column]);
                    let node = match charge {
                        true => entry.and_then(|entry| entry.charge),
                        false => entry.and_then(|entry| entry.static_part),
                    };
                    let slope = stamped(&evaluated, node);
                    let what = format!(
                        "volts {volts:?}: d({})/d(v{column}) at row {row}",
                        if charge { "charge" } else { "static" }
                    );
                    assert!(
                        (slope - difference).abs() <= tolerance * (1.0 + difference.abs()),
                        "{what}: the stamp gives {slope:e}, the difference {difference:e}"
                    );
                }
            }
        }
    }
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
            value: Some(value),
            noise: Vec::new(),
        },
        span: at_origin(),
    }
}

/// A contribution of a white noise source of `power` to the flow of the
/// one branch, with no value of its own.
fn contributes_noise(power: Expr) -> Stmt {
    Stmt {
        kind: StmtKind::Contribution {
            target: current(),
            value: None,
            noise: vec![sema::NoiseSource {
                function: NoiseFunction::White,
                name: None,
                power: Some(power),
                exponent: None,
                table: Vec::new(),
                factor: None,
                span: at_origin(),
            }],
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
        functions: Vec::new(),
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
            local: false,
            aliases: Vec::new(),
            default: real(1.0),
            value: Some(Number::Real(1.0)),
            simulator: false,
            ranges: Vec::new(),
            attributes: Vec::new(),
        }],
        vars: vec![Var {
            name: ident("x"),
            span: at_origin(),
            ty: Type::Real,
            depth: 0,
            initial: None,
            attributes: Vec::new(),
        }],
        analog: vec![Analog {
            initial: false,
            span: at_origin(),
            statement: Stmt {
                kind: StmtKind::Block(statements),
                span: at_origin(),
            },
        }],
        sim_params: Vec::new(),
        tables: Vec::new(),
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

    // A ddx that names no variable, one whose variable is no access, one
    // with respect to the flow of a branch, and one across two nets:
    // reported, and nothing left to contribute.
    let ddx = |args: Vec<Expr>| Expr {
        kind: ExprKind::Call {
            function: Function::Operator(AnalogOperator::Ddx),
            args,
        },
        ty: Type::Real,
        span: at_origin(),
    };
    let flow_probe = Expr {
        kind: ExprKind::Probe(Probe {
            branch,
            nature: NatureId(0),
            side: Side::Flow,
            orientation: Orientation::Forward,
            span: at_origin(),
        }),
        ty: Type::Real,
        span: at_origin(),
    };
    for call in [
        ddx(Vec::new()),
        ddx(vec![voltage()]),
        ddx(vec![voltage(), real(1.0)]),
        ddx(vec![voltage(), flow_probe]),
        ddx(vec![voltage(), voltage()]),
    ] {
        let module = hand_made(vec![contributes(call)]);
        let lowered = ad::lower(&module, &options);
        assert_eq!(kinds(&lowered), [Kind::Unsupported]);
        let contribution = lowered.contribution(branch).unwrap();
        assert!(contribution.static_part.is_none() && contribution.charge.is_none());
    }
    // With the second terminal the ground, the voltage is that of the
    // first: its derivative with respect to itself is one.
    let mut module = hand_made(vec![contributes(ddx(vec![voltage(), voltage()]))]);
    module.branches[0].to = Terminal::Ground;
    module.nodes.truncate(1);
    let lowered = ad::lower(&module, &options);
    assert!(!lowered.has_errors());
    let derivative = lowered.contribution(branch).unwrap().static_part;
    assert_eq!(kind(&lowered, derivative.unwrap()), &NodeKind::Const(1.0));

    // A declared value the semantic stage would not make, holding an
    // access function, is reported where it stands and leaves the variable
    // at zero; one it would make is the value the analog block reads.
    let mut module = hand_made(vec![contributes(variable())]);
    module.vars[0].initial = Some(voltage());
    let lowered = ad::lower(&module, &options);
    assert_eq!(kinds(&lowered), [Kind::Unsupported]);
    assert!(lowered.setup_values().next().is_none());
    close(
        lowered
            .evaluate(&Inputs::new())
            .contribution(&lowered, branch)
            .unwrap()
            .0,
        0.0,
    );
    module.vars[0].initial = Some(real(2.0));
    let lowered = ad::lower(&module, &options);
    assert!(!lowered.has_errors());
    close(
        lowered
            .evaluate(&Inputs::new())
            .contribution(&lowered, branch)
            .unwrap()
            .0,
        2.0,
    );
}

#[test]
fn noise_sources_lower_to_arguments_over_the_dag_and_leave_the_stamp_alone() {
    let declarations = concat!(
        "  parameter real r = 2.0;\n",
        "  parameter real kf = 1e-12;\n",
        "  parameter real ef = 1.3;\n",
        "  parameter real k = 2.0;\n",
    );
    let plain_text = framed(declarations, "    I(a, b) <+ V(a, b) / r;\n");
    let noisy_text = framed(
        declarations,
        concat!(
            "    I(a, b) <+ V(a, b) / r\n",
            "      + white_noise(4.0 * $temperature / r, \"thermal\")\n",
            "      + k * flicker_noise(kf, ef, \"flicker\");\n",
            "    if (V(a, b) > 0.5) I(a, b) <+ white_noise(r);\n",
        ),
    );
    let (out, analyzed, lowered) = lower("m.va", &noisy_text);
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    let (plain_out, plain_analyzed, plain) = lower("m.va", &plain_text);
    assert!(!plain.has_errors(), "{}", plain.render(&plain_out));
    let module = last_module(&analyzed);
    let sources = lowered.noise_sources();
    assert_eq!(sources.len(), 3);
    for (source, (function, name)) in sources.iter().zip([
        (NoiseFunction::White, Some("thermal")),
        (NoiseFunction::Flicker, Some("flicker")),
        (NoiseFunction::White, None),
    ]) {
        assert_eq!((source.function, source.name.as_deref()), (function, name));
        assert_eq!(source.branch, between(module, "a", "b"));
        assert!(
            out.source_map().snippet(source.span).is_some(),
            "the call is written in the model"
        );
    }
    assert_eq!(sources[0].exponent, None);
    assert_eq!(sources[2].exponent, None);
    let exponent = sources[1]
        .exponent
        .expect("the exponent of a flicker source");
    let inputs = |volts: f64| {
        let mut inputs = Inputs::new();
        inputs.set(Input::Temperature, 300.15);
        inputs.set(potential(between(module, "a", "b")), volts);
        for (name, value) in [("r", 2.0), ("kf", 1e-12), ("ef", 1.3), ("k", 2.0)] {
            inputs.set(parameter(module, name), value);
        }
        inputs
    };
    // The argument of a white source is its power; of a flicker source,
    // its power times the square of its factor; and its exponent is a node
    // of its own. The density follows from them.
    let evaluated = lowered.evaluate(&inputs(0.25));
    close(evaluated.value(sources[0].argument), 4.0 * 300.15 / 2.0);
    close(evaluated.value(sources[1].argument), 4.0 * 1e-12);
    close(evaluated.value(exponent), 1.3);
    for freq in [1.0, 10.0, 1.0e4] {
        close(
            evaluated.noise_density(&lowered, 0, freq),
            4.0 * 300.15 / 2.0,
        );
        close(
            evaluated.noise_density(&lowered, 1, freq),
            4.0 * 1e-12 * freq.powf(-1.3),
        );
        close(evaluated.noise_density(&lowered, 2, freq), 0.0);
    }
    assert_eq!(evaluated.noise_density(&lowered, 3, 1.0), None);
    // The source under the if contributes where the arm runs: its argument
    // is a selection over zero, and the arm runs above half a volt.
    let (_, then, otherwise) = selection(&lowered, sources[2].argument);
    close(evaluated.value(then), 2.0);
    assert!(matches!(kind(&lowered, otherwise), NodeKind::Const(0.0)));
    let evaluated = lowered.evaluate(&inputs(1.0));
    close(evaluated.value(sources[2].argument), 2.0);
    close(evaluated.noise_density(&lowered, 2, 1.0), 2.0);
    // The contribution and the stamp are those of the model without the
    // noise: the same entries and residuals, with the same values.
    let options = ad::Options::default();
    let (module, plain_module) = (last_module(&analyzed), last_module(&plain_analyzed));
    let (noisy, plain) = (
        lowered.differentiate(module, &options),
        plain.differentiate(plain_module, &options),
    );
    let (noisy_dag, plain_dag) = (noisy.lowered(), plain.lowered());
    let (noisy, plain) = (noisy.jacobian(), plain.jacobian());
    assert!(!noisy.has_errors() && !plain.has_errors());
    let shape = |jacobian: &ad::Jacobian| {
        jacobian
            .entries()
            .iter()
            .map(|entry| (entry.row, entry.col))
            .collect::<Vec<_>>()
    };
    assert_eq!(shape(noisy), shape(plain));
    for volts in [-1.0, 0.25, 1.0] {
        let inputs = inputs(volts);
        let noisy_evaluated = noisy_dag.evaluate(&inputs);
        let plain_evaluated = plain_dag.evaluate(&inputs);
        let both = |noisy: Option<NodeId>, plain: Option<NodeId>| {
            if let Some(plain) = plain {
                close(
                    noisy.and_then(|node| noisy_evaluated.value(node)),
                    plain_evaluated.value(plain).unwrap_or(f64::NAN),
                );
            } else {
                assert_eq!(noisy, None, "the same absent part");
            }
        };
        for (entry, plain_entry) in noisy.entries().iter().zip(plain.entries()) {
            both(entry.static_part, plain_entry.static_part);
            both(entry.charge, plain_entry.charge);
        }
        for (node, residual) in noisy.residuals() {
            let plain_residual = plain.residual(node).expect("the same residual");
            both(residual.static_part, plain_residual.static_part);
            both(residual.charge, plain_residual.charge);
        }
    }
}

#[test]
fn a_noise_source_takes_the_flow_of_a_branch_and_factors_that_hold_no_ddt() {
    // Built without the stages before the lowering: a white source with its
    // power alone is a source whose argument is that power, and nothing of
    // it reaches the contribution or the inputs of the DAG.
    let lowered = ad::lower(
        &hand_made(vec![contributes_noise(the_parameter())]),
        &ad::Options::default(),
    );
    assert!(!lowered.has_errors());
    let [source] = lowered.noise_sources() else {
        panic!("one noise source")
    };
    assert_eq!(source.branch, BranchId(0));
    assert_eq!(source.exponent, None);
    assert_eq!(
        reachable(&lowered, source.argument)
            .into_iter()
            .filter(|&node| matches!(kind(&lowered, node), NodeKind::Input(_)))
            .collect::<Vec<_>>(),
        vec![source.argument],
        "the argument is the parameter alone"
    );
    assert!(
        lowered
            .contributions()
            .all(|(_, contribution)| contribution.static_part.is_none()
                && contribution.charge.is_none()),
        "a contribution of noise alone adds nothing to the branch"
    );

    // A source contributed to a potential is reported where the call stands,
    // and left out.
    let mut source = sema::NoiseSource {
        function: NoiseFunction::White,
        name: None,
        power: Some(the_parameter()),
        exponent: None,
        table: Vec::new(),
        factor: None,
        span: at_origin(),
    };
    source.span = Span::new(BytePos(3), BytePos(9));
    let across = Stmt {
        kind: StmtKind::Contribution {
            target: Probe {
                side: Side::Potential,
                ..current()
            },
            value: None,
            noise: vec![source],
        },
        span: at_origin(),
    };
    let lowered = ad::lower(&hand_made(vec![across]), &ad::Options::default());
    assert!(lowered.noise_sources().is_empty());
    let [diagnostic] = lowered.diagnostics().iter().collect::<Vec<_>>()[..] else {
        panic!("one diagnostic")
    };
    assert_eq!(diagnostic.kind, Kind::Unsupported);
    assert_eq!(diagnostic.span, Some(Span::new(BytePos(3), BytePos(9))));
    assert!(
        diagnostic
            .message
            .starts_with("a noise source is contributed to the flow of a branch"),
        "{}",
        diagnostic.message
    );

    // A factor that holds `ddt` is reported and leaves no source.
    let source = sema::NoiseSource {
        function: NoiseFunction::Flicker,
        name: Some("flicker".to_owned()),
        power: Some(the_parameter()),
        exponent: Some(real(1.0)),
        table: Vec::new(),
        factor: Some(ddt(vec![voltage()])),
        span: at_origin(),
    };
    let statement = Stmt {
        kind: StmtKind::Contribution {
            target: current(),
            value: None,
            noise: vec![source],
        },
        span: at_origin(),
    };
    let lowered = ad::lower(&hand_made(vec![statement]), &ad::Options::default());
    assert!(lowered.noise_sources().is_empty());
    let [diagnostic] = lowered.diagnostics().iter().collect::<Vec<_>>()[..] else {
        panic!("one diagnostic")
    };
    assert!(
        diagnostic
            .message
            .starts_with("an expression that holds `ddt` is a factor of a noise source"),
        "{}",
        diagnostic.message
    );
}

/// The closed forms of the two tables of the fixture below, as Accellera
/// Verilog-AMS LRM 4.6.4.3 and 4.6.4.4 give them, over the points `(1.0,
/// 1e-20), (10.0, 1e-21), (100.0, 1e-22)` sorted by frequency.
fn table_powers(freq: f64) -> (f64, f64) {
    let points = [(1.0f64, 1e-20f64), (10.0, 1e-21), (100.0, 1e-22)];
    // Below the lowest frequency and above the highest, the power of the end.
    if freq <= 1.0 {
        return (1e-20, 1e-20);
    }
    if freq >= 100.0 {
        return (1e-22, 1e-22);
    }
    let (f1, p1, f2, p2) = if freq < 10.0 {
        (points[0].0, points[0].1, points[1].0, points[1].1)
    } else {
        (points[1].0, points[1].1, points[2].0, points[2].1)
    };
    // The share of the way from one neighbour to the other: in the
    // frequency for one table, in its base-10 logarithm for the other.
    let t = (freq - f1) / (f2 - f1);
    let tl = (freq.log10() - f1.log10()) / (f2.log10() - f1.log10());
    (
        p1 + (p2 - p1) * t,
        10f64.powf(p1.log10() + (p2.log10() - p1.log10()) * tl),
    )
}

#[test]
fn noise_table_sources_lower_to_the_square_of_their_factor_over_their_table() {
    // The pairs of the first table are written out of order: the semantic
    // stage sorts them, and the lowering keeps the sorted table. A factor
    // before and one after the call scale a source by their product's
    // square; a source under an `if` contributes where the arm runs.
    let declarations = concat!("  parameter real r = 2.0;\n", "  parameter real k = 3.0;\n",);
    let text = framed(
        declarations,
        concat!(
            "    I(a, b) <+ V(a, b) / r\n",
            "      + noise_table('{10, 1e-21, 1.0, 1e-20, 100.0, 1e-22}, \"linear\")\n",
            "      + k * noise_table_log('{1.0, 1e-20, 10.0, 1e-21, 100, 1e-22}) * 2.0;\n",
            "    if (V(a, b) > 0.5) I(a, b) <+ k * noise_table('{1.0, 1e-20, 10.0, 1e-21, 100.0, 1e-22});\n",
        ),
    );
    let (out, analyzed, lowered) = lower("tables.va", &text);
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    let module = last_module(&analyzed);
    let branch = between(module, "a", "b");
    let sources = lowered.noise_sources();
    assert_eq!(sources.len(), 3);
    let point = |frequency, power| NoisePoint { frequency, power };
    let sorted = [point(1.0, 1e-20), point(10.0, 1e-21), point(100.0, 1e-22)];
    for (source, (function, name)) in sources.iter().zip([
        (NoiseFunction::Table, Some("linear")),
        (NoiseFunction::TableLog, None),
        (NoiseFunction::Table, None),
    ]) {
        assert_eq!(
            (source.function, source.name.as_deref(), source.branch),
            (function, name, branch)
        );
        assert_eq!(source.table, sorted);
        assert_eq!(source.exponent, None);
        assert!(
            out.source_map().snippet(source.span).is_some(),
            "the call is written in the model"
        );
    }
    // Without a factor the argument is the constant one, and nothing of
    // the source reaches the inputs of the DAG.
    assert_eq!(kind(&lowered, sources[0].argument), &NodeKind::Const(1.0));
    let inputs = |volts: f64| {
        let mut inputs = Inputs::new();
        inputs.set(potential(branch), volts);
        inputs.set(parameter(module, "r"), 2.0);
        inputs.set(parameter(module, "k"), 3.0);
        inputs
    };
    // The argument of a source with factors is their product's square,
    // under the conditions that lead to it.
    let evaluated = lowered.evaluate(&inputs(0.25));
    close(evaluated.value(sources[1].argument), 36.0);
    let (_, then, otherwise) = selection(&lowered, sources[2].argument);
    assert!(matches!(kind(&lowered, otherwise), NodeKind::Const(0.0)));
    // The arm does not run at a quarter of a volt.
    close(evaluated.value(sources[2].argument), 0.0);
    // The density is the table at the frequency times the argument: at the
    // points of the table, between them, below the lowest and above the
    // highest.
    let frequencies = [0.1, 1.0, 10f64.sqrt(), 10.0, 50.0, 100.0, 1.0e4];
    for freq in frequencies {
        let (linear, logarithmic) = table_powers(freq);
        close(evaluated.noise_density(&lowered, 0, freq), linear);
        close(
            evaluated.noise_density(&lowered, 1, freq),
            36.0 * logarithmic,
        );
        close(evaluated.noise_density(&lowered, 2, freq), 0.0);
    }
    for (freq, power) in [(1.0, 1e-20), (10.0, 1e-21), (100.0, 1e-22)] {
        close(evaluated.noise_density(&lowered, 0, freq), power);
        close(evaluated.noise_density(&lowered, 1, freq), 36.0 * power);
    }
    // Where the arm runs, the argument is the square of the factor.
    let evaluated = lowered.evaluate(&inputs(1.0));
    close(evaluated.value(then), 9.0);
    close(evaluated.value(sources[2].argument), 9.0);
    for freq in frequencies {
        let (linear, _) = table_powers(freq);
        close(evaluated.noise_density(&lowered, 2, freq), 9.0 * linear);
    }
    assert_eq!(evaluated.noise_density(&lowered, 3, 1.0), None);

    // The interpolation on its own: the power written at a point of the
    // table, exactly; the ends held outside; a frequency that is no number
    // gives none; a table of one pair is one power; and no pair gives none.
    let table = [point(1.0, 1e-20), point(10.0, 1e-21), point(100.0, 1e-22)];
    for (freq, power) in [(1.0, 1e-20), (10.0, 1e-21), (100.0, 1e-22)] {
        for logarithmic in [false, true] {
            assert_eq!(
                ad::noise_table_density(&table, freq, logarithmic),
                Some(power)
            );
        }
    }
    assert_eq!(ad::noise_table_density(&table, 1e-3, false), Some(1e-20));
    assert_eq!(ad::noise_table_density(&table, 1e9, true), Some(1e-22));
    // A decade per point: the logarithmic table gives the mean power of
    // its neighbours at the geometric mean of their frequencies, and the
    // linear one the mean power at the arithmetic mean.
    let geometric = 10f64.sqrt();
    assert!(matches!(
        ad::noise_table_density(&table, geometric, true),
        Some(power) if (power - 10f64.powf(-20.5)).abs() < 1e-4 * power
    ));
    assert_eq!(
        ad::noise_table_density(&table, 5.5, false),
        Some(1e-20 + (1e-21 - 1e-20) * 0.5)
    );
    // A frequency that is no number gives none; zero is below the lowest
    // frequency of this table, so the logarithm is never taken of it.
    assert!(ad::noise_table_density(&table, f64::NAN, false)
        .unwrap()
        .is_nan());
    assert_eq!(ad::noise_table_density(&table, 0.0, true), Some(1e-20));
    assert_eq!(
        ad::noise_table_density(&[point(1.0, 1e-20)], 1e9, false),
        Some(1e-20)
    );
    assert_eq!(ad::noise_table_density(&[], 1.0, false), None);
}

#[test]
fn a_table_source_built_by_hand_is_lowered_without_a_panic() {
    // A table function whose table is empty, which no source of an accepted
    // module holds, gives no density rather than a panic.
    let source = sema::NoiseSource {
        function: NoiseFunction::TableLog,
        name: None,
        power: None,
        exponent: None,
        table: Vec::new(),
        factor: Some(the_parameter()),
        span: at_origin(),
    };
    let statement = Stmt {
        kind: StmtKind::Contribution {
            target: current(),
            value: None,
            noise: vec![source],
        },
        span: at_origin(),
    };
    let lowered = ad::lower(&hand_made(vec![statement]), &ad::Options::default());
    assert!(!lowered.has_errors());
    let [source] = lowered.noise_sources() else {
        panic!("one noise source")
    };
    assert!(source.table.is_empty());
    let mut inputs = Inputs::new();
    inputs.set(Input::Param(sema::ParamId(0)), 1.0);
    let evaluated = lowered.evaluate(&inputs);
    close(evaluated.value(source.argument), 1.0);
    assert_eq!(evaluated.noise_density(&lowered, 0, 1.0), None);
}

#[test]
fn a_term_subtracted_after_a_noise_function_keeps_its_sign() {
    let declarations = "  parameter real g = 2.0;\n";
    for (noisy, plain) in [
        ("white_noise(1.0e-20) - g * V(a, b)", "-(g * V(a, b))"),
        (
            "white_noise(1.0e-20) - g * V(a, b) - 1.0",
            "-(g * V(a, b)) - 1.0",
        ),
        (
            "white_noise(1.0e-20) + 2.0 * white_noise(1.0e-20) - 3 + V(a, b)",
            "-3 + V(a, b)",
        ),
        (
            "g * V(a, b) + (white_noise(1.0e-20) - V(a, b))",
            "g * V(a, b) + -V(a, b)",
        ),
    ] {
        let lowered_residuals = |value: &str| {
            let text = framed(declarations, &format!("    I(a, b) <+ {value};\n"));
            let (_, analyzed, differentiated) = differentiate("m.va", &text);
            let module = last_module(&analyzed);
            let mut inputs = Inputs::new();
            inputs.set(potential(between(module, "a", "b")), 2.0);
            inputs.set(parameter(module, "g"), 2.0);
            residuals(
                differentiated.jacobian(),
                &differentiated.lowered().evaluate(&inputs),
                &[circuit_node(module, "a"), circuit_node(module, "b")],
            )
        };
        assert_eq!(
            lowered_residuals(noisy),
            lowered_residuals(plain),
            "{noisy}"
        );
    }
}

const SMOOTH_ABS: &str = include_str!("fixtures/analog/smooth_abs.va");
const HORNER: &str = include_str!("fixtures/analog/horner.va");
const SOFT_STEP: &str = include_str!("fixtures/analog/soft_step.va");
const FOR_SERIES: &str = include_str!("fixtures/analog/for_series.va");
const REPEAT_SERIES: &str = include_str!("fixtures/analog/repeat_series.va");
const WHILE_SERIES: &str = include_str!("fixtures/analog/while_series.va");

/// A fixture over `v = V(p, n)`: the current it contributes, and the slope
/// of that current, as closed forms the test computes on its own, and the
/// biases to check them at, on both sides of every condition the model
/// holds.
struct Law {
    name: &'static str,
    text: &'static str,
    current: fn(f64) -> f64,
    slope: fn(f64) -> f64,
    biases: &'static [f64],
}

/// The conductance of every fixture, `g` at its default.
const FIXTURE_G: f64 = 1e-3;

/// `smooth_abs.va`: the parabola meets the lines at `-a` and `a`.
fn smooth_abs_current(v: f64) -> f64 {
    let a = 0.2;
    FIXTURE_G
        * if v > a {
            2.0 * v
        } else if v < -a {
            -2.0 * v
        } else {
            (v * v + a * a) / (2.0 * a) + v * v / a
        }
}

fn smooth_abs_slope(v: f64) -> f64 {
    let a = 0.2;
    FIXTURE_G
        * if v > a {
            2.0
        } else if v < -a {
            -2.0
        } else {
            3.0 * v / a
        }
}

/// `horner.va`: the cubic, plus the accumulated magnitude times the voltage.
fn horner_current(v: f64) -> f64 {
    let (c0, c1, c2, c3, k) = (0.5, 1.0, 0.25, 0.125, 0.5);
    FIXTURE_G * (c0 + c1 * v + c2 * v * v + c3 * v * v * v) + k * v * v.abs()
}

fn horner_slope(v: f64) -> f64 {
    let (c1, c2, c3, k) = (1.0, 0.25, 0.125, 0.5);
    FIXTURE_G * (c1 + 2.0 * c2 * v + 3.0 * c3 * v * v) + 2.0 * k * v.abs()
}

fn softplus(x: f64) -> f64 {
    (1.0 + x.exp()).ln()
}

fn sigmoid(x: f64) -> f64 {
    1.0 / (1.0 + (-x).exp())
}

/// `soft_step.va`: the step, from the two softplus terms, and its slope,
/// from the two sigmoids.
fn soft_step_current(v: f64) -> f64 {
    let step = |x: f64| softplus(x + 0.5) - softplus(-x + 0.5);
    FIXTURE_G * (step(v) + 0.5 * step(2.0 * v))
}

fn soft_step_slope(v: f64) -> f64 {
    let slope = |x: f64| sigmoid(x + 0.5) + sigmoid(-x + 0.5);
    FIXTURE_G * (slope(v) + slope(2.0 * v))
}

/// `for_series.va`: the first five terms of `-ln(1 - v) / v`.
fn for_series_current(v: f64) -> f64 {
    FIXTURE_G * (0..5).map(|i| v.powi(i) / (i + 1) as f64).sum::<f64>()
}

fn for_series_slope(v: f64) -> f64 {
    FIXTURE_G
        * (1..5)
            .map(|i| i as f64 * v.powi(i - 1) / (i + 1) as f64)
            .sum::<f64>()
}

/// `repeat_series.va`: the first four terms of the geometric series in
/// `v / 2`, less two.
fn repeat_series_current(v: f64) -> f64 {
    FIXTURE_G * ((0..4).map(|i| (v / 2.0).powi(i)).sum::<f64>() - 2.0)
}

fn repeat_series_slope(v: f64) -> f64 {
    FIXTURE_G
        * (1..4)
            .map(|i| i as f64 * (v / 2.0).powi(i - 1) / 2.0)
            .sum::<f64>()
}

/// `while_series.va`: the first six terms of `ln(1 + v)`.
fn while_series_current(v: f64) -> f64 {
    FIXTURE_G * (0..6).map(|i| (-v).powi(i) / (i + 1) as f64).sum::<f64>()
}

fn while_series_slope(v: f64) -> f64 {
    FIXTURE_G
        * (1..6)
            .map(|i| -(-v).powi(i - 1) * i as f64 / (i + 1) as f64)
            .sum::<f64>()
}

/// The fixtures with analog functions and loops, with the defaults of their
/// parameters, and the biases to check them at: on both sides of every
/// condition the model holds, and away from the kinks, where no finite
/// difference of the current agrees with the slope.
fn laws() -> Vec<Law> {
    vec![
        Law {
            name: "smooth_abs.va",
            text: SMOOTH_ABS,
            current: smooth_abs_current,
            slope: smooth_abs_slope,
            biases: &[-0.6, -0.1, 0.05, 0.5],
        },
        Law {
            name: "horner.va",
            text: HORNER,
            current: horner_current,
            slope: horner_slope,
            biases: &[-0.7, -0.3, 0.25, 0.8],
        },
        Law {
            name: "soft_step.va",
            text: SOFT_STEP,
            current: soft_step_current,
            slope: soft_step_slope,
            biases: &[-1.5, -0.4, 0.6, 2.0],
        },
        Law {
            name: "for_series.va",
            text: FOR_SERIES,
            current: for_series_current,
            slope: for_series_slope,
            biases: &[-0.7, -0.3, 0.1, 0.8],
        },
        Law {
            name: "repeat_series.va",
            text: REPEAT_SERIES,
            current: repeat_series_current,
            slope: repeat_series_slope,
            biases: &[-0.7, -0.3, 0.1, 0.8],
        },
        Law {
            name: "while_series.va",
            text: WHILE_SERIES,
            current: while_series_current,
            slope: while_series_slope,
            biases: &[-0.7, -0.3, 0.1, 0.8],
        },
    ]
}

/// The inputs of a fixture over `v = V(p, n)` at the voltage `v`, with the
/// defaults of its parameters.
fn fixture_inputs(module: &Module, v: f64) -> Inputs {
    let mut inputs = Inputs::new();
    inputs.set(Input::Temperature, TEMPERATURE);
    inputs.set(potential(between(module, "p", "n")), v);
    for (index, param) in module.params.iter().enumerate() {
        let value = param.value.unwrap_or_else(|| panic!("{}", param.name.name));
        inputs.set(
            Input::Param(ParamId(index)),
            match value {
                Number::Int(value) => value as f64,
                Number::WideBased(value) => f64::from(value as i32),
                Number::Real(value) => value,
            },
        );
    }
    inputs
}

#[test]
fn the_function_and_loop_fixtures_give_the_current_and_the_slope_of_their_closed_forms() {
    for law in laws() {
        let (out, analyzed, differentiated) = differentiate(law.name, law.text);
        let (lowered, jacobian) = (differentiated.lowered(), differentiated.jacobian());
        assert!(
            !jacobian.has_errors(),
            "{}: {}",
            law.name,
            jacobian.render(&out)
        );
        let module = last_module(&analyzed);
        assert_eq!(lowered.contributions().count(), 1, "{}", law.name);
        assert!(lowered.noise_sources().is_empty(), "{}", law.name);
        let (p, n) = (circuit_node(module, "p"), circuit_node(module, "n"));
        // The tolerances: every value within 1e-12 of its closed form,
        // relative to the closed form.
        for v in law.biases {
            let evaluated = lowered.evaluate(&fixture_inputs(module, *v));
            let what = format!("{} at v = {v}", law.name);
            let residual = residuals(jacobian, &evaluated, &[p, n]);
            near(
                Some(residual[0].0),
                (law.current)(*v),
                &format!("{what}: the current leaving p"),
            );
            near(Some(residual[0].1), 0.0, &format!("{what}: no charge"));
            near(
                Some(-residual[1].0),
                (law.current)(*v),
                &format!("{what}: the current entering n"),
            );
            let stamp = dense(jacobian, &evaluated, &[p, n]);
            for (row, sign) in [(0, 1.0), (1, -1.0)] {
                for (col, col_sign) in [(0, 1.0), (1, -1.0)] {
                    near(
                        Some(stamp[row][col].0),
                        sign * col_sign * (law.slope)(*v),
                        &format!("{what}: the slope of entry ({row}, {col})"),
                    );
                    near(
                        Some(stamp[row][col].1),
                        0.0,
                        &format!("{what}: no capacitance"),
                    );
                }
            }
        }
    }
}

#[test]
fn a_model_with_a_function_and_the_same_model_written_out_give_the_same_stamp() {
    let written_out = concat!(
        "`include \"disciplines.vams\"\n",
        "module soft_step(p, n);\n",
        "  inout p, n;\n",
        "  electrical p, n;\n",
        "  parameter real g = 1m from (0:inf);\n",
        "  real v;\n",
        "  analog begin\n",
        "    v = V(p, n);\n",
        "    I(p, n) <+ g * ((ln(1.0 + exp(v + 0.5)) - ln(1.0 + exp(-v + 0.5)))\n",
        "                 + 0.5 * (ln(1.0 + exp(2.0 * v + 0.5)) - ln(1.0 + exp(-2.0 * v + 0.5))));\n",
        "  end\n",
        "endmodule\n",
    );
    let (out, analyzed, with_calls) = differentiate("soft_step.va", SOFT_STEP);
    let (_, _, by_hand) = differentiate("written_out.va", written_out);
    let module = last_module(&analyzed);
    let (p, n) = (circuit_node(module, "p"), circuit_node(module, "n"));
    let nodes = [p, n];
    // The tolerance: every residual and every entry of the stamp within
    // 1e-12 relative of the other model's, or 1e-15 absolute near zero.
    let (relative, absolute) = (1e-12, 1e-15);
    for v in [-1.5, -0.4, 0.6, 2.0] {
        let inputs = fixture_inputs(module, v);
        let (a, b) = (
            with_calls.lowered().evaluate(&inputs),
            by_hand.lowered().evaluate(&inputs),
        );
        let (residuals_a, residuals_b) = (
            residuals(with_calls.jacobian(), &a, &nodes),
            residuals(by_hand.jacobian(), &b, &nodes),
        );
        let (stamp_a, stamp_b) = (
            dense(with_calls.jacobian(), &a, &nodes),
            dense(by_hand.jacobian(), &b, &nodes),
        );
        for row in 0..2 {
            for part in 0..2 {
                let pick = |value: (f64, f64)| [value.0, value.1][part];
                let (x, y) = (pick(residuals_a[row]), pick(residuals_b[row]));
                assert!(
                    (x - y).abs() <= relative * x.abs().max(y.abs()).max(absolute / relative),
                    "at v = {v}: the residual {part} of node {row}: {x:e} is not {y:e}"
                );
            }
            for col in 0..2 {
                for part in 0..2 {
                    let pick = |value: (f64, f64)| [value.0, value.1][part];
                    let (x, y) = (pick(stamp_a[row][col]), pick(stamp_b[row][col]));
                    assert!(
                        (x - y).abs() <= relative * x.abs().max(y.abs()).max(absolute / relative),
                        "at v = {v}: the stamp ({row}, {col}) part {part}: {x:e} is not {y:e}"
                    );
                }
            }
        }
    }
    assert!(
        !with_calls.jacobian().has_errors(),
        "{}",
        with_calls.jacobian().render(&out)
    );
}

#[test]
fn a_call_that_is_read_under_a_condition_keeps_every_arm_of_the_chain() {
    // Calls in the conditions of `else if` arms (two of them, with arms
    // without a call between and after), and in an alternative of `? :`.
    let text = concat!(
        "`include \"disciplines.vams\"\n",
        "module m(p, n);\n",
        "  inout p, n;\n",
        "  electrical p, n;\n",
        "  parameter real g = 1m from (0:inf);\n",
        "  real v, y;\n",
        "  analog function real f;\n",
        "    input u;\n",
        "    real u;\n",
        "    begin f = u - 0.5; end\n",
        "  endfunction\n",
        "  analog begin\n",
        "    v = V(p, n);\n",
        "    if (v > 3.0) y = v;\n",
        "    else if (f(v) > 1.0) y = 2.0 * v;\n",
        "    else if (v > 1.0) y = 3.0 * v;\n",
        "    else if (f(v) > 0.0) y = 4.0 * v;\n",
        "    else if (v > 0.0) y = 5.0 * v;\n",
        "    else y = 6.0 * v;\n",
        "    y = y + (v > 2.0 ? v * v : f(v * v));\n",
        "    I(p, n) <+ g * y;\n",
        "  end\n",
        "endmodule\n",
    );
    let (out, analyzed, differentiated) = differentiate("chain.va", text);
    let (lowered, jacobian) = (differentiated.lowered(), differentiated.jacobian());
    assert!(!jacobian.has_errors(), "{}", jacobian.render(&out));
    let module = last_module(&analyzed);
    let (p, n) = (circuit_node(module, "p"), circuit_node(module, "n"));
    // One bias for each arm of the chain, in the order of the arms.
    for (v, factor) in [
        (3.5_f64, 1.0),
        (2.5, 2.0),
        (1.25, 3.0),
        (0.75, 4.0),
        (0.25, 5.0),
        (-0.5, 6.0),
    ] {
        let (chosen, chosen_slope) = if v > 2.0 {
            (v * v, 2.0 * v)
        } else {
            (v * v - 0.5, 2.0 * v)
        };
        let evaluated = lowered.evaluate(&fixture_inputs(module, v));
        let residual = residuals(jacobian, &evaluated, &[p, n]);
        let stamp = dense(jacobian, &evaluated, &[p, n]);
        near(
            Some(residual[0].0),
            1e-3 * (factor * v + chosen),
            &format!("at v = {v}: the current"),
        );
        near(
            Some(stamp[0][0].0),
            1e-3 * (factor + chosen_slope),
            &format!("at v = {v}: the slope"),
        );
    }
}

#[test]
fn nested_loops_over_a_call_are_unrolled_as_the_module_is_compiled() {
    let text = concat!(
        "`include \"disciplines.vams\"\n",
        "module m(p, n);\n",
        "  inout p, n;\n",
        "  electrical p, n;\n",
        "  parameter real g = 1m from (0:inf);\n",
        "  integer i, j;\n",
        "  real v, s, t;\n",
        "  analog function real sq;\n",
        "    input x;\n",
        "    real x;\n",
        "    begin sq = x * x; end\n",
        "  endfunction\n",
        "  analog begin\n",
        "    v = V(p, n);\n",
        "    s = 0.0;\n",
        "    for (i = 0; i < 3; i = i + 1) begin\n",
        "      t = 0.0;\n",
        "      for (j = 0; j < 2; j = j + 1) t = t + sq(v + i + j);\n",
        "      s = s + t;\n",
        "    end\n",
        "    for (i = 0; i < 20; i = i + 1) for (j = 0; j < 20; j = j + 1) s = s + 1.0;\n",
        "    repeat (0) s = s + 100.0;\n",
        "    I(p, n) <+ g * s;\n",
        "  end\n",
        "endmodule\n",
    )
    .to_owned();
    let (out, analyzed, differentiated) = differentiate("nested.va", &text);
    let (lowered, jacobian) = (differentiated.lowered(), differentiated.jacobian());
    assert!(!jacobian.has_errors(), "{}", jacobian.render(&out));
    let module = last_module(&analyzed);
    let (p, n) = (circuit_node(module, "p"), circuit_node(module, "n"));
    let (g, expected) = (1e-3, 400.0);
    for v in [-0.9, 0.2, 1.5] {
        let current: f64 = g
            * ((0..3)
                .flat_map(|i| (0..2).map(move |j| (v + i as f64 + j as f64).powi(2)))
                .sum::<f64>()
                + expected);
        let slope = g
            * (0..3)
                .flat_map(|i| (0..2).map(move |j| 2.0 * (v + i as f64 + j as f64)))
                .sum::<f64>();
        let evaluated = lowered.evaluate(&fixture_inputs(module, v));
        let residual = residuals(jacobian, &evaluated, &[p, n]);
        let stamp = dense(jacobian, &evaluated, &[p, n]);
        near(
            Some(residual[0].0),
            current,
            &format!("at v = {v}: the current"),
        );
        near(
            Some(stamp[0][0].0),
            slope,
            &format!("at v = {v}: the slope"),
        );
    }
}

#[test]
fn a_loop_that_cannot_be_unrolled_or_run_at_setup_is_reported_where_it_stands() {
    for (body, needle, message) in [
        (
            "repeat (twice(V(a, b))) x = x + 1.0;\n",
            "repeat",
            "the `repeat` loop depends on the bias, through a branch signal, so it can neither be unrolled when the module is compiled nor run when an instance is set up",
        ),
        (
            "repeat (twice($simparam(\"trips\", 2))) x = x + 1.0;\n",
            "repeat",
            "the `repeat` loop depends on the simulation parameter `trips`, so it can neither be unrolled when the module is compiled nor run when an instance is set up",
        ),
        (
            "repeat ($mfactor) x = x + 1.0;\n",
            "repeat",
            "the `repeat` loop depends on the instance multiplier `$mfactor`, so it can neither be unrolled when the module is compiled nor run when an instance is set up",
        ),
        (
            "repeat ($vt(V(a,b)) > 0) x = x + 1.0;\n",
            "repeat",
            "the `repeat` loop depends on the bias, through a branch signal, so it can neither be unrolled when the module is compiled nor run when an instance is set up",
        ),
        (
            "while (V(a, b) > x) x = x + 1.0;\n",
            "while",
            "the `while` loop depends on the bias, through a branch signal, so it can neither be unrolled when the module is compiled nor run when an instance is set up",
        ),
        (
            "repeat (r + V(a, b)) x = x + 1.0;\n",
            "repeat",
            "the `repeat` loop depends on the bias, through a branch signal, so it can neither be unrolled when the module is compiled nor run when an instance is set up",
        ),
        (
            "repeat (r) x = x + V(a, b);\n",
            "repeat",
            "the `repeat` loop depends on the bias, through a branch signal, so it can neither be unrolled when the module is compiled nor run when an instance is set up",
        ),
        (
            "x = V(a, b); repeat (r) x = x + 1.0;\n",
            "repeat",
            "the `repeat` loop depends on the bias, through a branch signal, so it can neither be unrolled when the module is compiled nor run when an instance is set up",
        ),
        (
            "repeat (r) begin x = x + 1.0; repeat (r) x = x + V(a, b); end\n",
            "repeat",
            "the `repeat` loop depends on the bias, through a branch signal, so it can neither be unrolled when the module is compiled nor run when an instance is set up",
        ),
        // The store of a nested loop keeps no charge either.
        (
            "y = ddt(V(a, b)); x = 0.0; repeat (r) repeat (r) x = y;\n",
            "repeat (r) repeat",
            "the `repeat` loop depends on the bias, through `ddt`, so it can neither be unrolled when the module is compiled nor run when an instance is set up",
        ),
        // Run at setup, these could fail an instance that never reaches them.
        (
            "if (r > 0.0 && V(a, b) > 0.0) repeat (r) x = 1 % (r > 2.0);\n",
            "repeat",
            "the `repeat` loop stands under a condition that depends on the bias, through a branch signal, so it cannot run when an instance is set up",
        ),
        (
            "repeat (r) if (V(a, b) > 0.0) repeat (r) x = x + 1.0;\n",
            "repeat",
            "the `repeat` loop depends on the bias, through a branch signal, so it can neither be unrolled when the module is compiled nor run when an instance is set up",
        ),
        (
            "for (i = 0; i < 2000; i = i + 1) x = x + 1.0;\n",
            "for",
            "the `for` loop would exceed the module limit of 1024 unrolled iterations. This and later iterations are skipped",
        ),
        (
            "repeat (1024) x = 1; while (1) x = 2; repeat (2) x = 3;\n",
            "while",
            "the `while` loop would exceed the module limit of 1024 unrolled iterations. This and later iterations are skipped",
        ),
        (
            "while (1) x = x + 1.0;\n",
            "while",
            "the `while` loop would exceed the module limit of 1024 unrolled iterations. This and later iterations are skipped",
        ),
        (
            "for (i = 0; i < 40; i = i + 1) for (j = 0; j < 40; j = j + 1) x = x + 1.0;\n",
            "for (j",
            "the `for` loop would exceed the module limit of 1024 unrolled iterations. This and later iterations are skipped",
        ),
        (
            "repeat (r) $strobe(\"turn\");\n",
            "repeat",
            "the `repeat` loop runs when an instance is set up, and a system task in it is not supported",
        ),
        (
            "repeat (r) begin x = $limit(V(a, b), \"fetlim\", 0.5); x = 2.0; end\n",
            "repeat",
            "the `repeat` loop depends on the bias, through a branch signal, so it can neither be unrolled when the module is compiled nor run when an instance is set up",
        ),
        (
            "repeat (r) begin x = V(a, b); x = 2.0; end\n",
            "repeat",
            "the `repeat` loop depends on the bias, through a branch signal, so it can neither be unrolled when the module is compiled nor run when an instance is set up",
        ),
        (
            "y = ddt(V(a, b));\nrepeat (r) begin x = y; x = 2.0; end\n",
            "repeat",
            "the `repeat` loop depends on the bias, through `ddt`, so it can neither be unrolled when the module is compiled nor run when an instance is set up",
        ),
    ] {
        let text = framed(
            "  parameter real r = 1.0;\n  real x, y;\n  integer i, j;\n  analog function real twice; input u; real u; begin twice = 2*u; end endfunction\n",
            &format!("    {body}"),
        );
        let (out, analyzed, lowered) = lower_any("m.va", &text, &ad::Options::default());
        assert!(!analyzed.has_errors(), "{body}: {}", analyzed.render(&out));
        let diagnostic = only_diagnostic(&out, &lowered, "m.va", &text, needle);
        assert_eq!(diagnostic.message, message, "{body}");
    }
}

/// The loop could fail where the task never runs, in DC for a step bound.
#[test]
fn a_loop_run_at_setup_for_a_system_task_alone_is_reported() {
    for task in ["$bound_step(trips(r));", "$strobe(\"%g\", trips(r));"] {
        let text = framed(
            "  parameter real r = 2.0;\n  analog function real trips; input u; real u; begin trips = 1.0; repeat (u) trips = trips + 1.0; end endfunction\n",
            &format!("    {task}\n"),
        );
        let (out, analyzed, lowered) = lower_any("m.va", &text, &ad::Options::default());
        assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
        let diagnostic = only_diagnostic(&out, &lowered, "m.va", &text, "repeat");
        assert_eq!(
            diagnostic.message,
            "the `repeat` loop stands under a condition that depends on the phase in which a system task runs, so it cannot run when an instance is set up",
            "{task}"
        );
    }
}

#[test]
fn an_event_block_in_a_loop_run_at_setup_is_reported() {
    let body = "repeat (r) begin @(initial_step) x = 1.0; end\n";
    let text = framed(
        "  parameter real r = 1.0;\n  real x;\n",
        &format!("    {body}    I(a, b) <+ x * V(a, b);\n"),
    );
    let (out, analyzed, lowered) = lower_any("m.va", &text, &ad::Options::default());
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
    // The assignment is reported too, as inside and outside the block.
    let (line, column) = place(&text, "@(initial_step)");
    assert!(
        lowered.diagnostics().iter().any(|diagnostic| {
            diagnostic.message
                == "an `@(initial_step)` block under a condition or in a loop is not supported: write it outside them"
                && anchored(&out, diagnostic) == ("m.va", line, column)
        }),
        "{}",
        lowered.render(&out)
    );
}

#[test]
fn a_loop_in_an_event_block_runs_at_setup() {
    let text = framed(
        "  parameter integer n = 1;\n  real x;\n",
        "    @(initial_step) begin x = 0.0; repeat (n) x = x + 2.0; end\n    I(a, b) <+ x * V(a, b);\n",
    );
    let (analyzed, lowered) = integer_lowered(&text);
    let module = last_module(&analyzed);
    let branch = between(module, "a", "b");
    for n in [0, 1, 7] {
        let mut inputs = Inputs::new();
        inputs.set(potential(branch), 1.5);
        inputs.set(Input::Param(ParamId(0)), f64::from(n));
        let evaluated = lowered.evaluate(&inputs);
        assert!(!evaluated.failed(), "n = {n}");
        assert_eq!(
            evaluated.contribution(&lowered, branch),
            Some((Some(2.0 * f64::from(n) * 1.5), None)),
            "n = {n}"
        );
    }
}

#[test]
fn a_loop_on_what_an_instance_has_at_setup_is_accepted() {
    for body in [
        "repeat ($vt() > 0) x = x + 1.0;\n",
        "repeat (r) x = x + 1.0;\n",
        "while (x < $temperature + $param_given(r)) x = x + 1.0;\n",
        "if (r > 0.0) i = 2; else i = 3;\n    while (i > 0) begin x = x + 1.0; i = i - 1; end\n",
        "if (r > 0.0) repeat (r) x = x + 1.0;\n",
        "i = 0; while (i < 2 + r) i = i + 1;\n",
    ] {
        let text = framed(
            "  parameter real r = 1.0;\n  real x;\n  integer i;\n",
            &format!("    {body}    I(a, b) <+ (x + i) * V(a, b);\n"),
        );
        let (out, analyzed, lowered) = lower_any("m.va", &text, &ad::Options::default());
        assert!(!analyzed.has_errors(), "{body}: {}", analyzed.render(&out));
        assert!(!lowered.has_errors(), "{body}: {}", lowered.render(&out));
    }
}

#[test]
fn a_loop_on_a_setup_value_is_accepted() {
    let text = framed(
        "parameter integer limit = 2; integer count; real y;\n  analog initial count = limit + 1;\n",
        "    repeat (count) y = y + 1.0;\n    I(a,b) <+ y * V(a,b);\n",
    );
    let (out, analyzed, lowered) = lower_any("setup_count.va", &text, &ad::Options::default());
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
}

#[test]
fn noise_preserves_real_arithmetic_and_integer_grouping() {
    for (expression, expected) in [
        ("white_noise(1.0) - n", 2147483648.0),
        ("white_noise(1.0) + k + 1", 2147483648.0),
        ("white_noise(1.0) + (k + 1)", -2147483648.0),
        ("k + white_noise(1.0) + 1", 2147483648.0),
    ] {
        let inputs = [("n", i32::MIN), ("k", i32::MAX)];
        assert_eq!(
            integer_value(&integer_model(expression), &inputs),
            (false, Some(expected)),
            "{expression}"
        );
    }
}

#[test]
fn decimal_integer_assignments_agree_with_adding_zero() {
    for literal in ["-2147483648", "0", "2147483647"] {
        let text = framed(
            "  integer x;\n",
            &format!("    x = {literal}; I(a, b) <+ x == x + 0;\n"),
        );
        let (analyzed, lowered) = integer_lowered(&text);
        let evaluated = lowered.evaluate(&Inputs::new());
        let branch = between(last_module(&analyzed), "a", "b");
        assert_eq!(
            evaluated.contribution(&lowered, branch),
            Some((Some(1.0), None))
        );
    }
}

#[test]
fn a_32_bit_literal_keeps_its_bits_in_the_integer_domain() {
    for (expression, expected) in [
        ("1 & 32'h8000_0000", 0.0),
        ("1 & 32'sh8000_0000", 0.0),
        ("32'h8000_0000 >> 31", 1.0),
        ("32'hFFFF_FFFF + 0", -1.0),
        ("32'h8000_0000 == -2147483648", 1.0),
        ("-32'h8000_0000", -2147483648.0),
        ("32'h8000_0000 * 1.0", 2147483648.0),
        ("33'h0_8000_0000 * 1.0", 2147483648.0),
        ("32'sh8000_0000 * 1.0", -2147483648.0),
        ("(32'h8000_0000 + 0) * 1.0", -2147483648.0),
        ("60'h800_0000_0000_0001 & 1", 1.0),
    ] {
        let (failed, value) = integer_value(&integer_model(expression), &[]);
        assert!(!failed, "{expression}");
        assert_eq!(value, Some(expected), "{expression}");
    }
}

#[test]
fn abs_of_the_signed_minimum_is_one_integer_to_every_use() {
    for (expr, expected) in [
        ("+x", -2147483648.0),
        ("x + 0", -2147483648.0),
        ("x == x + 0", 1.0),
        ("x == 2147483647", 0.0),
        ("x === 2147483647", 0.0),
        ("x < 0", 1.0),
    ] {
        let text = framed(
            "  parameter integer m = -2147483648;\n  integer x;\n",
            &format!("    x = abs(m); I(a, b) <+ {expr};\n"),
        );
        let (out, analyzed, lowered) = lower("abs.va", &text);
        assert!(!lowered.has_errors(), "{}", lowered.render(&out));
        let module = last_module(&analyzed);
        let mut inputs = Inputs::new();
        inputs.set(parameter(module, "m"), f64::from(i32::MIN));
        let evaluated = lowered.evaluate(&inputs);
        assert_eq!(
            evaluated.contribution(&lowered, between(module, "a", "b")),
            Some((Some(expected), None)),
            "{expr}"
        );
    }
}

#[test]
fn simparam_mfactor_and_the_message_tasks_are_nodes_of_the_dag() {
    use compactc::sema::{Format, TaskKind};

    let text = framed(
        "  parameter real r = 1.0;\n  real x;\n",
        concat!(
            "    x = $simparam(\"gmin\", 1e-12) + $simparam(\"scale\") + $mfactor * V(a, b);\n",
            "    I(a, b) <+ x;\n",
            "    if (V(a, b) > 0.5) $display(\"v=%g x=%g m=%d\", V(a, b), x, $mfactor);\n",
            "    $fatal(1, \"bad\");\n",
        ),
    );
    let (out, analyzed, lowered) = lower("simparam.va", &text);
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    let lowered = &lowered;
    let module = last_module(&analyzed);
    let (gmin, scale) = (
        Input::SimParam(module.sim_param("gmin").unwrap()),
        Input::SimParam(module.sim_param("scale").unwrap()),
    );
    let ab = between(module, "a", "b");
    // The inputs: the two simulation parameters, the multiplier and the
    // branch potential. A simulation parameter and the multiplier depend on
    // no branch signal, so they stay constant in time.
    let listed: HashSet<Input> = lowered.inputs().iter().copied().collect();
    assert_eq!(
        listed,
        [gmin, scale, Input::Mfactor, potential(ab)]
            .into_iter()
            .collect()
    );
    for input in [gmin, scale, Input::Mfactor] {
        let node = find(lowered, |kind| *kind == NodeKind::Input(input));
        assert!(lowered[node].time_invariant, "{input:?}");
    }

    // A call with a default selects between what the simulator supplies
    // and the default by presence of the name. A call without a default
    // reads the value alone.
    let supplied = find(lowered, |kind| *kind == NodeKind::Input(gmin));
    let NodeKind::Select { condition, .. } = kind(
        lowered,
        find(
            lowered,
            |kind| matches!(kind, NodeKind::Select { then, .. } if *then == supplied),
        ),
    ) else {
        panic!("the selection of the default")
    };
    assert_eq!(
        kind(lowered, *condition),
        &NodeKind::SimParamGiven(module.sim_param("gmin").unwrap())
    );
    assert_eq!(
        count(lowered, |kind| matches!(
            kind,
            NodeKind::Input(Input::SimParam(_))
        )),
        2
    );
    assert_eq!(count(lowered, |kind| *kind == NodeKind::Input(scale)), 1);
    assert_eq!(
        count(lowered, |kind| *kind == NodeKind::Input(Input::Mfactor)),
        1
    );

    // The value: the default where the simulator supplies none, its value
    // where it does, and the multiplier read as any input.
    let contribution = |gmin: Option<f64>, scale: f64, mfactor: f64| {
        let mut inputs = Inputs::new();
        inputs.set(potential(ab), 1.0);
        inputs.set(Input::Mfactor, mfactor);
        inputs.set(Input::SimParam(module.sim_param("scale").unwrap()), scale);
        if let Some(gmin) = gmin {
            inputs.set(Input::SimParam(module.sim_param("gmin").unwrap()), gmin);
        }
        lowered
            .evaluate(&inputs)
            .contribution(lowered, ab)
            .unwrap()
            .0
            .unwrap()
    };
    close(Some(contribution(None, 2.0, 3.0)), 1e-12 + 2.0 + 3.0);
    close(Some(contribution(Some(1e-9), 0.5, 1.0)), 1e-9 + 0.5 + 1.0);

    assert!(contribution(Some(f64::NAN), 0.5, 1.0).is_nan());
    assert!(contribution(Some(1e-9), f64::NAN, 1.0).is_nan());

    // The two tasks, in order: their text and their arguments as nodes, the
    // conditions that lead to each, and the newline.
    let messages = lowered.messages();
    assert_eq!(messages.len(), 2);
    let (display, fatal) = (&messages[0], &messages[1]);
    assert_eq!((display.kind, display.newline), (TaskKind::Display, true));
    assert_eq!(display.conditions.len(), 1);
    let (condition, when) = display.conditions[0];
    assert!(when);
    assert_eq!(binary(lowered, condition).0, BinaryOp::Gt);
    assert_eq!(message_text(&display.parts[0]), "v=");
    assert_eq!(message_text(&display.parts[2]), " x=");
    assert_eq!(message_text(&display.parts[4]), " m=");
    let (voltage, format, integer) = argument(&display.parts[1]);
    assert_eq!(kind(lowered, voltage), &NodeKind::Input(potential(ab)));
    assert_eq!((format, integer), (&Format::Real("%g".to_owned()), false));
    let (x, _, _) = argument(&display.parts[3]);
    // The contribution also reads x, even when its value is NaN.
    assert!(lowered.evaluate(&Inputs::new()).value(x).unwrap().is_nan());
    let (mfactor, format, _) = argument(&display.parts[5]);
    assert_eq!(kind(lowered, mfactor), &NodeKind::Input(Input::Mfactor));
    assert_eq!(format, &Format::Integer("%lld".to_owned()));
    assert_eq!(
        (fatal.kind, fatal.newline, fatal.conditions.len()),
        (TaskKind::Fatal, true, 0)
    );
    assert_eq!(message_text(&fatal.parts[0]), "bad");

    // An argument that holds `ddt` is no value a task can display.
    let text = framed("", "    $display(\"v=%g\", ddt(V(a, b)));\n");
    let (out, _, lowered) = lower("ddt.va", &text);
    let diagnostic = only_diagnostic(&out, &lowered, "ddt.va", &text, "ddt(");
    assert!(
        diagnostic
            .message
            .contains("is an argument of a system task"),
        "{}",
        diagnostic.message
    );
}

#[test]
fn the_dag_reaches_a_task_argument_only_through_its_enclosing_conditions() {
    let text = framed(
        "",
        r#"
        if (V(a,b) > 0)
            if (sqrt(V(a,b)) > 1) $display("%g", ln(V(a,b)));
    "#,
    );
    let (out, analyzed, lowered) = lower("guarded-task.va", &text);
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    let message = &lowered.messages()[0];
    let argument = argument(&message.parts[0]).0;
    let inner_condition = message.conditions[1].0;
    let branch = between(last_module(&analyzed), "a", "b");
    let evaluate = |v| {
        let mut inputs = Inputs::new();
        inputs.set(potential(branch), v);
        lowered.evaluate(&inputs)
    };
    let inactive = evaluate(-1.0);
    assert_eq!(inactive.value(inner_condition), None);
    assert_eq!(inactive.value(argument), None);
    assert_eq!(evaluate(1.0).value(argument), None);
    close(evaluate(4.0).value(argument), 4.0_f64.ln());
}

#[test]
fn integer_errors_in_a_task_argument_follow_its_guards() {
    let text = framed(
        "  parameter integer d = 0;\n",
        r#"if (V(a,b) >= 0) $display("%d", (V(a,b) > 0) && $simparam("gain", 7 % d));"#,
    );
    let (out, analyzed, lowered) = lower("task-check.va", &text);
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    let module = last_module(&analyzed);
    let probe = potential(between(module, "a", "b"));
    let argument = argument(&lowered.messages()[0].parts[0]).0;
    for (bias, gain, expected, failed) in [
        (-1.0, None, None, false),
        (0.0, None, Some(0.0), false),
        (1.0, None, Some(1.0), true),
        (1.0, Some(0.0), Some(0.0), false),
    ] {
        let mut inputs = Inputs::new();
        inputs.set(probe, bias);
        inputs.set(Input::Param(module.param("d").unwrap()), 0.0);
        if let Some(gain) = gain {
            inputs.set(Input::SimParam(module.sim_param("gain").unwrap()), gain);
        }
        let evaluated = lowered.evaluate(&inputs);
        assert_eq!(evaluated.value(argument), expected, "at {bias} V");
        assert_eq!(evaluated.failed(), failed, "at {bias} V");
    }
}

#[test]
fn inlined_table_calls_check_the_outer_slope_only_for_the_task_that_reads_it() {
    // The calls share data and coordinates. The strobe needs only the first
    // isoline, while the step bound needs the slope to the second one too.
    let text = framed(
        r#"analog function real curve;
             input x; real x;
             curve = $table_model(x, 0.5, '{1,1,2,2}, '{0,2,1,2}, '{4,8,6,10}, "E,E");
           endfunction"#,
        r#"$strobe("%g", curve(V(a,b)));
           $bound_step(ddx(curve(V(a,b)), V(a)));"#,
    );
    let (out, analyzed, lowered) = lower("task-tables.va", &text);
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    let module = last_module(&analyzed);
    let mut inputs = Inputs::new();
    inputs.set(potential(between(module, "a", "b")), 1.0);
    let check = |dag: &ad::Lowered, inputs: &mut Inputs| {
        inputs.set(Input::TaskPhase(ad::TaskPhase::Transient), 0.0);
        assert!(!dag.evaluate(inputs).failed());
        inputs.set(Input::TaskPhase(ad::TaskPhase::Transient), 1.0);
        assert!(dag.evaluate(inputs).failed());
    };
    check(&lowered, &mut inputs);
    check(
        lowered.differentiate(module, &Default::default()).lowered(),
        &mut inputs,
    );
}

#[test]
fn a_stored_table_value_leaves_its_outer_slope_to_the_readers_of_the_slope() {
    let table = r#"y = $table_model(V(a), V(b), '{0,0,1,1}, '{0,2,1,2}, '{4,8,6,10}, "C,E");"#;
    // Whether the DAG fails at (0, 0.5) before and after it gains a Jacobian,
    // outside and inside a transient analysis.
    for (reader, before, after) in [
        (
            "I(a) <+ V(a); $bound_step(ddx(y, V(a)));",
            [false, true],
            [false, true],
        ),
        ("I(a) <+ V(a); $bound_step(y);", [false; 2], [false; 2]),
        ("I(a) <+ (V(b) > 0.75 ? y : V(a));", [false; 2], [false; 2]),
        ("I(a) <+ y;", [false; 2], [true; 2]),
        ("I(a) <+ ddx(y, V(a));", [true; 2], [true; 2]),
    ] {
        let text = framed("  real y;\n", &format!("    {table} {reader}\n"));
        let (out, analyzed, lowered) = lower("stored-table.va", &text);
        assert!(!lowered.has_errors(), "{}", lowered.render(&out));
        let module = last_module(&analyzed);
        let mut inputs = Inputs::new();
        for (index, path) in module.branches.iter().enumerate() {
            let at_b = path.from == Terminal::Node(module.node("b").unwrap());
            inputs.set(
                potential(sema::BranchId(index)),
                if at_b { 0.5 } else { 0.0 },
            );
        }
        let failed = |dag: &ad::Lowered, inputs: &mut Inputs| {
            [0.0, 1.0].map(|transient| {
                inputs.set(Input::TaskPhase(ad::TaskPhase::Transient), transient);
                dag.evaluate(inputs).failed()
            })
        };
        assert_eq!(failed(&lowered, &mut inputs), before, "{reader}");
        let dag = lowered.differentiate(module, &Default::default());
        assert_eq!(failed(dag.lowered(), &mut inputs), after, "{reader}");
    }
}

#[test]
fn inlined_arguments_update_variables_in_the_enabled_task_phases() {
    // The unused charge is local to each call. Only the update to n crosses
    // the phase boundary and contributes to the branch.
    let text = framed(
        "integer n; analog function integer bump; inout x; input unused; integer x; real unused;
           begin x = x + 1; bump = x; end endfunction",
        r#"n = 0; $display("%d", bump(n, ddt(V(a,b)))); $bound_step(bump(n, ddt(V(a,b)))); I(a,b) <+ n;"#,
    );
    let (out, analyzed, lowered) = lower("task-phases.va", &text);
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    let branch = between(last_module(&analyzed), "a", "b");
    let current = lowered.contribution(branch).unwrap().static_part.unwrap();
    for (repeat, transient, count, bound) in [
        (0.0, 0.0, 0.0, f64::INFINITY),
        (1.0, 0.0, 1.0, f64::INFINITY),
        (0.0, 1.0, 1.0, 1.0),
        (1.0, 1.0, 2.0, 2.0),
    ] {
        let mut inputs = Inputs::new();
        inputs.set(Input::TaskPhase(ad::TaskPhase::FirstRepeat), repeat);
        inputs.set(Input::TaskPhase(ad::TaskPhase::Transient), transient);
        let evaluated = lowered.evaluate(&inputs);
        assert_eq!(evaluated.value(current), Some(count));
        assert_eq!(evaluated.bound_step(), Some(bound));
        assert!(!evaluated.failed());
    }
}

// ---- Ports, the step bound and the discontinuity ----

#[test]
fn port_connected_is_an_input_fixed_per_instance() {
    let text = framed(
        "",
        concat!(
            "    I(a, b) <+ $port_connected(b) * V(a, b);\n",
            "    if ($port_connected(a)) I(a, b) <+ ddt(V(a, b));\n",
            "    $display(\"%d\", $port_connected(b));\n",
        ),
    );
    let (out, analyzed, lowered) = lower("ports.va", &text);
    let lowered = &lowered;
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    let module = last_module(&analyzed);
    let (a, b) = (module.node("a").unwrap(), module.node("b").unwrap());
    let ab = between(module, "a", "b");
    // The inputs: the connection of each port the model asks about, and the
    // branch potential. One node per port, however many times it is asked,
    // and each depends on no branch signal.
    let listed: HashSet<Input> = lowered.inputs().iter().copied().collect();
    assert_eq!(
        listed,
        [Input::Connected(a), Input::Connected(b), potential(ab)]
            .into_iter()
            .collect()
    );
    for input in [Input::Connected(a), Input::Connected(b)] {
        let node = find(lowered, |kind| *kind == NodeKind::Input(input));
        assert!(lowered[node].time_invariant, "{input:?}");
    }
    assert_eq!(
        count(lowered, |kind| matches!(
            kind,
            NodeKind::Input(Input::Connected(_))
        )),
        2
    );
    // The task displays the node of the connection the contribution reads.
    let (shown, _, integer) = argument(&lowered.messages()[0].parts[0]);
    assert_eq!(
        (kind(lowered, shown), integer),
        (&NodeKind::Input(Input::Connected(b)), true)
    );
    // With `b` connected the branch is a 1 S conductance, and with `a`
    // connected a 1 F capacitance as well: a condition on the connection is
    // constant through the simulation, so a charge may stand under it.
    for (a_on, b_on) in [(1.0, 1.0), (1.0, 0.0), (0.0, 1.0), (0.0, 0.0)] {
        let mut inputs = Inputs::new();
        inputs.set(potential(ab), 2.0);
        inputs.set(Input::Connected(a), a_on);
        inputs.set(Input::Connected(b), b_on);
        let (static_part, charge) = lowered.evaluate(&inputs).contribution(lowered, ab).unwrap();
        close(static_part, b_on * 2.0);
        close(charge, a_on * 2.0);
    }
}

#[test]
fn a_dollar_spelled_mathematical_function_shares_the_nodes_of_its_keyword() {
    let text = framed(
        "  real x;\n",
        concat!(
            "    x = ln(2.0) + $ln(2.0);\n",
            "    x = log(2.0) + $log10(2.0);\n",
            "    x = $min(x, $max(x, 1.0));\n",
            "    I(a, b) <+ x;\n",
        ),
    );
    let (out, analyzed, lowered) = lower("aliases.va", &text);
    let lowered = &lowered;
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    // Two calls of one function, one written with the keyword and one with
    // `$`, are one node: the HIR has already made them the same call.
    for function in [
        MathFunction::Ln,
        MathFunction::Log,
        MathFunction::Min,
        MathFunction::Max,
    ] {
        assert_eq!(
            count(
                lowered,
                |kind| matches!(kind, NodeKind::Function { function: found, .. } if *found == function)
            ),
            1,
            "{function:?}"
        );
    }
    // The value is that of the keywords: `log` is the decimal logarithm,
    // so x is 2 log10 2, below the 1.0 of the maximum.
    let ab = between(last_module(&analyzed), "a", "b");
    let mut inputs = Inputs::new();
    inputs.set(potential(ab), 0.0);
    close(
        lowered
            .evaluate(&inputs)
            .contribution(lowered, ab)
            .unwrap()
            .0,
        2.0 * 2.0_f64.log10(),
    );
}

#[test]
fn bound_step_gathers_the_smallest_step_of_the_calls_that_run() {
    let text = framed(
        "  parameter real base = 1e-6;\n  parameter integer d = 0;\n",
        concat!(
            "    I(a, b) <+ V(a, b);\n",
            "    $bound_step(base);\n",
            "    if (V(a, b) > 0.5) $bound_step(1e-7 * (1.0 + abs(V(a, b))));\n",
            "    if (V(a, b) < -0.5) $bound_step(1e-8);\n",
            "    if (V(a, b) > 1e3) $bound_step(7 % d);\n",
        ),
    );
    let (out, analyzed, lowered) = lower("steps.va", &text);
    let lowered = &lowered;
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    assert!(lowered.has_bound_step());
    let module = last_module(&analyzed);
    let ab = between(module, "a", "b");
    let (base, d) = (module.param("base").unwrap(), module.param("d").unwrap());
    // The calls in the order they are written: the first under no
    // condition, the others under one that holds when it is true, and the
    // checks of each with it.
    let steps = lowered.bound_steps();
    assert_eq!(steps.len(), 4);
    assert!(steps[0].conditions.is_empty());
    assert_eq!(
        kind(lowered, steps[0].bound),
        &NodeKind::Input(Input::Param(base))
    );
    assert_eq!(steps[1].conditions.len(), 1);
    assert!(steps[1].conditions[0].1);
    assert_eq!(steps[2].conditions.len(), 1);
    assert!(steps[2].conditions[0].1);
    assert_eq!(steps[3].conditions.len(), 1);
    assert!(steps[3].conditions[0].1);

    let mut inputs = Inputs::new();
    inputs.set(Input::Param(base), 1e-6);
    inputs.set(Input::Param(d), 0.0);
    // Below every threshold: the unconditional bound alone.
    inputs.set(potential(ab), 0.25);
    assert_eq!(lowered.evaluate(&inputs).bound_step(), Some(1e-6));
    // A negative step binds nothing; zero is a request like any other.
    for (step, expected) in [(-1e-9, f64::INFINITY), (0.0, 0.0)] {
        inputs.set(Input::Param(base), step);
        assert_eq!(lowered.evaluate(&inputs).bound_step(), Some(expected));
    }
    inputs.set(Input::Param(base), 1e-6);
    // Above the first threshold, the smaller of the two that run: 2e-7 at 1 V.
    inputs.set(potential(ab), 1.0);
    assert_eq!(lowered.evaluate(&inputs).bound_step(), Some(2e-7));
    // Below the second: 1e-8.
    inputs.set(potential(ab), -1.0);
    assert_eq!(lowered.evaluate(&inputs).bound_step(), Some(1e-8));
    // A call that does not run binds nothing and checks nothing: at 1 V the
    // remainder by zero is not reached. Where it runs, the step is not a
    // number, which binds nothing, and the failure is reported.
    inputs.set(potential(ab), 1.0);
    let evaluated = lowered.evaluate(&inputs);
    assert_eq!(
        (evaluated.bound_step(), evaluated.failed()),
        (Some(2e-7), false)
    );
    inputs.set(potential(ab), 2e3);
    let evaluated = lowered.evaluate(&inputs);
    assert_eq!(
        (evaluated.bound_step(), evaluated.failed()),
        (Some(1e-6), true)
    );

    // An evaluation that runs no call leaves no bound from an earlier one.
    let text = framed(
        "",
        concat!(
            "    I(a, b) <+ V(a, b);\n",
            "    if (V(a, b) > 1e3) $bound_step(1e-6);\n",
        ),
    );
    let (out, analyzed, lowered) = lower("never.va", &text);
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    let probe = potential(between(last_module(&analyzed), "a", "b"));
    for (bias, expected) in [(2e3, 1e-6), (1.0, f64::INFINITY), (2e3, 1e-6)] {
        let mut inputs = Inputs::new();
        inputs.set(probe, bias);
        assert_eq!(lowered.evaluate(&inputs).bound_step(), Some(expected));
    }

    // The argument may be a value computed at setup, and is then what
    // makes that value needed.
    let text = concat!(
        "`include \"disciplines.vams\"\n",
        "module m(a, b);\n",
        "  inout a, b;\n",
        "  electrical a, b;\n",
        "  real t;\n",
        "  analog initial t = 1e-6;\n",
        "  analog begin\n",
        "    I(a, b) <+ V(a, b);\n",
        "    $bound_step(t);\n",
        "  end\n",
        "endmodule\n",
    );
    let (out, analyzed, lowered) = lower("setup-step.va", text);
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    let t = last_module(&analyzed).var("t").unwrap();
    let setup: Vec<_> = lowered.setup_values().collect();
    assert_eq!(setup.len(), 1);
    assert_eq!(setup[0].0, t);
    // The setup value is the constant the block gave, and the call reads it
    // through the input of the variable.
    assert_eq!(kind(&lowered, setup[0].1), &NodeKind::Const(1e-6));
    assert_eq!(
        kind(&lowered, lowered.bound_steps()[0].bound),
        &NodeKind::Input(Input::Setup(t))
    );

    // A module without a `$bound_step` has no step bound at all.
    let (_, _, lowered) = lower("steps.va", &framed("", "    I(a, b) <+ V(a, b);\n"));
    assert!(lowered.bound_steps().is_empty());
    assert!(!lowered.has_bound_step());
    assert_eq!(lowered.evaluate(&Inputs::new()).bound_step(), None);
}

#[test]
fn discontinuity_lowers_to_nothing_and_bound_step_obeys_the_rules_of_a_value() {
    // The interface carries no discontinuity: the task leaves no node, no
    // message and no diagnostic, and the DAG is that of the model without it.
    let with = framed(
        "",
        concat!(
            "    $discontinuity;\n",
            "    $discontinuity(3);\n",
            "    I(a, b) <+ V(a, b);\n",
        ),
    );
    let (out, _, lowered) = lower("discontinuity.va", &with);
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    assert!(lowered.messages().is_empty());
    assert!(lowered.bound_steps().is_empty());
    let without = framed("", "    I(a, b) <+ V(a, b);\n");
    let (_, _, plain) = lower("discontinuity.va", &without);
    assert_eq!(lowered.nodes().len(), plain.nodes().len());
    assert_eq!(lowered.inputs(), plain.inputs());

    // An argument that holds `ddt` is no step a simulator can take.
    let text = framed("", "    $bound_step(ddt(V(a, b)));\n");
    let (out, _, lowered) = lower("ddt-step.va", &text);
    let diagnostic = only_diagnostic(&out, &lowered, "ddt-step.va", &text, "ddt(");
    assert!(
        diagnostic
            .message
            .contains("is an argument of `$bound_step`"),
        "{}",
        diagnostic.message
    );

    // Before the simulation, there is no step to bound and no solution to
    // be discontinuous at.
    let text = concat!(
        "`include \"disciplines.vams\"\n",
        "module m(a, b);\n",
        "  inout a, b;\n",
        "  electrical a, b;\n",
        "  analog initial $bound_step(1e-6);\n",
        "  analog initial $discontinuity;\n",
        "  analog I(a, b) <+ V(a, b);\n",
        "endmodule\n",
    );
    let (out, _, lowered) = lower("initial-tasks.va", text);
    assert_eq!(kinds(&lowered), [Kind::Unsupported, Kind::Unsupported]);
    let diagnostics: Vec<_> = lowered.diagnostics().iter().collect();
    for (diagnostic, needle) in diagnostics.iter().zip(["$bound_step(", "$discontinuity;"]) {
        let (line, column) = place(text, needle);
        assert_eq!(
            anchored(&out, diagnostic),
            ("initial-tasks.va", line, column)
        );
    }
    assert!(diagnostics[0]
        .message
        .contains("does not support `$bound_step` in an `analog initial` block"));
    assert!(diagnostics[1]
        .message
        .contains("does not support `$discontinuity` in an `analog initial` block"));
}

#[test]
fn limit_is_a_node_over_its_access_function_that_passes_its_derivative_through() {
    // The call is one node over the node of its access function and of its
    // arguments, and no limiting function is called here: the evaluation
    // gives the value of the access function, as the generated library does
    // where the simulator disables limiting (OSDI v0.3 §6.5.9).
    let text = framed(
        "  parameter real vth = 0.5;\n  real vd;\n",
        concat!(
            "    vd = $limit(V(a, b), \"fetlim\", vth);\n",
            "    I(a, b) <+ 2.0 * vd + ddt(0.5 * vd);\n",
        ),
    );
    let (out, analyzed, lowered) = lower("limit.va", &text);
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    assert!(lowered.has_limits());
    let module = last_module(&analyzed);
    let ab = between(module, "a", "b");
    let vth = module.param("vth").unwrap();
    let limits = lowered.limits();
    assert_eq!(limits.len(), 1);
    assert!(limits[0].conditions.is_empty());
    match kind(&lowered, limits[0].node) {
        NodeKind::Limit {
            function,
            value,
            args,
            ..
        } => {
            assert_eq!(*function, LimitFunction::Fetlim);
            assert_eq!(kind(&lowered, *value), &NodeKind::Input(potential(ab)));
            assert_eq!(args.len(), 1);
            assert_eq!(kind(&lowered, args[0]), &NodeKind::Input(Input::Param(vth)));
        }
        other => panic!("a $limit: {other:?}"),
    }
    let mut inputs = Inputs::new();
    inputs.set(potential(ab), 0.75);
    inputs.set(Input::Param(vth), 0.5);
    let evaluated = lowered.evaluate(&inputs);
    assert_eq!(evaluated.value(limits[0].node), Some(0.75));
    assert_eq!(
        evaluated.contribution(&lowered, ab),
        Some((Some(1.5), Some(0.375)))
    );

    // The model is evaluated at the limited value and its Jacobian is the
    // one it has there: the derivative with respect to the access function
    // passes through the call, so every entry is the one of the model
    // without `$limit`. The right-hand side of §2.4 reads the derivative of
    // each residual with respect to the call, which the Jacobian gives for
    // each slot, the two parts apart as it gives the residuals.
    let differentiated = ad::lower(last_module(&analyzed), &ad::Options::default())
        .differentiate(last_module(&analyzed), &ad::Options::default());
    assert!(!differentiated.jacobian().has_errors());
    let jacobian = differentiated.jacobian();
    assert_eq!(jacobian.limits(), 1);
    let (a, b) = (module.node("a").unwrap(), module.node("b").unwrap());
    let evaluated = differentiated.lowered().evaluate(&inputs);
    let derivative = |row, col, charge: bool| {
        let entry = jacobian.entry(row, col).expect("the entry");
        evaluated
            .value(
                if charge {
                    entry.charge
                } else {
                    entry.static_part
                }
                .unwrap(),
            )
            .unwrap()
    };
    for (row, sign) in [(a, 1.0), (b, -1.0)] {
        assert_eq!(derivative(row, a, false), 2.0 * sign);
        assert_eq!(derivative(row, b, false), -2.0 * sign);
        assert_eq!(derivative(row, a, true), 0.5 * sign);
        let gradient = jacobian
            .limit_gradient(0, ad::Unknown::Voltage(row))
            .expect("the residual reads the call");
        assert_eq!(
            evaluated.value(gradient.static_part.unwrap()),
            Some(2.0 * sign)
        );
        assert_eq!(evaluated.value(gradient.charge.unwrap()), Some(0.5 * sign));
    }
    // No slot beyond the calls, and a residual of no row is none.
    assert!(jacobian
        .limit_gradient(1, ad::Unknown::Voltage(a))
        .is_none());

    // Every call of the source is a node of its own with a slot of its own,
    // however alike two are written, and each carries the conditions of the
    // statements that lead to it. An access written the other way round is
    // negated before the call, as any access is.
    let text = framed(
        "  parameter integer mode = 1;\n  real vd, ve, vf;\n",
        concat!(
            "    if (V(a, b) > 0.5) vd = $limit(V(a, b), \"fetlim\", 0.5); else vd = V(a, b);\n",
            "    if (mode == 1) ve = $limit(V(a, b), \"fetlim\", 0.5); else ve = 0.0;\n",
            "    vf = $limit(V(b, a), \"pnjlim\", $vt, 0.7);\n",
            "    I(a, b) <+ vd + ve + vf;\n",
        ),
    );
    let (out, analyzed, lowered) = lower("calls.va", &text);
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    let module = last_module(&analyzed);
    let ab = between(module, "a", "b");
    let limits = lowered.limits();
    assert_eq!(limits.len(), 3);
    assert_ne!(limits[0].node, limits[1].node);
    for call in &limits[..2] {
        match kind(&lowered, call.node) {
            NodeKind::Limit {
                function, value, ..
            } => {
                assert_eq!(*function, LimitFunction::Fetlim);
                assert_eq!(kind(&lowered, *value), &NodeKind::Input(potential(ab)));
            }
            other => panic!("a $limit: {other:?}"),
        }
    }
    // The first runs above half a volt, the second where the parameter says
    // so, and the third wherever the statement is reached.
    assert_eq!(limits[0].conditions.len(), 1);
    assert!(limits[0].conditions[0].1);
    assert!(matches!(
        kind(&lowered, limits[0].conditions[0].0),
        NodeKind::Binary {
            op: BinaryOp::Gt,
            ..
        }
    ));
    assert_eq!(limits[1].conditions.len(), 1);
    assert!(limits[1].conditions[0].1);
    assert!(limits[2].conditions.is_empty());
    let NodeKind::Limit { function, args, .. } = kind(&lowered, limits[2].node) else {
        panic!("a $limit")
    };
    assert_eq!(*function, LimitFunction::Pnjlim);
    assert_eq!(args.len(), 2);
    // An access written in reverse is the negation of the branch signal.
    assert!(matches!(
        kind(&lowered, differentiated_value(&lowered, limits[2].node)),
        NodeKind::Unary {
            op: UnaryOp::Minus,
            ..
        }
    ));
    let mut inputs = Inputs::new();
    inputs.set(potential(ab), -0.3);
    assert_eq!(lowered.evaluate(&inputs).value(limits[2].node), Some(0.3));

    // Without a `$limit` there is no call and no slot.
    let (_, _, lowered) = lower("plain.va", &framed("", "    I(a, b) <+ V(a, b);\n"));
    assert!(lowered.limits().is_empty());
    assert!(!lowered.has_limits());

    // An argument that holds `ddt`, and a call that multiplies one: neither
    // is a static expression nor the derivative of a charge.
    for (body, needle) in [
        (
            "    I(a, b) <+ $limit(V(a, b), \"fetlim\", ddt(V(a, b)));\n",
            "an expression that holds `ddt` is an argument of `$limit`",
        ),
        (
            "    I(a, b) <+ $limit(V(a, b), \"fetlim\", 0.5) * ddt(V(a, b));\n",
            "a `ddt` is multiplied by an expression that depends on the bias",
        ),
        (
            "    I(a, b) <+ $limit(I(<a>), \"fetlim\", 0.5);\n",
            "the lowering does not support a flow probe through a port",
        ),
    ] {
        let (out, _, lowered) =
            lower_any("reported.va", &framed("", body), &ad::Options::default());
        assert!(lowered.has_errors(), "{body}");
        let rendered = lowered.render(&out);
        assert!(rendered.contains(needle), "{body}: {rendered}");
    }
}

/// The node a `Limit` reads as its access function.
fn differentiated_value(lowered: &ad::Lowered, call: NodeId) -> NodeId {
    match kind(lowered, call) {
        NodeKind::Limit { value, .. } => *value,
        other => panic!("a $limit: {other:?}"),
    }
}

#[test]
fn a_loop_run_at_setup_is_evaluated_with_its_slope_and_its_limit() {
    let text = concat!(
        "`include \"disciplines.vams\"\n",
        "module m(p, n);\n",
        "  inout p, n;\n",
        "  electrical p, n;\n",
        "  parameter integer nf = 1;\n",
        "  integer i, j;\n",
        "  real s;\n",
        "  analog begin\n",
        "    s = 0.0;\n",
        "    if (nf > 0) for (i = 0; i < nf; i = i + 1) begin\n",
        "      j = 0;\n",
        "      while (j <= i) begin s = s + 1.0 / (1.0 + j); j = j + 1; end\n",
        "    end\n",
        "    I(p, n) <+ s * V(p, n) * V(p, n);\n",
        "  end\n",
        "endmodule\n",
    )
    .to_owned();
    let (out, analyzed, differentiated) = differentiate("runtime.va", &text);
    let (lowered, jacobian) = (differentiated.lowered(), differentiated.jacobian());
    assert!(!jacobian.has_errors(), "{}", jacobian.render(&out));
    let module = last_module(&analyzed);
    let (p, n) = (circuit_node(module, "p"), circuit_node(module, "n"));
    let v = 1.5;
    for nf in [0, 1, 2, 7] {
        let sum: f64 = (0..nf)
            .flat_map(|i| (0..=i).map(|j| 1.0 / (1.0 + f64::from(j))))
            .sum();
        let mut inputs = fixture_inputs(module, v);
        inputs.set(Input::Param(ParamId(0)), f64::from(nf));
        let evaluated = lowered.evaluate(&inputs);
        assert!(!evaluated.failed(), "nf = {nf}");
        let residual = residuals(jacobian, &evaluated, &[p, n]);
        let stamp = dense(jacobian, &evaluated, &[p, n]);
        near(Some(residual[0].0), sum * v * v, &format!("nf = {nf}"));
        near(Some(stamp[0][0].0), 2.0 * sum * v, &format!("nf = {nf}"));
    }
}

#[test]
fn a_loop_run_at_setup_counts_nested_iterations_against_its_limit() {
    // Empty bodies: an iteration costs the evaluator as little as it can.
    let text = framed(
        "  parameter integer n = 1;\n",
        "    repeat (n) repeat (n) ;\n    I(a, b) <+ V(a, b);\n",
    );
    let (analyzed, lowered) = integer_lowered(&text);
    let module = last_module(&analyzed);
    // Neither loop alone takes a million, and the two together take more.
    for (n, overrun) in [(10, false), (1001, true)] {
        let mut inputs = Inputs::new();
        inputs.set(potential(between(module, "a", "b")), 1.5);
        inputs.set(Input::Param(ParamId(0)), f64::from(n));
        assert_eq!(lowered.evaluate(&inputs).failed(), overrun, "n = {n}");
    }
}
