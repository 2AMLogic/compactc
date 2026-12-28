//! Modified nodal equations, checked at the generated OSDI boundary.

mod common;

use common::{crate_dir, Scratch};
use compactc::codegen;
use compactc::osdi::{Device, Library, Tolerance};

/// A nonzero derivative in (row, column, resistive, reactive) order.
type Entry = (usize, usize, f64, f64);

fn check(
    fixture: &str,
    params: &[(&str, f64)],
    terminals: usize,
    bias: &[f64],
    residuals: &[(f64, f64)],
    entries: &[Entry],
) {
    let scratch = Scratch::new("branch-equations");
    let output = scratch.path().join("model.osdi");
    let source = crate_dir().join("tests/fixtures").join(fixture);
    codegen::compile(&source, &output, &codegen::Options::default()).unwrap();
    let library = Library::open(&output).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    assert_eq!(descriptor.raw().num_terminals as usize, terminals);
    assert_eq!(descriptor.raw().num_nodes as usize, bias.len());
    for (index, node) in descriptor.nodes().enumerate() {
        let flow = index >= terminals;
        assert_eq!(node.raw().is_flow, flow);
        assert_eq!(node.units(), Some(if flow { "A" } else { "V" }));
        // In the probe fixture the load is a flow source, whose row is a flow.
        let potential_row = flow && !(fixture == "osdi/current_probe.va" && index == 4);
        assert_eq!(
            node.residual_units(),
            Some(if potential_row { "V" } else { "A" })
        );
    }
    let mut device = Device::setup(descriptor, 300.0, params, &[]).unwrap();
    let mut point = device.evaluate(bias).unwrap();
    let found = point.residuals().unwrap();
    let stamp = point.jacobian().unwrap();
    let near = |actual: f64, expected: f64| {
        assert!(
            (actual - expected).abs() <= 1e-12,
            "{fixture}: {actual} vs {expected}"
        );
    };
    assert_eq!(found.len(), residuals.len());
    for (row, &(r, q)) in residuals.iter().enumerate() {
        near(found[row].resistive, r);
        near(found[row].reactive, q);
        for col in 0..bias.len() {
            let value = stamp.get(&(row, col)).copied().unwrap_or_default();
            let (_, _, dr, dq) = entries
                .iter()
                .copied()
                .find(|&(i, j, _, _)| (i, j) == (row, col))
                .unwrap_or((row, col, 0.0, 0.0));
            near(value.resistive, dr);
            near(value.reactive, dq);
        }
    }
    let report = device
        .check_jacobian(
            bias,
            Tolerance {
                absolute: 1e-8,
                relative: 1e-6,
            },
        )
        .unwrap();
    assert!(report.passed(), "{fixture}: {report:?}");
}

#[test]
fn potential_resistor_and_inductor_stamp_current_and_flux() {
    let incidence = [
        (0, 2, 1., 0.),
        (1, 2, -1., 0.),
        (2, 0, 1., 0.),
        (2, 1, -1., 0.),
    ];
    let mut entries = incidence.to_vec();
    entries.push((2, 2, -8., 0.));
    check(
        "analog/resistor.va",
        &[("r", 8.)],
        2,
        &[3., 1., 0.5],
        &[(0.5, 0.), (-0.5, 0.), (-2., 0.)],
        &entries,
    );
    entries[4] = (2, 2, 0., -0.002);
    check(
        "osdi/inductive.va",
        &[],
        2,
        &[3., 1., 0.5],
        &[(0.5, 0.), (-0.5, 0.), (2., -0.001)],
        &entries,
    );
}

#[test]
fn voltage_control_and_current_probes_have_off_diagonal_stamps() {
    check(
        "osdi/voltage_gain.va",
        &[],
        4,
        &[5., 3., 2., 1., 0.5],
        &[(0.5, 0.), (-0.5, 0.), (0., 0.), (0., 0.), (-1., 0.)],
        &[
            (0, 4, 1., 0.),
            (1, 4, -1., 0.),
            (4, 0, 1., 0.),
            (4, 1, -1., 0.),
            (4, 2, -3., 0.),
            (4, 3, 3., 0.),
        ],
    );
    // meter is a short to ground. The second current obeys
    // i_load - (2 i_meter + i_load/4) - d(i_meter/2)/dt = 0.
    // A separate output reads i_load.
    check(
        "osdi/current_probe.va",
        &[],
        3,
        &[5., 3., 2., 1., 0.5],
        &[(0.5, 0.), (1., 0.), (1., 0.), (2., 0.), (-1.625, -0.5)],
        &[
            (0, 4, 1., 0.),
            (1, 4, 2., 0.),
            (2, 3, 1., 0.),
            (3, 2, 1., 0.),
            (4, 4, 0.75, 0.),
            (4, 3, -2., -0.5),
        ],
    );
}

