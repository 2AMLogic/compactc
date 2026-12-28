//! A compiled four-terminal MOSFET beside the built-in level 1 MOSFET of
//! the external simulator, run as a black box: the fixture of
//! `fixtures/osdi/mosfet.va`, the square law of Shichman and Hodges with the
//! body effect, the channel-length modulation and three constant gate
//! overlap capacitances, and the built-in one on the same deck with the
//! same geometry and parameters, give the same signed drain current in DC,
//! the same terminal currents under a gate excitation in AC, and the same
//! output of a loaded CMOS inverter in transient.
//!
//! The decks hold the four terminals on voltage sources, suppress the bulk
//! junctions of the built-in device (`is`, `js`, `cbd` and `cbs` at zero) and
//! lower `gmin` to 1e-15 S, which leaves a conductance of that size from the
//! drain and the source to the bulk. The oxide is 1 m thick, so the channel
//! capacitance of the built-in device is 3.5e-22 F, far below the overlap
//! capacitances. Every comparison names its tolerance with its units and
//! the effect it resolves; a mismatch reports the vector, the sample and
//! both values through the harness.
//!
//! Without ngspice the test skips unless `COMPACTC_REQUIRE_NGSPICE` is set.

mod common;

use std::f64::consts::TAU;
use std::path::{Path, PathBuf};
use std::process::Command;

use common::Scratch;
use compactc::codegen;
use compactc_harness::{AcScale, Analysis, Compare, Comparison, Deck, Harness, RawData, Tolerance};

const MODEL: &str = include_str!("fixtures/osdi/mosfet.va");

/// The channel: an n-channel device at `type` +1, the keyword `nmos` of the
/// built-in model and voltages of one sign, a p-channel device at `type`
/// -1, the keyword `pmos`, `vto` of the other sign and every voltage
/// turned around.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Channel {
    N,
    P,
}

impl Channel {
    /// The `type` of the fixture, which is also the sign of every voltage
    /// and current of the channel.
    fn sign(self) -> f64 {
        match self {
            Self::N => 1.0,
            Self::P => -1.0,
        }
    }

    /// The model keyword of the built-in level 1 MOSFET.
    fn keyword(self) -> &'static str {
        match self {
            Self::N => "nmos",
            Self::P => "pmos",
        }
    }

    /// The threshold voltage as the model cards give it: positive for the
    /// n-channel, negative for the p-channel.
    fn vto(self) -> f64 {
        self.sign() * VTO
    }
}

/// The width and the length of every device, in m.
const WIDTH: f64 = 10e-6;
const LENGTH: f64 = 1e-6;

/// The channel: the transconductance in A/V^2, the threshold in V, the body
/// effect in sqrt(V), the surface potential in V and the channel-length
/// modulation in 1/V.
const KP: f64 = 100e-6;
const VTO: f64 = 0.6;
const GAMMA: f64 = 0.4;
const PHI: f64 = 0.6;
const LAMBDA: f64 = 0.02;

/// The overlap capacitances of the built-in model in F/m: `cgso` and `cgdo`
/// per unit of width, `cgbo` per unit of length, as its manual gives them.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Overlaps {
    source: f64,
    drain: f64,
    bulk: f64,
}

const ALL: Overlaps = Overlaps {
    source: 2e-10,
    drain: 3e-10,
    bulk: 4e-10,
};
const SOURCE_ONLY: Overlaps = Overlaps {
    source: 2e-10,
    drain: 0.0,
    bulk: 0.0,
};
const DRAIN_ONLY: Overlaps = Overlaps {
    source: 0.0,
    drain: 3e-10,
    bulk: 0.0,
};
const BULK_ONLY: Overlaps = Overlaps {
    source: 0.0,
    drain: 0.0,
    bulk: 4e-10,
};
const NONE: Overlaps = Overlaps {
    source: 0.0,
    drain: 0.0,
    bulk: 0.0,
};

impl Overlaps {
    /// The three capacitances in F: gate to source, gate to drain, gate to
    /// bulk, each multiplied by what the model multiplies it by.
    fn farads(self) -> [f64; 3] {
        [self.source * WIDTH, self.drain * WIDTH, self.bulk * LENGTH]
    }

    fn text(self) -> String {
        format!(
            "cgso={} cgdo={} cgbo={}",
            self.source, self.drain, self.bulk
        )
    }
}

