//! Loops that run when an instance is set up (5.9): a finger-count loop
//! against the same model with the loop written out by hand, at the generated
//! OSDI boundary and, with ngspice run as a black box, in the simulator.
//!
//! The ngspice test skips without it unless `COMPACTC_REQUIRE_NGSPICE` is set.

mod common;

use common::Scratch;
use compactc::codegen;
use compactc::osdi::{eval_ret, Device, EvalError, Library, Tolerance};
use compactc_harness::{Analysis, Compare, Deck, Harness};

const COUNTS: [usize; 3] = [1, 2, 7];

/// A model whose stress term sums over the fingers, `stress` being how the
/// sum is written. The sum stands inside conditionals on parameters, which
/// also give the count, and it scales a current and a charge.
fn model(name: &str, stress: &str) -> String {
    format!(
        "`include \"disciplines.vams\"\n\
         module {name}(p, n);\n\
         inout p, n;\n\
         electrical p, n;\n\
         (* type = \"instance\" *) parameter integer nf = 1 from [1:inf);\n\
         parameter integer sel = 1;\n\
         parameter real sa = 1.0 from [0:inf);\n\
         parameter real l = 0.5;\n\
         parameter real sd = 0.25;\n\
         integer nfi;\n\
         real loop, inv;\n\
         analog begin\n\
         nfi = 1;\n\
         if (sel > 0) nfi = nf;\n\
         inv = 0.0;\n\
         if (sa > 0.0) begin\n\
         {stress}\n\
         end\n\
         I(p, n) <+ 1e-3 * inv * V(p, n) * V(p, n) * V(p, n);\n\
         I(p, n) <+ ddt(1e-9 * inv * V(p, n) * V(p, n));\n\
         end\n\
         endmodule\n"
    )
}

const TERM: &str = "inv = inv + 1.0 / (sa + 0.5 * l + loop * (sd + l));";

