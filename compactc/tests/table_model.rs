//! Inline $table_model data, VAMS-2023 §§4.2.14 and 9.21.

mod common;

use common::{compiled, place, Scratch};
use compactc::codegen::{self, Options};
use compactc::osdi::{eval_ret, log, Device, EvalError};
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
    format!(
        r#"`include "disciplines.vams"
module lookup(a,b);
  inout a,b; electrical a,b;
  parameter real k = 1;
  analog I(a) <+ {expression};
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

#[test]
fn a_reached_call_is_checked_even_when_its_result_is_overwritten() {
    let text = model("y").replace(
        "analog I(a) <+ y;",
        r#"real y;
  analog begin
    if (V(b) > 0) y = $table_model(V(a), '{0,1}, '{1,3}, "E");
    y = V(a);
    I(a) <+ y;
  end"#,
    );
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
