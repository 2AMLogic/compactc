//! BSIM-CMG 107.0.0 default-parameter DC gate sweeps in ngspice, compiled by
//! compactc and by OpenVAF from the same unmodified source.
//!
//! The model and the reference compiler are external downloads, so the test
//! is ignored by default. `scripts/bsimcmg-dc.sh` fetches both, checks their
//! hashes and runs it; `docs/bsimcmg.md` describes the setup.

mod common;

use std::path::{Path, PathBuf};

use common::Scratch;
use compactc::codegen;
use compactc_harness::{
    compile_openvaf, Analysis, Compare, Deck, Harness, Ngspice, RawData, Tolerance,
};

/// The bound on `|compactc - openvaf|` at each point: 1e-15 A, far below the
/// smallest current of either sweep (about 3e-13 A), plus 1e-6 of the
/// reference.
const LIMIT: Tolerance = Tolerance {
    abs_tol: 1e-15,
    rel_tol: 1e-6,
};

const POINTS: usize = 17;

/// The path an environment variable must name.
fn required(name: &str) -> PathBuf {
    std::env::var_os(name)
        .map(PathBuf::from)
        .unwrap_or_else(|| panic!("set {name}; see docs/bsimcmg.md"))
}

/// The gate sweep of one polarity, `sign` being 1 for n and -1 for p.
fn sweep(harness: &Harness, library: &Path, sign: f64) -> RawData {
    let devtype = i32::from(sign > 0.0);
    let deck = Deck::new("BSIM-CMG 107 default DC smoke check")
        .pre_osdi(library)
        .line(".temp 27")
        .line(format!(".model cmg bsimcmg devtype={devtype}"))
        .line("N1 d g 0 0 cmg")
        .line(format!("VD d 0 {}", 0.7 * sign))
        .line("VG g 0 0")
        .saves(["i(vd)"]);
    let analysis = Analysis::Dc {
        source: "VG".to_owned(),
        start: 0.0,
        stop: 0.8 * sign,
        step: 0.05 * sign,
    };
    let plot = harness
        .run(&deck, &analysis)
        .unwrap_or_else(|err| panic!("{} devtype={devtype}: {err}", library.display()));
    assert_eq!(
        plot.points(),
        POINTS,
        "{} devtype={devtype}: incomplete sweep",
        library.display()
    );
    let current = plot.signal("i(vd)").expect("i(vd) is saved");
    for (index, sample) in current.samples.iter().enumerate() {
        assert!(
            sample.re.is_finite(),
            "{} devtype={devtype}: point {index} is {}",
            library.display(),
            sample.re
        );
    }
    plot
}

#[test]
#[ignore = "needs external downloads; run scripts/bsimcmg-dc.sh"]
fn default_dc_sweeps_agree_with_openvaf() {
    let source = required("BSIMCMG_SOURCE");
    let openvaf = required("OPENVAF_BIN");
    let harness = Harness::new(Ngspice::new(required("NGSPICE_BIN")));

    let scratch = Scratch::new("bsimcmg");
    let candidate = scratch.path().join("compactc.osdi");
    let reference = scratch.path().join("openvaf.osdi");
    let text = std::fs::read_to_string(&source).expect("read the model");
    let name = source.to_str().expect("a UTF-8 path");
    codegen::compile_source(name, &text, &candidate, &codegen::Options::default())
        .unwrap_or_else(|err| panic!("compactc: {err:?}"));
    compile_openvaf(&openvaf, &source, &reference).expect("OpenVAF compiles the model");

    let mut failed = Vec::new();
    for (polarity, sign) in [("n", 1.0), ("p", -1.0)] {
        let expected = sweep(&harness, &reference, sign);
        let actual = sweep(&harness, &candidate, sign);
        let comparison = Compare::new(LIMIT)
            .plots(&expected, &actual)
            .expect("the plots have the same vectors and grid");
        let signal = &comparison.signals[0];
        // The point furthest along its own bound.
        let worst = expected
            .signal("i(vd)")
            .unwrap()
            .samples
            .iter()
            .zip(actual.signal("i(vd)").unwrap().samples)
            .enumerate()
            .map(|(index, (want, got))| {
                let deviation = (got.re - want.re).abs();
                (index, deviation, deviation / want.re.abs())
            })
            .max_by(|a, b| a.2.total_cmp(&b.2))
            .expect("17 points");
        println!(
            "{polarity}-type: {} points, max |a-b| = {:.3e} A, worst relative {:.3e} at point {}",
            signal.points, signal.max_abs_diff, worst.2, worst.0
        );
        if !comparison.passes() {
            failed.push(format!("{polarity}-type:\n{comparison}"));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}
