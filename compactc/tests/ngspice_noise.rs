//! The noise of a compiled resistor in the external simulator, run as a
//! black box: ngspice gives a resistor compiled by compactc, with its noise
//! written in Verilog-A, the same `onoise_spectrum` it gives its built-in
//! resistor, gives a flicker noise source the spectrum the test computes on
//! its own, and gives a noise table the spectrum the test interpolates by
//! hand. A source on a branch to the reference node is heard too.
//!
//! Without ngspice the test skips unless `COMPACTC_REQUIRE_NGSPICE` is set.

mod common;

use common::Scratch;
use compactc::codegen;
use compactc_harness::{AcScale, Analysis, Deck, Harness};

/// The resistor fixture the in-process checks of `codegen.rs` compile too:
/// Ohm's law with the thermal noise of the Accellera Verilog-AMS LRM
/// (4.6.4.1) and a flicker noise (4.6.4.2) on its branch, and the sources
/// for scaling, bias and conditional evaluation beside them. Both decks bias
/// the device at zero volts across its terminals and leave k at one and c
/// and g at zero, so those add nothing to the spectra here.
const MODEL: &str = include_str!("fixtures/osdi/noisy_resistor.va");

/// The relative error of `found` from `expected`, which is not zero.
fn relative(found: f64, expected: f64) -> f64 {
    (found - expected).abs() / expected.abs()
}

/// The fixture of the noise tables: `table_resistor.va`, a resistor with a
/// `noise_table` and a `noise_table_log` on its branch, each scaled by a
/// factor (Accellera Verilog-AMS LRM, 4.6.4.3, 4.6.4.4), and a second
/// module that writes the same tables with its pairs out of order.
const TABLES: &str = include_str!("fixtures/osdi/table_resistor.va");

/// The points of the two tables of the fixture, each as `(frequency,
/// power)`, sorted by frequency: the linear one, and the logarithmic one.
const LINEAR: [(f64, f64); 3] = [(1.0, 1e-20), (10.0, 1e-21), (100.0, 1e-22)];
const LOGARITHMIC: [(f64, f64); 3] = [(1.0, 1e-19), (10.0, 1e-20), (100.0, 1e-22)];

/// The power a table of three points gives at `freq`, as the test computes
/// it by hand (Accellera Verilog-AMS LRM, 4.6.4.3, 4.6.4.4): the power of
/// an end outside the table, and between two neighbours a line in the
/// frequency, or in the base-10 logarithm of both when `logarithmic`.
fn table_power(freq: f64, points: &[(f64, f64); 3], logarithmic: bool) -> f64 {
    if freq <= points[0].0 {
        return points[0].1;
    }
    if freq >= points[2].0 {
        return points[2].1;
    }
    let next = usize::from(freq > points[1].0);
    let ((f1, p1), (f2, p2)) = (points[next], points[next + 1]);
    if logarithmic {
        let share = (freq.log10() - f1.log10()) / (f2.log10() - f1.log10());
        return 10f64.powf(p1.log10() + (p2.log10() - p1.log10()) * share);
    }
    p1 + (p2 - p1) * (freq - f1) / (f2 - f1)
}

#[test]
fn ngspice_gives_a_resistor_with_noise_tables_the_spectrum_computed_by_hand() {
    let Some(harness) = Harness::for_test() else {
        return;
    };
    let scratch = Scratch::new("ngspice-noise-table");
    let library = scratch.path().join("table_resistor.osdi");
    let compiled = codegen::compile_source(
        "table_resistor.va",
        TABLES,
        &library,
        &codegen::Options::default(),
    )
    .unwrap();
    assert_eq!(compiled.modules, ["table_resistor", "shuffled_resistor"]);
    // Two points per decade from 0.1 Hz to 1 kHz: the sweep holds the three
    // points of the tables, 1, 10 and 100 Hz, one frequency between each
    // two of them, and two below and two above them.
    let analysis = Analysis::Noise {
        output: "v(out)".to_owned(),
        source: "V1".to_owned(),
        scale: AcScale::Dec,
        points: 2,
        start: 0.1,
        stop: 1.0e3,
    };
    // The resistor from the input node, itself at ground for the noise, to
    // the output: each noise current becomes a noise voltage over the
    // resistance, so the spectrum in volts over the square root of a hertz
    // is r times the square root of the sum of the two densities, each the
    // table at the frequency times the square of its factor.
    let r = 1.0e3;
    let deck = |module: &str, a: f64, b: f64| {
        Deck::new("noise tables")
            .pre_osdi(&library)
            .line("N1 in out tabled")
            .line(format!(".model tabled {module} r=1k a={a} b={b}"))
            .line("V1 in 0 DC 0 AC 1")
            .saves(["onoise_spectrum"])
    };
    let mut checked = 0;
    // Both modules, the second with its pairs written out of order; each
    // source alone; and both together.
    for (module, a, b) in [
        ("table_resistor", 2.0, 0.5),
        ("shuffled_resistor", 2.0, 0.5),
        ("table_resistor", 0.0, 0.5),
        ("table_resistor", 2.0, 0.0),
        ("shuffled_resistor", 0.0, 1.0),
    ] {
        let found = harness.run(&deck(module, a, b), &analysis).unwrap();
        let spectrum = found.signal("onoise_spectrum").unwrap();
        assert_eq!(spectrum.sweep.len(), 9, "{:?}", spectrum.sweep);
        for (frequency, sample) in spectrum.sweep.iter().zip(&spectrum.samples) {
            let linear = a * a * table_power(*frequency, &LINEAR, false);
            let logarithmic = b * b * table_power(*frequency, &LOGARITHMIC, true);
            let expected = r * (linear + logarithmic).sqrt();
            let error = relative(sample.re, expected);
            eprintln!(
                "table check at {frequency} Hz ({module}, a = {a}, b = {b}): compiled {}, by hand {expected}",
                sample.re
            );
            assert!(
                error <= 1e-6,
                "at {frequency} Hz ({module}, a = {a}, b = {b}): the compiled resistor gives {}, by hand {expected}",
                sample.re
            );
            checked += 1;
        }
    }
    assert_eq!(checked, 5 * 9);
}

