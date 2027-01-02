//! Code generation: the Verilog-A source of a module to an OSDI v0.3 device
//! library.
//!
//! [`compile`] reads a Verilog-A file, [`compile_source`] text the caller
//! holds, and both write a loadable `.osdi` shared library: the front end
//! ([`preproc`], [`syntax`], [`sema`]), the differentiation and the stamp of
//! [`ad`], and then C that a host C compiler turns into the library. The C
//! is standalone C99 over the platform C runtime and libm alone, written
//! from the published OSDI v0.3 specification, and [`c_source`] gives it
//! without compiling it. [`osdi::Library::open`] loads what they make.
//!
//! ```
//! use compactc::codegen::{self, Options};
//! use compactc::osdi::{Device, Library};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let dir = std::env::temp_dir().join(format!("compactc-doc-{}", std::process::id()));
//! std::fs::create_dir_all(&dir)?;
//! let output = dir.join("resistor.osdi");
//! let compiled = codegen::compile_source(
//!     "resistor.va",
//!     concat!(
//!         "`include \"disciplines.vams\"\n",
//!         "module resistor(p, n);\n",
//!         "  inout p, n;\n",
//!         "  electrical p, n;\n",
//!         "  parameter real r = 1k from (0:inf);\n",
//!         "  analog I(p, n) <+ V(p, n) / r;\n",
//!         "endmodule\n",
//!     ),
//!     &output,
//!     &Options::default(),
//! )?;
//! assert_eq!(compiled.modules, ["resistor"]);
//!
//! let library = Library::open(&output)?;
//! let descriptor = library.descriptor(0).unwrap();
//! let mut device = Device::setup(descriptor, 300.15, &[("r", 2.0e3)], &[])?;
//! let mut point = device.evaluate(&[1.0, 0.0])?;
//! assert_eq!(point.residuals()?[0].resistive, 5.0e-4);
//! drop(device);
//! drop(library);
//! std::fs::remove_dir_all(&dir)?;
//! # Ok(())
//! # }
//! ```
//!
//! # What is compiled
//!
//! Every module of the source becomes one descriptor of the library, in the
//! order of the source. Its unknowns are its terminals, in the order of the
//! module header, followed by the internal nodes the analog block branches
//! to, then branch-current unknowns marked `is_flow` (§5.4.8). Ground is
//! the reference (Accellera Verilog-AMS LRM, 3.6.4). Voltage rows sum the
//! outgoing currents. Each current row enforces the branch constitutive
//! equation. Both take their resistive and reactive derivatives from
//! [`ad::Jacobian`] (OSDI v0.3 §2.4). The setup routines fill in the
//! default of every parameter that was not given and
//! report a value outside the ranges of its parameter (§3.2, §3.3, §6.8.1);
//! the default and the bounds are constant expressions of the parameters
//! declared before them, evaluated as the model is set up. A default may also read
//! `$simparam`: the model data keeps, for each such parameter, the name its
//! default needed and the simulator did not supply, and a setup routine fails
//! with the fatal flag where neither the model nor the instance gave the
//! parameter.
//!
//! The operators over integers of 32 bits (Accellera Verilog-AMS LRM, 3.2,
//! 4.2) wrap where a result does not fit, and a quotient by zero is zero. A
//! remainder by zero and a power by a negative exponent have no value: in a
//! constant default or bound they are reported and fail the compilation,
//! and in an analog equation they set `OSDI_EVAL_FATAL` when reached in
//! instance setup or evaluation (§6.6.2).
//!
//! `$table_model` (VAMS-2023 §9.21) uses immutable inline columns shared
//! by the descriptor's instances. The same C helper evaluates the lookup
//! and its piecewise partials. A lookup that requires extrapolation on an
//! `E` end logs a fatal message and sets `OSDI_EVAL_FATAL` when reached.
//!
//! The `analog initial` blocks run in source order when a fresh instance is
//! set up (Accellera Verilog-AMS LRM, 5.2.1). A later block can read a value
//! assigned by an earlier one. After resolving the instance overrides and
//! temperature, `setup_instance` computes the values needed for evaluation
//! and stores them in that instance. Each call to `eval` reads those stored
//! values. To use changed parameters or temperature, set up fresh instance
//! storage (§3.3). Each instance of a shared model has its own values.
//! The semantic stage reports contributions, access functions and analog
//! operators in an initial block at their source locations.
//!
//! A parameter is a model parameter unless the attribute `type` says
//! `instance` (§6.2.6-6.2.7): `(* type = "instance" *) parameter real w =
//! 1;`. The `desc` and `units` attributes give the description and the units
//! of the table of parameters (§5.3.3-5.3.4).
//!
//! A module-level variable with a `desc` or `units` attribute is an output
//! variable (Accellera Verilog-AMS LRM, 3.2.1): an operating-point variable of
//! the table, after the parameters (§5.1.14-5.1.15), whose value at the end of
//! the analog block `eval` stores under `CALC_OP` (§6.5.6). Its
//! `multiplicity` attribute says whether `$mfactor` scales the value.
//!
//! The noise functions `white_noise`, `flicker_noise`, `noise_table` and
//! `noise_table_log` (Accellera Verilog-AMS LRM, 4.6.4) in a contribution
//! to a flow each make one noise source of the descriptor (OSDI v0.3
//! §5.1.10-5.1.11, §5.2), attached to the nodes of the branch or to its
//! current equation if one is present. The density is its power times the
//! squared factor, over `freq^exp` for a flicker source, and the table
//! interpolated at the frequency times the squared factor for a table
//! source (4.6.4.3, 4.6.4.4), and nothing where a conditional statement
//! leaves the contribution out. `eval` calculates what the density needs of
//! the operating point when the flags ask for the noise sources (§6.5.5),
//! and `load_noise` writes the density of each source into `noise_dens`
//! (§3.5). The logarithm of §3.5 goes into `ln_noise_dens` only with
//! [`Options::log_noise_density`]: ngspice 42 and 47 pass no array there
//! (measured, 2026-12-27). The noise adds nothing to the residuals or to
//! the Jacobian.
//!
//! Every descriptor declares the instance parameter `m`, the multiplier of
//! the instance (Accellera Verilog-AMS LRM, 6.3.6): the simulator sets it
//! through `access` from the `m=` of the instance line, and `eval` scales
//! the currents, the charges and the noise by it, as the simulator does not
//! (measured with ngspice 47, 2026-12-28). `$mfactor` reads it. `$simparam`
//! reads the simulator's table of real parameters (§5.11); a call without a
//! default whose parameter the simulator does not supply fails the setup by
//! the fatal flag (§6.6.2) and a message naming it.
//!
//! `$port_connected(p)` (Accellera Verilog-AMS LRM, clause 9) reads the
//! count of terminals `setup_instance` is given (§3.3): the port at
//! position `k` of the module header is connected when `k` is below it.
//! `$bound_step(expr)` (clause 9) is the step bound of §5.1.20, which
//! `eval` stores into the instance data of a module whose analog block holds
//! one: no bound at the start of every evaluation, then the smallest step of
//! the calls whose conditions hold. `$discontinuity` is typed by the
//! semantic stage and written to nothing.
//!
//! `$limit(access, "name", args)` (Accellera Verilog-AMS LRM, 9.17.3) is
//! one entry of the library's `OSDI_LIM_TABLE` (OSDI v0.3 §4.2, §5.12) and
//! one state slot of the instance (§5.1.18-§5.1.19): the simulator writes
//! the callback into the entry and keeps the value of the access function
//! from the iteration before in the slot. `eval` computes each call once,
//! where the conditions that lead to it hold; with `ENABLE_LIM` (§6.5.9)
//! and a callback, what the callback returns is what the model is evaluated
//! at and goes back into the slot, and the flag of §6.6.1 is added when the
//! callback says it limited. Without the flag or without a callback the
//! call gives the value of the access function. The model is evaluated at
//! the limited value, and the SPICE right-hand side of §2.4 adds the terms
//! that move the linearization there (`c` says how).
//!
//! The tasks that report a message (Accellera Verilog-AMS LRM, 9.4, 9.7)
//! format their text in C and send it through the message slot of §4.1.1
//! with the level of their task (§6.7). The interface has no flag that says
//! an iteration was accepted. Ordinary tasks report on the first consecutive
//! repeat of time and all local unknowns (node voltages and branch currents).
//! Several accepted points can share those values, and an intermediate
//! iteration can repeat them.
//! `$fatal` logs once, immediately, and latches the fatal flag for the
//! instance. `$finish` and `$stop` add their flags where the rule lets them
//! report. The slot is optional in the interface, and ngspice 47 refuses a
//! library without it (measured, 2026-12-27). What the generated libraries
//! did in that simulator is recorded in `compactc/README.md`; the parity
//! checks of ngspice are #14 and not here.
//!
//! # Zero-volt branches
//!
//! A series resistance that switches to `V(a, b) <+ 0.0` at zero ohms, or a
//! branch that is always that source, is declared as a collapsible node pair
//! (OSDI v0.3 §5.1.7-5.1.9) with no current unknown, and `setup_instance`
//! says whether this instance merges the two nodes. [`crate::ad::Collapsible`]
//! gives the branches that qualify. The others, among them every branch
//! between two terminals and one switched by what `$simparam` reads, keep a
//! branch equation in both modes.
//!
//! # The shape of `eval`
//!
//! A large model in one C function takes a C compiler minutes to optimize,
//! so no function `eval` calls grows with the analog block. Each value of the
//! DAG has one place in an array, whichever block of the evaluation reads
//! it. The values every evaluation reads are computed in the order of the
//! DAG by functions of a bounded number of values each. Every other value
//! has a function of its own, which computes it the first time a reader
//! asks, so that nothing runs under an arm that was not chosen. The array is
//! on the stack of `eval`: it takes nine bytes for each value of the model,
//! and concurrent evaluations share none of it.
//! The C compiler may inline these functions into one another in a module of
//! few values, to spare the calls in every evaluation.
//!
//! # What is not compiled
//!
//! A bias-dependent switch between source types and a port-current probe
//! produce located diagnostics. A port declared as ground is reported
//! because the interface needs a terminal for each port. `$discontinuity` is
//! written to nothing, as the interface carries none of it. A noise function anywhere
//! but in
//! a contribution to a flow, multiplied by factors alone, is reported by the
//! semantic stage where the call stands, as is a table of `noise_table` or
//! `noise_table_log` that is not written inline.
//!
//! # The host toolchain
//!
//! The C compiler is the one [`Options::compiler`] names, else the one `CC`
//! names, else the first of `cc`, `gcc` and `clang` that runs. It is given
//! C99, `-O2`, `-fPIC -shared`, `-ffp-contract=off`, `-fmath-errno` and `-lm`, then the
//! flags of [`Options::c_flags`]. A compiler that is missing or fails is an
//! [`Error::Toolchain`], and nothing is left at the output path: the library
//! is written beside it and moved into place once it is made.
//!
//! [`preproc`]: crate::preproc
//! [`syntax`]: crate::syntax
//! [`sema`]: crate::sema
//! [`ad::Jacobian`]: crate::ad::Jacobian
//! [`osdi::Library::open`]: crate::osdi::Library::open

