//! Running decks through ngspice and comparing the plots.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::compare::{Compare, Comparison};
use crate::deck::{Analysis, Deck, RawFormat};
use crate::error::Error;
use crate::ngspice::{output_tail, run_process, status_text, Ngspice, ProcessError, WorkDir};
use crate::raw::RawData;

/// Compiles a Verilog-A source with an external OpenVAF executable.
///
/// Kills the compiler if it takes longer than 60 seconds. A timeout or an
/// unsuccessful exit reports the tail of the captured output.
pub fn compile_openvaf(
    compiler: impl AsRef<OsStr>,
    source: &Path,
    library: &Path,
) -> io::Result<()> {
    let timeout = Duration::from_secs(60);
    let output = run_process(
        Command::new(compiler).arg("-o").arg(library).arg(source),
        timeout,
    )
    .map_err(|err| match err {
        ProcessError::Spawn(source) | ProcessError::Wait(source) => source,
        ProcessError::Timeout { stdout, stderr } => io::Error::new(
            io::ErrorKind::TimedOut,
            format!(
                "OpenVAF timed out after {timeout:?}. Last output\n{}",
                output_tail(&stdout, &stderr)
            ),
        ),
    })?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "OpenVAF ended with {}. Last output\n{}",
            status_text(&output.status),
            output_tail(&output.stdout, &output.stderr)
        )));
    }
    Ok(())
}

/// Runs decks through an external ngspice binary, one analysis per run.
///
/// ```
/// use compactc_harness::Harness;
///
/// let Some(harness) = Harness::for_test() else { return };
/// // Run decks with the harness.
/// # let _ = harness;
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Harness {
    ngspice: Ngspice,
    timeout: Duration,
    format: RawFormat,
    strict_dc: bool,
}

impl Harness {
    /// How long a run may take before it is killed.
    pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(600);

    /// A harness running `ngspice` with [`Self::DEFAULT_TIMEOUT`] and binary
    /// `.raw` output.
    pub fn new(ngspice: Ngspice) -> Self {
        Self {
            ngspice,
            timeout: Self::DEFAULT_TIMEOUT,
            format: RawFormat::Binary,
            strict_dc: false,
        }
    }

    /// [`Self::new`] for the binary found by [`Ngspice::from_env`]; `None`
    /// when there is none.
    pub fn from_env() -> Result<Option<Harness>, Error> {
        Ok(Ngspice::from_env()?.map(Self::new))
    }

    /// Finds ngspice for a test, printing a skip notice if it is absent.
    ///
    /// # Panics
    ///
    /// If `NGSPICE_BIN` is invalid or `COMPACTC_REQUIRE_NGSPICE` is set and
    /// no binary is found.
    pub fn for_test() -> Option<Self> {
        match Self::from_env() {
            Ok(Some(harness)) => Some(harness),
            Ok(None) => {
                let message = "no ngspice binary found. Set NGSPICE_BIN or put ngspice on PATH";
                assert!(
                    std::env::var_os("COMPACTC_REQUIRE_NGSPICE").is_none(),
                    "COMPACTC_REQUIRE_NGSPICE is set but {message}"
                );
                eprintln!("skipping: {message}");
                None
            }
            Err(err) => panic!("{err}"),
        }
    }

    /// Kills a run that takes longer than `timeout`.
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Writes the `.raw` file of every analysis but a transient one in
    /// `format`.
    ///
    /// A transient run always writes ASCII: ngspice streams binary rows while
    /// the simulation runs and, with the `.option interp` grid the harness
    /// asks for, leaves more rows in the file than its header announces
    /// (observed with ngspice 42 and 47), so only the ASCII file holds the
    /// announced points.
    pub fn raw_format(mut self, format: RawFormat) -> Self {
        self.format = format;
        self
    }

    /// Rejects a failed DC stepping method or a transient operating-point
    /// fallback in any analysis that computes a DC solution, even if ngspice
    /// exits successfully and writes every requested point.
    pub fn strict_dc(mut self) -> Self {
        self.strict_dc = true;
        self
    }

