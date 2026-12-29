//! Zero-volt branches as the collapsible node pairs of OSDI v0.3
//! (§5.1.7-5.1.9), checked at the generated OSDI boundary and, with ngspice
//! run as a black box, against its built-in devices.
//!
//! The ngspice tests skip without it unless `COMPACTC_REQUIRE_NGSPICE` is set.

mod common;

use common::{crate_dir, Scratch};
use compactc::codegen;
use compactc::osdi::{Device, Library, Tolerance};
use compactc_harness::{AcScale, Analysis, Compare, Deck, Harness};

fn module(name: &str, ports: &str, body: &str) -> String {
    format!(
        "`include \"disciplines.vams\"\nmodule {name}({ports});\ninout {ports};\nelectrical {ports};\n{body}\nendmodule\n"
    )
}

fn compile(scratch: &Scratch, name: &str, text: &str) -> std::path::PathBuf {
    let output = scratch.path().join(format!("{name}.osdi"));
    codegen::compile_source(&format!("{name}.va"), text, &output, &Default::default()).unwrap();
    output
}

const TIGHT: Tolerance = Tolerance {
    absolute: 1e-8,
    relative: 1e-6,
};

/// The index of the node named `name` among the nodes of the descriptor.
fn node(device: &Device<'_>, library: &Library, name: &str) -> Option<usize> {
    let index = library
        .descriptor(0)
        .unwrap()
        .nodes()
        .position(|node| node.name() == Some(name))
        .unwrap();
    device.index(index)
}

/// Evaluates at the node voltages `voltages`, one per independent unknown
/// named there, and checks the residual of each and the Jacobian.
fn check_point(
    library: &Library,
    device: &mut Device<'_>,
    voltages: &[(&str, f64)],
    residuals: &[(&str, f64)],
) {
    let mut bias = vec![0.0; device.unknowns().len()];
    for &(name, value) in voltages {
        bias[node(device, library, name).unwrap()] = value;
    }
    let slots: Vec<usize> = residuals
        .iter()
        .map(|&(name, _)| node(device, library, name).unwrap())
        .collect();
    let found = device.evaluate(&bias).unwrap().residuals().unwrap();
    for (&(name, expected), slot) in residuals.iter().zip(slots) {
        let found = found[slot].resistive;
        assert!(
            (found - expected).abs() <= 1e-12,
            "{name}: {found} vs {expected}"
        );
    }
    let report = device.check_jacobian(&bias, TIGHT).unwrap();
    assert!(report.passed(), "{report:?}");
}

#[test]
fn a_switched_series_resistance_collapses_its_internal_node_at_zero() {
    let text = module(
        "series",
        "p, n",
        "electrical pi; parameter real r = 0 from [0:inf);
         analog begin
           if (r > 0) I(p, pi) <+ V(p, pi) / r; else V(p, pi) <+ 0;
           I(pi, n) <+ 0.5 * V(pi, n);
         end",
    );
    let scratch = Scratch::new("collapse-series");
    let library = Library::open(compile(&scratch, "series", &text)).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    assert_eq!(descriptor.raw().num_collapsible, 1);
    assert_eq!(descriptor.raw().num_nodes, 3, "no branch current");
    let pair = descriptor.collapsible()[0];
    assert_eq!((pair.node_1, pair.node_2), (2, 0));

    let mut device = Device::setup(descriptor, 300.0, &[("r", 0.0)], &[]).unwrap();
    assert_eq!(device.collapsed(), [true]);
    assert_eq!(device.unknowns(), [0, 1]);
    check_point(
        &library,
        &mut device,
        &[("p", 3.0), ("n", 1.0)],
        &[("p", 1.0), ("n", -1.0)],
    );

    let mut device = Device::setup(descriptor, 300.0, &[("r", 4.0)], &[]).unwrap();
    assert_eq!(device.collapsed(), [false]);
    assert_eq!(device.unknowns(), [0, 1, 2]);
    check_point(
        &library,
        &mut device,
        &[("p", 3.0), ("n", 1.0), ("pi", 2.0)],
        &[("p", 0.25), ("n", -0.5), ("pi", 0.25)],
    );
}