#[test]
fn a_switched_source_keeps_its_current_unknown_in_both_modes() {
    for r in [0., 2.] {
        let mut entries = vec![(0, 2, 1., 0.), (1, 2, -1., 0.)];
        let residual = if r == 0. {
            entries.extend([(2, 0, 1., 0.), (2, 1, -1., 0.)]);
            2.
        } else {
            entries.extend([(2, 0, -0.5, 0.), (2, 1, 0.5, 0.), (2, 2, 1., 0.)]);
            -0.5
        };
        check(
            "osdi/series_resistance.va",
            &[("r", r)],
            2,
            &[3., 1., 0.5],
            &[(0.5, 0.), (-0.5, 0.), (residual, 0.)],
            &entries,
        );
    }
}

#[test]
fn noise_drives_the_probed_current_and_obeys_source_type_changes() {
    let text = r#"`include "disciplines.vams"
        module noise_probe(p,n);
          inout p,n; electrical p,n;
          branch (p,n) path;
          parameter integer erase = 0;
          analog begin
            I(path) <+ flicker_noise(8, 1, "first");
            if (erase) V(path) <+ 3;
            I(path) <+ white_noise(3, "last");
            I(n) <+ 2 * I(path);
          end
        endmodule"#;
    let scratch = Scratch::new("branch-noise");
    let output = scratch.path().join("probe.osdi");
    codegen::compile_source("probe.va", text, &output, &Default::default()).unwrap();
    let library = Library::open(&output).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    for source in descriptor.noise_sources() {
        let pair = source.nodes();
        assert_eq!((pair.node_1, pair.node_2), (2, u32::MAX));
    }
    for (erase, first) in [(0., 4.), (1., 0.)] {
        let mut device = Device::setup(descriptor, 300., &[("erase", erase)], &[]).unwrap();
        let mut point = device.evaluate(&[5., 1., 0.25]).unwrap();
        assert_eq!(point.noise_densities(2.).unwrap(), [first, 3.]);
        // The last noise-only contribution selects flow, with zero DC value.
        assert_eq!(point.residuals().unwrap()[2].resistive, 0.25);
    }
}

#[test]
fn ngspice_solves_the_voltage_resistor_and_the_zero_resistance_limit() {
    use compactc_harness::{Analysis, Deck, Harness};

    let Some(harness) = Harness::for_test() else {
        return;
    };
    let scratch = Scratch::new("branch-resistance-op");
    let output = scratch.path().join("resistor.osdi");
    // Use a distinct type name for .model, since ngspice owns "resistor".
    let resistor = include_str!("fixtures/analog/resistor.va")
        .replace("module resistor(", "module potential_r(");
    codegen::compile_source("resistor.va", &resistor, &output, &Default::default()).unwrap();
    let base = Deck::new("series resistor operating point")
        .line("V1 in 0 2")
        .line("Rload out 0 12")
        .saves(["v(out)", "i(v1)"]);
    let run = |deck: Deck| {
        let raw = harness.run(&deck, &Analysis::Op).unwrap();
        ["v(out)", "i(v1)"].map(|name| raw.signal(name).unwrap().samples[0].re)
    };
    let reference = run(base.clone().line("R1 in out 8"));
    let compiled = run(base
        .clone()
        .pre_osdi(&output)
        .line("N1 in out test_r")
        .line(".model test_r potential_r r=8"));
    for (found, expected) in compiled.into_iter().zip(reference) {
        assert!((found - expected).abs() < 1e-9, "{found} vs {expected}");
    }
    let output = scratch.path().join("series.osdi");
    codegen::compile(
        &crate_dir().join("tests/fixtures/osdi/series_resistance.va"),
        &output,
        &Default::default(),
    )
    .unwrap();
    for r in [0., 8.] {
        let [v, i] = run(base
            .clone()
            .pre_osdi(&output)
            .line("N1 in out series")
            .line(format!(".model series series_resistance r={r}")));
        let current = 2. / (12. + r);
        assert!((v - 12. * current).abs() < 1e-9, "r={r}: v={v}");
        assert!((i + current).abs() < 1e-9, "r={r}: i={i}");
    }
}