    /// The binary runs go through.
    pub fn ngspice(&self) -> &Ngspice {
        &self.ngspice
    }

    /// Renders the same netlist that [`Self::run`] would give ngspice,
    /// including the run's raw format and absolute OSDI paths.
    pub fn render_deck(&self, deck: &Deck, analysis: &Analysis) -> Result<String, Error> {
        let (_, text) = self.prepare_deck(deck, analysis)?;
        Ok(text)
    }

    fn prepare_deck(&self, deck: &Deck, analysis: &Analysis) -> Result<(PathBuf, String), Error> {
        let format = match analysis {
            Analysis::Tran { .. } | Analysis::TranUic { .. } => RawFormat::Ascii,
            _ => self.format,
        };
        let caller = std::env::current_dir()
            .map_err(|source| io_error("resolve the caller directory", source))?;
        let text = deck.render_with_base(analysis, format, Some(&caller))?;
        Ok((caller, text))
    }

    /// Runs `analysis` on `deck` and parses the `.raw` file it writes.
    pub fn run(&self, deck: &Deck, analysis: &Analysis) -> Result<RawData, Error> {
        self.run_with_output(deck, analysis).map(|(plot, _)| plot)
    }

    /// [`Self::run`], also giving the tail of ngspice's output, where its
    /// solver messages are, such as which convergence aids it used.
    pub fn run_with_output(
        &self,
        deck: &Deck,
        analysis: &Analysis,
    ) -> Result<(RawData, String), Error> {
        let (caller, text) = self.prepare_deck(deck, analysis)?;
        let dir = WorkDir::new("ngspice")
            .map_err(|source| io_error("create the work directory", source))?;
        let deck_path = dir.path().join("deck.cir");
        let raw_path = dir.path().join("plot.raw");
        fs::write(&deck_path, text).map_err(|source| io_error("write the deck", source))?;
        let binary = self.ngspice.path();
        let binary = if binary.components().count() == 1 && !binary.is_file() {
            // Preserve PATH lookup for a bare program name supplied to Ngspice::new.
            std::env::var_os("PATH")
                .and_then(|path| {
                    std::env::split_paths(&path)
                        .map(|dir| caller.join(dir).join(binary))
                        .find(|path| path.is_file())
                })
                .unwrap_or_else(|| caller.join(binary))
        } else {
            caller.join(binary)
        };
        let mut command = Command::new(binary);
        command
            .args(["-n", "-b", "-r"])
            .arg(&raw_path)
            .arg(&deck_path)
            .current_dir(dir.path());
        // An ngspice built with OpenMP evaluates OSDI devices on the thread
        // count its `spinit` sets, and the waiting threads spin. On a busy
        // host that costs tens of milliseconds per model load, and the decks
        // the harness runs are far too small to gain from threads. A caller
        // that sets the variable keeps their value.
        if std::env::var_os("OMP_THREAD_LIMIT").is_none() {
            command.env("OMP_THREAD_LIMIT", "1");
        }
        let output = run_process(&mut command, self.timeout).map_err(|err| match err {
            ProcessError::Spawn(source) => io_error("start ngspice", source),
            ProcessError::Wait(source) => io_error("wait for ngspice", source),
            ProcessError::Timeout { stdout, stderr } => Error::Timeout {
                timeout: self.timeout,
                output: output_tail(&stdout, &stderr),
            },
        })?;
        let output_text = output_tail(&output.stdout, &output.stderr);
        // A failed pre_osdi command may still leave a successful analysis and plot.
        let loader_error = [&output.stderr, &output.stdout]
            .into_iter()
            .find_map(|stream| {
                String::from_utf8_lossy(stream).lines().find_map(|line| {
                    let lower = line.trim_start().to_ascii_lowercase();
                    (lower.starts_with("error opening osdi lib")
                        || (lower.starts_with("error: library ")
                            && lower.contains("couldn't be loaded"))
                        || (lower.starts_with("pre_osdi") && lower.contains("no such command")))
                    .then(|| line.to_owned())
                })
            });
        if let Some(diagnostic) = loader_error {
            return Err(Error::Failed {
                status: format!(
                    "OSDI load failure: {diagnostic} ({}); check the library path, and that \
                     {} was built with OSDI v0.3 support, or set NGSPICE_BIN to one that was",
                    status_text(&output.status),
                    self.ngspice.path().display()
                ),
                output: output_text,
            });
        }
        if !output.status.success() {
            return Err(Error::Failed {
                status: status_text(&output.status),
                output: output_text,
            });
        }
        if self.strict_dc && !matches!(analysis, Analysis::TranUic { .. }) {
            if let Some(diagnostic) = dc_convergence_diagnostic([&output.stderr, &output.stdout]) {
                return Err(Error::Failed {
                    status: format!("an unreliable DC solution: {diagnostic}"),
                    output: output_text,
                });
            }
        }
        if !raw_path.is_file() {
            return Err(Error::NoRawFile {
                output: output_text,
            });
        }
        let bytes = fs::read(&raw_path).map_err(|source| io_error("read the raw file", source))?;
        let plot = RawData::parse(&bytes)?;
        for name in deck.requested_vectors() {
            if !plot
                .variables()
                .iter()
                .any(|variable| variable.name.eq_ignore_ascii_case(name))
            {
                return Err(Error::MissingSavedVector {
                    name: name.to_owned(),
                });
            }
        }
        Ok((plot, output_text))
    }

