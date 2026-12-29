//! `idt` (Accellera Verilog-AMS LRM, 4.5.4) in process: the unknown each call
//! adds, the equation it has at an operating point and elsewhere, its
//! Jacobian against finite differences, and the forms reported.

mod common;

use common::compiled;
use compactc::ad::{self, Unknown};
use compactc::osdi::{Descriptor, Device, LimitCallback, Values};
use compactc::preproc::{preprocess_source, Options as SourceOptions};
use compactc::sema;
use compactc::syntax;

const INTEGRATOR: &str = include_str!("fixtures/idt/integrator.va");
const FOLLOWER: &str = include_str!("fixtures/idt/follower.va");

/// A central difference with `STEP` of a residual quadratic in the unknowns
/// has rounding error alone; this bounds it, relative to `1 + |entry|`.
const FD_BOUND: f64 = 1e-7;
const STEP: f64 = 1e-6;

fn node(descriptor: Descriptor<'_>, name: &str) -> usize {
    descriptor
        .nodes()
        .position(|node| node.name().unwrap() == name)
        .unwrap_or_else(|| panic!("missing node {name}"))
}

fn two_terminal(body: &str) -> String {
    format!(
        "`include \"disciplines.vams\"\nmodule m(i, o); inout i, o; electrical i, o;
         analog begin {body} end endmodule"
    )
}

/// Which of the evaluations of a device to make.
#[derive(Clone, Copy, Debug)]
enum Mode {
    OperatingPoint,
    SmallSignal,
    TransientStart,
}

fn residuals(device: &mut Device<'_>, mode: Mode, bias: &[f64]) -> Vec<Values> {
    let mut evaluation = match mode {
        Mode::OperatingPoint => device.evaluate(bias),
        Mode::SmallSignal => device.evaluate_small_signal(bias),
        Mode::TransientStart => device.evaluate_transient(bias),
    }
    .unwrap();
    evaluation.residuals().unwrap()
}

/// The Jacobian at `bias`, each entry checked against central differences of
/// the residuals.
fn checked_jacobian(device: &mut Device<'_>, mode: Mode, bias: &[f64]) -> Vec<Vec<Values>> {
    let n = bias.len();
    let zero = Values {
        resistive: 0.0,
        reactive: 0.0,
    };
    let mut matrix = vec![vec![zero; n]; n];
    let mut evaluation = match mode {
        Mode::OperatingPoint => device.evaluate(bias),
        Mode::SmallSignal => device.evaluate_small_signal(bias),
        Mode::TransientStart => device.evaluate_transient(bias),
    }
    .unwrap();
    for ((row, col), value) in evaluation.jacobian().unwrap() {
        matrix[row][col] = value;
    }
    for col in 0..n {
        let mut moved = bias.to_vec();
        moved[col] += STEP;
        let above = residuals(device, mode, &moved);
        moved[col] -= 2.0 * STEP;
        let below = residuals(device, mode, &moved);
        for row in 0..n {
            let found = matrix[row][col];
            for (entry, high, low) in [
                (found.resistive, above[row].resistive, below[row].resistive),
                (found.reactive, above[row].reactive, below[row].reactive),
            ] {
                let difference = (high - low) / (2.0 * STEP);
                assert!(
                    (entry - difference).abs() <= FD_BOUND * (1.0 + entry.abs()),
                    "{mode:?} ({row}, {col}): {entry} against {difference}"
                );
            }
        }
    }
    matrix
}