/// The built-in level 1 MOSFET, its bulk junctions off and its oxide thick
/// enough to leave the channel almost without a charge.
fn level1(channel: Channel, overlaps: Overlaps) -> String {
    format!(
        ".model m {} level=1 kp={} vto={} gamma={} phi={} lambda={} tox=1 {} cbd=0 cbs=0 is=0 js=0",
        channel.keyword(),
        KP,
        channel.vto(),
        GAMMA,
        PHI,
        LAMBDA,
        overlaps.text()
    )
}

/// The compiled fixture with the same parameters.
fn fixture(channel: Channel, overlaps: Overlaps) -> String {
    format!(
        ".model m mosfet type={} kp={} vto={} gamma={} phi={} lambda={} {}",
        channel.sign(),
        KP,
        channel.vto(),
        GAMMA,
        PHI,
        LAMBDA,
        overlaps.text()
    )
}

/// The options of the DC and AC decks. `gmin` at 1e-15 S leaves the built-in
/// device a conductance of that size where the fixture has none. `reltol`
/// at 1e-12 makes a DC sweep of the compiled device converge: ngspice
/// accepts a sweep point while the terminal currents of the compiled device
/// are still the linear extrapolation from the previous point, which at
/// the default reltol of 1e-3 leaves 1.17e-6 A at a drain current of
/// 1.28e-3 A (vd = 0.6 V, vgs = 3 V, measured on ngspice 42 and 47), while
/// the built-in device iterates once more and lands on the exact value. At
/// 1e-12 a point is accepted only once its currents repeat to about 1e-12 A
/// (`reltol` times the current, and the default `abstol`), and both devices
/// give the square law to roundoff.
const DC_OPTIONS: &str = "gmin=1e-15 reltol=1e-12";

/// A deck with the MOSFET of `channel` between four voltage sources at the
/// drain, gate, source and bulk voltages `vd`, `vg`, `vs` and `vb` in V, in
/// the built-in (`compiled` false) or the compiled form. With `swapped`
/// the device is connected with its drain and its source exchanged, so the
/// deck node `d` holds its source terminal and the device works with its
/// drain and source reversed. The gate source has the AC amplitude `ac`.
fn device(
    library: &Path,
    compiled: bool,
    channel: Channel,
    overlaps: Overlaps,
    [vd, vg, vs, vb]: [f64; 4],
    swapped: bool,
    ac: f64,
) -> Deck {
    let [d, s] = if swapped { ["s", "d"] } else { ["d", "s"] };
    let deck = Deck::new("mosfet").line(format!(".option {DC_OPTIONS}"));
    let deck = if compiled {
        deck.pre_osdi(library)
            .line(format!("N1 {} g {} b m w={} l={}", d, s, WIDTH, LENGTH))
            .line(fixture(channel, overlaps))
    } else {
        deck.line(format!("M1 {} g {} b m w={} l={}", d, s, WIDTH, LENGTH))
            .line(level1(channel, overlaps))
    };
    deck.line(format!("Vd d 0 {vd}"))
        .line(format!("Vg g 0 {vg} AC {ac}"))
        .line(format!("Vs s 0 {vs}"))
        .line(format!("Vb b 0 {vb}"))
        .saves(["i(vd)", "i(vs)", "i(vg)", "i(vb)"])
}

/// The ngspice release of the harness, for the record.
fn release(harness: &Harness) -> String {
    let output = Command::new(harness.ngspice().path())
        .arg("-v")
        .output()
        .expect("run ngspice -v");
    let banner = String::from_utf8_lossy(&output.stdout).to_string()
        + &String::from_utf8_lossy(&output.stderr);
    banner
        .lines()
        .find(|line| line.contains("ngspice-"))
        .unwrap_or("ngspice, version unknown")
        .trim()
        .to_owned()
}

/// Compiles the fixture once, and prints the conditions of the comparisons.
fn compiled() -> (Scratch, PathBuf) {
    let scratch = Scratch::new("ngspice-mosfet");
    let library = scratch.path().join("mosfet.osdi");
    let result =
        codegen::compile_source("mosfet.va", MODEL, &library, &codegen::Options::default())
            .unwrap();
    assert_eq!(result.modules, ["mosfet"]);
    eprintln!(
        "mosfet comparison: w = {WIDTH} m, l = {LENGTH} m, kp = {KP} A/V^2, vto = ±{VTO} V, \
         gamma = {GAMMA} sqrt(V), phi = {PHI} V, lambda = {LAMBDA} 1/V, \
         cgso = {} F/m, cgdo = {} F/m, cgbo = {} F/m, gmin = 1e-15 S, 27 °C",
        ALL.source, ALL.drain, ALL.bulk
    );
    (scratch, library)
}