#[test]
fn ngspice_gives_a_compiled_resistor_the_noise_spectrum_of_its_built_in_one() {
    let Some(harness) = Harness::for_test() else {
        return;
    };
    let scratch = Scratch::new("ngspice-noise");
    let library = scratch.path().join("noisy_resistor.osdi");
    codegen::compile_source(
        "noisy_resistor.va",
        MODEL,
        &library,
        &codegen::Options::default(),
    )
    .unwrap();
    let sweep = |points: u32, stop: f64| Analysis::Noise {
        output: "v(out)".to_owned(),
        source: "V1".to_owned(),
        scale: AcScale::Dec,
        points,
        start: 1.0,
        stop,
    };
    let analysis = sweep(3, 1.0e6);
    // The resistor from the input node, itself at ground for the noise, to
    // the output: its noise current becomes a noise voltage over the
    // resistance, 4 k T r in power, about 4 nV over the square root of a
    // hertz for 1 kOhm at 300 K.
    let deck = |compiled: bool| {
        let deck = Deck::new("resistor noise");
        let deck = if compiled {
            deck.pre_osdi(&library)
                .line("N1 in out noisy")
                .line(".model noisy noisy_resistor r=1k")
        } else {
            deck.line("R1 in out 1k")
        };
        deck.line("V1 in 0 DC 0 AC 1").saves(["onoise_spectrum"])
    };
    let reference = harness.run(&deck(false), &analysis).unwrap();
    let candidate = harness.run(&deck(true), &analysis).unwrap();
    let expected = reference.signal("onoise_spectrum").unwrap();
    let found = candidate.signal("onoise_spectrum").unwrap();
    assert!(expected.samples.len() > 10, "{:?}", expected.sweep);
    assert_eq!(found.sweep, expected.sweep);
    let spectrum: f64 = 4.0 * 1.380649e-23 * 300.15 * 1.0e3;
    for ((frequency, expected), found) in expected
        .sweep
        .iter()
        .zip(&expected.samples)
        .zip(&found.samples)
    {
        // The signal is far above the 1e-9 an absolute tolerance of some
        // harness tests would let pass anything below: the comparison is
        // relative alone, and the spectrum is the size it should be.
        assert!(
            relative(expected.re, spectrum.sqrt()) < 1e-3,
            "at {frequency} Hz the built-in resistor gives {}",
            expected.re
        );
        let error = relative(found.re, expected.re);
        assert!(
            error <= 1e-6,
            "at {frequency} Hz: the compiled resistor gives {}, the built-in one {}",
            found.re,
            expected.re
        );
        eprintln!(
            "noise check at {frequency} Hz: compiled {}, built-in {}",
            found.re, expected.re
        );
    }

    // A flicker source of power kf at 1 Hz and exponent ef adds kf / f^ef
    // to the density of the current. With the resistor across the input
    // node and 100 Ohm to ground, the noise current sees the two in
    // parallel, and the spectrum the built-in resistor gives already holds
    // the thermal part through that same transfer.
    let (r, r2, kf, ef): (f64, f64, f64, f64) = (1.0e3, 100.0, 1e-12, 1.2);
    let analysis = sweep(2, 1.0e3);
    let deck = |compiled: bool| {
        let deck = Deck::new("flicker noise");
        let deck = if compiled {
            deck.pre_osdi(&library)
                .line("N1 in out noisy")
                .line(".model noisy noisy_resistor r=1k kf=1e-12 ef=1.2")
        } else {
            deck.line("R1 in out 1k")
        };
        deck.line("V1 in 0 DC 0 AC 1")
            .line("R2 out 0 100")
            .saves(["onoise_spectrum"])
    };
    let reference = harness.run(&deck(false), &analysis).unwrap();
    let candidate = harness.run(&deck(true), &analysis).unwrap();
    let thermal = reference.signal("onoise_spectrum").unwrap();
    let found = candidate.signal("onoise_spectrum").unwrap();
    assert_eq!(found.sweep, thermal.sweep);
    let transfer = (r * r2 / (r + r2)).powi(2);
    for ((frequency, thermal), found) in thermal
        .sweep
        .iter()
        .zip(&thermal.samples)
        .zip(&found.samples)
    {
        let expected = (thermal.re * thermal.re + kf * frequency.powf(-ef) * transfer).sqrt();
        let error = relative(found.re, expected);
        eprintln!(
            "flicker check at {frequency} Hz: compiled {}, expected {expected}",
            found.re
        );
        assert!(
            error <= 1e-6,
            "at {frequency} Hz: the compiled resistor gives {}, the closed form {}",
            found.re,
            expected
        );
    }
}