/// Ports `p`, `n`; `r1` from `p` to `a`, `r2` from `a` to `b`, `rg` from `x`
/// to ground, and fixed conductances from `b` and `x` to `n`. `order` is the
/// order of the two switched branches of the chain.
fn ladder(order: [usize; 2]) -> String {
    let chain = [
        "if (r1 > 0) I(p, a) <+ V(p, a) / r1; else V(p, a) <+ 0;",
        "if (r2 > 0) I(a, b) <+ V(a, b) / r2; else V(a, b) <+ 0;",
    ];
    module(
        "ladder",
        "p, n",
        &format!(
            "electrical a, b, x;
             parameter real r1 = 0 from [0:inf);
             parameter real r2 = 0 from [0:inf);
             parameter real rg = 0 from [0:inf);
             analog begin
               {}
               {}
               if (rg > 0) I(x) <+ V(x) / rg; else V(x) <+ 0;
               I(b, n) <+ 0.5 * V(b, n);
               I(n, x) <+ 0.25 * V(n, x);
             end",
            chain[order[0]], chain[order[1]]
        ),
    )
}

#[test]
fn chains_and_grounded_internal_nodes_match_their_equations() {
    let scratch = Scratch::new("collapse-ladder");
    for (name, order) in [("forward", [0, 1]), ("backward", [1, 0])] {
        let library = Library::open(compile(&scratch, name, &ladder(order))).unwrap();
        let descriptor = library.descriptor(0).unwrap();
        assert_eq!(descriptor.raw().num_collapsible, 3);
        assert_eq!(descriptor.raw().num_nodes, 5);
        // The nodes are p, n, a, b, x: `a` merges into `p`, `b` into `a`,
        // and `x` into ground.
        let mut pairs: Vec<_> = descriptor
            .collapsible()
            .iter()
            .map(|pair| (pair.node_1, pair.node_2))
            .collect();
        pairs.sort_unstable();
        assert_eq!(pairs, [(2, 0), (3, 2), (4, u32::MAX)]);
        for case in 0..8 {
            let r = [0, 1, 2].map(|bit| if case >> bit & 1 == 1 { 2.0 } else { 0.0 });
            let params = [("r1", r[0]), ("r2", r[1]), ("rg", r[2])];
            let mut device = Device::setup(descriptor, 300.0, &params, &[]).unwrap();
            let zeros = r.iter().filter(|&&r| r == 0.0).count();
            assert_eq!(device.unknowns().len(), 5 - zeros, "{r:?}");

            let (vp, vn) = (3.0, 1.0);
            let va = if r[0] == 0.0 { vp } else { 2.5 };
            let vb = if r[1] == 0.0 { va } else { 1.75 };
            let vx = if r[2] == 0.0 { 0.0 } else { -0.5 };
            let mut voltages = vec![("p", vp), ("n", vn)];
            if r[0] != 0.0 {
                voltages.push(("a", va));
            }
            if r[1] != 0.0 {
                voltages.push(("b", vb));
            }
            if r[2] != 0.0 {
                voltages.push(("x", vx));
            }
            // The flow of each branch into the rows of its nodes; the rows
            // of merged nodes add, and ground has none.
            let g = |r: f64, v: f64| if r > 0.0 { v / r } else { 0.0 };
            let (i1, i2, ix) = (g(r[0], vp - va), g(r[1], va - vb), g(r[2], vx));
            let (ib, inx) = (0.5 * (vb - vn), 0.25 * (vn - vx));
            let rows = [
                ("p", i1),
                ("a", i2 - i1),
                ("b", ib - i2),
                ("n", inx - ib),
                ("x", ix - inx),
            ];
            let mut merged = Vec::new();
            for &(name, _) in &rows {
                let Some(slot) = node(&device, &library, name) else {
                    continue;
                };
                if merged.iter().any(|&(_, other, _)| other == slot) {
                    continue;
                }
                let sum = rows
                    .iter()
                    .filter(|row| node(&device, &library, row.0) == Some(slot))
                    .map(|row| row.1)
                    .sum();
                merged.push((name, slot, sum));
            }
            let residuals: Vec<_> = merged.iter().map(|&(name, _, v)| (name, v)).collect();
            check_point(&library, &mut device, &voltages, &residuals);
        }
    }
}