#[test]
fn ngspice_solves_the_controlled_sources_in_the_declared_direction() {
    use compactc_harness::{Analysis, Deck, Harness};
    let Some(harness) = Harness::for_test() else {
        return;
    };
    let scratch = Scratch::new("controlled-sources");
    let output = scratch.path().join("controlled.osdi");
    let sources = concat!(
        include_str!("fixtures/osdi/voltage_gain.va"),
        "\n",
        include_str!("fixtures/osdi/current_probe.va")
    );
    codegen::compile_source("controlled.va", sources, &output, &Default::default()).unwrap();
    let deck = Deck::new("controlled sources")
        .pre_osdi(&output)
        .line("V1 control 0 0.5")
        .line("N1 out 0 control 0 amplifier")
        .line(".model amplifier voltage_gain")
        .line("Rload out 0 20")
        .line("I1 0 sense 2m")
        .line("N2 x y sense mirror")
        .line(".model mirror current_probe")
        .line("R1 x 0 1k")
        .line("R2 y 0 1k")
        .saves(["v(out)", "v(x)", "v(y)"]);
    let op = harness.run(&deck, &Analysis::Op).unwrap();
    // At DC the ammeter carries 2 mA and i_load = 2 i_meter / (1 - 1/4).
    for (signal, expected) in [("v(out)", 1.5), ("v(x)", -4. / 0.75), ("v(y)", -8. / 0.75)] {
        let value = op.signal(signal).unwrap().samples[0].re;
        assert!(
            (value - expected).abs() < 1e-9,
            "{signal}: {value} vs {expected}"
        );
    }
}

#[test]
fn ngspice_matches_a_builtin_inductor_in_ac_and_an_rl_step() {
    use compactc_harness::{AcScale, Analysis, Compare, Deck, Harness, Tolerance};
    let Some(harness) = Harness::for_test() else {
        return;
    };
    let scratch = Scratch::new("branch-inductor");
    let output = scratch.path().join("coil.osdi");
    codegen::compile(
        &crate_dir().join("tests/fixtures/osdi/inductive.va"),
        &output,
        &Default::default(),
    )
    .unwrap();
    let base = Deck::new("series RL")
        .line("V1 in 0 DC 0 AC 1 PULSE(0 1 1u 1u 1u 1m 2m)")
        .line("R1 in out 20")
        .line(".options reltol=1e-8 abstol=1e-13")
        .saves(["i(v1)"]);
    let primitive = base.clone().line("L1 out 0 2m");
    let compiled = base
        .pre_osdi(&output)
        .line("N1 out 0 coil")
        .line(".model coil inductive l=2m");
    for (analysis, tolerance) in [
        (
            Analysis::Ac {
                scale: AcScale::Dec,
                points: 5,
                start: 10.,
                stop: 1e6,
            },
            Tolerance::new(1e-10, 1e-8),
        ),
        (
            Analysis::Tran {
                step: 1e-6,
                stop: 500e-6,
            },
            Tolerance::new(1e-7, 1e-5),
        ),
    ] {
        let reference = harness.run(&primitive, &analysis).unwrap();
        let result = harness.run(&compiled, &analysis).unwrap();
        let signal = reference.signal("i(v1)").unwrap();
        assert!(signal.samples.len() > 20);
        match analysis {
            Analysis::Ac { .. } => assert!(signal.samples.iter().any(|z| z.im.abs() > 0.01)),
            _ => {
                assert!(signal.samples[0].re.abs() < 1e-9);
                assert!(signal.samples.last().unwrap().re < -0.049);
            }
        }
        let report = Compare::new(tolerance)
            .selected(&reference, &result, &["i(v1)"])
            .unwrap();
        eprintln!("{analysis:?}: {report}");
        assert!(report.passes(), "{report}");
    }
}

