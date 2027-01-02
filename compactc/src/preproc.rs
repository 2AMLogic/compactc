//! Source mapping and `include` expansion: the first stage of the front end.
//!
//! [`preprocess`] reads a Verilog-A file, replaces each `include` directive
//! with the text of the file it names, expands the macros it uses and keeps
//! the branches its conditional directives select, and returns the result
//! with a map from every byte of it back to the file, line and column it came
//! from. [`preprocess_source`] does the same for text the caller already
//! holds. [`expand_includes`] and [`expand_includes_source`] do the includes
//! alone.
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
//! and leaves everything else alone, so a directive inside a comment (2.4),
//! a string literal (2.7) or an escaped identifier (2.8.1) is never one: a
//! `include there includes nothing and a macro there is neither defined nor
//! expanded. A `define` is one directive that runs to the end of its last
//! line continued by a backslash, so nothing in the text of a macro is read
//! as a directive where the macro is defined.
//!
//! [`preprocess`] and [`preprocess_source`] interpret these directives:
//!
//! - `include` (below);
//! - `define` and `undef`, and the use of a macro ([macros](#macros));
//! - `ifdef`, `ifndef`, `elsif`, `else` and `endif`
//!   ([conditional directives](#conditional-directives)).
//!
//! The other directives (VAMS-2023, 10.1), such as `timescale`, `resetall`,
//! `default_discipline`, `default_transition`, `default_nettype`, `line`,
//! `__FILE__`, `__LINE__`, `pragma`, `begin_keywords`, `celldefine` and
//! `undefineall`, are left in the text where they stand. The lexer reports
//! each as a directive it cannot
//! read ([`Kind::CompilerDirective`]), until a later stage of the front end
//! interprets them.
//!
//! [`expand_includes`] and [`expand_includes_source`] stop after the
//! includes: every other directive stays in the text as it is written, so a
//! conditional directive never hides an `include` there.
//!
//! # Macros
//!
//! A macro is defined from its `define` to its `undef` or to the end of the
//! pass, over every file, and may be defined again. A macro without a
//! parameter list is replaced by its text wherever its name follows a grave
//! accent. A macro with a parameter list, `` `define F(a, b) ``, takes its
//! arguments from the parentheses that follow its use, `` `F(x, (y, z))``:
//! commas inside nested parentheses, brackets, braces, comments, strings and
//! escaped identifiers stay in the argument. Each identifier token that
//! matches a formal parameter gives way to its argument, including an
//! identifier used as the name of another macro. An escaped identifier keeps
//! its leading backslash when the name after it is substituted. Replacement
//! text is rescanned with the remaining caller text, so an alias for a
//! function-like macro can take its argument list from the caller. The use of a macro
//! is expanded as the macro is defined at that moment, and only where the
//! text it stands in is reached, so a macro used in a branch
//! that a conditional directive leaves out is never expanded and never
//! reported as undefined. A use that names no defined macro is reported
//! there.
//!
//! Two consecutive grave accents in replacement text or an actual argument
//! separate tokens for substitution and contribute no bytes to the output. A macro
//! `PIN(n)` with the body ```sense_``n``_dc``` expands `` `PIN(out) ``
//! to `sense_out_dc`. An escaped replacement such as ```\sense.``n```
//! expands to `\sense.out`. The letters of the result retain their individual
//! source locations. A bare name next to the separator stays a bare name,
//! even when a macro of that name exists. In a conditional or `undef`
//! operand, a join collects identifier characters. A separate grave-accented
//! macro use ends that name.
//! Whitespace and comments around an actual argument are not part of it. A
//! grave accent joined to a following name, as in ```a``b``` with `` ` `` for
//! `a`, is rescanned as a use of that macro or as that directive. In a macro
//! use with several joins, each new name is looked up before joining the next
//! token. A defined prefix expands with the rest of the input still available.
//! Preprocessing recognizes comments before joining tokens. Macro and
//! directive processing continues after a delimiter formed by a join. The
//! lexer recognizes that delimiter in the preprocessed text.
//!
//! Macro stringification is unsupported. A macro-quoted string delimited by
//! `` `" `` passes through verbatim, including formal parameter names and
//! the embedded-quote spelling `` `\`" ``. The replacement `` `"n`" ``
//! reaches the output exactly as written even when the argument is `out`.
//!
//! [`Options::defines`] defines macros before the first line of the root
//! file, as the `-D` of a command line does. Their text is a file of the
//! source map called [`COMMAND_LINE`], added after the root, so that no line
//! of the source moves.
//!
//! ```
//! use compactc::preproc::{preprocess_source, Options};
//!
//! let options = Options {
//!     defines: vec![("R".to_owned(), "2k".to_owned())],
//!     ..Options::default()
//! };
//! let out = preprocess_source(
//!     "model.va",
//!     "`ifdef R\nparameter real r = `R;\n`endif\n",
//!     &options,
//! )
//! .unwrap();
//! assert_eq!(out.text(), "\nparameter real r = 2k;\n\n");
//! let at = out.text().find("parameter").unwrap();
//! assert_eq!(out.locate(at).unwrap().line, 2);
//! ```
//!
//! `__VAMS_ENABLE__` and `__VAMS_COMPACT_MODELING__` are predefined with an
//! empty replacement and survive `undef` (VAMS-2023, 10.4–10.5). Compiler
//! directive names and names beginning with `__VAMS_` are reserved in macro
//! definitions. 10.5 defines `__VAMS_COMPACT_MODELING__` only where all the
//! compact modeling extensions are supported. compactc does not support all
//! of them and defines it regardless: compact models select their intended
//! branches with it, and the other branches compile to a numerically
//! different model without a diagnostic.
//!
//! A `define`, an `undef`, a conditional directive or an `include` that an
//! expansion produces takes effect like one written in the file that uses the
//! macro, so a macro can open a conditional that the file closes. Arguments
//! are substituted first: a formal can supply the name of a directive or the
//! macro name it operates on. A generated `define` reads its name and formal
//! list after substitution, then stores the body with its source origins.
//! Token joins in the generating macro take effect as it builds this body.
//! When called, the new macro binds its own parameters throughout that text.
//! Directive operands can start in one argument and continue in the calling
//! text. An uncontinued newline ends the logical line.
//!
//! A macro name may be an escaped identifier (2.8.1), whose backslash is not
//! part of the name. An escaped name is never a compiler directive. The white
//! space that ends it keeps a parenthesis from following the name at once, so
//! a macro defined with an escaped name takes no parameter list.
//!
//! The text of a macro is its `define` from after the macro name, or after
//! the parameter list, to the end of its last continued line, without the
//! white space at either end. Each line continuation in it becomes one space.
//! Block comments and string literals are part of it. An unclosed block comment
//! is reported when a definition is read in an active branch. A line comment
//! stays out of the replacement. One that ends in a backslash continues the
//! definition on the next line.
//!
//! ```
//! use compactc::preproc::{preprocess_source, Options};
//!
//! let out = preprocess_source(
//!     "model.va",
//!     concat!(
//!         "`define SQUARE(x) ((x) * (x))\n",
//!         "`define W_MIN 1e-6\n",
//!         "parameter real w = `SQUARE(W_MIN + `W_MIN);\n",
//!     ),
//!     &Options::default(),
//! )
//! .unwrap();
//! assert_eq!(out.text(), "\n\nparameter real w = ((W_MIN + 1e-6) * (W_MIN + 1e-6));\n");
//! ```
//!
//! A macro may use another macro. A use that leads back to a definition
//! already being expanded is reported as recursive. If an intervening
//! directive replaces that definition, the next use expands the new one.
//! An argument keeps the scope in
//! which it was written, so nested calls such as `` `ID(`ID(3)) `` are finite
//! even inside another macro. A chain that nests deeper
//! than [`MAX_MACRO_DEPTH`] levels is reported too. Macro calls and visits to
//! bound arguments share the [`Options::max_expansions`] limit. The pass
//! writes at most [`Options::max_output_bytes`] bytes, so a chain that doubles at
//! every level ends in a diagnostic and not in exhaustion.
//!
//! # Conditional directives
//!
//! `ifdef` and `ifndef` keep what follows them up to the matching `elsif`,
//! `else` or `endif` when the macro they name is defined, or not defined,
//! and leave it out otherwise; `elsif` tests another macro once no branch
//! has been taken, and `else` takes what is left. The directives nest, and
//! they have effect across files (VAMS-2023, 10.1), so one file can open a
//! conditional that another closes. A conditional left open when the root
//! file ends, or an `else`, `elsif` or `endif` that has no `ifdef` or `ifndef`
//! to belong to, is reported where it stands. The directives are followed in a branch that is
//! left out too, so the state of a macro can change between two inclusions
//! of one file and the second can take another branch. Nothing in a branch
//! that is left out reaches the output, and no macro is expanded, defined or
//! reported there, and no file is included from there.
//!
//! An include guard makes use of that: a header that opens with
//! `` `ifndef ITS_NAME ``, defines `ITS_NAME`, and ends with the `endif that
//! closes it declares nothing from its second inclusion on, and is harmless
//! to include again ([cycles and bounds](#cycles-and-bounds)).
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
//!    `constants.vams`, which [`bundled_header`] returns the text of. The
//!    older names `discipline.h` and `constants.h` stand for them, so that a
//!    source that includes both names of one header gets one set of
//!    definitions, by the include guard of the header.
//!
//! An absolute file name is used as it is. A file of the user's therefore
//! shadows the bundled header of the same name whenever an earlier rule finds
//! it. With no search path configured, which is the default, the bundled
//! headers still resolve.
//!
//! A bundled header includes another by the third rule alone.
//!
//! A macro can supply the quoted file name of an `include`. The pass skips
//! leading comments and whitespace, reads one string token after expansion
//! and preserves the text that follows it after the included file. A compiler
//! directive encountered while reading the filename is a malformed operand.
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
//! [`preprocess`] reports a cycle when it would enter an active file with
//! the same text and macro definitions as on an earlier entry. A change in
//! definitions lets the pass select branches again, so a guard need only
//! cover the recursive include. [`expand_includes`] reads no directive but
//! `include`, so there every re-inclusion is a cycle. Two inclusions are of
//! the same file when a header bundled with compactc gives them the same
//! name, and otherwise when their canonical paths are equal.
//!
//! Includes nest at most [`Options::max_include_depth`] deep, macro
//! expansion nests at most [`MAX_MACRO_DEPTH`] deep, and a pass makes at
//! most [`Options::max_expansions`] calls and argument substitutions in total.
//! It writes at most [`Options::max_output_bytes`] bytes and records at most
//! [`Options::max_diagnostics`] diagnostics, counting the rest. Nothing in
//! the source makes a pass panic or loop.
//!
//! # Where an error is reported
//!
//! What goes wrong in the text of a macro is reported where the source text
//! uses the macro, as that is where the reader can do something: the use of
//! `` `F `` and not the line of its `define`, and the outermost use when
//! macros are nested. What goes wrong in an argument of a use is reported
//! where it is written in the argument, which says which macro it is an
//! argument of. Reserved macro names and compiler directives in filename
//! operands are diagnosed at their spelling, with the invocation location
//! when expansion produced them. Every diagnostic has a span of a real file.
//!
//! # Later stages
//!
//! [`scan`] yields each directive on its own, with the span of its keyword
//! and of its operand, and resolving a file name is a step of its own that takes
//! the name, the directory of the including file and [`Options`]. A later
//! directive processor can therefore walk the directives itself and resolve
//! only the `include` directives that reach it. [`Preprocessed::locate`] and
//! [`Preprocessed::span_of`] map the output back to [`Loc`]s and [`Span`]s
//! the tokenizer can use.
//!
mod diag;
mod directives;
mod expand;
mod scan;
mod search;
mod source;

#[cfg(test)]
mod test_support;

pub use diag::{Diagnostic, Diagnostics, Kind, Severity};
pub use expand::MAX_MACRO_DEPTH;
pub use expand::{
    expand_includes, expand_includes_source, preprocess, preprocess_source, Failure, Preprocessed,
};
pub use scan::{scan, Directive, Item};
pub use search::{bundled_header, Options, BUNDLED_DIR, COMMAND_LINE};
pub use source::{BytePos, FileId, Loc, SourceFile, SourceMap, Span};
