//! The host C toolchain: the compiler that turns the emitted C into a shared
//! library.
//!
//! The compiler is the one [`Options::compiler`] names, else the one `CC`
//! names, else the first of `cc`, `gcc` and `clang` that runs. It is asked
//! for a C99 shared library with the strict floating-point semantics the
//! emitted code is written for: no contraction of expressions, so that every
//! operation rounds as the DAG's evaluation does, and with the math
//! functions setting `errno`, so that none runs ahead of its condition.
//!
//! [`Options::compiler`]: super::Options::compiler

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::path::Path;
use std::process::Command;

/// The compilers tried, in order, when neither the options nor `CC` names one.
const CANDIDATES: [&str; 3] = ["cc", "gcc", "clang"];

/// The flags every compilation is given: a C99 shared library, with
/// expression contraction off and nothing else that would change a value.
const FLAGS: [&str; 6] = [
    "-std=c99",
    "-O2",
    "-fPIC",
    "-shared",
    "-ffp-contract=off",
    // Apple's clang leaves `errno` out by default, which lets it run a `sqrt`
    // ahead of the condition that guards it and raise the invalid-operation
    // exception where the model computes nothing.
    "-fmath-errno",
];

/// The libraries to link. They follow the source: a linker that keeps only
/// the libraries needed so far would drop one named ahead of it.
pub(super) const LIBRARIES: [&str; 1] = ["-lm"];

/// Why the host toolchain could not compile the emitted C.
#[derive(Debug)]
pub(super) enum ToolchainError {
    /// No C compiler could be run: names those that were tried.
    Missing {
        /// The compilers tried, in order.
        tried: Vec<String>,
        /// Why the last of them could not be run.
        reason: String,
    },
    /// The compiler ran and failed: says which, and what it printed.
    Failed {
        /// The compiler.
        compiler: String,
        /// The command it was given.
        command: String,
        /// How it ended.
        status: String,
        /// What it wrote to its error stream.
        stderr: String,
        /// What it wrote to its output stream.
        stdout: String,
    },
}

impl fmt::Display for ToolchainError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing { tried, reason } => write!(
                f,
                "no C compiler could be run (tried {}): {reason}; set CC or Options::compiler to a working compiler",
                tried.join(", ")
            ),
            Self::Failed {
                compiler,
                command,
                status,
                stderr,
                stdout,
            } => {
                write!(f, "the C compiler {compiler} failed ({status}): {command}")?;
                let text = format!("{stderr}{stdout}");
                if text.trim().is_empty() {
                    Ok(())
                } else {
                    write!(f, "\n{}", text.trim_end())
                }
            }
        }
    }
}

/// Why a program could not be run, in words.
fn why(err: &std::io::Error) -> String {
    match err.kind() {
        std::io::ErrorKind::NotFound => "it is not on PATH".to_owned(),
        std::io::ErrorKind::PermissionDenied => "it cannot be run".to_owned(),
        _ => err.to_string(),
    }
}

/// The compiler the options name, else the one `CC` names, else the first
/// of [`CANDIDATES`] that runs.
pub(super) fn compiler(named: Option<&OsString>) -> Result<OsString, ToolchainError> {
    let mut tried = Vec::new();
    let from_env = std::env::var_os("CC");
    let mut candidates = named.into_iter().chain(from_env.iter());
    if let Some(compiler) = candidates.next() {
        tried.push(compiler.to_string_lossy().into_owned());
        // A compiler that is named is used as it stands: its failure is
        // reported rather than passed over for another.
        return match Command::new(compiler).arg("--version").output() {
            Ok(_) => Ok(compiler.clone()),
            Err(err) => Err(ToolchainError::Missing {
                tried,
                reason: why(&err),
            }),
        };
    }
    let mut reason = String::new();
    for candidate in CANDIDATES {
        tried.push(candidate.to_owned());
        match Command::new(candidate).arg("--version").output() {
            Ok(_) => return Ok(OsString::from(candidate)),
            Err(err) => reason = why(&err),
        }
    }
    Err(ToolchainError::Missing { tried, reason })
}

/// The flags of a compilation: [`FLAGS`], then those of `extra`.
pub(super) fn flags(extra: &[OsString]) -> Vec<OsString> {
    FLAGS
        .iter()
        .map(OsString::from)
        .chain(extra.iter().cloned())
        .collect()
}

/// The command line of a compilation, as text.
fn line(compiler: &OsStr, flags: &[OsString], source: &Path, output: &Path) -> String {
    let mut words = vec![compiler.to_string_lossy().into_owned()];
    words.extend(flags.iter().map(|flag| flag.to_string_lossy().into_owned()));
    words.extend([
        "-o".to_owned(),
        output.display().to_string(),
        source.display().to_string(),
    ]);
    words.extend(LIBRARIES.map(str::to_owned));
    words.join(" ")
}

/// Compiles `source` into the shared library `library`, with `flags`.
pub(super) fn compile(
    compiler: &OsStr,
    flags: &[OsString],
    source: &Path,
    library: &Path,
) -> Result<(), ToolchainError> {
    let run = Command::new(compiler)
        .args(flags)
        .arg("-o")
        .arg(library)
        .arg(source)
        .args(LIBRARIES)
        .output();
    let result = match run {
        Ok(result) => result,
        Err(err) => {
            return Err(ToolchainError::Missing {
                tried: vec![compiler.to_string_lossy().into_owned()],
                reason: why(&err),
            })
        }
    };
    if result.status.success() {
        return Ok(());
    }
    Err(ToolchainError::Failed {
        compiler: compiler.to_string_lossy().into_owned(),
        command: line(compiler, flags, source, library),
        status: match result.status.code() {
            Some(code) => format!("exit status {code}"),
            None => "it was terminated by a signal".to_owned(),
        },
        stderr: String::from_utf8_lossy(&result.stderr).into_owned(),
        stdout: String::from_utf8_lossy(&result.stdout).into_owned(),
    })
}
