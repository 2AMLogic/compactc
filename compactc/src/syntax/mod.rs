//! Tokens, declarations and analog statements: the second stage of the
//! front end.
//!
//! [`parse`] reads the text the preprocessor hands on and returns the
//! declarations it finds, each with the analog behavior of its module, all
//! with the source they were written in. [`lex`] stops before that, at the
//! tokens.
//!
//! ```
//! use compactc::preproc::{expand_includes_source, Options};
//! use compactc::syntax::{
//!     self, AccessBranch, ExprKind, Item, ModuleItem, Number, StmtKind,
//! };
//!
//! let out = expand_includes_source(
//!     "resistor.va",
//!     concat!(
//!         "module resistor(p, n);\n",
//!         "  inout p, n;\n",
//!         "  electrical p, n;\n",
//!         "  parameter real r = 1k from (0:inf);\n",
//!         "  analog V(p, n) <+ r * I(p, n);\n",
//!         "endmodule\n",
//!     ),
//!     &Options::default(),
//! )
//! .unwrap();
//! let parsed = syntax::parse(&out, &syntax::Options::default());
//! assert!(!parsed.has_errors(), "{}", parsed.render(&out));
//!
//! let [Item::Module(module)] = parsed.items() else { panic!("one module") };
//! assert_eq!(module.name.name, "resistor");
//! let ports: Vec<&str> = module.ports.iter().map(|port| port.name.name.as_str()).collect();
//! assert_eq!(ports, ["p", "n"]);
//!
//! let [.., ModuleItem::Parameter(parameters), ModuleItem::Analog(analog)] = &module.items[..]
//! else {
//!     panic!("the parameter and the analog block")
//! };
//! let [parameter] = &parameters.params[..] else { panic!("one parameter") };
//! assert_eq!(parameter.name.name, "r");
//! assert_eq!(parameter.default.kind, ExprKind::Number(Number::Real(1000.0)));
//!
//! let StmtKind::Contribution(contribution) = &analog.statement.kind else {
//!     panic!("one contribution")
//! };
//! assert_eq!(contribution.target.function.name, "V");
//! let AccessBranch::Nets { from, to } = &contribution.target.branch else {
//!     panic!("the branch from one net to the other")
//! };
//! assert_eq!((from.name.as_str(), to.name.as_str()), ("p", "n"));
//! assert!(matches!(&contribution.value.kind, ExprKind::Binary { .. }));
//! ```
//!
//! # What is parsed
//!
//! The lexer and the parser follow the published Accellera Verilog-AMS LRM;
//! each function and type cites the clause it comes from, with the clause
//! numbers of Accellera Std VAMS-2023 and of version 2.4, which agree for
//! every one cited.
//!
//! - **Tokens** (clause 2): white space and comments (2.3, 2.4), operators
//!   (2.5), numbers in decimal, exponent and scaled notation and based
//!   numbers (2.6), strings (2.7), simple, escaped and system names and
//!   keywords (2.8), and the `(*` and `*)` of attributes (2.9).
//! - **Attributes** `(* name = value *)` before a declaration or a
//!   statement (2.9).
//! - **Natures**, with their parent and their attributes (3.6.1).
//! - **Disciplines**, with their nature bindings, domain, overridden
//!   attributes and attributes of their own (3.6.2).
//! - **Modules**: the header with its ports and parameters (6.2, 6.5), and
//!   in the body the ports by direction (6.5.2.2), nets of a discipline
//!   (3.6.3), grounds (3.6.4), parameters with their ranges and exclusions
//!   (3.4), `integer` and `real` variables (3.2) and named branches
//!   (3.12).
//! - **Analog blocks** (5.2): `analog` and `analog initial`, each with one
//!   statement or a `begin ... end` block; blocks named and nested, with
//!   the `integer`, `real` and `parameter` declarations a named block holds
//!   (5.3.1, A.2.8); `if`, `else if` and `else` (5.8.1); `case` with its
//!   labels and its `default` (5.8.3); the loops `repeat (n)`, `while (c)`
//!   and `for (i = a; c; i = b)` (5.9, A.6.8), each with one statement;
//!   assignments to variables (5.7); the null statement; and contributions
//!   `I(a, b) <+ expr;` and `V(a, b) <+ expr;` to a named branch, to a net
//!   and the ground, or from one net to another (5.6.1). `I(<p>)`, the flow
//!   through a port, is read in an expression alone (5.4.3).
//! - **Analog functions** `analog function [real|integer] name; ...`
//!   (4.7.1, A.2.6), with the `input`, `output` and `inout` declarations of
//!   their arguments, the `parameter`, `integer` and `real` declarations of
//!   their body, and its one statement, read as the statement of an analog
//!   block is. Which argument has which type is for resolution to find.
//! - **Expressions** as far as those hold them: the literals, names, calls
//!   and operators of 4.2, the mathematical functions of 4.3, the analog
//!   operators of 4.5 such as `ddt` and `limexp`, the system functions of
//!   clause 9 such as `$vt` and `$param_given`, and the calls of the analog
//!   functions of the module, read as any call is. Which name stands for a
//!   parameter, a variable, an access function, a branch or an analog
//!   function is not decided here.
//! - **System task enables**, `$strobe("x is %g", x);` and `$finish;`
//!   (A.6.9), with their arguments read as expressions and kept with the
//!   task. Which of them the stages after this one lower is for them to
//!   say.
//! - **Not read, but reported and kept in the tree**: `forever` loops,
//!   which no analog statement is (A.6.8), `return` statements, which only
//!   Accellera Std VAMS-2023 adds (A.6.4), event controls (5.10), indirect
//!   contributions (5.6.7), and elements of arrays.
//!
//! # Source
//!
//! The input is a [`Preprocessed`]: text and the map from each of its bytes
//! back to the file, line and column it came from. Every token and every
//! node of the tree keeps a [`Span`] of that source. A token or a node that
//! an expanded `include` runs through has its two ends in two files; each
//! end is still a real position, and a diagnostic reports the first.
//! Macro operands keep their individual spelling locations. When a construct
//! combines different pieces of an expansion, its span uses the invocation
//! to locate those pieces together.
//!
//! # Diagnostics
//!
//! A malformed token and a token out of place are reported where they stand,
//! as an error with a [`Kind`], and the parser goes on to read what follows
//! a declaration or a statement it cannot read. A construct the parser does
//! not read is reported as [`Kind::Unsupported`] and kept in the tree. One
//! parse records at most [`Options::max_diagnostics`] of them and counts
//! the rest. The render [`Parsed::render`] writes names the file, line and
//! column of each, with the chain of `include` directives that led there.
//!
//! Nothing in the text makes a lex or a parse panic or loop. An expression
//! that nests deeper than 128 levels, or holds more than 512 binary
//! operators, and a statement that nests deeper than 128 levels, are
//! reported and left unread.