#[test]
fn an_idt_is_an_unknown_with_the_equation_of_an_integrator() {
    // The argument and the initial value both depend on the bias.
    let source = INTEGRATOR.replace("idt(k * V(i),", "idt(k * V(i) * V(r),");
    let (_scratch, library) = compiled("idt", "integrator", &source);
    let descriptor = library.descriptor(0).unwrap();
    let (i, r, y) = (
        node(descriptor, "i"),
        node(descriptor, "r"),
        node(descriptor, "idt(0)"),
    );
    let mut device = Device::setup(
        descriptor,
        300.0,
        &[("k", 3.0), ("v0", 2.0), ("a", 0.5)],
        &[],
    )
    .unwrap();
    let mut bias = vec![0.0; device.unknowns().len()];
    (bias[i], bias[r], bias[y]) = (0.7, 1.5, 0.25);
    let initial = 2.0 + 0.5 * 1.5 * 1.5;

    for mode in [Mode::OperatingPoint, Mode::TransientStart] {
        let found = residuals(&mut device, mode, &bias)[y];
        assert_eq!(found.resistive, 0.25 - initial, "{mode:?}");
        assert_eq!(found.reactive, 0.25, "{mode:?}");
        let matrix = checked_jacobian(&mut device, mode, &bias);
        assert_eq!(matrix[y][y].resistive, 1.0);
        assert_eq!(matrix[y][r].resistive, -2.0 * 0.5 * 1.5);
        assert_eq!(matrix[y][i].resistive, 0.0);
    }

    let found = residuals(&mut device, Mode::SmallSignal, &bias)[y];
    assert_eq!(found.resistive, -(3.0 * 0.7 * 1.5));
    let matrix = checked_jacobian(&mut device, Mode::SmallSignal, &bias);
    assert_eq!(matrix[y][y].resistive, 0.0);
    assert_eq!(matrix[y][y].reactive, 1.0);
    assert_eq!(matrix[y][i].resistive, -3.0 * 1.5);
    assert_eq!(matrix[y][r].resistive, -3.0 * 0.7);
}

#[test]
fn an_idt_without_an_initial_value_has_one_equation_and_an_unused_arm_none() {
    let (_scratch, library) = compiled("idt", "follower", FOLLOWER);
    let descriptor = library.descriptor(0).unwrap();
    let y = node(descriptor, "idt(0)");
    let mut bias = vec![0.0; descriptor.nodes().count()];
    bias[0] = 0.5;
    bias[y] = 0.25;
    for on in [1.0, 0.0] {
        let mut device = Device::setup(descriptor, 300.0, &[("on", on)], &[]).unwrap();
        for mode in [Mode::OperatingPoint, Mode::SmallSignal] {
            let found = residuals(&mut device, mode, &bias)[y];
            let matrix = checked_jacobian(&mut device, mode, &bias);
            if on == 1.0 {
                assert_eq!(found.resistive, -1e6 * 0.5);
                assert_eq!(found.reactive, 0.25);
                assert_eq!(matrix[y][y].resistive, 0.0);
                assert_eq!(matrix[y][y].reactive, 1.0);
            } else {
                // The row is `y = 0`: not singular.
                assert_eq!(found.resistive, 0.25);
                assert_eq!(found.reactive, 0.0);
                assert_eq!(matrix[y][y].resistive, 1.0);
                assert_eq!(matrix[y][y].reactive, 0.0);
            }
        }
    }
}

#[test]
fn an_idt_in_an_operand_runs_whether_the_operand_is_read() {
    for expr in [
        "(V(i) > 0.5) && (idt(V(i), 0.0) > 1.0)",
        r#"(V(i) > 0.5) || (idt($limit(V(i), "pnjlim", 0.025, 0.6), 0.0) > 1.0)"#,
        // A condition of `? :` around `idt` is constant: here the parameter
        // `a`, zero, leaves the first arm unread and then the second.
        r#"a != 0.0 ? idt($limit(V(i), "pnjlim", 0.025, 0.6), 0.0) : 0.0"#,
        "a == 0.0 ? 0.0 : idt(V(i), 0.0)",
    ] {
        let source = INTEGRATOR.replace("idt(k * V(i), v0 + a * V(r) * V(r))", expr);
        let (_scratch, library) = compiled("idt", "integrator", &source);
        let descriptor = library.descriptor(0).unwrap();
        let (i, y) = (node(descriptor, "i"), node(descriptor, "idt(0)"));
        let mut device = Device::setup(descriptor, 300.0, &[], &[]).unwrap();
        // One bias on each side of the condition.
        for voltage in [0.25, 0.75] {
            let mut bias = vec![0.0; device.unknowns().len()];
            (bias[i], bias[y]) = (voltage, 2.0);
            let found = residuals(&mut device, Mode::SmallSignal, &bias)[y];
            assert_eq!(found.resistive, -voltage, "{expr}");
            assert_eq!(found.reactive, 2.0, "{expr}");
        }
    }
}

#[test]
fn a_limited_integrand_and_its_jacobian_follow_the_same_path() {
    let source = include_str!("fixtures/idt/operands.va");
    let (_scratch, library) = compiled("idt", "operands", source);
    let descriptor = library.descriptor(0).unwrap();
    let (i, e, y) = (
        node(descriptor, "i"),
        node(descriptor, "e"),
        node(descriptor, "idt(0)"),
    );
    let mut device = Device::setup(descriptor, 300.0, &[], &[]).unwrap();
    let mut bias = vec![0.0; device.unknowns().len()];
    (bias[i], bias[y]) = (0.1, 2.0);
    for enable in [0.0, 1.0] {
        bias[e] = enable;
        let matrix = checked_jacobian(&mut device, Mode::SmallSignal, &bias);
        assert_eq!(matrix[y][i].resistive, -1e7);
        let row = residuals(&mut device, Mode::SmallSignal, &bias)[y];
        assert_eq!((row.resistive, row.reactive), (-1e6, 2.0));
    }
}