mod c;
mod dag;
mod toolchain;

use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::preproc::{Diagnostics, Options as SourceOptions};
use crate::{ad, sema, syntax};

/// Settings of a compilation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    /// Directories searched for the file a non-absolute `include` names,
    /// after the directory of the including file and before the headers
    /// bundled with compactc
    /// ([`preproc::Options::search_paths`](crate::preproc::Options)).
    pub search_paths: Vec<PathBuf>,
    /// Macros defined before the first line of the source, by name and
    /// replacement text
    /// ([`preproc::Options::defines`](crate::preproc::Options)).
    pub defines: Vec<(String, String)>,
    /// The C compiler, with the name it is run by. `None` takes the one `CC`
    /// names, else the first of `cc`, `gcc` and `clang` that runs.
    pub compiler: Option<OsString>,
    /// Flags given to the C compiler after those of
    /// [the compilation](self#the-host-toolchain).
    pub c_flags: Vec<OsString>,
    /// The greatest number of diagnostics one pass records.
    pub max_diagnostics: usize,
    /// Whether `load_noise` also writes the natural logarithm of each noise
    /// density into `ln_noise_dens` (OSDI v0.3 §3.5). Off by default:
    /// ngspice 42 and 47 pass no array of doubles there (measured,
    /// 2026-12-27), and a library that writes through that pointer crashes
    /// ngspice 47 and hangs 42; the density in `noise_dens` is enough for
    /// the simulator to take the logarithm itself.
    pub log_noise_density: bool,
    /// Emit the experimental C entry point for batched DC evaluation alongside
    /// each OSDI descriptor. See the batch experiment in the crate README.
    pub experimental_batch: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            search_paths: Vec::new(),
            defines: Vec::new(),
            compiler: None,
            c_flags: Vec::new(),
            max_diagnostics: 100,
            log_noise_density: false,
            experimental_batch: false,
        }
    }
}

