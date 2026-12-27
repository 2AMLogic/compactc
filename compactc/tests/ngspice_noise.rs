//! The noise of a compiled resistor in the external simulator, run as a
//! black box: ngspice gives a resistor compiled by compactc, with its noise
//! written in Verilog-A, the same `onoise_spectrum` it gives its built-in
//! resistor, and gives a flicker noise source the spectrum the test computes
//! on its own. A source on a branch to the reference node is heard too.
//!
//! Without ngspice the test skips unless `COMPACTC_REQUIRE_NGSPICE` is set.

mod common;

use common::Scratch;
use compactc::codegen;
use compactc_harness::{AcScale, Analysis, Deck, Harness};

/// A resistor with the thermal noise of the Accellera Verilog-AMS LRM
/// (4.6.4.1) and a flicker noise (4.6.4.2) on its branch.
const MODEL: &str = concat!(
    "`include \"disciplines.vams\"\n",
    "`include \"constants.vams\"\n",
    "module noisy_resistor(p, n);\n",
    "  inout p, n;\n",
    "  electrical p, n;\n",
    "  parameter real r = 1k from (0:inf);\n",
    "  parameter real kf = 0.0;\n",
    "  parameter real ef = 1.0;\n",
    "  analog I(p, n) <+ V(p, n) / r\n",
    "    + white_noise(4.0 * `P_K * $temperature / r, \"thermal\")\n",
    "    + flicker_noise(kf, ef, \"flicker\");\n",
    "endmodule\n",
);

/// The relative error of `found` from `expected`, which is not zero.
fn relative(found: f64, expected: f64) -> f64 {
    (found - expected).abs() / expected.abs()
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