/// Runs both decks and compares every vector of the reference plot with the
/// candidate's, reporting the widest deviation of each.
fn agree(
    harness: &Harness,
    reference: &Deck,
    candidate: &Deck,
    analysis: &Analysis,
    tolerance: Tolerance,
    what: &str,
) {
    let comparison = harness
        .compare(reference, candidate, analysis, &Compare::new(tolerance))
        .unwrap();
    report(&comparison, what);
    assert!(comparison.passes(), "{what}: {comparison}");
}

fn report(comparison: &Comparison, what: &str) {
    for signal in &comparison.signals {
        eprintln!(
            "{what}: {} max |a-b| = {:.3e}",
            signal.name, signal.max_abs_diff
        );
    }
}

#[test]
fn ngspice_gives_the_compiled_mosfet_the_drain_current_of_its_level_1_one_in_dc() {
    let Some(harness) = Harness::for_test() else {
        return;
    };
    let (_scratch, library) = compiled();
    eprintln!("mosfet comparison: {}", release(&harness));

    // 1e-13 A is above the gmin current of the junctions, 7e-15 A at the
    // largest drain-bulk voltage of 7 V, and 1e-9 relative is far below the
    // channel-length modulation, 2 % per volt of vds, and the body effect,
    // which moves the drain current by a third.
    let dc = Tolerance::new(1e-13, 1e-9);
    for channel in [Channel::N, Channel::P] {
        let sign = channel.sign();
        // The output curves, the drain taken from the source potential to
        // 5 V into the channel, and the transfer curve at a drain 5 V into
        // the channel: triode, saturation and cutoff in the direction of
        // the channel.
        let output = Analysis::Dc {
            source: "Vd".to_owned(),
            start: 0.0,
            stop: sign * 5.0,
            step: sign * 0.05,
        };
        let transfer = Analysis::Dc {
            source: "Vg".to_owned(),
            start: 0.0,
            stop: sign * 3.0,
            step: sign * 0.02,
        };
        // Zero and 2 V of reverse body bias.
        for body in [0.0, 2.0] {
            let vb = -sign * body;
            for swapped in [false, true] {
                let what = format!(
                    "{channel:?} channel, body {body} V, {}",
                    if swapped {
                        "drain and source exchanged"
                    } else {
                        "forward"
                    }
                );
                let both = |bias| {
                    let pair =
                        |compiled| device(&library, compiled, channel, NONE, bias, swapped, 0.0);
                    (pair(false), pair(true))
                };
                // The gate below threshold, in the triode region and in
                // saturation.
                for vgs in [0.3, 1.5, 3.0] {
                    let (reference, candidate) = both([0.0, sign * vgs, 0.0, vb]);
                    agree(
                        &harness,
                        &reference,
                        &candidate,
                        &output,
                        dc,
                        &format!("{what}, vgs {vgs} V"),
                    );
                }
                let (reference, candidate) = both([sign * 5.0, 0.0, 0.0, vb]);
                agree(
                    &harness,
                    &reference,
                    &candidate,
                    &transfer,
                    dc,
                    &format!("{what}, transfer"),
                );
            }
        }
    }
}

#[test]
fn ngspice_gives_the_compiled_mosfet_the_terminal_currents_of_its_level_1_one_under_a_gate_excitation(
) {
    let Some(harness) = Harness::for_test() else {
        return;
    };
    let (_scratch, library) = compiled();
    eprintln!("mosfet comparison: {}", release(&harness));

    // The built-in device keeps the channel charge of the Meyer model: in
    // saturation 2/3 of its 3.5e-22 F oxide capacitance from the gate to
    // the source, which draws 1.45e-14 A at the top frequency of 10 MHz and
    // is the one current the fixture lacks. The 2e-14 A of the absolute
    // part covers it and stays 126 times below the smallest overlap current,
    // the gate-bulk overlap of 4e-16 F at 1 kHz, 2.5e-12 A. The devices
    // charge constant capacitances, so the 1e-6 of the relative part is
    // roundoff to them, while a missing or a swapped capacitor changes a
    // terminal current by a factor of at least 1.5 (cgso against cgdo).
    let ac = Tolerance::new(2e-14, 1e-6);
    let analysis = Analysis::Ac {
        scale: AcScale::Dec,
        points: 2,
        start: 1e3,
        stop: 1e7,
    };
    for channel in [Channel::N, Channel::P] {
        let sign = channel.sign();
        // Saturation with the body 2 V in reverse: the gate at 2 V over the
        // threshold, the drain at 3 V.
        let [vd, vg, vs, vb] = [sign * 3.0, sign * 2.0, 0.0, -sign * 2.0];
        for swapped in [false, true] {
            // Every overlap capacitance alone, then all three.
            for overlaps in [SOURCE_ONLY, DRAIN_ONLY, BULK_ONLY, ALL] {
                let what = format!(
                    "{channel:?} channel, {}, {}",
                    overlaps.text(),
                    if swapped {
                        "drain and source exchanged"
                    } else {
                        "forward"
                    }
                );
                let bias = [vd, vg, vs, vb];
                let reference = device(&library, false, channel, overlaps, bias, swapped, 1.0);
                let candidate = device(&library, true, channel, overlaps, bias, swapped, 1.0);
                let expected = harness.run(&reference, &analysis).unwrap();
                let found = harness.run(&candidate, &analysis).unwrap();
                let comparison = Compare::new(ac).plots(&expected, &found).unwrap();
                report(&comparison, &what);
                assert!(comparison.passes(), "{what}: {comparison}");
                // The built-in device alone against the capacitances by
                // hand: the gate current lags the excitation by the sum,
                // and each other terminal receives its share.
                by_hand(&expected, overlaps.farads(), swapped, ac, &what);
            }
        }
    }
}