#[test]
fn an_unconditional_zero_source_is_collapsed_for_every_parameter_set() {
    let text = module(
        "short",
        "p, n",
        "electrical a, b; parameter real g = 1;
         analog begin
           V(a, p) <+ 0;
           V(b) <+ 0;
           I(a, n) <+ g * V(a, n);
           I(n, b) <+ g * V(n, b);
         end",
    );
    let scratch = Scratch::new("collapse-always");
    let library = Library::open(compile(&scratch, "short", &text)).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    assert_eq!(descriptor.raw().num_nodes, 4);
    for g in [0.0, 1.0, 7.0] {
        let mut device = Device::setup(descriptor, 300.0, &[("g", g)], &[]).unwrap();
        assert_eq!(device.collapsed(), [true, true]);
        assert_eq!(device.unknowns(), [0, 1]);
        check_point(
            &library,
            &mut device,
            &[("p", 3.0), ("n", 1.0)],
            &[("p", 2.0 * g), ("n", -g)],
        );
    }
}

#[test]
fn a_chain_between_two_terminals_keeps_one_current_unknown() {
    let text = module(
        "through",
        "p, n",
        "electrical m; parameter real r = 0 from [0:inf);
         analog begin
           if (r > 0) I(p, m) <+ V(p, m) / r; else V(p, m) <+ 0;
           if (r > 0) I(m, n) <+ V(m, n) / r; else V(m, n) <+ 0;
         end",
    );
    let scratch = Scratch::new("collapse-through");
    let library = Library::open(compile(&scratch, "through", &text)).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    assert_eq!(descriptor.raw().num_collapsible, 1);
    assert_eq!(descriptor.raw().num_nodes, 4);
    let mut device = Device::setup(descriptor, 300.0, &[], &[]).unwrap();
    assert_eq!(device.unknowns(), [0, 1, 3]);
    // The current of the branch that stayed shorts `m`, and so `p`, to `n`.
    let found = device
        .evaluate(&[3.0, 1.0, 0.5])
        .unwrap()
        .residuals()
        .unwrap();
    assert_eq!(found[2].resistive, 2.0);
}

#[test]
fn what_may_change_or_is_read_keeps_the_current_unknown() {
    // Each body joins `p` to the internal node `m`, which `0.5 V(m, n)`
    // loads, by a branch that must not collapse. The last number is the flow
    // of that load's supply the branch row or the node sees at the bias.
    let scratch = Scratch::new("collapse-not");
    for (name, body) in [
        (
            "simparam",
            "if ($simparam(\"x\", r) > 0) I(p, m) <+ V(p, m) / r; else V(p, m) <+ 0;",
        ),
        ("given", "if ($simparam(\"x\", 0) == 0) V(p, m) <+ 0;"),
        ("probed", "V(p, m) <+ 0; I(n) <+ 0 * I(p, m);"),
        ("source", "V(p, m) <+ r;"),
        ("flux", "V(p, m) <+ ddt(1e-9 * V(n));"),
    ] {
        let text = module(
            name,
            "p, n",
            &format!(
                "electrical m; parameter real r = 0 from [0:inf);
                 analog begin {body} I(m, n) <+ 0.5 * V(m, n); end"
            ),
        );
        let library = Library::open(compile(&scratch, name, &text)).unwrap();
        let descriptor = library.descriptor(0).unwrap();
        assert_eq!(descriptor.raw().num_collapsible, 0, "{name}");
        assert_eq!(descriptor.raw().num_nodes, 4, "{name}");
        let mut device = Device::setup(descriptor, 300.0, &[], &[]).unwrap();
        // Unknowns p, n, m and the current from p to m.
        let found = device
            .evaluate(&[3.0, 1.0, 2.0, 0.125])
            .unwrap()
            .residuals()
            .unwrap();
        let found: Vec<f64> = found.iter().map(|value| value.resistive).collect();
        assert_eq!(found, [0.125, -0.5, 0.375, 1.0], "{name}");
        assert!(device
            .check_jacobian(&[3.0, 1.0, 2.0, 0.125], TIGHT)
            .unwrap()
            .passed());
    }
}

