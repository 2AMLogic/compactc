//! The long-channel EKV 2.6 MOSFET of `fixtures/osdi/ekv26.va`, compiled by
//! compactc, against the [`Reference`] below, a second implementation of the
//! same equations of the EPFL report the fixture cites. The reference shares
//! no code with the compiler and inverts the interpolation function (42) by
//! bisection, where the fixture takes Newton steps.
//!
//! The checks are in-process: the drain current in weak, moderate and strong
//! inversion and in accumulation, its antisymmetry under the exchange of
//! drain and source, and the Jacobian against finite differences. The ngspice
//! gate sweep drives all four terminals with ideal voltage sources, so it
//! checks the OSDI evaluation at prescribed biases. The sweep is compared with
//! the reference and, when `OPENVAF_BIN` is set, with the same source compiled
//! by that compiler.
//!
//! Without ngspice the simulator tests skip unless
//! `COMPACTC_REQUIRE_NGSPICE` is set.

mod common;

use std::path::{Path, PathBuf};

use common::Scratch;
use compactc::codegen;
use compactc::osdi::{Device, Library};
use compactc_harness::{compile_openvaf, Analysis, Deck, Error, Harness, RawData, Tolerance};

const MODEL: &str = include_str!("fixtures/osdi/ekv26.va");

/// The example values of section 10 of the report for an n-channel device,
/// on a long and wide channel. The bias points exercise the field dependence
/// of the mobility with the `e0` formulation.
const W: f64 = 10e-6;
const L: f64 = 10e-6;
const VTO: f64 = 0.7;
const GAMMA: f64 = 0.7;
const PHI: f64 = 0.5;
const KP: f64 = 150e-6;
const COX: f64 = 3.45e-3;
const E0: f64 = 200e6;

/// 27 °C, the default of ngspice.
const TEMPERATURE: f64 = 300.15;

/// The bound on a current of the compiled device against the reference:
/// 1e-9 relative, far below the smallest effect in the model (the constants
/// of the report against those of `$vt` move a weak inversion current by
/// 1e-3), and 1e-18 A, far below the smallest current compared, 1e-12 A.
const IN_PROCESS: Tolerance = Tolerance {
    abs_tol: 1e-18,
    rel_tol: 1e-9,
};

/// The inversion region by the forward normalized current of the source end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Region {
    Weak,
    Moderate,
    Strong,
}

impl Region {
    fn of(forward: f64) -> Self {
        if forward < 0.1 {
            Self::Weak
        } else if forward <= 10.0 {
            Self::Moderate
        } else {
            Self::Strong
        }
    }
}

struct Reference {
    /// The drain current in A, positive into the drain.
    current: f64,
    /// The forward and the reverse normalized current.
    forward: f64,
    reverse: f64,
    /// The transconductance factor over its value without the vertical field.
    mobility: f64,
}

/// `F(v)` of (41)-(42): the `y > 0` with `2 y + ln y = v`, found by halving
/// an interval of `ln y`, and from it `i = y^2 + y`.
fn interpolation(v: f64) -> f64 {
    let (mut low, mut high) = (v.min(0.0) - 2.0, v.max(1.0).ln() + 1.0);
    for _ in 0..200 {
        let mid = 0.5 * (low + high);
        if 2.0 * f64::exp(mid) + mid < v {
            low = mid;
        } else {
            high = mid;
        }
    }
    let y = f64::exp(low);
    y * (y + 1.0)
}

