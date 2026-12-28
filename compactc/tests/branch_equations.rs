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
        assert_eq!(node.residual_units(), Some(if flow { "V" } else { "A" }));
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
