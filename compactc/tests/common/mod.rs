//! Shared by the integration tests of the `compactc` crate: keeps the scratch
//! files of a test in one place, compiles the OSDI fixture with `rustc`, and
//! holds the helpers more than one test binary needs. Each test binary
//! compiles this module on its own and uses the part it needs.

#![allow(dead_code)]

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
