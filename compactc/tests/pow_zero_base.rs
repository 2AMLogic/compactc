//! The derivative of `pow(x, y)` in its exponent at a base of zero.
//!
//! `x^y ln(x) y'` evaluates to `0 * -inf` there. A saturation function such
//! as `pow(vds / vdsat, m)`, with a bias-dependent `m`, meets it at the first
//! point of a DC sweep, where one NaN in the Jacobian stops the simulator.

mod common;

use common::Scratch;
use compactc::codegen;
use compactc::osdi::{Device, Library};

/// The exponent reads the gate. With `k = 0` its derivative is zero only
/// when the model runs, so the compiler cannot drop the term.
const MODEL: &str = r#"
nature Voltage; units = "V"; access = V; abstol = 1u; endnature
nature Current; units = "A"; access = I; abstol = 1p; endnature
discipline electrical; potential Voltage; flow Current; enddiscipline

module zero_base(d, g, s);
    inout d, g, s;
    electrical d, g, s;
    parameter real k = 0.0;
    parameter real m = 4.0;
    analog I(d, s) <+ pow(V(d, s), m + k * V(g, s));
endmodule
"#;

#[test]
fn the_jacobian_is_finite_and_right_at_and_above_a_zero_base() {
    let scratch = Scratch::new("pow-zero-base");
    let path = scratch.path().join("zero_base.osdi");
    codegen::compile_source("zero_base.va", MODEL, &path, &codegen::Options::default()).unwrap();
    let library = Library::open(path).unwrap();
    for k in [0.0, 0.5] {
        let mut device =
            Device::setup(library.descriptor(0).unwrap(), 300.15, &[("k", k)], &[]).unwrap();
        // The drain, gate and source voltages; the source is grounded.
        for (vd, vg) in [(0.0, 0.0), (0.0, 0.7), (0.5, 0.7)] {
            let jacobian = device.evaluate(&[vd, vg, 0.0]).unwrap().jacobian().unwrap();
            let exponent = 4.0 + k * vg;
            let by_drain = exponent * f64::powf(vd, exponent - 1.0);
            let by_gate = if vd == 0.0 {
                0.0
            } else {
                k * f64::powf(vd, exponent) * vd.ln()
            };
            for (column, expected) in [(0, by_drain), (1, by_gate)] {
                let actual = jacobian
                    .get(&(0, column))
                    .map_or(0.0, |entry| entry.resistive);
                assert!(
                    (actual - expected).abs() <= 1e-12 * expected.abs(),
                    "k = {k}, vd = {vd}, vg = {vg}, column {column}: {actual}, not {expected}"
                );
            }
        }
    }
}
