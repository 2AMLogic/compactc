//! Operating-point variables in the external simulator, run as a black box:
//! the value ngspice saves as `@<instance>[<name>]` is the one the in-process
//! host reads at the same bias.
//!
//! Without ngspice the test skips unless `COMPACTC_REQUIRE_NGSPICE` is set.

mod common;

use common::Scratch;
use compactc::codegen;
use compactc::osdi::{Device, Library};
use compactc_harness::{Analysis, Deck, Harness};

const DIODE: &str = include_str!("fixtures/osdi/opvar_diode.va");

#[test]
fn ngspice_saves_the_operating_point_values_the_in_process_host_reads() {
    let Some(harness) = Harness::for_test() else {
        return;
    };
    let scratch = Scratch::new("ngspice-opvars");
    let path = scratch.path().join("opvar_diode.osdi");
    codegen::compile_source("opvar_diode.va", DIODE, &path, &codegen::Options::default()).unwrap();
    let library = Library::open(&path).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    let names = ["id", "gd", "qd", "itotal", "rd"];
    let bias = 0.6;
    for m in [1.0, 3.0] {
        let deck = Deck::new("operating-point variables")
            .pre_osdi(&path)
            .line(format!("V1 a 0 {bias}"))
            .line(format!("N1 a 0 opvar_diode m={m}"))
            .line(".model opvar_diode opvar_diode")
            .saves(names.map(|name| format!("@n1[{name}]")));
        let plot = harness.run(&deck, &Analysis::Op).unwrap();
        // ngspice 47 sets the circuit temperature of 27 C.
        let mut device = Device::setup(descriptor, 300.15, &[], &[("m", m)]).unwrap();
        let mut point = device.evaluate(&[bias, 0.0]).unwrap();
        for name in names {
            // ngspice 47 wraps the name of a vector by its units, as in
            // `i(@n1[id])` for amperes.
            let saved = format!("@n1[{name}]");
            let found = plot
                .variables()
                .iter()
                .find(|variable| variable.name.contains(&saved))
                .unwrap_or_else(|| panic!("ngspice saves {saved}"));
            let actual = plot.signal(&found.name).unwrap().samples[0].re;
            let expected = point.opvar(name).unwrap();
            eprintln!("m={m} {name}: ngspice {actual:e}, in process {expected:e}");
            assert!(
                (actual - expected).abs() <= 1e-9 * expected.abs(),
                "m={m} {name}: {actual:e} is not {expected:e}"
            );
        }
    }
}