/// A resistor whose thermal noise is written on a named branch from its one
/// terminal to the reference node.
const GROUNDED: &str = concat!(
    "`include \"disciplines.vams\"\n",
    "`include \"constants.vams\"\n",
    "module grounded_resistor(p, n);\n",
    "  inout p, n;\n",
    "  electrical p, n;\n",
    "  branch (p) to_ground;\n",
    "  parameter real r = 1k from (0:inf);\n",
    "  analog begin\n",
    "    I(p, n) <+ V(p, n) / r;\n",
    "    I(to_ground) <+ white_noise(4.0 * `P_K * $temperature / r, \"thermal\");\n",
    "  end\n",
    "endmodule\n",
);

#[test]
fn a_noise_source_to_the_reference_node_is_heard_by_ngspice() {
    let Some(harness) = Harness::for_test() else {
        return;
    };
    let scratch = Scratch::new("ngspice-noise-ground");
    let library = scratch.path().join("grounded_resistor.osdi");
    codegen::compile_source(
        "grounded_resistor.va",
        GROUNDED,
        &library,
        &codegen::Options::default(),
    )
    .unwrap();
    // The source is attached to the terminal and to the reference node,
    // which the interface has no unknown for: the second node is UINT32_MAX.
    let loaded = compactc::osdi::Library::open(&library).unwrap();
    let source = loaded
        .descriptor(0)
        .unwrap()
        .noise_sources()
        .next()
        .unwrap();
    assert_eq!(source.name(), Some("thermal"));
    assert_eq!(source.nodes().node_1, 0);
    assert_eq!(source.nodes().node_2, u32::MAX);
    drop(loaded);
    let analysis = Analysis::Noise {
        output: "v(out)".to_owned(),
        source: "V1".to_owned(),
        scale: AcScale::Dec,
        points: 2,
        start: 1.0,
        stop: 1.0e3,
    };
    let deck = |compiled: bool| {
        let deck = Deck::new("resistor to ground");
        let deck = if compiled {
            deck.pre_osdi(&library)
                .line("N1 out 0 grounded")
                .line(".model grounded grounded_resistor r=1k")
        } else {
            deck.line("R1 out 0 1k")
        };
        deck.line("V1 in 0 DC 0 AC 1").saves(["onoise_spectrum"])
    };
    let reference = harness.run(&deck(false), &analysis).unwrap();
    let candidate = harness.run(&deck(true), &analysis).unwrap();
    let expected = reference.signal("onoise_spectrum").unwrap();
    let found = candidate.signal("onoise_spectrum").unwrap();
    assert_eq!(found.sweep, expected.sweep);
    for (frequency, (expected, found)) in expected
        .sweep
        .iter()
        .zip(expected.samples.iter().zip(&found.samples))
    {
        assert!(expected.re > 1e-10, "{}", expected.re);
        let error = relative(found.re, expected.re);
        eprintln!(
            "grounded noise check at {frequency} Hz: compiled {}, built-in {}",
            found.re, expected.re
        );
        assert!(
            error <= 1e-6,
            "at {frequency} Hz: the compiled resistor gives {}, the built-in one {}",
            found.re,
            expected.re
        );
    }
}