impl Options {
    /// Selects the host C compiler the same way as [`compile`].
    pub fn resolve_c_compiler(&self) -> Result<OsString, Error> {
        toolchain::compiler(self.compiler.as_ref())
            .map_err(|error| Error::Toolchain(error.to_string()))
    }

    /// The host compiler and linker flags used to build the library, in
    /// invocation order.
    pub fn effective_c_flags(&self) -> Vec<OsString> {
        let mut flags = toolchain::flags(&self.c_flags);
        flags.extend(toolchain::LIBRARIES.map(OsString::from));
        flags
    }
}

/// What a compilation made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Compiled {
    /// The library, at the path the compilation was given.
    pub output: PathBuf,
    /// The names of the modules the library holds, in the order of the source.
    pub modules: Vec<String>,
}

/// Why a compilation made no library.
#[derive(Debug)]
pub enum Error {
    /// The source could not be read.
    Read {
        /// The file.
        path: PathBuf,
        /// The failure.
        source: std::io::Error,
    },
    /// A stage reported an error in the source: every diagnostic, each with
    /// the file, line and column it was found at and the line of every
    /// `include` that led there.
    Source(String),
    /// No C compiler could be run, or the one that ran failed: says which,
    /// and what it printed.
    Toolchain(String),
    /// A file of the compilation could not be written or moved.
    Write {
        /// The file.
        path: PathBuf,
        /// The failure.
        source: std::io::Error,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read { path, source } => write!(f, "cannot read {}: {source}", path.display()),
            Self::Source(rendered) => write!(f, "{}", rendered.trim_end()),
            Self::Toolchain(message) => write!(f, "{message}"),
            Self::Write { path, source } => {
                write!(f, "cannot write {}: {source}", path.display())
            }
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Read { source, .. } | Self::Write { source, .. } => Some(source),
            Self::Source(_) | Self::Toolchain(_) => None,
        }
    }
}