fn loop_forms() -> [(&'static str, String); 3] {
    [
        (
            "while_form",
            format!("loop = 0; while (loop < (nfi - 0.5)) begin {TERM} loop = loop + 1.0; end"),
        ),
        (
            "for_form",
            format!("for (loop = 0; loop < nfi; loop = loop + 1.0) {TERM}"),
        ),
        (
            "repeat_form",
            format!("loop = 0; repeat (nfi) begin {TERM} loop = loop + 1.0; end"),
        ),
    ]
}

fn unrolled(count: usize) -> String {
    (0..count)
        .map(|finger| format!("loop = {finger}.0; {TERM}\n"))
        .collect()
}

fn compile(scratch: &Scratch, name: &str, text: &str) -> std::path::PathBuf {
    let output = scratch.path().join(format!("{name}.osdi"));
    // The warnings the generated C is held to (see `tests/codegen.rs`).
    let options = codegen::Options {
        c_flags: ["-Wall", "-Wextra", "-Werror", "-Wshadow"]
            .map(|flag| flag.into())
            .to_vec(),
        ..Default::default()
    };
    codegen::compile_source(&format!("{name}.va"), text, &output, &options).unwrap();
    output
}

/// Residuals or Jacobian entries, static and reactive.
type Parts = Vec<(f64, f64)>;

/// The residuals and the Jacobian of the first module at the voltages `bias`.
fn evaluate(device: &mut Device<'_>, bias: &[f64]) -> (Parts, Parts) {
    let mut point = device.evaluate(bias).unwrap();
    let residuals = point.residuals().unwrap();
    let jacobian = point.jacobian_entries(1.0).unwrap();
    let pairs = |values: Vec<compactc::osdi::Values>| {
        values
            .into_iter()
            .map(|value| (value.resistive, value.reactive))
            .collect()
    };
    (pairs(residuals), pairs(jacobian))
}

fn close(found: &[(f64, f64)], expected: &[(f64, f64)], what: &str) {
    assert_eq!(found.len(), expected.len(), "{what}");
    for (found, expected) in found.iter().zip(expected) {
        for (found, expected) in [(found.0, expected.0), (found.1, expected.1)] {
            assert!(
                (found - expected).abs() <= 1e-12 * expected.abs(),
                "{what}: {found} vs {expected}"
            );
        }
    }
}

#[test]
fn a_finger_count_loop_matches_the_loop_written_out_by_hand() {
    let scratch = Scratch::new("loops-fingers");
    for (name, stress) in loop_forms() {
        let looped = Library::open(compile(&scratch, name, &model(name, &stress))).unwrap();
        for count in COUNTS {
            let hand_name = format!("{name}_by_hand_{count}");
            let text = model(&hand_name, &unrolled(count));
            let hand = Library::open(compile(&scratch, &hand_name, &text)).unwrap();
            let instance = [("nf", count as f64)];
            let mut device =
                Device::setup(looped.descriptor(0).unwrap(), 300.15, &[], &instance).unwrap();
            let mut reference =
                Device::setup(hand.descriptor(0).unwrap(), 300.15, &[], &instance).unwrap();
            for bias in [[0.7, 0.0], [-1.3, 0.4]] {
                let (residuals, jacobian) = evaluate(&mut device, &bias);
                let (expected_residuals, expected_jacobian) = evaluate(&mut reference, &bias);
                assert!(expected_residuals[0].0 != 0.0 && expected_jacobian[0].1 != 0.0);
                close(&residuals, &expected_residuals, &hand_name);
                close(&jacobian, &expected_jacobian, &hand_name);
                // Against finite differences of the residuals.
                let tolerance = Tolerance {
                    absolute: 1e-8,
                    relative: 1e-6,
                };
                let report = device.check_jacobian(&bias, tolerance).unwrap();
                assert!(report.passed(), "{hand_name}: {report:?}");
            }
        }
    }
}

/// A module whose conductance is `x` after `body` ran at setup.
fn conductance(body: &str) -> String {
    format!(
        "`include \"disciplines.vams\"\nmodule m(p, n);\ninout p, n;\nelectrical p, n;\n\
         parameter real r = 3.0;\nparameter integer k = 2;\ninteger i, j;\nreal x;\n\
         analog begin\nx = 0.0;\n{body}\nI(p, n) <+ x * V(p, n);\nend\nendmodule\n"
    )
}

#[test]
fn loops_on_temperature_given_parameters_and_setup_values_run_at_setup() {
    let scratch = Scratch::new("loops-setup");
    for (index, (body, model, expected)) in [
        // 300.15 K: i = 0 to 3.
        (
            "for (i = 0; i < $temperature / 100.0; i = i + 1) x = x + 1.0;",
            vec![],
            4.0,
        ),
        ("while (x < 1000.0 * $vt) x = x + 1.0;", vec![], 26.0),
        ("repeat (2 + $param_given(r)) x = x + 1.0;", vec![], 2.0),
        (
            "repeat (2 + $param_given(r)) x = x + 1.0;",
            vec![("r", 5.0)],
            3.0,
        ),
        // The first tests are known when compiling, the later ones are not.
        (
            "i = 0; while (i < 2 + k) begin x = x + 2.0; i = i + 1; end",
            vec![],
            8.0,
        ),
        // Loops nested in loops, with counts that depend on the outer one.
        (
            "for (i = 0; i < k + 1; i = i + 1) for (j = 0; j < i; j = j + 1) x = x + 1.0;",
            vec![("k", 3.0)],
            6.0,
        ),
        // A negative count runs no iteration.
        ("x = 7.0; repeat (k - 5) x = x + 1.0;", vec![], 7.0),
        // An integer operation the loop guards is not run.
        (
            "i = k; while (i > 0) begin x = x + 6 / i; i = i - 1; end",
            vec![],
            9.0,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let name = format!("setup_{index}");
        let library = Library::open(compile(&scratch, &name, &conductance(body))).unwrap();
        let mut device =
            Device::setup(library.descriptor(0).unwrap(), 300.15, &model, &[]).unwrap();
        let (residuals, jacobian) = evaluate(&mut device, &[2.0, 0.0]);
        assert_eq!(residuals[0].0, 2.0 * expected, "{body}");
        assert_eq!(jacobian[0].0, expected, "{body}");
    }
}

#[test]
fn a_setup_loop_shares_subexpressions_with_setup_values_and_its_guards() {
    let scratch = Scratch::new("loops-shared");
    // `r * 3.0 + 1.0` is computed for a setup value, for both conditions
    // around the loop, before it, and in it: each in a C scope of its own.
    let text = "`include \"disciplines.vams\"\nmodule m(p, n);\ninout p, n;\n\
        electrical p, n;\nparameter real r = 3.0;\nreal base, x;\ninteger i;\n\
        analog initial base = r * 3.0 + 1.0;\n\
        analog begin\nx = r * 3.0 + 1.0;\n\
        if (r * 3.0 + 1.0 > 0.0) if (r * 3.0 + 1.0 < 100.0)\n\
        for (i = 0; i < r * 3.0 + 1.0; i = i + 1) x = x + r * 3.0 + 1.0;\n\
        I(p, n) <+ (x + base) * V(p, n);\nend\nendmodule\n";
    let library = Library::open(compile(&scratch, "shared", text)).unwrap();
    let mut device = Device::setup(library.descriptor(0).unwrap(), 300.15, &[], &[]).unwrap();
    let (_, jacobian) = evaluate(&mut device, &[2.0, 0.0]);
    // 10 before the loop, 10 iterations of 10, and 10 in `base`.
    assert_eq!(jacobian[0].0, 120.0);
}

#[test]
fn a_loop_that_does_not_end_stops_at_the_iteration_limit() {
    let scratch = Scratch::new("loops-limit");
    for (index, body) in [
        "while (r > 0.0) x = x + 1.0;",
        // The limit holds over the loops together.
        "for (i = 0; i < k + 2000; i = i + 1) for (j = 0; j < k + 2000; j = j + 1) x = x + 1.0;",
        "repeat (k * 1000000) x = x + 1.0;",
    ]
    .into_iter()
    .enumerate()
    {
        let name = format!("endless_{index}");
        let library = Library::open(compile(&scratch, &name, &conductance(body))).unwrap();
        let error = Device::setup(library.descriptor(0).unwrap(), 300.15, &[], &[]).err();
        let Some(EvalError::Setup {
            stage,
            flags,
            messages,
            ..
        }) = error
        else {
            panic!("{body}: {error:?}");
        };
        assert_eq!(
            (stage, flags),
            ("setup_instance", eval_ret::FATAL),
            "{body}"
        );
        let text = format!("{messages:?}");
        assert!(
            text.contains("did not end within 1000000 iterations"),
            "{body}: {text}"
        );
    }
}

#[test]
fn ngspice_gives_the_finger_count_loop_the_operating_point_of_the_loop_written_out() {
    let Some(harness) = Harness::for_test() else {
        return;
    };
    let scratch = Scratch::new("ngspice-loops");
    let [(_, stress), ..] = loop_forms();
    let looped = compile(&scratch, "fingers", &model("fingers", &stress));
    for count in COUNTS {
        let hand_name = format!("by_hand_{count}");
        let hand = compile(&scratch, &hand_name, &model(&hand_name, &unrolled(count)));
        // A device behind 100 ohm, swept in voltage.
        let deck = |library: &std::path::Path, module: &str| {
            Deck::new("fingers")
                .pre_osdi(library)
                .line("V1 in 0 1")
                .line("R1 in a 100")
                .line(format!("N1 a 0 d nf={count}"))
                .line(format!(".model d {module}"))
                .saves(["i(v1)", "v(a)"])
        };
        let sweep = Analysis::Dc {
            source: "V1".to_owned(),
            start: 0.5,
            stop: 2.0,
            step: 0.5,
        };
        let reference = harness.run(&deck(&hand, &hand_name), &sweep).unwrap();
        let candidate = harness.run(&deck(&looped, "fingers"), &sweep).unwrap();
        let report = Compare::new(compactc_harness::Tolerance::new(1e-12, 1e-9))
            .selected(&reference, &candidate, &["i(v1)", "v(a)"])
            .unwrap();
        eprintln!("fingers = {count}: {report}");
        assert!(report.passes(), "{report}");
    }
}

/// Loops in analog functions, which the condition of a loop and an
/// assignment call.
#[test]
fn loops_in_functions_of_a_condition_and_of_an_assignment_compile() {
    let scratch = Scratch::new("loops-functions");
    let text = "`include \"disciplines.vams\"\n\
         module m(p, n);\ninout p, n;\nelectrical p, n;\n\
         parameter integer k = 2;\ninteger i, s;\n\
         analog function integer count;\ninput n; integer n;\ninteger t;\n\
         begin t = 0; repeat (600) t = t + 1; count = n + t; end\nendfunction\n\
         analog function integer sum;\ninput n; integer n;\ninteger t;\n\
         begin t = 0; repeat (n) t = t + 1; sum = t; end\nendfunction\n\
         analog begin\ni = 0;\nwhile (i < count(k)) i = i + 1;\n\
         s = sum(k);\n$strobe(\"%d\", s);\nI(p, n) <+ i * V(p, n);\nend\nendmodule\n";
    let library = Library::open(compile(&scratch, "functions", text)).unwrap();
    let mut device = Device::setup(library.descriptor(0).unwrap(), 300.15, &[], &[]).unwrap();
    let (residuals, _) = evaluate(&mut device, &[1.0, 0.0]);
    assert_eq!(residuals[0].0, 602.0);
}

/// A loop under a false condition computes neither its count nor the
/// conditions inside that one.
#[test]
fn a_loop_that_is_not_reached_computes_nothing() {
    let scratch = Scratch::new("loops-unreached");
    for (name, body) in [
        ("count", "if (enable) repeat (sqrt(a)) x = x + 1.0;"),
        (
            "guard",
            "if (enable) if (sqrt(a) > 0.0) repeat (k) x = x + 1.0;",
        ),
    ] {
        let text = format!(
            "`include \"disciplines.vams\"\n\
             module m(p, n);\ninout p, n;\nelectrical p, n;\n\
             parameter integer enable = 0, k = 2;\nparameter real a = -1.0;\nreal x;\n\
             analog begin\nx = 1.0;\n{body}\nI(p, n) <+ x * V(p, n);\nend\nendmodule\n"
        );
        let library = Library::open(compile(&scratch, name, &text)).unwrap();
        // SAFETY: `feclearexcept` and `fetestexcept` only touch the
        // floating point flags of this thread.
        unsafe { feclearexcept(FE_INVALID) };
        let mut device = Device::setup(library.descriptor(0).unwrap(), 300.15, &[], &[]).unwrap();
        // SAFETY: as above.
        assert_eq!(unsafe { fetestexcept(FE_INVALID) }, 0, "{name}");
        let (residuals, _) = evaluate(&mut device, &[1.0, 0.0]);
        assert_eq!(residuals[0].0, 1.0, "{name}");
    }
}

/// `FE_INVALID` of `<fenv.h>`.
const FE_INVALID: std::ffi::c_int = 0x01;

extern "C" {
    fn feclearexcept(excepts: std::ffi::c_int) -> std::ffi::c_int;
    fn fetestexcept(excepts: std::ffi::c_int) -> std::ffi::c_int;
}