#[test]
fn the_integral_in_a_simparam_default_runs_only_when_the_parameter_is_missing() {
    // An executed callback stores its input voltage in the limiter's state.
    extern "C" fn passthrough(_: bool, _: *mut bool, voltage: f64, _: f64, _: f64, _: f64) -> f64 {
        voltage
    }
    let source =
        two_terminal(r#"V(o) <+ $simparam("gmin", idt($limit(V(i,o), "pnjlim", 0.025, 0.6)));"#);
    let (_scratch, library) = compiled("idt", "simparam", &source);
    assert!(library.set_limit_function("pnjlim", LimitCallback::Two(passthrough)));
    let descriptor = library.descriptor(0).unwrap();
    let y = node(descriptor, "idt(0)");
    let output_branch = node(descriptor, "I(o,<ground>)");
    for supplied in [false, true] {
        let params: &[(&str, f64)] = if supplied { &[("gmin", 0.0)] } else { &[] };
        let mut device = Device::setup_with(descriptor, 300.0, &[], &[], params).unwrap();
        let mut bias = vec![0.0; device.unknowns().len()];
        bias[node(descriptor, "i")] = 0.1;
        bias[y] = 0.25;
        let mut dc = device.evaluate_limited(&bias, false).unwrap();
        assert_eq!(dc.state(), &[if supplied { 0.0 } else { 0.1 }]);
        let rows = dc.residuals().unwrap();
        let row = rows[y];
        let matrix = checked_jacobian(&mut device, Mode::OperatingPoint, &bias);
        if supplied {
            assert_eq!((row.resistive, row.reactive), (0.25, 0.0));
            assert_eq!(matrix[y][y].resistive, 1.0);
            assert_eq!(rows[output_branch].resistive, 0.0);
        } else {
            assert_eq!((row.resistive, row.reactive), (-0.1, 0.25));
            assert_eq!(matrix[y][node(descriptor, "o")].resistive, 1.0);
            assert_eq!(rows[output_branch].resistive, -0.25);
        }
    }
}

#[test]
fn an_integral_in_a_bound_step_argument_runs_only_in_transient() {
    let source = two_terminal("V(o) <+ V(i); $bound_step(idt(V(i)));");
    let (_scratch, library) = compiled("idt", "bound_step", &source);
    let descriptor = library.descriptor(0).unwrap();
    let (i, y) = (node(descriptor, "i"), node(descriptor, "idt(0)"));
    let mut device = Device::setup(descriptor, 300.0, &[], &[]).unwrap();
    let mut bias = vec![0.0; device.unknowns().len()];
    (bias[i], bias[y]) = (0.1, 0.25);
    let mut dc = device.evaluate(&bias).unwrap();
    let row = dc.residuals().unwrap()[y];
    assert_eq!((row.resistive, row.reactive), (0.25, 0.0));
    assert_eq!(dc.bound_step(), Some(f64::INFINITY));
    let mut tran = device.evaluate_transient(&bias).unwrap();
    let row = tran.residuals().unwrap()[y];
    assert_eq!((row.resistive, row.reactive), (-0.1, 0.25));
    assert_eq!(tran.bound_step(), Some(0.25));
}

#[test]
fn a_message_samples_a_continuously_solved_integral() {
    let source = two_terminal(
        r#"
        $strobe("y=%g", idt($limit(V(i), "pnjlim", 0.025, 0.6), 2.0));
        V(o) <+ V(i);
    "#,
    );
    let (_scratch, library) = compiled("idt", "strobe", &source);
    let descriptor = library.descriptor(0).unwrap();
    let (i, y) = (node(descriptor, "i"), node(descriptor, "idt(0)"));
    let mut device = Device::setup(descriptor, 300.0, &[], &[]).unwrap();
    let mut bias = vec![0.0; device.unknowns().len()];
    (bias[i], bias[y]) = (0.1, 2.0);
    for reports in [0, 1, 1] {
        let row = residuals(&mut device, Mode::SmallSignal, &bias)[y];
        assert_eq!((row.resistive, row.reactive), (-0.1, 2.0));
        assert_eq!(device.messages().len(), reports);
    }
    assert_eq!(device.messages()[0].0, "y=2\n");
}

#[test]
fn a_charged_integrand_stamps_both_parts_of_its_equation() {
    let source = two_terminal("V(o) <+ idt(3 * V(i) + ddt(V(i)*V(i)), 2.0);");
    let (_scratch, library) = compiled("idt", "charged", &source);
    let descriptor = library.descriptor(0).unwrap();
    let (i, y) = (node(descriptor, "i"), node(descriptor, "idt(0)"));
    let mut device = Device::setup(descriptor, 300.0, &[], &[]).unwrap();
    let mut bias = vec![0.0; device.unknowns().len()];
    (bias[i], bias[y]) = (0.5, 2.0);
    let row = residuals(&mut device, Mode::SmallSignal, &bias)[y];
    assert_eq!((row.resistive, row.reactive), (-1.5, 1.75));
    let matrix = checked_jacobian(&mut device, Mode::SmallSignal, &bias);
    assert_eq!(
        (matrix[y][i].resistive, matrix[y][i].reactive),
        (-3.0, -1.0)
    );
    assert_eq!((matrix[y][y].resistive, matrix[y][y].reactive), (0.0, 1.0));
}

#[test]
fn the_name_of_the_unknown_differs_from_every_net() {
    let source = INTEGRATOR.replace(
        "electrical i, o, r;",
        "electrical i, o, r;\n  electrical \\IDT(0) , \\idt(0)_1 ;\n  \
         analog V(\\IDT(0) ) <+ 7.0;\n  analog V(\\idt(0)_1 ) <+ 7.0;",
    );
    let (_scratch, library) = compiled("idt", "integrator", &source);
    let names: Vec<_> = library
        .descriptor(0)
        .unwrap()
        .nodes()
        .map(|node| node.name().unwrap().to_ascii_lowercase())
        .collect();
    assert!(names.contains(&"idt(0)_2".to_owned()), "{names:?}");
    let mut unique = names.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), names.len(), "{names:?}");
}