/// Compiles the Verilog-A file `source` into the OSDI v0.3 library `output`.
///
/// Every module of the file becomes a descriptor of the library. The
/// includes are searched for as [`preproc::preprocess`] searches for them.
///
/// [`preproc::preprocess`]: crate::preproc::preprocess
pub fn compile(source: &Path, output: &Path, options: &Options) -> Result<Compiled, Error> {
    let text = std::fs::read_to_string(source).map_err(|err| Error::Read {
        path: source.to_path_buf(),
        source: err,
    })?;
    let name = source.display().to_string();
    compile_text(&name, &text, output, options)
}

/// Compiles the Verilog-A `text`, a file called `name`, into the OSDI v0.3
/// library `output`, as [`compile`] does. Relative `include` files are
/// searched for beside `name`, when it names a directory, and in the search
/// paths.
pub fn compile_source(
    name: &str,
    text: &str,
    output: &Path,
    options: &Options,
) -> Result<Compiled, Error> {
    compile_text(name, text, output, options)
}

/// The C of the Verilog-A file `source`, before the host toolchain compiles
/// it: what [`compile`] would give the compiler.
pub fn c_source(source: &Path, options: &Options) -> Result<String, Error> {
    let text = std::fs::read_to_string(source).map_err(|err| Error::Read {
        path: source.to_path_buf(),
        source: err,
    })?;
    let (c, _) = generate(&source.display().to_string(), &text, options)?;
    Ok(c)
}

/// The C of the Verilog-A `text`, a file called `name`.
pub fn c_source_text(name: &str, text: &str, options: &Options) -> Result<String, Error> {
    let (c, _) = generate(name, text, options)?;
    Ok(c)
}