/// The imaginary parts of the terminal currents of a plot under a gate
/// excitation of 1 V are the angular frequency times the capacitance from
/// the gate to the terminal, negative into the gate, within `tolerance`.
/// The source and the drain are the deck nodes `s` and `d`, exchanged when
/// the device is.
fn by_hand(
    plot: &RawData,
    [cgs, cgd, cgb]: [f64; 3],
    swapped: bool,
    tolerance: Tolerance,
    what: &str,
) {
    let (source, drain) = if swapped {
        ("i(vd)", "i(vs)")
    } else {
        ("i(vs)", "i(vd)")
    };
    for (index, frequency) in plot.sweep().unwrap().into_iter().enumerate() {
        let omega = TAU * frequency;
        for (name, expected) in [
            ("i(vg)", -omega * (cgs + cgd + cgb)),
            (source, omega * cgs),
            (drain, omega * cgd),
            ("i(vb)", omega * cgb),
        ] {
            let found = plot.signal(name).unwrap().samples[index].im;
            assert!(
                tolerance.allows(found, expected),
                "{what}: at {frequency} Hz the built-in device gives {name} imaginary {found} A, by hand {expected} A"
            );
        }
    }
}

/// The supply of the inverter, in V, and the resistance of its load, in
/// Ohm, as `settled_high` computes with them; the deck writes the cards
/// `Vdd vdd 0 5` and `RL out 0 100k`.
const SUPPLY: f64 = 5.0;
const LOAD_R: f64 = 1e5;

/// The options of the transient decks: the gmin of the other decks, and
/// tolerances tight enough that the two runs keep their local errors far
/// below the comparison. The runs choose their own time steps, so the
/// output of the compiled inverter moves from the built-in one by up to
/// 6.5e-5 V at the steepest point of an edge, where it falls at 2e7 V/s
/// (measured on ngspice 42 and 47); at reltol 1e-6 it is 9.4e-4 V.
const TRAN_OPTIONS: &str = "gmin=1e-15 reltol=1e-9 abstol=1e-15 vntol=1e-12";

/// The loaded CMOS inverter: the n-channel device pulls the output down,
/// the p-channel device pulls it up, both gates at the input; a 100 kOhm
/// resistor and a 100 pF capacitor load the output. Both runs start from
/// the same operating point and see the same input.
fn inverter(library: &Path, compiled: bool, saves: &[&str]) -> Deck {
    let deck = Deck::new("cmos inverter").line(format!(".option {TRAN_OPTIONS}"));
    let deck = if compiled {
        deck.pre_osdi(library)
            .line("Nn out in 0 0 nm w=10u l=1u")
            .line("Np out in vdd vdd pm w=10u l=1u")
            .line(fixture(Channel::N, ALL).replace(".model m", ".model nm"))
            .line(fixture(Channel::P, ALL).replace(".model m", ".model pm"))
    } else {
        deck.line("Mn out in 0 0 nm w=10u l=1u")
            .line("Mp out in vdd vdd pm w=10u l=1u")
            .line(level1(Channel::N, ALL).replace(".model m", ".model nm"))
            .line(level1(Channel::P, ALL).replace(".model m", ".model pm"))
    };
    deck.line("Vdd vdd 0 5")
        .line("Vin in 0 PULSE(0 5 200n 20n 20n 780n 3u)")
        .line("RL out 0 100k")
        .line("CL out 0 100p")
        .saves(saves.iter().copied())
}

