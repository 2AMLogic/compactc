//! Compile one CMC model with both compilers and check each ngspice plot
//! against its declared grid before comparing the two builds.

use std::path::{Path, PathBuf};

use compactc::codegen;
use compactc_harness::{compile_openvaf, AcScale, Analysis, RawData, Tolerance};

pub fn compile_libraries(dir: &Path, source: &Path, openvaf: &Path) -> (PathBuf, PathBuf) {
    let candidate = dir.join("compactc.osdi");
    let reference = dir.join("openvaf.osdi");
    let text = std::fs::read_to_string(source).expect("read the model");
    let name = source.to_str().expect("a UTF-8 path");
    codegen::compile_source(name, &text, &candidate, &codegen::Options::default())
        .unwrap_or_else(|err| panic!("compactc: {err:?}"));
    compile_openvaf(openvaf, source, &reference).expect("OpenVAF compiles the model");
    (candidate, reference)
}

fn sweep_coordinate(analysis: &Analysis, index: usize) -> f64 {
    let index = index as f64;
    match analysis {
        Analysis::Dc { start, step, .. } => start + step * index,
        Analysis::Tran { step, .. } => step * index,
        Analysis::Ac {
            scale: AcScale::Dec,
            start,
            points,
            ..
        }
        | Analysis::Noise {
            scale: AcScale::Dec,
            start,
            points,
            ..
        } => start * 10_f64.powf(index / f64::from(*points)),
        _ => unreachable!("the CMC checks use only DC, transient and decade sweeps"),
    }
}

/// Check one plot against the declared analysis before comparing the two builds.
pub fn validate_plot(
    plot: &RawData,
    analysis: &Analysis,
    points: usize,
    quantities: &[&str],
) -> Result<(), String> {
    if plot.points() != points {
        return Err(format!(
            "incomplete: {} points, expected {points}",
            plot.points()
        ));
    }
    let complex = matches!(analysis, Analysis::Ac { .. });
    if plot.is_complex() != complex {
        let expected = if complex { "complex" } else { "real" };
        return Err(format!("expected a {expected} plot"));
    }
    let sweep = plot.sweep().ok_or("the plot has no sweep")?;
    // Allow rounding of coordinates independently of the signal error limits.
    let grid_tolerance = Tolerance::new(0.0, 1e-9);
    for (index, &got) in sweep.iter().enumerate() {
        let expected = sweep_coordinate(analysis, index);
        if !grid_tolerance.allows(got, expected) {
            return Err(format!(
                "sweep point {index}: got {got:.12e}, expected {expected:.12e}"
            ));
        }
    }
    for name in quantities {
        let signal = plot
            .signal(name)
            .ok_or_else(|| format!("no vector {name}"))?;
        for (index, sample) in signal.samples.iter().enumerate() {
            if !sample.re.is_finite() || !sample.im.is_finite() {
                return Err(format!("{name}: non-finite sample at point {index}"));
            }
        }
    }
    Ok(())
}
