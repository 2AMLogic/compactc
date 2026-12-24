//! Shared by the OSDI tests: compiles the fixture with `rustc` and keeps the
//! scratch files of a test in one place. Each test binary compiles this module
//! on its own and uses the part it needs.

#![allow(dead_code)]

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// A directory under the system temporary directory, removed when dropped.
pub struct Scratch {
    path: PathBuf,
}

impl Scratch {
    /// A new, empty directory.
    pub fn new(tag: &str) -> Self {
        let temp = std::env::temp_dir();
        for _ in 0..64 {
            let path = temp.join(format!(
                "compactc-osdi-{tag}-{}-{}",
                std::process::id(),
                SEQUENCE.fetch_add(1, Ordering::Relaxed)
            ));
            match std::fs::create_dir(&path) {
                Ok(()) => return Self { path },
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => panic!("cannot create a scratch directory: {err}"),
            }
        }
        panic!("no free scratch directory name")
    }

    /// The directory.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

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

/// Writes `source` into `dir` as `name.rs`, with the ABI declarations of
/// [`abi_source`] available as module `abi`, and returns its path.
pub fn write_source(dir: &Path, name: &str, source: &str) -> PathBuf {
    let path = dir.join(format!("{name}.rs"));
    std::fs::write(&path, source).unwrap_or_else(|err| panic!("cannot write the source: {err}"));
    path
}