#[test]
fn a_condition_fixed_at_setup_decides_the_collapse() {
    let text = module(
        "fixed",
        "p",
        "electrical m; parameter real r = 0; real on;
         analog initial on = $simparam(\"gain\", 1) * r;
         analog begin
           if (on > 0 && $temperature > 0 && $param_given(r)) I(p, m) <+ V(p, m) / on;
           else V(p, m) <+ 0.0;
           I(m) <+ V(m);
         end",
    );
    let scratch = Scratch::new("collapse-setup");
    let library = Library::open(compile(&scratch, "fixed", &text)).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    assert_eq!(descriptor.raw().num_collapsible, 1);
    for (params, sim, collapsed) in [
        (&[][..], 1.0, true),
        (&[("r", 2.0)][..], 1.0, false),
        (&[("r", 2.0)][..], 0.0, true),
    ] {
        let device = Device::setup_with(descriptor, 300.0, params, &[], &[("gain", sim)]).unwrap();
        assert_eq!(device.collapsed(), [collapsed]);
    }
}

#[test]
fn ngspice_solves_collapsed_chains_and_grounded_nodes() {
    let Some(harness) = Harness::for_test() else {
        return;
    };
    let scratch = Scratch::new("collapse-ngspice-ladder");
    for (name, order) in [("forward", [0, 1]), ("backward", [1, 0])] {
        let library = compile(&scratch, name, &ladder(order));
        for case in 0..8 {
            let r = [0, 1, 2].map(|bit| if case >> bit & 1 == 1 { 2.0 } else { 0.0 });
            let deck = Deck::new("ladder")
                .pre_osdi(&library)
                .line("V1 p 0 3")
                .line("R9 n 0 5")
                .line("N1 p n l")
                .line(format!(
                    ".model l ladder r1={} r2={} rg={}",
                    r[0], r[1], r[2]
                ))
                .saves(["i(v1)", "v(n)"]);
            let plot = harness.run(&deck, &Analysis::Op).unwrap();
            // p - (r1 + r2 + 2) - n; n has 5 and (4 + rg) to ground.
            let load = 1.0 / (1.0 / 5.0 + 1.0 / (4.0 + r[2]));
            let current = 3.0 / (r[0] + r[1] + 2.0 + load);
            for (signal, expected) in [("i(v1)", -current), ("v(n)", current * load)] {
                let found = plot.signal(signal).unwrap().samples[0].re;
                assert!(
                    (found - expected).abs() <= 1e-8,
                    "{name} {r:?} {signal}: {found} vs {expected}"
                );
            }
        }
    }
}

#[test]
fn ngspice_matches_its_diode_with_and_without_series_resistance() {
    let Some(harness) = Harness::for_test() else {
        return;
    };
    let scratch = Scratch::new("collapse-ngspice-diode");
    let output = scratch.path().join("diode.osdi");
    codegen::compile(
        &crate_dir().join("tests/fixtures/osdi/collapsible_diode.va"),
        &output,
        &Default::default(),
    )
    .unwrap();
    let base = Deck::new("diode with series resistance")
        .line("V1 in 0 DC 0.7 AC 1 PULSE(0.3 0.8 10n 5n 5n 100n 300n)")
        .line("R1 in out 100")
        .line(".options reltol=1e-7 abstol=1e-15 vntol=1e-9 gmin=1e-15");
    for (rs, rc) in [(0.0, 0.0), (10.0, 0.0), (0.0, 5.0), (10.0, 5.0)] {
        // The built-in diode has one series resistance, the sum of the two.
        let total: f64 = rs + rc;
        let builtin = base
            .clone()
            .line("D1 out 0 d")
            .line(format!(".model d D(is=1e-14 n=1 cjo=20p m=0 rs={total})"));
        let compiled = base
            .clone()
            .pre_osdi(&output)
            .line("N1 out 0 d")
            .line(format!(
                ".model d collapsible_diode is=1e-14 cj=20p rs={rs} rc={rc}"
            ));
        for (analysis, names, tolerance) in [
            (
                Analysis::Dc {
                    source: "V1".to_owned(),
                    start: 0.0,
                    stop: 0.9,
                    step: 0.05,
                },
                &["v(out)", "i(v1)"][..],
                compactc_harness::Tolerance::new(1e-9, 1e-5),
            ),
            (
                Analysis::Ac {
                    scale: AcScale::Dec,
                    points: 5,
                    start: 1e3,
                    stop: 1e10,
                },
                &["v(out)", "i(v1)"][..],
                compactc_harness::Tolerance::new(1e-9, 1e-5),
            ),
            (
                Analysis::Tran {
                    step: 1e-9,
                    stop: 200e-9,
                },
                &["v(out)"][..],
                compactc_harness::Tolerance::new(2e-3, 2e-3),
            ),
            (
                Analysis::Noise {
                    output: "v(out)".to_owned(),
                    source: "V1".to_owned(),
                    scale: AcScale::Dec,
                    points: 5,
                    start: 1e3,
                    stop: 1e10,
                },
                &["onoise_spectrum"][..],
                compactc_harness::Tolerance::new(1e-14, 1e-4),
            ),
        ] {
            let deck = |deck: &Deck| deck.clone().saves(names.to_vec());
            let reference = harness.run(&deck(&builtin), &analysis).unwrap();
            let candidate = harness.run(&deck(&compiled), &analysis).unwrap();
            let report = Compare::new(tolerance)
                .selected(&reference, &candidate, names)
                .unwrap();
            eprintln!("rs={rs} rc={rc} {analysis:?}: {report}");
            assert!(report.passes(), "rs={rs} rc={rc} {analysis:?}: {report}");
        }
    }
}

/// Zero sources that share nodes, which the library has to declare as pairs a
/// simulator can merge: a star whose centre `x` is declared after its ends, a
/// triangle, and a chain to ground. `order` is the order in which the
/// branches of the star are written.
fn knots(name: &str, order: [usize; 3]) -> String {
    let arms = ["V(x, a) <+ 0;", "V(x, b) <+ 0;", "V(x, p) <+ 0;"];
    module(
        name,
        "p, n",
        &format!(
            "electrical a, b, x, u, v, w, g, h;
             analog begin
               {} {} {}
               I(a, u) <+ 0.5 * V(a, u);
               I(b, u) <+ 0.5 * V(b, u);
               V(v, u) <+ 0; V(w, v) <+ 0; if ($temperature < 0) V(w, u) <+ 0;
               V(g) <+ 0; V(h, g) <+ 0;
               I(w, h) <+ 0.25 * V(w, h);
               I(h, n) <+ V(h, n) * 1e-12;
               I(w, n) <+ 0.25 * V(w, n);
             end",
            arms[order[0]], arms[order[1]], arms[order[2]]
        ),
    )
}

#[test]
fn ngspice_merges_pairs_that_share_a_node() {
    let Some(harness) = Harness::for_test() else {
        return;
    };
    let scratch = Scratch::new("collapse-ngspice-knots");
    for (index, order) in [[0, 1, 2], [2, 1, 0], [1, 2, 0]].into_iter().enumerate() {
        let name = format!("knots{index}");
        let library = compile(&scratch, &name, &knots(&name, order));
        let deck = Deck::new("knots")
            .pre_osdi(&library)
            .line("V1 p 0 3")
            .line("R9 n 0 5")
            .line("N1 p n s")
            .line(format!(".model s {name}"))
            .saves(["i(v1)", "v(n)"]);
        let plot = harness.run(&deck, &Analysis::Op).unwrap();
        // From p: 2 and 2 ohm in parallel to w, then 4 ohm to ground (by
        // way of h) beside 4 ohm and the 5 ohm load to ground.
        let beside = 1.0 / (1.0 / 4.0 + 1.0 / 9.0);
        let current = 3.0 / (1.0 + beside);
        let load = current * beside / 9.0;
        for (signal, expected) in [("i(v1)", -current), ("v(n)", 5.0 * load)] {
            let found = plot.signal(signal).unwrap().samples[0].re;
            assert!(
                (found - expected).abs() <= 1e-8,
                "{name} {signal}: {found} vs {expected}"
            );
        }
    }
}