#[test]
fn the_order_of_parameter_switched_arms_does_not_matter() {
    let module = |body: &str| {
        format!(
            r#"`include "disciplines.vams"
            module order(p,n);
              inout p,n; electrical p,n;
              branch (p,n) b;
              parameter real r = 1 from [0:inf);
              analog {body}
            endmodule"#
        )
    };
    let flow = "begin I(b) <+ V(b) / r; if (V(b) > 1) I(b) <+ (V(b) - 1) / r; end";
    let bodies = [
        format!("if (r == 0) V(b) <+ 0; else {flow}"),
        format!("if (r != 0) {flow} else V(b) <+ 0;"),
    ];
    let scratch = Scratch::new("branch-arm-order");
    for (index, body) in bodies.iter().enumerate() {
        let output = scratch.path().join(format!("order{index}.osdi"));
        codegen::compile_source("order.va", &module(body), &output, &Default::default()).unwrap();
        let library = Library::open(&output).unwrap();
        for r in [0., 2.] {
            for v in [0.5, 3.] {
                let descriptor = library.descriptor(0).unwrap();
                let mut device = Device::setup(descriptor, 300., &[("r", r)], &[]).unwrap();
                let mut point = device.evaluate(&[v, 0., 0.25]).unwrap();
                let above = if v > 1. { 1. } else { 0. };
                let (residual, dv, di) = if r == 0. {
                    (v, 1., 0.)
                } else {
                    (0.25 - v / r - above * (v - 1.) / r, -(1. + above) / r, 1.)
                };
                assert_eq!(point.residuals().unwrap()[2].resistive, residual);
                let stamp = point.jacobian().unwrap();
                for (col, expected) in [dv, -dv, di].into_iter().enumerate() {
                    let found = stamp.get(&(2, col)).copied().unwrap_or_default();
                    assert_eq!(found.resistive, expected, "{index} r={r} v={v} col={col}");
                }
            }
        }
    }
}

#[test]
fn a_later_voltage_write_can_settle_a_bias_dependent_source_type() {
    let scratch = Scratch::new("branch-write-order");
    let optional = "if (V(ctl) > 0) V(out) <+ 1;";
    let always = "V(out) <+ 2;";
    for (index, [first, second]) in [[optional, always], [always, optional]]
        .into_iter()
        .enumerate()
    {
        let text = format!(
            r#"`include "disciplines.vams"
            module driver(out,ctl);
              inout out,ctl; electrical out,ctl;
              parameter real r = 0;
              analog if (r == 0) begin
                {first}
                {second}
              end else I(out) <+ V(out) / r;
            endmodule"#
        );
        let output = scratch.path().join(format!("driver{index}.osdi"));
        codegen::compile_source("driver.va", &text, &output, &Default::default()).unwrap();
        let library = Library::open(&output).unwrap();
        for r in [0., 2.] {
            let mut device =
                Device::setup(library.descriptor(0).unwrap(), 300., &[("r", r)], &[]).unwrap();
            for (control, level) in [(-1., 2.), (1., 3.)] {
                let mut point = device.evaluate(&[5., control, 0.25]).unwrap();
                let (residual, derivatives) = if r == 0. {
                    (5. - level, [1., 0., 0.])
                } else {
                    (0.25 - 5. / r, [-1. / r, 0., 1.])
                };
                let row = point.residuals().unwrap()[2];
                assert_eq!(
                    (row.resistive, row.reactive),
                    (residual, 0.),
                    "first={first} r={r} control={control}"
                );
                let stamp = point.jacobian().unwrap();
                for (col, expected) in derivatives.into_iter().enumerate() {
                    let entry = stamp.get(&(2, col)).copied().unwrap_or_default();
                    assert_eq!(
                        (entry.resistive, entry.reactive),
                        (expected, 0.),
                        "first={first} r={r} control={control} col={col}"
                    );
                }
            }
        }
    }
}