/// The sample of `signal` at time `time`, a point of the grid.
fn at(plot: &RawData, signal: &str, time: f64) -> f64 {
    let index = plot
        .sweep()
        .unwrap()
        .iter()
        .position(|&x| (x - time).abs() < 1e-12)
        .unwrap_or_else(|| panic!("no sample at {time} s"));
    plot.signal(signal).unwrap().samples[index].re
}

/// The output of the inverter at rest with the input low: the p-channel
/// device, its gate 5 V below its source and both source and bulk at the
/// supply, has no body bias and sits in the triode region with the drain
/// 5 V below the source, and feeds the load resistor. The level is where
/// its current, the square law of the fixture, equals the current of the
/// load; it is found by halving the interval, since the difference of the
/// two falls with the output.
fn settled_high() -> f64 {
    let beta = KP * WIDTH / LENGTH;
    let current = |vout: f64| {
        let vsd = SUPPLY - vout;
        beta * (SUPPLY - VTO - vsd / 2.0) * vsd * (1.0 + LAMBDA * vsd) - vout / LOAD_R
    };
    let (mut low, mut high) = (SUPPLY - 1.0, SUPPLY);
    for _ in 0..100 {
        let mid = (low + high) / 2.0;
        if current(mid) > 0.0 {
            low = mid;
        } else {
            high = mid;
        }
    }
    (low + high) / 2.0
}

#[test]
fn ngspice_gives_a_cmos_inverter_of_compiled_mosfets_the_output_of_one_of_level_1_devices() {
    let Some(harness) = Harness::for_test() else {
        return;
    };
    let (_scratch, library) = compiled();
    eprintln!("mosfet comparison: {}", release(&harness));
    eprintln!(
        "inverter: supply {SUPPLY} V, load {} kOhm and 100 pF, \
         input 0 to {SUPPLY} V with 20 ns edges at 200 ns and 1 µs",
        LOAD_R / 1e3
    );

    // 2 ns from 0 to 2.5 µs: through the falling edge at 200 ns and the
    // rising one at 1 µs.
    let analysis = Analysis::Tran {
        step: 2e-9,
        stop: 2.5e-6,
    };
    let reference = inverter(&library, false, &["v(out)", "i(vdd)"]);
    let candidate = inverter(&library, true, &["v(out)", "i(vdd)"]);
    let expected = harness.run(&reference, &analysis).unwrap();
    let found = harness.run(&candidate, &analysis).unwrap();

    // The output through both edges: 1e-3 V is 0.02 % of the supply and, at
    // the edge rate of 2e7 V/s, the equal of a 50 ps shift of an edge. It
    // is held by the channel currents, while the overlap capacitances stay
    // below it: the gate-drain one couples 3e-15 F times 5 V over the
    // 100 pF load, 1.5e-4 V, into the output, and the AC comparison is what
    // holds them. The supply current peaks at about 1e-2 A in an edge; 1e-6 A
    // is 1e-4 of it, and it holds the 5e-5 A the load draws at rest to 2 %.
    let output = Compare::new(Tolerance::new(1e-3, 1e-4))
        .selected(&expected, &found, &["v(out)"])
        .unwrap();
    report(&output, "inverter output");
    assert!(output.passes(), "inverter output: {output}");
    let supply = Compare::new(Tolerance::new(1e-6, 1e-5))
        .selected(&expected, &found, &["i(vdd)"])
        .unwrap();
    report(&supply, "inverter supply current");
    assert!(supply.passes(), "inverter supply current: {supply}");

    // The settled levels: the output starts high, is low before the input
    // rises, and is high again at the end, with the same level in both runs.
    // At rest the p-channel device holds the output 1.1e-2 V below the
    // supply against the load, and the n-channel device holds it at the
    // ground, where nothing draws a current.
    let high = settled_high();
    for (time, level) in [(0.0, high), (2.5e-6, high)] {
        for (name, plot) in [("built-in", &expected), ("compiled", &found)] {
            let found = at(plot, "v(out)", time);
            eprintln!("inverter {name}: v(out) at {time} s = {found:.9} V, by hand {level:.9} V");
            assert!(
                (found - level).abs() <= 1e-6,
                "inverter {name}: v(out) at {time} s is {found} V, by hand {level} V"
            );
        }
    }
    for (name, plot) in [("built-in", &expected), ("compiled", &found)] {
        let found = at(plot, "v(out)", 0.9e-6);
        eprintln!("inverter {name}: v(out) at 0.9 µs = {found:.3e} V");
        assert!(
            found.abs() <= 1e-9,
            "inverter {name}: v(out) at 0.9 µs is {found} V, not the ground"
        );
    }
}