use crate::preproc::Preprocessed;

mod ast;
mod lexer;
mod parser;
mod token;

pub use crate::preproc::{
    BytePos, Diagnostic, Diagnostics, FileId, Kind, Loc, Severity, SourceFile, SourceMap, Span,
};
pub use ast::{
    AccessBranch, AliasDecl, AnalogBlock, AnalogFunction, Assignment, Attribute, BinaryOp, Block,
    BlockItem, Bound, BranchDecl, BranchTerminals, CaseItem, CaseKind, CaseStmt, Contribution,
    Declarator, Direction, DisciplineDecl, DisciplineItem, Domain, Exclusion, Expr, ExprKind,
    FunctionArgument, GroundDecl, Ident, IfArm, IfStmt, InitialStep, Item, LoopKind, LoopStmt,
    ModuleDecl, ModuleItem, NatureAttribute, NatureDecl, NatureParent, NodeDecl, Parameter,
    ParameterDecl, Port, PortDecl, Range, Side, SignalAccess, Stmt, StmtKind, SystemTask, Type,
    UnaryOp, Unsupported, ValueRange, VarDecl,
};
pub use token::{Keyword, Number, Punct, Token, TokenKind};

/// Settings of a parse.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    /// The greatest number of diagnostics one lex or parse records.
    pub max_diagnostics: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            max_diagnostics: 100,
        }
    }
}

/// What one parse found.
#[derive(Debug)]
pub struct Parsed {
    items: Vec<Item>,
    diags: Diagnostics,
}

impl Parsed {
    /// The declarations, in the order they are written, each as complete
    /// as the parser could read it.
    pub fn items(&self) -> &[Item] {
        &self.items
    }

    /// What went wrong, in the order it was found.
    pub fn diagnostics(&self) -> &Diagnostics {
        &self.diags
    }

    /// Whether anything went wrong, counted whether or not it was recorded.
    pub fn has_errors(&self) -> bool {
        self.diags.has_errors()
    }

    /// The diagnostics as text: one line each with the file, line and
    /// column it was found at and the line of every `include` that led
    /// there, and a last line counting those not recorded.
    pub fn render(&self, source: &Preprocessed) -> String {
        self.diags.render(source.source_map())
    }
}

/// The tokens of one text, and what was malformed in it.
#[derive(Debug)]
pub struct Lexed<'a> {
    tokens: Vec<Token<'a>>,
    diags: Diagnostics,
}

impl<'a> Lexed<'a> {
    /// The tokens in order, the last of which is the end of the text.
    pub fn tokens(&self) -> &[Token<'a>] {
        &self.tokens
    }

    /// The tokens in order, without the diagnostics.
    pub fn into_tokens(self) -> Vec<Token<'a>> {
        self.tokens
    }

    /// What went wrong, in the order it was found.
    pub fn diagnostics(&self) -> &Diagnostics {
        &self.diags
    }

    /// Whether anything went wrong, counted whether or not it was recorded.
    pub fn has_errors(&self) -> bool {
        self.diags.has_errors()
    }
}

/// Cuts the text of `source` into tokens and records what is malformed.
pub fn lex<'a>(source: &'a Preprocessed, options: &Options) -> Lexed<'a> {
    let mut diags = Diagnostics::with_limit(options.max_diagnostics);
    let tokens = lexer::lex(source, &mut diags);
    Lexed { tokens, diags }
}

/// Parses the declarations and the analog blocks of the text of `source`,
/// the output of the preprocessor, and records what is wrong.
pub fn parse(source: &Preprocessed, options: &Options) -> Parsed {
    let mut diags = Diagnostics::with_limit(options.max_diagnostics);
    let tokens = lexer::lexemes(source, &mut diags);
    let items = parser::parse(source, &tokens, &mut diags);
    Parsed { items, diags }
}
