//! Inline $table_model data, VAMS-2023 §§4.2.14 and 9.21.

mod common;

use common::{compiled, place, Scratch};
use compactc::codegen::{self, Options};
use compactc::osdi::{eval_ret, log, Device, EvalError, Library};
use compactc_harness::{Analysis, Deck, Harness};

const RESISTOR: &str = include_str!("fixtures/analog/table_resistor.va");

#[test]
fn resistor_jacobian_matches_finite_differences_on_both_segments() {
    let (_dir, lib) = compiled("table", "resistor", RESISTOR);
    let mut dev = Device::setup(lib.descriptor(0).unwrap(), 300.0, &[], &[]).unwrap();
    for bias in [[-1.5, 0.0], [-0.25, 0.25], [0.5, 0.0], [1.5, -0.1]] {
        let check = dev.check_jacobian(&bias, Default::default()).unwrap();
        assert!(check.passed(), "{bias:?}: {check:?}");
    }
}

#[test]
fn ngspice_dc_matches_the_two_conductances_through_a_series_resistor() {
    let Some(harness) = Harness::for_test() else {
        return;
    };
    let dir = Scratch::new("table-dc");
    let library = dir.path().join("table_resistor.osdi");
    codegen::compile_source("table_resistor.va", RESISTOR, &library, &Options::default()).unwrap();
    let deck = Deck::new("piecewise linear table resistor")
        .pre_osdi(&library)
        .line(".model dut table_resistor")
        .line("V1 in 0 DC 0")
        .line("R1 in a 200")
        .line("N1 a 0 dut")
        .line(".options reltol=1e-12 abstol=1e-15 vntol=1e-12")
        .saves(["v(in)", "v(a)", "i(v1)"]);
    let plot = harness
        .run(
            &deck,
            &Analysis::Dc {
                source: "V1".into(),
                start: -2.0,
                stop: 2.0,
                step: 0.025,
            },
        )
        .unwrap();
    for name in ["v(in)", "v(a)", "i(v1)"] {
        let signal = plot.signal(name).unwrap();
        assert_eq!(signal.samples.len(), 161);
        for (&v, sample) in signal.sweep.iter().zip(signal.samples) {
            let g = if v < 0.0 { 1e-3 } else { 3e-3 };
            let a = v / (1.0 + 200.0 * g);
            let expected = match name {
                "v(in)" => v,
                "v(a)" => a,
                _ => -g * a,
            };
            assert!(
                (sample.re - expected).abs() <= 1e-9,
                "{name} at {v}: {sample:?} vs {expected}"
            );
        }
    }
}

fn model(expression: &str) -> String {
    with_analog(&format!("I(a) <+ {expression};"))
}

fn with_analog(statement: &str) -> String {
    format!(
        r#"`include "disciplines.vams"
module lookup(a,b);
  inout a,b; electrical a,b;
  parameter real k = 1;
  analog {statement}
endmodule
"#
    )
}