/// The C of the modules of `text` and their names.
fn generate(name: &str, text: &str, options: &Options) -> Result<(String, Vec<String>), Error> {
    let sources = SourceOptions {
        search_paths: options.search_paths.clone(),
        defines: options.defines.clone(),
        max_diagnostics: options.max_diagnostics,
        ..SourceOptions::default()
    };
    let out = crate::preproc::preprocess_source(name, text, &sources)
        .map_err(|failure| Error::Source(failure.to_string()))?;
    let max_diagnostics = options.max_diagnostics;
    let parsed = syntax::parse(&out, &syntax::Options { max_diagnostics });
    if parsed.has_errors() {
        return Err(Error::Source(parsed.render(&out)));
    }
    let analyzed = sema::analyze(parsed.items(), &sema::Options { max_diagnostics });
    if analyzed.has_errors() {
        return Err(Error::Source(analyzed.render(&out)));
    }
    let models = analyzed
        .modules()
        .iter()
        .enumerate()
        .map(|(index, module)| {
            c::Model::lower(
                index,
                &analyzed,
                module,
                // Model::lower collects recorded diagnostics to signal failure.
                // Keep one internally even when the final report suppresses all.
                &ad::Options {
                    max_diagnostics: max_diagnostics.max(1),
                },
                options.log_noise_density,
            )
        })
        .collect::<Result<Vec<_>, Vec<crate::preproc::Diagnostic>>>()
        .and_then(|models| {
            Ok((
                c::library(&models, name, options.experimental_batch)?,
                models,
            ))
        })
        .map_err(|reported| {
            let mut diags = Diagnostics::with_limit(max_diagnostics);
            for diagnostic in reported {
                diags.push(diagnostic);
            }
            Error::Source(diags.render(out.source_map()))
        })?;
    let names = models
        .1
        .iter()
        .map(|model| model.name().to_owned())
        .collect();
    Ok((models.0, names))
}

/// A number no other call of this process has used, for a file of the moment.
fn sequence() -> u64 {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    SEQUENCE.fetch_add(1, Ordering::Relaxed)
}

/// Compiles the Verilog-A `text`, a file called `name`, into the library
/// `output`.
fn compile_text(
    name: &str,
    text: &str,
    output: &Path,
    options: &Options,
) -> Result<Compiled, Error> {
    let (c, modules) = generate(name, text, options)?;
    // The library is made beside the one asked for and moved into place once
    // it exists, so a failed compilation leaves nothing at that path.
    let directory = match output.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        Some(directory) if !directory.is_dir() => {
            return Err(Error::Write {
                path: output.to_path_buf(),
                source: std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    format!("the directory {} is not one", directory.display()),
                ),
            })
        }
        Some(directory) => directory,
        None => Path::new("."),
    };
    let staged = directory.join(format!(
        ".compactc-{}-{}.osdi",
        std::process::id(),
        sequence()
    ));
    // An output that cannot be written is told apart from a compiler that
    // fails by making the file of the moment before the compiler does.
    std::fs::File::create_new(&staged)
        .and_then(|_| std::fs::remove_file(&staged))
        .map_err(|source| Error::Write {
            path: output.to_path_buf(),
            source,
        })?;
    let compiler = options.resolve_c_compiler()?;
    let source =
        std::env::temp_dir().join(format!("compactc-{}-{}.c", std::process::id(), sequence()));
    std::fs::write(&source, c).map_err(|err| Error::Write {
        path: source.to_path_buf(),
        source: err,
    })?;
    let compiled = toolchain::compile(&compiler, &options.c_flags, &source, &staged);
    let _ = std::fs::remove_file(&source);
    if let Err(error) = compiled {
        let _ = std::fs::remove_file(&staged);
        return Err(Error::Toolchain(error.to_string()));
    }
    if !staged.is_file() {
        return Err(Error::Toolchain(format!(
            "the C compiler {} reported success and wrote no library",
            compiler.to_string_lossy()
        )));
    }
    std::fs::rename(&staged, output).map_err(|source| {
        let _ = std::fs::remove_file(&staged);
        Error::Write {
            path: output.to_path_buf(),
            source,
        }
    })?;
    Ok(Compiled {
        output: output.to_path_buf(),
        modules,
    })
}
