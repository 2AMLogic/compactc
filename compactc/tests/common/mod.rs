//! Shared by the integration tests of the `compactc` crate: keeps the scratch
//! files of a test in one place, compiles the OSDI fixture with `rustc`, and
//! holds the helpers more than one test binary needs. Each test binary
//! compiles this module on its own and uses the part it needs.

#![allow(dead_code)]

pub mod cmc;
pub mod ngspice;
mod scratch;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

use compactc::codegen::{self, Options};
use compactc::osdi::Library;

pub use scratch::Scratch;

/// The crate directory: where the fixture and the ABI declarations live.
pub fn crate_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// The `rustc` that compiles the fixtures: `$RUSTC` when set, else the one
/// next to the `cargo` that built this test, else the first on `PATH`.
fn rustc() -> OsString {
    if let Some(rustc) = std::env::var_os("RUSTC") {
        return rustc;
    }
    let next_to_cargo = Path::new(env!("CARGO")).with_file_name("rustc");
    if next_to_cargo.is_file() {
        return next_to_cargo.into_os_string();
    }
    OsString::from("rustc")
}

/// Compiles `source` into the shared library `name` inside `dir`, with the
/// `--cfg` values `cfgs`, and returns its path.
pub fn compile(dir: &Path, name: &str, source: &Path, cfgs: &[&str]) -> PathBuf {
    let library = dir.join(format!(
        "{}{name}{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    ));
    let mut command = Command::new(rustc());
    command
        .args(["--edition", "2021", "--crate-type", "cdylib"])
        .arg(source)
        .arg("-o")
        .arg(&library);
    for cfg in cfgs {
        command.args(["--cfg", cfg]);
    }
    let output = command
        .output()
        .unwrap_or_else(|err| panic!("cannot run rustc to compile {}: {err}", source.display()));
    assert!(
        output.status.success(),
        "rustc could not compile {}:\n{}",
        source.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    library
}

/// Compiles and opens a Verilog-A fixture. Keep the returned scratch directory
/// in scope while using the library.
pub fn compiled(suite: &str, name: &str, text: &str) -> (Scratch, Library) {
    let scratch = Scratch::new(&format!("{suite}-{name}"));
    let output = scratch.path().join(format!("{name}.osdi"));
    codegen::compile_source(&format!("{name}.va"), text, &output, &Options::default())
        .unwrap_or_else(|err| panic!("{name} compiles: {err}"));
    let library = Library::open(&output).unwrap();
    (scratch, library)
}

/// The path as text, to compare with the names a source map gives its files.
pub fn shown(path: &Path) -> String {
    path.display().to_string()
}

/// The one-based line and column of the first place `needle` is in `text`.
pub fn place(text: &str, needle: &str) -> (usize, usize) {
    let at = text
        .find(needle)
        .unwrap_or_else(|| panic!("{needle:?} is in the text"));
    let before = &text[..at];
    (
        before.matches('\n').count() + 1,
        before.rsplit('\n').next().unwrap_or("").chars().count() + 1,
    )
}

/// The relative error of `found` from `expected`, which is not zero.
pub fn relative(found: f64, expected: f64) -> f64 {
    (found - expected).abs() / expected.abs()
}

/// The power a table of three points gives at `freq` (Accellera Verilog-AMS
/// LRM, 4.6.4.3, 4.6.4.4), as the test computes it on its own: the power of
/// an end outside the table, and between two neighbours a line in the
/// frequency, or in the base-10 logarithm of both when `logarithmic`.
pub fn table_power(freq: f64, points: &[(f64, f64); 3], logarithmic: bool) -> f64 {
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

/// A small deterministic generator, so that a test is repeatable.
pub struct Sequence(pub u64);

impl Sequence {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}