// Run the same hand-computed rows through the differentiated Rust DAG and
// the compiled descriptor. The expected triple is (current, d/da, d/db).
fn check(expression: &str, rows: &[([f64; 2], [f64; 3])], errors: &[[f64; 2]]) {
    use compactc::{ad, preproc, sema, syntax};
    let text = model(expression);
    let (_dir, lib) = compiled("table", "lookup", &text);
    let mut dev = Device::setup(lib.descriptor(0).unwrap(), 300.0, &[], &[]).unwrap();
    let source = preproc::preprocess_source("lookup.va", &text, &Default::default()).unwrap();
    let parsed = syntax::parse(&source, &Default::default());
    let analyzed = sema::analyze(parsed.items(), &Default::default());
    let module = &analyzed.modules()[0];
    let dag = ad::lower(module, &Default::default()).differentiate(module, &Default::default());
    let evaluate = |bias: [f64; 2]| {
        let mut inputs = ad::Inputs::new();
        for (index, branch) in module.branches.iter().enumerate() {
            let sema::Terminal::Node(pin) = branch.from else {
                unreachable!()
            };
            inputs.set(
                ad::Input::Probe {
                    branch: sema::BranchId(index),
                    side: sema::Side::Potential,
                },
                bias[pin.0],
            );
        }
        dag.lowered().evaluate(&inputs)
    };
    let jac = dag.jacobian();
    let a = sema::NodeId(0);
    let derivative = |i| jac.entry(a, sema::NodeId(i)).and_then(|e| e.static_part);
    for &(bias, expected) in rows {
        let result = evaluate(bias);
        assert!(!result.failed(), "{expression} at {bias:?}");
        let rust = [
            jac.residual(a).unwrap().static_part,
            derivative(0),
            derivative(1),
        ]
        .map(|node| node.map_or(0.0, |id| result.value(id).unwrap()));
        assert_eq!(rust, expected, "DAG {expression} at {bias:?}");
        let mut point = dev.evaluate(&bias).unwrap();
        let stamp = point.jacobian().unwrap();
        let entry = |i| stamp.get(&(0, i)).map_or(0.0, |value| value.resistive);
        let c = [point.residuals().unwrap()[0].resistive, entry(0), entry(1)];
        assert_eq!(c, expected, "OSDI {expression} at {bias:?}");
    }
    assert!(dev.messages().is_empty());
    for &bias in errors {
        assert!(evaluate(bias).failed(), "{expression} at {bias:?}");
        assert_eq!(
            dev.evaluate(&bias).err(),
            Some(EvalError::Evaluation(eval_ret::FATAL)),
            "{expression} at {bias:?}"
        );
        let (msg, level) = dev.messages().last().unwrap();
        assert_eq!(*level, log::LVL_FATAL);
        assert!(
            msg.contains("$table_model") && msg.contains("outside"),
            "{msg}"
        );
        // A previous error must not poison a later in-range evaluation.
        dev.evaluate(&rows[0].0).unwrap();
    }
}

#[test]
fn one_dimension_uses_the_right_slope_at_a_knot_and_honours_both_ends() {
    // An exact duplicate is ignored. The two segments have slopes 2 and 4.
    let call =
        |control| format!("$table_model(V(a), '{{-1,0,0,2}}, '{{-1,1,1,3*3}}, \"{control}\")");
    let inside = [
        ([-1.0, 0.0], [-1.0, 2.0, 0.0]),
        ([-0.5, 0.0], [0.0, 2.0, 0.0]),
        ([0.0, 0.0], [1.0, 4.0, 0.0]),
        ([1.0, 0.0], [5.0, 4.0, 0.0]),
        ([2.0, 0.0], [9.0, 4.0, 0.0]),
    ];
    let (lo, hi) = ([-2.0, 0.0], [3.0, 0.0]);
    check(&call("1E"), &inside, &[lo, hi]);
    for (control, low, high) in [
        ("", [-3.0, 2.0, 0.0], [13.0, 4.0, 0.0]),
        ("C", [-1.0, 0.0, 0.0], [9.0, 0.0, 0.0]),
        ("1CL", [-1.0, 0.0, 0.0], [13.0, 4.0, 0.0]),
    ] {
        let mut rows = inside.to_vec();
        rows.extend([(lo, low), (hi, high)]);
        check(&call(control), &rows, &[]);
    }
}

// Outer 0 has inner slopes 2 then 4. Outer 2 has slope 2 on a wider
// interval. Outer 4 is constant. The middle isoline has no sample at x=1.
fn surface(control: &str) -> String {
    format!(
        r#"$table_model(V(a), V(b),
        '{{0,0,0, 2,2, 4,4}},
        '{{0,1,3,-1,3, 0,3}},
        '{{0,2,10,4,12,12,12}}, "{control}")"#
    )
}

