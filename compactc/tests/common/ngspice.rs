//! Direct runs of the harness's ngspice binary, for the tests that need what
//! `Harness::run` does not give: the version banner, the console text, the
//! exit status, or an edited deck. Neither run has a timeout.

use std::path::PathBuf;
use std::process::{Command, Output};

use compactc_harness::Harness;

use super::Scratch;

fn binary_path(harness: &Harness) -> PathBuf {
    // Discovery can return a caller-relative path, and batch changes the cwd.
    let path = harness.ngspice().path();
    std::path::absolute(path)
        .unwrap_or_else(|err| panic!("cannot resolve {}: {err}", path.display()))
}

/// Everything `ngspice -v` prints, standard output first.
pub fn banner(harness: &Harness) -> String {
    let path = binary_path(harness);
    let output = Command::new(&path)
        .arg("-v")
        .output()
        .unwrap_or_else(|err| panic!("cannot run {}: {err}", path.display()));
    console(&output)
}

/// The line of a banner that names the ngspice release.
pub fn release_line(banner: &str) -> Option<&str> {
    banner
        .lines()
        .find(|line| line.contains("ngspice-"))
        .map(str::trim)
}

/// The ngspice release of the harness, for the record.
pub fn release(harness: &Harness) -> String {
    release_line(&banner(harness))
        .unwrap_or("ngspice, version unknown")
        .to_owned()
}

/// Writes `deck` to the file `name` in `scratch` and runs it in batch mode
/// there, on one thread. Returns the path of the raw file the run was asked
/// to write, and the finished process. The status is the caller's to check.
pub fn batch(harness: &Harness, scratch: &Scratch, name: &str, deck: &str) -> (PathBuf, Output) {
    let deck_path = scratch.write(name, deck);
    let raw_path = deck_path.with_extension("raw");
    let output = Command::new(binary_path(harness))
        .args(["-n", "-b", "-r"])
        .arg(&raw_path)
        .arg(&deck_path)
        .current_dir(scratch.path())
        // ngspice evaluates device instances on OpenMP threads, whose
        // `OSDI(level) instance: ` prefixes and messages can interleave on
        // one line. One thread keeps each instance's lines whole, so the
        // caller's environment does not override it. `OMP_NUM_THREADS` does
        // not do this: ngspice sets its own count.
        .env("OMP_THREAD_LIMIT", "1")
        .output()
        .expect("run ngspice");
    (raw_path, output)
}

/// What a finished process printed, standard output first.
pub fn console(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}