/// The reference at the drain, gate, source and bulk voltages in V.
fn reference([drain, gate, source, bulk]: [f64; 4]) -> Reference {
    let ut = 1.3807e-23 * TEMPERATURE / 1.602e-19;
    let (vd, vg, vs) = (drain - bulk, gate - bulk, source - bulk);
    // (33), (38), (39).
    let effective = vg - VTO + PHI + GAMMA * PHI.sqrt();
    let pinch_off = if effective > 0.0 {
        effective - PHI - GAMMA * ((effective + (GAMMA / 2.0).powi(2)).sqrt() - GAMMA / 2.0)
    } else {
        -PHI
    };
    let slope = 1.0 + 0.5 * GAMMA / (pinch_off + PHI + 4.0 * ut).sqrt();
    // (44), (57).
    let forward = interpolation((pinch_off - vs) / ut);
    let reverse = interpolation((pinch_off - vd) / ut);
    // (69)-(75).
    let root = (pinch_off + PHI + 1e-6).sqrt();
    let nq = 1.0 + 0.5 * GAMMA / root;
    let (a, b) = ((forward + 0.25).sqrt(), (reverse + 0.25).sqrt());
    let inversion = nq * (1.0 - 4.0 * ((a + b).powi(2) - a * b) / (3.0 * (a + b)));
    let depletion = if effective > 0.0 {
        -GAMMA * root / ut - inversion * (1.0 - 1.0 / nq)
    } else {
        -effective / ut
    };
    // (59)-(62).
    let per_volt = COX / E0 / 104.5e-12;
    let mobility = (1.0 + per_volt * GAMMA * PHI.sqrt())
        / (1.0 + per_volt * ut * (depletion + inversion / 2.0).abs());
    // (58), (65), (66).
    let specific = 2.0 * slope * (KP * W / L * mobility) * ut.powi(2);
    Reference {
        current: specific * (forward - reverse),
        forward,
        reverse,
        mobility,
    }
}

/// The stated points: the region of the source end, then the drain, gate,
/// source and bulk voltages in V. Every region has points with the source
/// above the bulk, in triode or saturation.
const POINTS: [(Region, [f64; 4]); 10] = [
    (Region::Weak, [1.0, 0.3, 0.0, 0.0]),
    (Region::Weak, [1.3, 0.8, 0.3, 0.0]),
    (Region::Weak, [0.22, 0.8, 0.2, -0.5]),
    (Region::Moderate, [1.0, 0.75, 0.0, 0.0]),
    (Region::Moderate, [1.2, 1.1, 0.2, 0.0]),
    (Region::Moderate, [0.45, 1.4, 0.4, -0.3]),
    (Region::Strong, [3.0, 2.0, 0.0, 0.0]),
    (Region::Strong, [0.05, 2.0, 0.0, 0.0]),
    (Region::Strong, [0.4, 2.5, 0.3, 0.0]),
    (Region::Strong, [2.5, 2.2, 0.2, -1.0]),
];

/// The terminals with the drain and the source exchanged.
fn exchanged([d, g, s, b]: [f64; 4]) -> [f64; 4] {
    [s, g, d, b]
}

fn compiled() -> (Scratch, PathBuf) {
    compiled_with(&codegen::Options::default())
}

fn compiled_with(options: &codegen::Options) -> (Scratch, PathBuf) {
    let scratch = Scratch::new("ekv");
    let library = scratch.path().join("ekv26.osdi");
    let result = codegen::compile_source("ekv26.va", MODEL, &library, options).unwrap();
    assert_eq!(result.modules, ["ekv26"]);
    (scratch, library)
}