    /// Runs `analysis` on both decks and compares every vector of the
    /// reference plot with the candidate's.
    pub fn compare(
        &self,
        reference: &Deck,
        candidate: &Deck,
        analysis: &Analysis,
        compare: &Compare,
    ) -> Result<Comparison, Error> {
        let reference = self.run(reference, analysis)?;
        let candidate = self.run(candidate, analysis)?;
        Ok(compare.plots(&reference, &candidate)?)
    }
}

/// Keep the relevant diagnostics even when subsequent output pushes them
/// out of the tail reported for errors.
fn dc_convergence_diagnostic(streams: [&[u8]; 2]) -> Option<String> {
    let mut stepping = None;
    let mut transient = None;
    for stream in streams {
        for line in String::from_utf8_lossy(stream).split(['\r', '\n']) {
            let line = line.trim();
            match line.to_ascii_lowercase().as_str() {
                "warning: dynamic gmin stepping failed"
                | "warning: true gmin stepping failed"
                | "warning: source stepping failed" => {
                    stepping.get_or_insert_with(|| line.to_owned());
                }
                "note: transient op started" => {
                    transient.get_or_insert_with(|| line.to_owned());
                }
                _ => {}
            }
        }
    }
    match (stepping, transient) {
        (Some(stepping), Some(transient)) => Some(format!("{stepping}. {transient}")),
        (stepping, transient) => stepping.or(transient),
    }
}

