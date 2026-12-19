//! Running decks through ngspice and comparing the plots.

use std::fs;
use std::io;
use std::process::Command;
use std::time::Duration;

use crate::compare::{Compare, Comparison};
use crate::deck::{Analysis, Deck, RawFormat};
use crate::error::Error;
use crate::ngspice::{output_tail, run_process, status_text, Ngspice, ProcessError, WorkDir};
use crate::raw::RawData;

/// Runs decks through an external ngspice binary, one analysis per run.
///
/// ```
/// use compactc_harness::Harness;
///
/// match Harness::from_env() {
///     Ok(Some(harness)) => { /* run decks */ let _ = harness; }
///     Ok(None) => eprintln!("skipping: no ngspice binary found"),
///     Err(err) => panic!("NGSPICE_BIN is unusable: {err}"),
/// }
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Harness {
    ngspice: Ngspice,
    timeout: Duration,
    format: RawFormat,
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
        }
    }

    /// [`Self::new`] for the binary found by [`Ngspice::from_env`]; `None`
    /// when there is none.
    pub fn from_env() -> Result<Option<Harness>, Error> {
        Ok(Ngspice::from_env()?.map(Self::new))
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

    /// The binary runs go through.
    pub fn ngspice(&self) -> &Ngspice {
        &self.ngspice
    }

    /// Runs `analysis` on `deck` and parses the `.raw` file it writes.
    pub fn run(&self, deck: &Deck, analysis: &Analysis) -> Result<RawData, Error> {
        let format = match analysis {
            Analysis::Tran { .. } => RawFormat::Ascii,
            _ => self.format,
        };
        let text = deck.render(analysis, format)?;
        let dir = WorkDir::new("ngspice")
            .map_err(|source| io_error("create the work directory", source))?;
        let deck_path = dir.path().join("deck.cir");
        let raw_path = dir.path().join("plot.raw");
        fs::write(&deck_path, text).map_err(|source| io_error("write the deck", source))?;
        let mut command = Command::new(self.ngspice.path());
        command
            .args(["-n", "-b", "-r"])
            .arg(&raw_path)
            .arg(&deck_path)
            .current_dir(dir.path());
        let output = run_process(&mut command, self.timeout).map_err(|err| match err {
            ProcessError::Spawn(source) => io_error("start ngspice", source),
            ProcessError::Wait(source) => io_error("wait for ngspice", source),
            ProcessError::Timeout { stdout, stderr } => Error::Timeout {
                timeout: self.timeout,
                output: output_tail(&stdout, &stderr),
            },
        })?;
        let output_text = output_tail(&output.stdout, &output.stderr);
        if !output.status.success() {
            return Err(Error::Failed {
                status: status_text(&output.status),
                output: output_text,
            });
        }
        if !raw_path.is_file() {
            return Err(Error::NoRawFile {
                output: output_text,
            });
        }
        let bytes = fs::read(&raw_path).map_err(|source| io_error("read the raw file", source))?;
        Ok(RawData::parse(&bytes)?)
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

fn io_error(operation: &'static str, source: io::Error) -> Error {
    Error::Io { operation, source }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    use crate::compare::Tolerance;
    use crate::deck::DeckError;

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