fn in_process(check: impl FnOnce(&mut Device<'_>)) {
    let (_scratch, path) = compiled();
    let library = Library::open(path).unwrap();
    let mut device = Device::setup(
        library.descriptor(0).unwrap(),
        TEMPERATURE,
        &[
            ("vto", VTO),
            ("gamma", GAMMA),
            ("phi", PHI),
            ("kp", KP),
            ("cox", COX),
            ("e0", E0),
        ],
        &[("w", W), ("l", L)],
    )
    .unwrap();
    assert_eq!(device.unknowns().len(), 4);
    check(&mut device);
}

fn drain_current(device: &mut Device<'_>, bias: [f64; 4]) -> f64 {
    let residuals = device.evaluate(&bias).unwrap().residuals().unwrap();
    let drain = residuals[0].resistive;
    assert_eq!(residuals[2].resistive, -drain, "source current at {bias:?}");
    for (terminal, residual) in residuals.iter().enumerate() {
        assert_eq!(residual.reactive, 0.0, "charge at terminal {terminal}");
    }
    assert_eq!([residuals[1].resistive, residuals[3].resistive], [0.0; 2]);
    drain
}

#[test]
fn the_compiled_current_is_that_of_the_reference_in_every_inversion_region() {
    in_process(|device| {
        for (region, bias) in POINTS {
            let expected = reference(bias);
            assert_eq!(Region::of(expected.forward), region, "{bias:?}");
            let found = drain_current(device, bias);
            eprintln!(
                "{region:?} {bias:?} V: if = {:.3e}, ir = {:.3e}, mobility {:.3}, id = {found:.9e} A, reference {:.9e} A",
                expected.forward, expected.reverse, expected.mobility, expected.current
            );
            assert!(
                IN_PROCESS.allows(found, expected.current),
                "{bias:?}: {found} A, reference {} A",
                expected.current
            );
        }
    });
}

#[test]
fn the_compiled_current_matches_the_reference_in_accumulation() {
    in_process(|device| {
        let bias = [1.0, -0.8, 0.0, 0.0];
        let [_, gate, _, bulk] = bias;
        assert!(gate - bulk - VTO + PHI + GAMMA * PHI.sqrt() < 0.0);

        let expected = reference(bias).current;
        let found = drain_current(device, bias);
        // The current is small enough that the inversion tests' absolute
        // tolerance would mask a change to the accumulation formula.
        let tolerance = Tolerance::new(0.0, IN_PROCESS.rel_tol);
        assert!(
            expected > 0.0 && tolerance.allows(found, expected),
            "{bias:?}: {found} A, reference {expected} A"
        );
    });
}

#[test]
fn exchanging_drain_and_source_negates_the_current() {
    // The exchange swaps the two normalized currents and leaves all else, so
    // only rounding is left: 1e-12 relative.
    let tolerance = Tolerance::new(1e-20, 1e-12);
    in_process(|device| {
        let mut biased = 0;
        for (_, bias) in POINTS {
            let [_, _, source, bulk] = bias;
            if source == bulk {
                continue;
            }
            biased += 1;
            let forward = drain_current(device, bias);
            let reverse = drain_current(device, exchanged(bias));
            assert!(forward > 0.0 && reverse < 0.0, "{bias:?}");
            assert!(
                tolerance.allows(-reverse, forward),
                "{bias:?}: {forward} A, exchanged {reverse} A"
            );
        }
        assert!(biased >= 6, "{biased} points with a source above the bulk");
    });
}

#[test]
fn the_jacobian_matches_finite_differences_in_every_region_and_both_orientations() {
    in_process(|device| {
        for (region, bias) in POINTS {
            for bias in [bias, exchanged(bias)] {
                let report = device.check_jacobian(&bias, Default::default()).unwrap();
                assert!(report.passed(), "{region:?}: {report:?}");
            }
        }
    });
}

/// `FE_INVALID` and `FE_DIVBYZERO` of `<fenv.h>`.
#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
mod fenv {
    use std::ffi::c_int;

    pub const INVALID: c_int = 0x01;
    #[cfg(target_arch = "aarch64")]
    pub const DIVBYZERO: c_int = 0x02;
    #[cfg(target_arch = "x86_64")]
    pub const DIVBYZERO: c_int = 0x04;

    extern "C" {
        pub fn feclearexcept(excepts: c_int) -> c_int;
        pub fn fetestexcept(excepts: c_int) -> c_int;
    }
}

/// The interpolation function guards a logarithm, whose derivative divides by
/// a value that is only assigned under the guard. A compiler that runs the
/// division ahead of the guard divides by zero where the model computes
/// nothing (Apple clang on arm64 does).
///
/// The operands are elements of an array on the stack, so what a speculated
/// division computes is whatever the stack holds, and whether it raises an
/// exception depends on the caller. The second library has such storage
/// zeroed: a division that is run is then 0/0, which raises `FE_INVALID`.
/// It is left out where the compiler rejects the flag, unless
/// `COMPACTC_REQUIRE_ZERO_INIT` is set, as it is on the macOS CI runner.
#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
#[test]
fn evaluation_raises_no_exception_on_either_side_of_the_interpolation_guard() {
    check_exceptions(&codegen::Options::default());

    let zeroed = codegen::Options {
        c_flags: vec![ZERO_INIT.into()],
        ..codegen::Options::default()
    };
    if std::env::var_os("COMPACTC_REQUIRE_ZERO_INIT").is_some() || accepts(&zeroed) {
        check_exceptions(&zeroed);
    } else {
        eprintln!("skipping the zero-initialised build: the compiler rejects {ZERO_INIT}");
    }
}

#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
const ZERO_INIT: &str = "-ftrivial-auto-var-init=zero";

/// Whether the compiler takes the flags of `options`, given that it builds the
/// model without them: GCC 11 does not know [`ZERO_INIT`], and upstream
/// Clang 14 wants a second flag with it.
#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
fn accepts(options: &codegen::Options) -> bool {
    let scratch = Scratch::new("ekv-probe");
    let library = scratch.path().join("ekv26.osdi");
    match codegen::compile_source("ekv26.va", MODEL, &library, options) {
        Ok(_) => true,
        Err(codegen::Error::Toolchain(message)) => {
            eprintln!("{message}");
            false
        }
        Err(error) => panic!("{error}"),
    }
}

#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
fn check_exceptions(options: &codegen::Options) {
    const KELVIN: f64 = 285.0;
    const CARD_VTO: f64 = 0.42;
    let flags = &options.c_flags;
    let (_scratch, path) = compiled_with(options);
    let library = Library::open(path).unwrap();
    let mut device = Device::setup(
        library.descriptor(0).unwrap(),
        KELVIN,
        &[("vto", CARD_VTO)],
        &[("w", 5e-6), ("l", 1e-6)],
    )
    .unwrap();

    // The argument of the reverse interpolation, whose guard is `v > 1`.
    let reverse_argument = |[drain, gate, _, bulk]: [f64; 4]| {
        let (gamma, phi) = (1.0_f64, 0.7_f64);
        let effective = gate - bulk - CARD_VTO + phi + gamma * phi.sqrt();
        let pinch_off =
            effective - phi - gamma * ((effective + gamma * gamma / 4.0).sqrt() - gamma / 2.0);
        (pinch_off - (drain - bulk)) / (1.3807e-23 * KELVIN / 1.602e-19)
    };

    for (taken, bias) in [
        (false, [0.9, 0.2, 0.05, -0.4]),
        (true, [0.1, 2.0, 0.05, -0.4]),
    ] {
        assert_eq!(reverse_argument(bias) > 1.0, taken, "{bias:?}");

        // SAFETY: these only touch the floating-point flags of this thread.
        assert_eq!(
            unsafe { fenv::feclearexcept(fenv::INVALID | fenv::DIVBYZERO) },
            0
        );
        let mut point = device.evaluate(&bias).unwrap();
        let residuals = point.residuals().unwrap().to_vec();
        let jacobian = point.jacobian().unwrap();
        // SAFETY: as above.
        let raised = unsafe { fenv::fetestexcept(fenv::INVALID | fenv::DIVBYZERO) };
        assert_eq!(
            raised & fenv::DIVBYZERO,
            0,
            "{flags:?} {bias:?}: FE_DIVBYZERO"
        );
        assert_eq!(raised & fenv::INVALID, 0, "{flags:?} {bias:?}: FE_INVALID");

        for residual in &residuals {
            assert!(residual.resistive.is_finite(), "{bias:?}");
            assert!(residual.reactive.is_finite(), "{bias:?}");
        }
        for entry in jacobian.values() {
            assert!(entry.resistive.is_finite(), "{bias:?}");
            assert!(entry.reactive.is_finite(), "{bias:?}");
        }
        assert!(residuals[0].resistive != 0.0, "{bias:?}");
        let report = device.check_jacobian(&bias, Default::default()).unwrap();
        assert!(report.passed(), "{bias:?}: {report:?}");
    }
}

/// The bound on a simulated current against the reference: 1e-9 relative,
/// as in-process, and 1e-20 A, far below the weakest current of the sweeps,
/// about 1e-14 A.
const SIMULATED: Tolerance = Tolerance {
    abs_tol: 1e-20,
    rel_tol: 1e-9,
};

/// The bound on the curves of the two compilers in one simulator: the same.
const COMPILERS: Tolerance = SIMULATED;

/// The bias of the sweeps: drain, gate (swept), source and bulk voltages in V,
/// the source 0.2 V above the bulk.
const SWEPT: [f64; 4] = [1.2, 0.0, 0.2, 0.0];

/// The gate from weak to strong inversion, in V.
const SWEEP: (f64, f64, f64) = (0.3, 2.5, 0.05);

/// The gate voltages and drain currents of a gate sweep of the device of
/// `library`, with its drain and source voltages as in `bias`. The deck uses
/// a tight `reltol` and sets `abstol` below the smallest drain currents
/// (see `compactc/README.md`).
fn sweep(
    harness: &Harness,
    library: &Path,
    [vd, vg, vs, vb]: [f64; 4],
) -> Result<Vec<(f64, f64)>, Error> {
    let deck = Deck::new("ekv")
        .line(".option gmin=1e-15 reltol=1e-12 abstol=1e-18")
        .pre_osdi(library)
        .line(format!("N1 d g s b m w={W} l={L}"))
        .line(format!(
            ".model m ekv26 vto={VTO} gamma={GAMMA} phi={PHI} kp={KP} cox={COX} e0={E0}"
        ))
        .line(format!("Vd d 0 {vd}"))
        .line(format!("Vg g 0 {vg}"))
        .line(format!("Vs s 0 {vs}"))
        .line(format!("Vb b 0 {vb}"))
        .saves(["i(vd)"]);
    let (start, stop, step) = SWEEP;
    let plot: RawData = harness.run(
        &deck,
        &Analysis::Dc {
            source: "Vg".to_owned(),
            start,
            stop,
            step,
        },
    )?;
    let gates = plot.sweep().expect("a sweep");
    let samples = &plot.signal("i(vd)").expect("the drain source").samples;
    assert_eq!(gates.len(), ((stop - start) / step).round() as usize + 1);
    // The current of the source `Vd` is the negative of that into the drain.
    Ok(gates
        .into_iter()
        .zip(samples.iter().map(|sample| -sample.re))
        .collect())
}

#[test]
fn an_ngspice_sweep_from_weak_to_strong_inversion_gives_the_reference_currents() {
    let Some(harness) = Harness::for_test() else {
        return;
    };
    let (_scratch, library) = compiled();
    for bias in [SWEPT, exchanged(SWEPT)] {
        let curve = sweep(&harness, &library, bias).unwrap();
        let mut regions = Vec::new();
        let mut widest: f64 = 0.0;
        for (gate, found) in curve {
            let [vd, _, vs, vb] = bias;
            let expected = reference([vd, gate, vs, vb]);
            let region = Region::of(expected.forward.max(expected.reverse));
            if regions.last() != Some(&region) {
                regions.push(region);
            }
            if expected.current != 0.0 {
                widest = widest.max(((found - expected.current) / expected.current).abs());
            }
            assert!(
                SIMULATED.allows(found, expected.current),
                "{bias:?}, vg {gate} V: {found} A, reference {} A",
                expected.current
            );
        }
        eprintln!("{bias:?}: widest relative deviation from the reference {widest:.3e}");
        assert_eq!(regions, [Region::Weak, Region::Moderate, Region::Strong]);
    }
}

#[test]
fn the_reference_compiler_gives_the_same_curves() {
    let Some(compiler) = std::env::var_os("OPENVAF_BIN") else {
        eprintln!("skipping: set OPENVAF_BIN to an external OpenVAF executable");
        return;
    };
    let Some(harness) = Harness::for_test() else {
        return;
    };
    let (scratch, library) = compiled();
    let source = scratch.write("reference/ekv26.va", MODEL);
    let external = scratch.path().join("reference/ekv26.osdi");
    compile_openvaf(compiler, &source, &external).expect("run OPENVAF_BIN");
    for bias in [SWEPT, exchanged(SWEPT)] {
        let theirs = match sweep(&harness, &external, bias) {
            // ngspice names the OSDI version it refuses.
            Err(Error::Failed { status, output })
                if output.contains("NGSPICE only supports OSDI") =>
            {
                eprintln!(
                    "skipping: the selected ngspice cannot load the OSDI version \
                     OPENVAF_BIN emits: {status}\n{output}"
                );
                return;
            }
            result => result.unwrap(),
        };
        let ours = sweep(&harness, &library, bias).unwrap();
        let mut widest: f64 = 0.0;
        for ((gate, expected), (_, found)) in theirs.into_iter().zip(ours) {
            if expected != 0.0 {
                widest = widest.max(((found - expected) / expected).abs());
            }
            assert!(
                COMPILERS.allows(found, expected),
                "{bias:?}, vg {gate} V: compactc {found} A, OPENVAF_BIN {expected} A"
            );
        }
        eprintln!("{bias:?}: widest relative deviation between the compilers {widest:.3e}");
    }
}
