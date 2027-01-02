//! The helpers that the unit tests of the passes share. Each reads the
//! diagnostics of a failed pass in the order the pass found them.

use super::diag::Diagnostic;
use super::expand::Failure;
use super::source::Loc;

/// The diagnostics of a failed pass, in the order the pass found them.
pub(super) fn diags(failure: &Failure) -> Vec<&Diagnostic> {
    failure.diagnostics().iter().collect()
}

/// The message of each diagnostic, in the order the pass found them.
pub(super) fn messages(failure: &Failure) -> Vec<String> {
    failure
        .diagnostics()
        .iter()
        .map(|diagnostic| diagnostic.message.clone())
        .collect()
}

/// Where each diagnostic starts, in the order the pass found them.
///
/// Every diagnostic of a pass has a span of a real file, so a diagnostic
/// without a span, or whose start lies in no file, panics.
pub(super) fn locations(failure: &Failure) -> impl Iterator<Item = Loc> + '_ {
    failure.diagnostics().iter().map(|diagnostic| {
        failure
            .source_map()
            .lookup(diagnostic.span.expect("a span").lo)
            .expect("located")
    })
}