fn io_error(operation: &'static str, source: io::Error) -> Error {
    Error::Io { operation, source }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::compare::Tolerance;
    use crate::deck::{AcScale, DeckError};

    fn harness() -> Harness {
        Harness::new(Ngspice::new("/nonexistent/ngspice"))
    }

    #[test]
    fn an_unrenderable_deck_is_rejected_before_ngspice_starts() {
        let err = harness()
            .run(&Deck::new("two\nlines"), &Analysis::Op)
            .unwrap_err();
        assert!(matches!(err, Error::Deck(DeckError::Newline("title"))));
    }

    #[test]
    fn a_rendered_run_deck_uses_the_run_format_and_osdi_path() {
        let deck = Deck::new("t").pre_osdi("model.osdi");
        let harness = harness();
        let tran = Analysis::Tran {
            step: 1e-12,
            stop: 1e-9,
        };
        let transient = harness.render_deck(&deck, &tran).unwrap();
        assert!(transient.contains("set filetype=ascii\n"));
        assert!(transient.contains(".option interp\n"));
        let model = std::env::current_dir().unwrap().join("model.osdi");
        assert!(transient.contains(&format!("pre_osdi {}\n", model.display())));

        let dc = Analysis::Dc {
            source: "V1".to_owned(),
            start: 0.0,
            stop: 1.0,
            step: 0.1,
        };
        assert!(!harness
            .render_deck(&deck, &dc)
            .unwrap()
            .contains("set filetype=ascii\n"));
        assert!(harness
            .raw_format(RawFormat::Ascii)
            .render_deck(&deck, &dc)
            .unwrap()
            .contains("set filetype=ascii\n"));
    }

    #[cfg(unix)]
    #[test]
    fn run_with_output_receives_the_printed_transient_deck() {
        use std::os::unix::fs::PermissionsExt;

        let dir = WorkDir::new("echo-deck").unwrap();
        let echo_deck = dir.path().join("ngspice");
        // Echo the input deck and leave the raw file absent.
        fs::write(&echo_deck, "#!/bin/sh\ncat \"$5\"\n").unwrap();
        fs::set_permissions(&echo_deck, fs::Permissions::from_mode(0o755)).unwrap();
        let harness = Harness::new(Ngspice::new(echo_deck));
        let deck = Deck::new("transient").pre_osdi("model.osdi");
        let tran = Analysis::Tran {
            step: 1e-12,
            stop: 1e-9,
        };
        let printed = harness.render_deck(&deck, &tran).unwrap();
        let err = harness.run_with_output(&deck, &tran).unwrap_err();
        let Error::NoRawFile { output } = err else {
            panic!("{err}");
        };
        assert_eq!(output, printed);
    }

    #[test]
    fn a_binary_that_cannot_start_is_an_io_error() {
        let err = harness().run(&Deck::new("t"), &Analysis::Op).unwrap_err();
        assert!(
            matches!(&err, Error::Io { operation: "start ngspice", source } if source.kind() == io::ErrorKind::NotFound)
        );
        let compare = Compare::new(Tolerance::new(1.0, 0.0));
        let err = harness()
            .compare(&Deck::new("t"), &Deck::new("t"), &Analysis::Op, &compare)
            .unwrap_err();
        assert!(matches!(err, Error::Io { .. }));
    }

    #[test]
    fn dc_convergence_diagnostics_survive_a_successful_batch_and_a_long_log() {
        let stdout = format!("Note: Transient op started\n{}", "log line\n".repeat(1000));
        let stderr =
            b"Note: Starting dynamic gmin stepping\n\rWarning: Dynamic gmin stepping failed\n";
        assert_eq!(
            dc_convergence_diagnostic([stderr, stdout.as_bytes()]).as_deref(),
            Some("Warning: Dynamic gmin stepping failed. Note: Transient op started")
        );
        assert!(dc_convergence_diagnostic([stderr, b""]).is_some());
        assert!(dc_convergence_diagnostic([b"", stdout.as_bytes()]).is_some());
        assert!(dc_convergence_diagnostic([
            b"Note: Starting source stepping\nNote: Source stepping completed\n",
            b"No. of Data Rows : 25\n"
        ])
        .is_none());
    }

    #[test]
    fn strict_dc_rejects_fallback_even_when_ac_noise_and_tran_write_complete_plots() {
        let Some(harness) = Harness::for_test() else {
            return;
        };
        // A DC current into a capacitor has no DC equilibrium. ngspice can
        // still exit successfully and produce all the samples after fallback.
        let deck = Deck::new("current into a floating capacitor")
            .line("I1 0 out dc 1u ac 1")
            .line("C1 out 0 1n");
        let strict = harness.clone().strict_dc();
        for (analysis, saves, points) in [
            (
                Analysis::Ac {
                    scale: AcScale::Dec,
                    points: 5,
                    start: 1e8,
                    stop: 1e11,
                },
                &["v(out)"][..],
                16,
            ),
            (
                Analysis::Noise {
                    output: "v(out)".to_owned(),
                    source: "I1".to_owned(),
                    scale: AcScale::Dec,
                    points: 5,
                    start: 1e8,
                    stop: 1e11,
                },
                &["onoise_spectrum", "inoise_spectrum"][..],
                16,
            ),
            (
                Analysis::Tran {
                    step: 1e-9,
                    stop: 5e-8,
                },
                &["v(out)"][..],
                51,
            ),
        ] {
            let deck = deck.clone().saves(saves.iter().copied());
            let (plot, output) = harness.run_with_output(&deck, &analysis).unwrap();
            assert_eq!(plot.points(), points, "{analysis:?}");
            assert!(output.contains("Transient op started"), "{output}");
            let err = strict.run(&deck, &analysis).unwrap_err();
            assert!(
                matches!(&err, Error::Failed { status, .. }
                    if status.contains("unreliable DC solution")
                        && status.contains("Transient op started")),
                "{analysis:?}: {err}"
            );
        }

        let uic = Analysis::TranUic {
            step: 1e-9,
            stop: 5e-8,
        };
        assert!(strict.run(&deck, &uic).unwrap().points() > 1);
    }

    #[test]
    fn an_external_osdi_resistor_can_be_loaded_and_instantiated() {
        let Some(harness) = Harness::for_test() else {
            return;
        };
        let Some(compiler) = std::env::var_os("OPENVAF_BIN") else {
            eprintln!("skipping: set OPENVAF_BIN to an external OpenVAF executable");
            return;
        };
        let dir = WorkDir::new("osdi-test").unwrap();
        let model = dir.path().join("resistor.va");
        let library = dir.path().join("resistor.osdi");
        fs::write(
            &model,
            r#"
nature Voltage;
    units = "V";
    access = V;
    abstol = 1u;
endnature
nature Current;
    units = "A";
    access = I;
    abstol = 1p;
endnature
discipline electrical;
    potential Voltage;
    flow Current;
enddiscipline
module compactc_probe(p,n);
    inout p,n;
    electrical p,n;
    analog I(p,n) <+ V(p,n)/1000.0;
endmodule
"#,
        )
        .unwrap();
        compile_openvaf(compiler, &model, &library).expect("run OPENVAF_BIN");
        let libraries = vec![library.clone()];
        // Exercise a real relative library path as well as the absolute one.
        #[cfg(unix)]
        let libraries = {
            let mut libraries = libraries;
            let caller = std::env::current_dir().unwrap();
            let mut relative = std::path::PathBuf::new();
            for _ in caller.components().skip(1) {
                relative.push("..");
            }
            libraries.push(relative.join(library.strip_prefix("/").unwrap()));
            libraries
        };
        for library in libraries {
            let deck = Deck::new("external OSDI resistor")
                .pre_osdi(library)
                .line("V1 in 0 1")
                .line(".model resistor compactc_probe")
                .line("N1 in 0 resistor")
                .saves(["i(v1)"]);
            for format in [RawFormat::Ascii, RawFormat::Binary] {
                let plot = harness
                    .clone()
                    .raw_format(format)
                    .run(&deck, &Analysis::Op)
                    .unwrap();
                assert!((plot.signal("i(v1)").unwrap().samples[0].re + 1e-3).abs() < 1e-9);
            }
        }
    }

    #[test]
    fn defaults_and_builders() {
        let harness = Harness::new(Ngspice::new("ngspice"));
        assert_eq!(harness.timeout, Harness::DEFAULT_TIMEOUT);
        assert_eq!(harness.format, RawFormat::Binary);
        assert_eq!(harness.ngspice().path(), Path::new("ngspice"));
        let tuned = harness
            .clone()
            .timeout(Duration::from_secs(5))
            .raw_format(RawFormat::Ascii);
        assert_eq!(tuned.timeout, Duration::from_secs(5));
        assert_eq!(tuned.format, RawFormat::Ascii);
        assert_eq!(harness.ngspice, tuned.ngspice);
    }
}