#[test]
fn unequal_isolines_interpolate_inner_values_and_slopes_before_outer_ones() {
    let inside = [
        ([0.0, 0.0], [0.0, 3.0, 2.0]),
        ([1.0, 0.5], [4.0, 3.0, 2.0]),
        ([1.0, 1.0], [5.0, 3.0, 3.0]),
        ([1.0, 2.0], [8.0, 2.0, 3.0]),
        ([2.0, 2.0], [10.0, 1.0, 2.0]),
        ([4.0, 3.0], [12.0, 0.0, 0.0]),
    ];
    let outside = [
        ([-1.0, 2.0], [4.0, 2.0, 5.0]),
        ([5.0, 2.0], [13.0, 1.0, -1.0]),
        ([1.0, -2.0], [-1.0, 3.0, 2.0]),
        ([1.0, 4.0], [14.0, 0.0, 3.0]),
    ];
    check(&surface("E,1EE"), &inside, &outside.map(|(bias, _)| bias));
    let mut linear = inside.to_vec();
    linear.extend(outside);
    check(&surface("1LL,;1"), &linear, &[]);
    check(
        &surface("1CL,LC"),
        &[
            ([-1.0, 2.0], [6.0, 0.0, 4.0]),
            ([1.0, 4.0], [11.0, 1.0, 0.0]),
            outside[1],
            outside[2],
        ],
        &[],
    );
    check(
        &surface("C,1C"),
        &[
            ([3.0, -0.5], [8.5, 3.5, 1.0]),
            ([5.0, 2.0], [12.0, 0.0, 0.0]),
        ],
        &[],
    );
    check(
        &format!("ddx({}, V(a))", surface(",")),
        &[
            ([1.0, 2.0], [2.0, 0.0, -1.0]),
            ([1.0, 0.5], [3.0, 0.0, 0.0]),
        ],
        &[],
    );
}

#[test]
fn extrapolation_errors_only_fire_on_the_selected_path() {
    check(
        r#"V(b) > 0 ? $table_model(V(a), '{0,1}, '{1,3}, "EC") : 4"#,
        &[
            ([-1.0, 0.0], [4.0, 0.0, 0.0]),
            ([2.0, 1.0], [3.0, 0.0, 0.0]),
        ],
        &[[-1.0, 1.0]],
    );
}