#[test]
fn a_bias_condition_may_choose_between_drivers_of_one_type() {
    let text = r#"`include "disciplines.vams"
        module driver(out,ctl);
          inout out,ctl; electrical out,ctl;
          analog begin
            I(out) <+ 7;
            if (V(ctl) > 0) V(out) <+ 1; else V(out) <+ -1;
          end
        endmodule"#;
    let scratch = Scratch::new("branch-driver");
    let output = scratch.path().join("driver.osdi");
    codegen::compile_source("driver.va", text, &output, &Default::default()).unwrap();
    let library = Library::open(&output).unwrap();
    for (control, level) in [(1., 1.), (-1., -1.)] {
        let descriptor = library.descriptor(0).unwrap();
        let mut device = Device::setup(descriptor, 300., &[], &[]).unwrap();
        let mut point = device.evaluate(&[3., control, 0.25]).unwrap();
        assert_eq!(point.residuals().unwrap()[2].resistive, 3. - level);
    }
    for body in [
        "if (V(ctl) > 0) V(out) <+ 1;",
        "if (V(ctl) > 0) V(out) <+ 1; else I(out) <+ 1;",
        "begin I(out) <+ ddt(V(out)); if (V(ctl) > 0) begin V(out) <+ 1; I(out) <+ 1; end end",
    ] {
        let text = text.replace("if (V(ctl) > 0) V(out) <+ 1; else V(out) <+ -1;", body);
        let error = codegen::compile_source("driver.va", &text, &output, &Default::default())
            .unwrap_err()
            .to_string();
        assert!(error.contains("bias-dependent"), "{body}: {error}");
    }
}

#[test]
fn a_thermal_branch_takes_its_units_from_its_discipline() {
    let text = r#"`include "disciplines.vams"
        module heat(a,b);
          inout a,b; thermal a,b;
          branch (a,b) path;
          analog Temp(path) <+ 3.0 * Pwr(path);
        endmodule
        module source(a,b);
          inout a,b; thermal a,b;
          branch (a,b) path;
          analog Pwr(path) <+ 3.0 + 0.5 * Pwr(path);
        endmodule"#;
    let scratch = Scratch::new("branch-thermal");
    let output = scratch.path().join("heat.osdi");
    codegen::compile_source("heat.va", text, &output, &Default::default()).unwrap();
    let library = Library::open(&output).unwrap();
    for (index, residual_units) in [(0, "K"), (1, "W")] {
        let descriptor = library.descriptor(index).unwrap();
        let flow = descriptor.nodes().nth(2).unwrap();
        assert!(flow.raw().is_flow);
        assert_eq!(flow.units(), Some("W"));
        assert_eq!(flow.residual_units(), Some(residual_units));
    }
}

#[test]
fn a_charge_of_a_sibling_arm_does_not_reach_a_source_switch() {
    let module = |body: &str| {
        format!(
            r#"`include "disciplines.vams"
            module sibling(p,n,ctl);
              inout p,n,ctl; electrical p,n,ctl;
              branch (p,n) b;
              parameter integer mode = 0;
              analog {body}
            endmodule"#
        )
    };
    let driver = "begin if (V(ctl) > 0) V(b) <+ 1; else V(b) <+ -1; end";
    let bodies = [
        format!("if (mode) I(b) <+ ddt(V(b)); else {driver}"),
        format!("if (!mode) {driver} else I(b) <+ ddt(V(b));"),
    ];
    let scratch = Scratch::new("branch-sibling-charge");
    let output = scratch.path().join("sibling.osdi");
    for (index, body) in bodies.iter().enumerate() {
        codegen::compile_source("sibling.va", &module(body), &output, &Default::default()).unwrap();
        let library = Library::open(&output).unwrap();
        for mode in [0., 1.] {
            for (control, level) in [(2., 1.), (-2., -1.)] {
                let descriptor = library.descriptor(0).unwrap();
                let params = [("mode", mode)];
                let mut device = Device::setup(descriptor, 300., &params, &[]).unwrap();
                let mut point = device.evaluate(&[3., 0., control, 0.25]).unwrap();
                // The row of the branch: i - ddt(V) with `mode`, else V - level.
                let (resistive, reactive, stamps) = if mode == 1. {
                    (0.25, -3., [(0., -1.), (0., 1.), (0., 0.), (1., 0.)])
                } else {
                    (3. - level, 0., [(1., 0.), (-1., 0.), (0., 0.), (0., 0.)])
                };
                let row = point.residuals().unwrap()[3];
                assert_eq!((row.resistive, row.reactive), (resistive, reactive));
                let stamp = point.jacobian().unwrap();
                for (col, expected) in stamps.into_iter().enumerate() {
                    let found = stamp.get(&(3, col)).copied().unwrap_or_default();
                    assert_eq!(
                        (found.resistive, found.reactive),
                        expected,
                        "{index} mode={mode} control={control} col={col}"
                    );
                }
            }
        }
    }
    // These switches can be reached by a charge, which they would discard.
    for body in [
        "begin if (mode) I(b) <+ ddt(V(b)); if (V(ctl) > 0) V(b) <+ 1; else V(b) <+ -1; end",
        "begin if (mode) V(b) <+ ddt(I(b)); if (V(ctl) > 0) I(b) <+ 1; else I(b) <+ -1; end",
        "if (mode) begin I(b) <+ ddt(V(b)); if (V(ctl) > 0) V(b) <+ 1; end",
    ] {
        let error =
            codegen::compile_source("sibling.va", &module(body), &output, &Default::default())
                .unwrap_err()
                .to_string();
        assert!(error.contains("discards"), "{body}: {error}");
    }
}