/// What the lowering reports for the contribution `I(a, b) <+ expr;`.
fn lowered(expr: &str) -> (usize, String) {
    let text = format!(
        "`include \"disciplines.vams\"\n\
         module m(a, b);\n\
         inout a, b;\n\
         electrical a, b;\n\
         analog I(a, b) <+ {expr};\n\
         endmodule\n"
    );
    let out = preprocess_source("m.va", &text, &SourceOptions::default()).unwrap();
    let parsed = syntax::parse(&out, &syntax::Options::default());
    let analyzed = sema::analyze(parsed.items(), &sema::Options::default());
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
    let module = &analyzed.modules()[0];
    let lowered = ad::lower(module, &ad::Options::default());
    let report = lowered.render(&out);
    let count = lowered.integrals().len();
    if report.is_empty() {
        let differentiated = lowered.differentiate(module, &ad::Options::default());
        for index in 0..count {
            let row = Unknown::Integral(index);
            assert!(differentiated.jacobian().residual(row).is_some(), "{expr}");
        }
    }
    (count, report)
}

#[test]
fn every_call_adds_one_unknown() {
    for (expr, count) in [
        ("idt(V(a, b))", 1),
        ("idt(V(a, b), 1.0)", 1),
        ("idt(V(a, b)) + idt(V(a, b))", 2),
        ("idt(idt(V(a, b), 1.0))", 2),
        ("ddt(idt(V(a, b)))", 1),
    ] {
        assert_eq!(lowered(expr), (count, String::new()), "{expr}");
    }
}

#[test]
fn what_is_not_supported_is_reported_where_it_stands() {
    for (expr, column, message) in [
        ("idt(V(a, b), 0.0, 1)", 37, "a reset, its third argument"),
        (
            "idt(V(a, b), 0.0, 0, 1e-6)",
            40,
            "a tolerance, its fourth argument",
        ),
        (
            "idt(V(a, b), ddt(V(a, b)))",
            32,
            "is the initial value of `idt`",
        ),
    ] {
        let (_, report) = lowered(expr);
        let line = report
            .lines()
            .find(|line| line.contains(message))
            .unwrap_or_else(|| panic!("{expr}: {report}"));
        assert!(
            line.starts_with(&format!("m.va:5:{column}:")),
            "{expr}: {line}"
        );
    }
}