#[test]
fn invalid_tables_report_the_offending_column_entry_or_control() {
    for (args, location, reason) in [
        ("V(a), '{0,2,-1}, '{1,2,3}", "-1", "sorted"),
        (
            "V(a), V(b), '{1,1,0,0}, '{0,1,0,1}, '{1,2,3,4}",
            "0,0}",
            "sorted",
        ),
        (
            "V(a), V(b), '{0,0,1,1}, '{0,1,0,-2}, '{1,2,3,4}",
            "-2",
            "sorted",
        ),
        ("V(a), '{0,0,1}, '{0,3,4}", "3,4}", "duplicate"),
        ("V(a), '{0,1}, '{5}", "'{5}", "equal lengths"),
        (
            "V(a), V(b), '{0,0,1,1}, '{0,1,0,1}, '{3,4}",
            "'{3,4}",
            "equal lengths",
        ),
        ("V(a), '{0,0}, '{1,1}", "'{0,0}", "two distinct"),
        (
            "V(a), V(b), '{0,1,1,1}, '{0,1,2,3}, '{0,1,2,3}",
            "'{0,1,1,1",
            "two distinct",
        ),
        (
            "V(a), V(b), '{0,0,0,0}, '{0,1,2,3}, '{0,1,2,3}",
            "'{0,0",
            "two distinct",
        ),
        ("V(a), '{0,1}, '{k,2}", "k,2}", "parameter"),
        ("V(a), '{0,1}, '{1,V(b)}", "V(b)", "signal"),
        ("V(a), '{0,1}, '{1,sqrt(-1)}", "sqrt", "domain"),
        (r#"V(a), "curve.tbl", "1E""#, "\"curve.tbl\"", "file-based"),
        (r#"V(a), V(b), "curve.tbl""#, "\"curve.tbl\"", "file-based"),
        (r#"V(a), '{0,1}, '{3,5}, "2""#, "\"2\"", "degree 1"),
        (r#"V(a), '{0,1}, '{3,5}, "3LL""#, "\"3LL\"", "degree 1"),
        (r#"V(a), '{0,1}, '{3,5}, "D""#, "\"D\"", "degree 1"),
        (r#"V(a), '{0,1}, '{3,5}, "I""#, "\"I\"", "degree 1"),
        (r#"V(a), '{0,1}, '{3,5}, "1Q""#, "\"1Q\"", "extrapolation"),
        (r#"V(a), '{0,1}, '{3,5}, "1CCC""#, "\"1CCC\"", "at most two"),
        (r#"V(a), '{0,1}, '{3,5}, "1,1""#, "\"1,1\"", "per input"),
        (r#"V(a), '{0,1}, '{3,5}, "1;2""#, "\"1;2\"", "selector"),
        ("V(a), 1, 2, '{1,2}", "$table_model", "one or two"),
        ("V(a), '{0,1}", "'{0,1}", "inline columns"),
    ] {
        let text = model(&format!("$table_model({args})"));
        let error = codegen::c_source_text("bad.va", &text, &Options::default())
            .unwrap_err()
            .to_string();
        let (line, col) = place(&text, location);
        assert!(
            error
                .lines()
                .any(|s| s.contains(&format!("bad.va:{line}:{col}: error:"))
                    && s.contains("$table_model")
                    && s.contains(reason)),
            "{args} at {line}:{col} ({reason}): {error}"
        );
    }
}

#[test]
fn descriptor_data_precedes_setup_and_eval_and_is_shared_by_the_partials() {
    let text = model(&format!(
        "{} + $table_model(V(a), '{{0,1}}, '{{1234,5678}}, \"1L\")",
        surface("1,1")
    ));
    let c = codegen::c_source_text("tables.va", &text, &Options::default()).unwrap();
    let (data, callbacks) = c.split_once("static void m0_setup_model(").unwrap();
    assert_eq!(
        data.matches("static const CompactcTable m0_table_").count(),
        2
    );
    assert_eq!(data.matches(".values = (const double[])").count(), 2);
    assert_eq!(c.matches("5678.0").count(), 1);
    assert!(data.contains("5678.0"));
    assert!(!callbacks.contains("(const double[]){"));
    assert_eq!(
        callbacks
            .matches("compactc_table_model(&m0_table_0,")
            .count(),
        3
    );
    assert_eq!(
        callbacks
            .matches("compactc_table_model(&m0_table_1,")
            .count(),
        2
    );
}

#[test]
fn setup_uses_the_live_coordinate_parameter_and_reports_extrapolation() {
    let text = model("y").replace(
        "analog I(a)",
        r#"real y;
  analog initial y = $table_model(k, '{0,1}, '{1,5}, "E");
  analog I(a)"#,
    );
    let (_dir, lib) = compiled("table", "setup", &text);
    let descriptor = lib.descriptor(0).unwrap();
    let mut dev = Device::setup(descriptor, 300.0, &[("k", 0.25)], &[]).unwrap();
    assert_eq!(
        dev.evaluate(&[0.0, 0.0]).unwrap().residuals().unwrap()[0].resistive,
        2.0
    );
    let error = Device::setup(descriptor, 300.0, &[("k", 2.0)], &[])
        .err()
        .unwrap();
    let EvalError::Setup {
        flags, messages, ..
    } = error
    else {
        panic!("{error}")
    };
    assert_eq!(flags, eval_ret::FATAL);
    assert!(messages
        .iter()
        .any(|(msg, lvl)| msg.contains("$table_model") && *lvl == log::LVL_FATAL));
}

#[test]
fn the_chain_rule_adds_both_paths_from_a_shared_probe() {
    // At (outer, inner) = (1, 2), the two partials are 2 and 3.
    let expression = surface("1,1").replace("V(a), V(b)", "2 * V(a), V(a) + V(b)");
    check(&expression, &[([0.5, 1.5], [8.0, 7.0, 3.0])], &[]);
}

// The first value of `y` is dead. Only its check can keep the call.
fn overwritten(control: &str) -> String {
    model("y").replace(
        "analog I(a) <+ y;",
        &format!(
            r#"real y;
  analog begin
    if (V(b) > 0) y = $table_model(V(a), '{{0,1}}, '{{1,3}}, "{control}");
    y = V(a);
    I(a) <+ y;
  end"#
        ),
    )
}

#[test]
fn a_reached_call_is_checked_even_when_its_result_is_overwritten() {
    let text = overwritten("E");
    let (_dir, lib) = compiled("table", "unused", &text);
    let mut dev = Device::setup(lib.descriptor(0).unwrap(), 300.0, &[], &[]).unwrap();
    dev.evaluate(&[2.0, -1.0]).unwrap();
    assert!(dev.messages().is_empty());
    assert_eq!(
        dev.evaluate(&[2.0, 1.0]).err(),
        Some(EvalError::Evaluation(eval_ret::FATAL))
    );
    assert!(dev.messages()[0].0.contains("$table_model"));
}

#[test]
fn an_exact_outer_sample_reads_only_its_own_isoline() {
    // Inner domains [0,2] and [1,2]. The outer input is constant.
    let fixed = |outer: &str| {
        format!("$table_model({outer}, V(b), '{{0,0,1,1}}, '{{0,2,1,2}}, '{{4,8,6,10}}, \"C,E\")")
    };
    check(
        &fixed("0"),
        &[
            ([0.0, 0.0], [4.0, 0.0, 2.0]),
            ([0.0, 0.5], [5.0, 0.0, 2.0]),
            ([0.0, 2.0], [8.0, 0.0, 2.0]),
        ],
        &[[0.0, -0.5], [0.0, 2.5]],
    );
    check(
        &fixed("1"),
        &[
            ([0.0, 1.0], [6.0, 0.0, 4.0]),
            ([0.0, 2.0], [10.0, 0.0, 4.0]),
        ],
        &[[0.0, 0.5]],
    );
    // Between the isolines the second one is needed.
    check(
        &fixed("0.5"),
        &[([0.0, 1.0], [6.0, 0.0, 3.0])],
        &[[0.0, 0.5]],
    );
    // The outer slope at the sample needs the neighbour as well, and cannot
    // be a silent `nan` in the Jacobian. Constant extension has none.
    check(
        &fixed("V(a)"),
        &[
            ([0.0, 1.0], [6.0, 0.0, 2.0]),
            ([-1.0, 0.5], [5.0, 0.0, 2.0]),
        ],
        &[[0.0, 0.5], [0.5, 0.5], [1.0, 0.5]],
    );
}

#[test]
fn the_outer_slope_takes_the_left_segment_where_the_right_one_is_forbidden() {
    let call = r#"$table_model(V(a), V(b),
        '{0,0,1,1,2,2}, '{0,2,0,2,1,2}, '{0,2,3,7,9,9}, "1E,1E")"#;
    check(
        call,
        &[([1.0, 0.5], [4.0, 3.5, 2.0]), ([1.0, 1.0], [5.0, 4.0, 2.0])],
        &[[1.5, 0.5], [2.0, 0.5]],
    );
}

#[test]
fn an_outer_slope_is_checked_only_where_something_reads_it() {
    let surface = "$table_model(V(a), V(b), '{0,0,1,1}, '{0,2,1,2}, '{4,8,6,10}, \"C,E\")";
    for (value, fatal) in [
        (surface.to_owned(), false),
        (format!("ddx({surface}, V(a))"), true),
    ] {
        let text = model("y").replace(
            "analog I(a) <+ y;",
            &format!("real y;\n  analog begin y = {value}; $strobe(\"%g\", y); I(a) <+ V(b); end"),
        );
        let (_dir, lib) = compiled("table", "strobe", &text);
        let mut dev = Device::setup(lib.descriptor(0).unwrap(), 300.0, &[], &[]).unwrap();
        let error = dev.evaluate(&[0.0, 0.5]).err();
        let expected = fatal.then_some(EvalError::Evaluation(eval_ret::FATAL));
        assert_eq!(error, expected, "{value}");
    }
}

// At (1, 0.5) the first isoline supplies a value, but finding the outer
// slope would extrapolate on the second. At (0, 0.5) even the value fails.
const OUTER_SLOPE: &str =
    r#"ddx($table_model(V(a), V(b), '{1,1,2,2}, '{0,2,1,2}, '{4,8,6,10}, "E,E"), V(a))"#;

#[test]
fn a_strobe_checks_its_table_slope_only_on_the_first_repeat() {
    let text = with_analog(&format!(
        r#"begin I(a) <+ V(a); $strobe("%g", {OUTER_SLOPE}); end"#
    ));
    let (_dir, lib) = compiled("table", "strobe-slope", &text);
    for bias in [[0.0, 0.5], [1.0, 0.5]] {
        let mut dev = Device::setup(lib.descriptor(0).unwrap(), 300.0, &[], &[]).unwrap();
        dev.evaluate(&bias).unwrap();
        assert!(dev.messages().is_empty());
        assert_eq!(
            dev.evaluate(&bias).err(),
            Some(EvalError::Evaluation(eval_ret::FATAL)),
        );
        assert!(dev
            .messages()
            .iter()
            .any(|(msg, level)| *level == log::LVL_FATAL && msg.contains("$table_model")));
    }
    let mut dev = Device::setup(lib.descriptor(0).unwrap(), 300.0, &[], &[]).unwrap();
    dev.evaluate(&[1.5, 1.5]).unwrap();
    dev.evaluate(&[1.5, 1.5]).unwrap();
    assert_eq!(dev.messages(), &[("1\n".to_owned(), log::LVL_DISPLAY)]);
}

#[test]
fn a_step_bound_checks_its_table_slope_only_in_transient_analysis() {
    let text = with_analog(&format!(
        "begin I(a) <+ V(a); $bound_step({OUTER_SLOPE}); end"
    ));
    let (_dir, lib) = compiled("table", "bound-slope", &text);
    for bias in [[0.0, 0.5], [1.0, 0.5]] {
        let mut dev = Device::setup(lib.descriptor(0).unwrap(), 300.0, &[], &[]).unwrap();
        assert_eq!(
            dev.evaluate(&bias).unwrap().bound_step(),
            Some(f64::INFINITY)
        );
        assert!(dev.messages().is_empty());
        assert_eq!(
            dev.evaluate_transient(&bias).err(),
            Some(EvalError::Evaluation(eval_ret::FATAL)),
        );
        assert!(dev
            .messages()
            .iter()
            .any(|(msg, level)| *level == log::LVL_FATAL && msg.contains("$table_model")));
    }
    let mut dev = Device::setup(lib.descriptor(0).unwrap(), 300.0, &[], &[]).unwrap();
    assert_eq!(
        dev.evaluate_transient(&[1.5, 1.5]).unwrap().bound_step(),
        Some(1.0)
    );
}

#[test]
fn finite_samples_of_opposite_sign_do_not_overflow() {
    let call = |xs, ys| format!("$table_model(V(a), '{{{xs}}}, '{{{ys}}}, \"E\")");
    let huge = "-1e308,1e308";
    check(
        &call(huge, huge),
        &[
            ([0.0, 0.0], [0.0, 1.0, 0.0]),
            ([-1e308, 0.0], [-1e308, 1.0, 0.0]),
            ([5e307, 0.0], [5e307, 1.0, 0.0]),
        ],
        &[[1.1e308, 0.0]],
    );
    check(
        &call(huge, "-1,1"),
        &[
            ([0.0, 0.0], [0.0, 1e-308, 0.0]),
            ([5e307, 0.0], [0.5, 1e-308, 0.0]),
        ],
        &[],
    );
    check(
        &call("-2,2", huge),
        &[
            ([0.0, 0.0], [0.0, 5e307, 0.0]),
            ([1.0, 0.0], [5e307, 5e307, 0.0]),
        ],
        &[],
    );
    // The same on the outer axis, and beyond both ends.
    check(
        "$table_model(V(a), V(b), '{-1e308,-1e308,1e308,1e308}, '{0,1,0,1}, '{-1e308,-1e308,1e308,1e308})",
        &[
            ([0.0, 0.5], [0.0, 1.0, 0.0]),
            ([1.5e308, 0.5], [1.5e308, 1.0, 0.0]),
            ([-1.5e308, 0.5], [-1.5e308, 1.0, 0.0]),
        ],
        &[],
    );
}

#[test]
fn a_lookup_that_is_not_a_number_is_no_extrapolation_error() {
    // The slope overflows, but the value between the samples does not.
    let steep = "$table_model(V(a), '{0,1e-10}, '{-1e308,1e308}, \"E\")";
    for (expression, bias) in [
        (steep, 5e-11),
        ("$table_model(sqrt(V(a)), '{0,1}, '{1,3}, \"E\")", -1.0),
    ] {
        let (_dir, lib) = compiled("table", "nan", &model(expression));
        let mut dev = Device::setup(lib.descriptor(0).unwrap(), 300.0, &[], &[]).unwrap();
        let current = dev.evaluate(&[bias, 0.0]).unwrap().residuals().unwrap()[0].resistive;
        if bias < 0.0 {
            assert!(current.is_nan(), "{expression}: {current}");
        } else {
            assert_eq!(current, 0.0, "{expression}");
        }
        assert!(dev.messages().is_empty());
    }
}

#[test]
fn only_the_tables_the_library_reads_are_written_under_strict_warnings() {
    let dir = Scratch::new("table-strict");
    for (name, text, tables) in [
        ("dead", overwritten("L"), 0),
        ("checked", overwritten("E"), 1),
        ("surface", model(&surface("E,1EE")), 1),
        (
            "initial",
            model("y").replace(
                "analog I(a)",
                r#"real y, z;
  analog initial begin
    z = $table_model(k, '{0,1}, '{1,7}, "L");
    y = $table_model(k, '{0,1}, '{1,5}, "L");
  end
  analog I(a)"#,
            ),
            1,
        ),
    ] {
        let c = codegen::c_source_text("strict.va", &text, &Options::default()).unwrap();
        let count = c.matches("static const CompactcTable ").count();
        assert_eq!(count, tables, "{name}");
        for cc in ["cc", "clang"] {
            if cc == "clang"
                && std::process::Command::new(cc)
                    .arg("--version")
                    .output()
                    .is_err()
            {
                continue;
            }
            let options = Options {
                compiler: Some(cc.into()),
                c_flags: ["-Wall", "-Wextra", "-Werror", "-Wshadow"]
                    .map(Into::into)
                    .to_vec(),
                ..Options::default()
            };
            let library = dir.path().join(format!("{name}-{cc}.osdi"));
            codegen::compile_source("strict.va", &text, &library, &options)
                .unwrap_or_else(|error| panic!("{name} with {cc}: {error}"));
            Library::open(&library).unwrap();
        }
    }
}

// At (0, 0.5) the first isoline gives the value 5. Only the outer slope
// needs the second one, whose inner range starts at 1.
const STORED: &str = r#"y = $table_model(V(a), V(b), '{0,0,1,1}, '{0,2,1,2}, '{4,8,6,10}, "C,E");"#;

fn stored(statements: &str) -> String {
    with_analog(&format!("begin {STORED} {statements} end"))
        .replace("  analog", "  real y;\n  analog")
}

#[test]
fn a_derivative_of_a_stored_lookup_is_checked_only_where_it_runs() {
    let fatal = Some(EvalError::Evaluation(eval_ret::FATAL));
    for (name, task) in [
        ("bound", "$bound_step(ddx(y, V(a)));"),
        ("bound-value", "$bound_step(y);"),
        ("strobe", r#"$strobe("%g", ddx(y, V(a)));"#),
        ("arm", "if (V(b) > 0.75) $bound_step(ddx(y, V(a)));"),
    ] {
        let (_dir, lib) = compiled("table", name, &stored(&format!("I(a) <+ 1m*V(a); {task}")));
        let setup = || Device::setup(lib.descriptor(0).unwrap(), 300.0, &[], &[]).unwrap();
        // The first DC evaluation runs no task.
        let mut dev = setup();
        dev.evaluate(&[0.0, 0.5]).unwrap();
        assert!(dev.messages().is_empty(), "{name}");
        // The value itself is checked where the lookup runs.
        assert_eq!(dev.evaluate(&[0.0, -0.5]).err(), fatal, "{name}");
        let mut dev = setup();
        match name {
            "bound" => {
                assert_eq!(dev.evaluate_transient(&[0.0, 0.5]).err(), fatal);
                let step = dev.evaluate_transient(&[0.0, 1.5]).unwrap().bound_step();
                assert_eq!(step, Some(1.0));
            }
            "bound-value" => {
                let step = dev.evaluate_transient(&[0.0, 0.5]).unwrap().bound_step();
                assert_eq!(step, Some(5.0));
            }
            "strobe" => {
                dev.evaluate(&[0.0, 0.5]).unwrap();
                assert_eq!(dev.evaluate(&[0.0, 0.5]).err(), fatal);
            }
            _ => {
                dev.evaluate_transient(&[0.0, 0.5]).unwrap();
                assert_eq!(dev.evaluate_transient(&[0.0, 0.8]).err(), fatal);
            }
        }
    }
}

#[test]
fn the_jacobian_checks_a_stored_lookup_only_in_the_selected_arm() {
    let text = stored("I(a) <+ (V(b) > 0.75 ? y : 1m*V(a));");
    let (_dir, lib) = compiled("table", "jacobian-arm", &text);
    let mut dev = Device::setup(lib.descriptor(0).unwrap(), 300.0, &[], &[]).unwrap();
    let mut point = dev.evaluate(&[0.0, 0.5]).unwrap();
    assert_eq!(point.jacobian().unwrap()[&(0, 0)].resistive, 1e-3);
    assert!(dev.messages().is_empty());
    assert_eq!(
        dev.evaluate(&[0.0, 0.8]).err(),
        Some(EvalError::Evaluation(eval_ret::FATAL))
    );
}

#[test]
fn ngspice_dc_ignores_the_step_bound_of_a_stored_lookup() {
    let Some(harness) = Harness::for_test() else {
        return;
    };
    let dir = Scratch::new("table-bound-dc");
    let library = dir.path().join("bound.osdi");
    let text = stored("I(a) <+ 1m*V(a); $bound_step(ddx(y, V(a)));");
    codegen::compile_source("bound.va", &text, &library, &Options::default()).unwrap();
    let deck = Deck::new("step bound of a stored table slope")
        .pre_osdi(&library)
        .line(".model dut lookup")
        .line("V1 a 0 DC 0")
        .line("V2 b 0 DC 0.5")
        .line("N1 a b dut")
        .saves(["v(a)", "i(v1)"]);
    let sweep = Analysis::Dc {
        source: "V1".into(),
        start: -0.5,
        stop: 0.0,
        step: 0.25,
    };
    let plot = harness.run(&deck, &sweep).unwrap();
    let current = plot.signal("i(v1)").unwrap();
    assert_eq!(current.samples.len(), 3);
    for (&v, sample) in current.sweep.iter().zip(current.samples) {
        assert!((sample.re + 1e-3 * v).abs() <= 1e-9, "{v}: {sample:?}");
    }
}

#[test]
fn an_inner_nan_does_not_hide_an_outer_range_violation() {
    let text = stored("I(a) <+ y;").replace(
        STORED,
        r#"y = $table_model(V(a), sqrt(V(b)), '{1,1,2,2}, '{0,2,1,2}, '{4,8,6,10}, "E,L");"#,
    );
    let (_dir, lib) = compiled("table", "inner-nan", &text);
    let mut dev = Device::setup(lib.descriptor(0).unwrap(), 300.0, &[], &[]).unwrap();
    let current = dev.evaluate(&[1.5, -1.0]).unwrap().residuals().unwrap()[0].resistive;
    assert!(current.is_nan(), "{current}");
    assert!(dev.messages().is_empty());
    check(
        r#"$table_model(V(a), sqrt(V(b)), '{1,1,2,2}, '{0,2,1,2}, '{4,8,6,10}, "E,L")"#,
        &[([1.0, 1.0], [6.0, 0.0, 1.0])],
        &[[2.5, -1.0], [2.5, 1.0], [0.5, -1.0]],
    );
}

#[test]
fn a_value_near_a_small_sample_keeps_its_sign_and_size() {
    for (xs, ys) in [("-1,1e-18", "1,1e-18"), ("-1e-18,1", "1e-18,1")] {
        let table = format!("$table_model(V(a), '{{{xs}}}, '{{{ys}}})");
        // 1e-18 / 2e-18, where a lost sample would divide by zero.
        for (expression, expected) in [(table.clone(), 2e-18), (format!("1e-18/{table}"), 0.5)] {
            let (_dir, lib) = compiled("table", "small", &model(&expression));
            let mut dev = Device::setup(lib.descriptor(0).unwrap(), 300.0, &[], &[]).unwrap();
            let current = dev.evaluate(&[0.0, 0.0]).unwrap().residuals().unwrap()[0].resistive;
            assert!(
                (current / expected - 1.0).abs() < 1e-15,
                "{expression}: {current}"
            );
        }
    }
}

#[test]
fn a_based_sample_is_promoted_to_real_with_its_sign() {
    let big = 2147483648.0;
    for (sample, value) in [
        ("32'h8000_0000", big),
        ("32'sh8000_0000", -big),
        ("32'h8000_0000 + 0", -big),
    ] {
        check(
            &format!("$table_model(V(a), '{{0.0,1.0}}, '{{0.0,{sample}}})"),
            &[([1.0, 0.0], [value, value, 0.0])],
            &[],
        );
    }
    // As a coordinate, the unsigned literal sorts after zero.
    check(
        "$table_model(V(a), '{0,32'h8000_0000}, '{0,32'h8000_0000})",
        &[([1.0, 0.0], [1.0, 1.0, 0.0])],
        &[],
    );
}
