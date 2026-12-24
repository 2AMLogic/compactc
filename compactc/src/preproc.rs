//! Source mapping and `include` expansion: the first stage of the front end.
//!
//! [`expand_includes`] reads a Verilog-A file, replaces each `include
//! directive with the text of the file it names, and returns the result with a
//! map from every byte of it back to the file, line and column it came from.
//! [`expand_includes_source`] does the same for text the caller already holds.
//!
//! ```
//! use compactc::preproc::{expand_includes_source, Loc, Options};
//!
//! let out = expand_includes_source(
//!     "model.va",
//!     "`include \"disciplines.vams\"\nmodule model(a, b);\n  inout a, b;\n  electrical a, b;\nendmodule\n",
//!     &Options::default(),
//! )
//! .unwrap();
//! let map = out.source_map();
//! let [model, header] = [map.files()[0].id(), map.files()[1].id()];
//! assert_eq!(map.files()[1].name(), "<builtin>/disciplines.vams");
//!
//! // The text that came from the header is located in the header.
//! let electrical = out.text().find("discipline electrical;").unwrap();
//! assert_eq!(out.locate(electrical).unwrap().file, header);
//! // The text around it is still located in the model, on its own line.
//! let endmodule = out.text().find("endmodule").unwrap();
//! assert_eq!(
//!     out.locate(endmodule),
//!     Some(Loc { file: model, line: 5, column: 1 })
//! );
//! ```
//!
//! # Directives
//!
//! A compiler directive is a grave accent followed by an identifier (Accellera
//! Verilog-AMS LRM, 2.8.4; clause numbers are those of Accellera Std
//! VAMS-2023 and of version 2.4). [`scan`] finds the directives of one file
//! and leaves everything else alone, so an `include` inside a comment (2.4),
//! a string literal (2.7) or an escaped identifier (2.8.1) is never expanded.
//! A `define` is one directive that runs to the end of its last line continued
//! by a backslash, so nothing in the text of a macro is expanded where the
//! macro is defined.
//!
//! Only `include` is interpreted. Every other directive stays in the text as
//! it is: a conditional directive never hides an `include`, and a file name
//! supplied through a macro is reported as malformed. Macro expansion and
//! conditional directives are the next stage of the front end.
//!
//! # Where an `include` file is searched for
//!
//! The Accellera Verilog-AMS LRM takes `include from IEEE Std 1364 Verilog
//! (2.8.4) and says nothing itself about where the file of a relative name is
//! looked for. compactc searches these places in order and takes the first
//! that is a file:
//!
//! 1. the directory of the file that holds the directive;
//! 2. each directory of [`Options::search_paths`], in the order given;
//! 3. the headers bundled with compactc, `disciplines.vams` and
//!    `constants.vams`, which [`bundled_header`] returns the text of.
//!
//! An absolute file name is used as it is. A file of the user's therefore
//! shadows the bundled header of the same name whenever an earlier rule finds
//! it. With no search path configured, which is the default, the bundled
//! headers still resolve.
//!
//! A bundled header includes another by the third rule alone.
//!
//! # File names
//!
//! Every file is known by the path it was opened by: the path the root was
//! given with, and the path an included file was found by. The LRM says the
//! same of the name of the current input file (Accellera Std VAMS-2023,
//! 10.7). A bundled header is known as `<builtin>/` and its file name, and
//! its text comes from the compactc library, so no file is read for it.
//!
//! # Cycles and bounds
//!
//! An `include` of a file that is being expanded already, directly or through
//! other files, is an error at the directive that closes the cycle. Two
//! inclusions are of the same file when a header bundled with compactc gives
//! them the same name, and otherwise when their canonical paths are equal.
//! The check compares the files the pass is expanding, so it belongs to the
//! pass and not to the search: a directive processor that skips the inactive
//! branches of conditionals, once there is one, decides for itself how a
//! re-inclusion an include guard makes harmless is treated. Includes nest at
//! most [`Options::max_include_depth`] deep, and a pass records at most
//! [`Options::max_diagnostics`] diagnostics, counting the rest.
//!
//! # Later stages
//!
//! [`scan`] yields each directive on its own, with the span of its keyword and
//! of its operand, and resolving a file name is a step of its own that takes
//! the name, the directory of the including file and [`Options`]. A later
//! directive processor can therefore walk the directives itself and resolve
//! only the `include` directives that reach it. [`Preprocessed::locate`] and
//! [`Preprocessed::span_of`] map the output back to [`Loc`]s and [`Span`]s
//! the tokenizer can use.

mod diag;
mod expand;
mod scan;
mod search;
mod source;

pub use diag::{Diagnostic, Diagnostics, Kind, Severity};
pub use expand::{expand_includes, expand_includes_source, Failure, Preprocessed};
pub use scan::{scan, Directive, Item};
pub use search::{bundled_header, Options, BUNDLED_DIR};
pub use source::{BytePos, FileId, Loc, SourceFile, SourceMap, Span};

#[cfg(test)]
pub(crate) mod testutil {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A directory under the system temporary directory that is removed when
    /// dropped.
    pub(crate) struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        pub(crate) fn new(tag: &str) -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let dir = Self {
                path: std::env::temp_dir().join(format!(
                    "compactc-preproc-{tag}-{}-{}",
                    std::process::id(),
                    NEXT.fetch_add(1, Ordering::Relaxed)
                )),
            };
            std::fs::create_dir_all(&dir.path).expect("create the temporary directory");
            dir
        }

        pub(crate) fn path(&self) -> &Path {
            &self.path
        }

        /// Writes `text` to the file `name` under the directory, creating the
        /// directories it needs, and returns the file's path.
        pub(crate) fn write(&self, name: &str, text: &str) -> PathBuf {
            let path = self.path.join(name);
            std::fs::create_dir_all(path.parent().expect("a parent directory"))
                .expect("create a directory");
            std::fs::write(&path, text).expect("write a file");
            path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}
