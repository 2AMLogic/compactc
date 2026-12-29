//! Everything a harness run can fail with.

use std::fmt;
use std::io;
use std::time::Duration;

use crate::compare::CompareError;
use crate::deck::DeckError;
use crate::ngspice::DiscoveryError;
use crate::raw::ParseError;

/// A failure of a harness run.
#[derive(Debug)]
pub enum Error {
    /// The ngspice binary could not be chosen.
    Discovery(DiscoveryError),
    /// The deck cannot be run.
    Deck(DeckError),
    /// A file or process operation failed.
    Io {
        /// What was being done.
        operation: &'static str,
        /// The underlying failure.
        source: io::Error,
    },
    /// ngspice did not finish in time and was killed.
    Timeout {
        /// The limit that was exceeded.
        timeout: Duration,
        /// The last of its output.
        output: String,
    },
    /// ngspice exited unsuccessfully, failed to load a library, or reported
    /// convergence diagnostics that the caller treats as a failure.
    Failed {
        /// How it ended, such as `exit code 1` or `signal 11`.
        status: String,
        /// The last of its output.
        output: String,
    },
    /// ngspice exited successfully but wrote no `.raw` file.
    NoRawFile {
        /// The last of its output.
        output: String,
    },
    /// The `.raw` file is malformed.
    Parse(ParseError),
    /// A requested voltage or current vector is absent from the plot.
    MissingSavedVector {
        /// The requested vector.
        name: String,
    },
    /// The two plots cannot be compared as asked.
    Compare(CompareError),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Discovery(err) => write!(f, "{err}"),
            Self::Deck(err) => write!(f, "{err}"),
            Self::Io { operation, source } => write!(f, "cannot {operation}: {source}"),
            Self::Timeout { timeout, output } => {
                write!(f, "ngspice did not finish within {timeout:?} and was killed; output tail:\n{output}")
            }
            Self::Failed { status, output } => {
                write!(f, "ngspice ended with {status}; output tail:\n{output}")
            }
            Self::NoRawFile { output } => {
                write!(
                    f,
                    "ngspice exited successfully but wrote no raw file; output tail:\n{output}"
                )
            }
            Self::Parse(err) => write!(f, "cannot parse the raw file: {err}"),
            Self::MissingSavedVector { name } => {
                write!(f, "requested vector {name} is missing from the plot")
            }
            Self::Compare(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Discovery(err) => Some(err),
            Self::Deck(err) => Some(err),
            Self::Io { source, .. } => Some(source),
            Self::Parse(err) => Some(err),
            Self::Compare(err) => Some(err),
            Self::Timeout { .. }
            | Self::Failed { .. }
            | Self::NoRawFile { .. }
            | Self::MissingSavedVector { .. } => None,
        }
    }
}

impl From<DiscoveryError> for Error {
    fn from(err: DiscoveryError) -> Self {
        Self::Discovery(err)
    }
}

impl From<DeckError> for Error {
    fn from(err: DeckError) -> Self {
        Self::Deck(err)
    }
}

impl From<ParseError> for Error {
    fn from(err: ParseError) -> Self {
        Self::Parse(err)
    }
}

impl From<CompareError> for Error {
    fn from(err: CompareError) -> Self {
        Self::Compare(err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::error::Error as _;

    #[test]
    fn every_error_says_what_went_wrong() {
        let cases = [
            (
                Error::Discovery(DiscoveryError::MissingBinary("/no/ngspice".into())),
                "NGSPICE_BIN names /no/ngspice, which is not a file",
            ),
            (
                Error::Deck(DeckError::Newline("title")),
                "deck title contains a line break",
            ),
            (
                Error::Io {
                    operation: "start ngspice",
                    source: io::Error::other("denied"),
                },
                "cannot start ngspice: denied",
            ),
            (
                Error::Timeout {
                    timeout: Duration::from_millis(250),
                    output: "half\n".to_owned(),
                },
                "ngspice did not finish within 250ms and was killed; output tail:\nhalf\n",
            ),
            (
                Error::Failed {
                    status: "signal 11".to_owned(),
                    output: "boom\n".to_owned(),
                },
                "ngspice ended with signal 11; output tail:\nboom\n",
            ),
            (
                Error::NoRawFile {
                    output: "quiet\n".to_owned(),
                },
                "ngspice exited successfully but wrote no raw file; output tail:\nquiet\n",
            ),
            (
                Error::Parse(ParseError {
                    line: 3,
                    message: "missing No. Points".to_owned(),
                }),
                "cannot parse the raw file: raw file line 3: missing No. Points",
            ),
            (
                Error::Compare(CompareError::EmptySelection),
                "no vectors selected",
            ),
        ];
        for (err, text) in cases {
            assert_eq!(err.to_string(), text);
        }
    }

    #[test]
    fn errors_convert_into_the_harness_error() {
        let err: Error = DiscoveryError::MissingBinary("/no/ngspice".into()).into();
        assert!(matches!(err, Error::Discovery(_)));
        let err: Error = DeckError::Newline("title").into();
        assert!(matches!(err, Error::Deck(_)));
        let err: Error = ParseError {
            line: 1,
            message: "x".to_owned(),
        }
        .into();
        assert!(matches!(err, Error::Parse(_)));
        let err: Error = CompareError::EmptySelection.into();
        assert!(matches!(err, Error::Compare(_)));
        assert!(err.source().is_some());
        assert!(Error::NoRawFile {
            output: String::new()
        }
        .source()
        .is_none());
    }
}
