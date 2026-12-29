//! The `compactc` command: compiles a Verilog-A file to an OSDI v0.3 library
//! and lists what a library holds.

mod args;
mod info;

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use args::{Command, Compile};
use compactc::codegen;

const HELP: &str = "\
Compile a Verilog-A file to an OSDI v0.3 device library.

Usage:
  compactc [OPTIONS] <MODEL.va>
  compactc info [--temperature <KELVIN>] <LIBRARY.osdi>

Compile options:
  -o <FILE>              Output file [default: MODEL.osdi beside the model;
                         with --emit-c, standard output]
  -I <DIR>               Search DIR for `include files (repeatable)
  -D <NAME>[=<VALUE>]    Define a macro; without =VALUE its text is empty
                         (repeatable)
  --cc <PROGRAM>         C compiler [default: $CC, else cc, gcc or clang]
  --c-flag <FLAG>        Extra flag for the C compiler (repeatable)
  --experimental-batch   Also emit the experimental batched DC evaluator
  --emit-c               Write the C text and run no C compiler
  --max-diagnostics <N>  Diagnostics recorded by one pass [default: 100]

info writes JSON: for each module its terminals, parameters with units and
defaults, and noise sources. Defaults are read at 300.15 K unless
--temperature says otherwise. info loads the library, which RUNS ITS CODE:
give it only a file you trust.

  -h, --help             Print this help
  -V, --version          Print the version

Exit codes:
  0  success
  1  error in the source, a missing `include included
  2  usage error
  3  the C compiler is missing or failed
  4  a file cannot be read or written
  5  the file is not a loadable OSDI v0.3 library
";

/// Why the command failed: its exit code and what it says.
pub struct Failure {
    code: u8,
    message: String,
}

impl Failure {
    const SOURCE: u8 = 1;
    const USAGE: u8 = 2;
    const TOOLCHAIN: u8 = 3;
    const FILE: u8 = 4;
    const LIBRARY: u8 = 5;

    fn new(code: u8, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    fn usage(message: impl Into<String>) -> Self {
        Self::new(Self::USAGE, message)
    }
}

/// The most lines, and bytes, of what the C compiler said that are shown.
const MAX_TOOLCHAIN_LINES: usize = 100;
const MAX_TOOLCHAIN_BYTES: usize = 16 * 1024;

/// `text` cut to the bounds above, saying so when it is.
fn bounded(text: &str) -> String {
    let mut end = text
        .match_indices('\n')
        .nth(MAX_TOOLCHAIN_LINES - 1)
        .map_or(text.len(), |(at, _)| at)
        .min(MAX_TOOLCHAIN_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    if end == text.len() {
        return text.to_owned();
    }
    format!(
        "{}\nnote: output truncated, {} further bytes not shown",
        &text[..end],
        text.len() - end
    )
}

impl From<codegen::Error> for Failure {
    fn from(error: codegen::Error) -> Self {
        let message = error.to_string();
        match error {
            codegen::Error::Source(_) => Self::new(Self::SOURCE, message),
            codegen::Error::Toolchain(_) => Self::new(Self::TOOLCHAIN, bounded(&message)),
            codegen::Error::Read { .. } | codegen::Error::Write { .. } => {
                Self::new(Self::FILE, message)
            }
        }
    }
}

fn print(text: &str) -> Result<(), Failure> {
    let mut out = io::stdout().lock();
    out.write_all(text.as_bytes())
        .and_then(|()| out.flush())
        .map_err(|error| {
            Failure::new(
                Failure::FILE,
                format!("cannot write standard output: {error}"),
            )
        })
}

/// Writes `text` to `path` through a file beside it, so that a failure leaves
/// what is at `path` alone.
fn replace(path: &Path, text: &str) -> Result<(), Failure> {
    let failed = |error: io::Error| {
        Failure::new(
            Failure::FILE,
            format!("cannot write {}: {error}", path.display()),
        )
    };
    let directory = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let staged = directory.join(format!(".compactc-{}.c", std::process::id()));
    let mut file = File::create_new(&staged).map_err(failed)?;
    let written = file
        .write_all(text.as_bytes())
        .and_then(|()| fs::rename(&staged, path));
    written.map_err(|error| {
        let _ = fs::remove_file(&staged);
        failed(error)
    })
}

/// Whether both paths name one existing file.
fn same_file(a: &Path, b: &Path) -> bool {
    matches!((fs::canonicalize(a), fs::canonicalize(b)), (Ok(a), Ok(b)) if a == b)
}

fn compile(command: Compile) -> Result<(), Failure> {
    let Compile {
        input,
        output,
        emit_c,
        options,
    } = command;
    let output: Option<PathBuf> = match output {
        Some(path) if emit_c && path.as_os_str() == "-" => None,
        Some(path) => Some(path),
        None if emit_c => None,
        None => Some(input.with_extension("osdi")),
    };
    if let Some(output) = &output {
        if same_file(&input, output) {
            return Err(Failure::usage(format!(
                "the output {} is the input",
                output.display()
            )));
        }
    }
    match output {
        Some(output) if !emit_c => {
            codegen::compile(&input, &output, &options)?;
            Ok(())
        }
        Some(output) => replace(&output, &codegen::c_source(&input, &options)?),
        None => print(&codegen::c_source(&input, &options)?),
    }
}

fn run() -> Result<(), Failure> {
    match args::parse(std::env::args_os().skip(1))? {
        Command::Help => print(HELP),
        Command::Version => print(concat!("compactc ", env!("CARGO_PKG_VERSION"), "\n")),
        Command::Compile(command) => compile(command),
        Command::Info {
            library,
            temperature,
        } => print(&info::report(&library, temperature)?),
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(failure) => {
            let mut err = io::stderr().lock();
            // A closed error stream leaves nobody to tell; the code still does.
            let _ = if failure.code == Failure::SOURCE {
                // Diagnostics start with their own file, line and column.
                writeln!(err, "{}", failure.message)
            } else {
                writeln!(err, "compactc: {}", failure.message)
            };
            if failure.code == Failure::USAGE {
                let _ = writeln!(err, "Run `compactc --help` for the usage.");
            }
            ExitCode::from(failure.code)
        }
    }
}