#[test]
fn a_noise_only_flow_source_has_flow_residual_units() {
    let scratch = Scratch::new("branch-noise-units");
    let output = scratch.path().join("noise.osdi");
    for (write, residual_units) in [
        ("I(b) <+ white_noise(4);", "A"),
        ("I(b) <+ 0 + white_noise(4);", "A"),
        ("", "V"),
    ] {
        let text = format!(
            r#"`include "disciplines.vams"
            module noise(p,n,q);
              inout p,n,q; electrical p,n,q;
              branch (p,n) b;
              analog begin {write} I(q) <+ 2 * I(b); end
            endmodule"#
        );
        codegen::compile_source("noise.va", &text, &output, &Default::default()).unwrap();
        let library = Library::open(&output).unwrap();
        let descriptor = library.descriptor(0).unwrap();
        let flow = descriptor.nodes().nth(3).unwrap();
        assert!(flow.raw().is_flow);
        assert_eq!(flow.units(), Some("A"), "{write}");
        assert_eq!(flow.residual_units(), Some(residual_units), "{write}");
    }
}

#[test]
fn ddx_holds_a_branch_current_fixed_and_keeps_its_column() {
    let text = r#"`include "disciplines.vams"
        module ddx_current(p,n);
          inout p,n; electrical p,n;
          branch (p,n) meter;
          branch (p,n) load;
          analog I(load) <+ ddx(I(meter) * V(p), V(p));
        endmodule"#;
    let scratch = Scratch::new("branch-ddx");
    let output = scratch.path().join("ddx.osdi");
    codegen::compile_source("ddx.va", text, &output, &Default::default()).unwrap();
    let library = Library::open(&output).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    let mut device = Device::setup(descriptor, 300., &[], &[]).unwrap();
    let mut point = device.evaluate(&[3., 1., 0.5]).unwrap();
    let residuals: Vec<f64> = point
        .residuals()
        .unwrap()
        .iter()
        .map(|residual| residual.resistive)
        .collect();
    assert_eq!(residuals, [1., -1., 2.]);
    let stamp = point.jacobian().unwrap();
    for (row, col, expected) in [(0, 2, 2.), (1, 2, -2.), (0, 0, 0.), (1, 0, 0.)] {
        let value = stamp.get(&(row, col)).copied().unwrap_or_default();
        assert_eq!(value.resistive, expected, "({row}, {col})");
    }
}

#[test]
fn integer_operators_select_a_source_type_and_keep_discarded_checks() {
    let text = r#"`include "disciplines.vams"
        module integer_switch(p,n);
          inout p,n; electrical p,n;
          branch (p,n) path;
          parameter integer mode = 0;
          parameter integer d = 1;
          analog begin
            if (mode & 1) V(path) <+ 7 % d;
            if (mode & 2) I(path) <+ 2;
          end
        endmodule"#;
    let scratch = Scratch::new("branch-integer");
    let output = scratch.path().join("switch.osdi");
    codegen::compile_source("switch.va", text, &output, &Default::default()).unwrap();
    let library = Library::open(&output).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    // The branch row is V - 3 as a voltage source and i - flow otherwise.
    for (mode, d, row) in [
        (0, 0, Some(0.25)),
        (1, 4, Some(1.)),
        (2, 0, Some(-1.75)),
        (3, 4, Some(-1.75)),
        // The remainder has executed although its contribution is discarded.
        (1, 0, None),
        (3, 0, None),
    ] {
        let params = [("mode", f64::from(mode)), ("d", f64::from(d))];
        let mut device = Device::setup(descriptor, 300., &params, &[]).unwrap();
        let found = device
            .evaluate(&[5., 1., 0.25])
            .map(|mut point| point.residuals().unwrap()[2].resistive);
        assert_eq!(found.ok(), row, "mode={mode} d={d}");
    }
}
