//! Resolution and type checking: the third stage of the front end.
//!
//! [`analyze`] takes the declarations [`syntax::parse`] read, resolves every
//! name in them, and lowers each module to a typed HIR that the stages after
//! this one work on. The clauses cited are those of the published Accellera
//! Verilog-AMS LRM, with the clause numbers of Accellera Std VAMS-2023 and of
//! version 2.4 unless a specific edition is named.
//!
//! ```
//! use compactc::preproc::{preprocess_source, Options as SourceOptions};
//! use compactc::sema::{
//!     self, BinaryOp, ExprKind, Orientation, Side, StmtKind, Terminal, Type,
//! };
//! use compactc::syntax;
//!
//! let out = preprocess_source(
//!     "resistor.va",
//!     concat!(
//!         "`include \"disciplines.vams\"\n",
//!         "module resistor(p, n);\n",
//!         "  inout p, n;\n",
//!         "  electrical p, n;\n",
//!         "  branch (p, n) ab;\n",
//!         "  parameter real r = 1k from (0:inf);\n",
//!         "  analog V(ab) <+ r * I(ab);\n",
//!         "endmodule\n",
//!     ),
//!     &SourceOptions::default(),
//! )
//! .unwrap();
//! let parsed = syntax::parse(&out, &syntax::Options::default());
//! let analyzed = sema::analyze(parsed.items(), &sema::Options::default());
//! assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
//!
//! let [module] = analyzed.modules() else { panic!("one module") };
//! assert_eq!(module.name.name, "resistor");
//! let ab = module.branch("ab").expect("the named branch");
//! let p = module.node("p").expect("the port");
//! let n = module.node("n").expect("the port");
//! assert_eq!((module[ab].from, module[ab].to), (Terminal::Node(p), Terminal::Node(n)));
//!
//! let StmtKind::Contribution { target, value, noise } =
//!     &module.analog().next().expect("an analog block").statement.kind
//! else {
//!     panic!("a contribution")
//! };
//! assert_eq!(
//!     (target.branch, target.side, target.orientation),
//!     (ab, Side::Potential, Orientation::Forward)
//! );
//! assert!(noise.is_empty(), "a contribution to a potential adds no noise");
//! let value = value.as_ref().expect("the value");
//! let ExprKind::Binary { op, lhs, rhs } = &value.kind else {
//!     panic!("a product")
//! };
//! assert_eq!((*op, value.ty), (BinaryOp::Mul, Type::Real));
//! assert!(
//!     matches!(&lhs.kind, ExprKind::Param(id) if module[*id].name.name == "r")
//! );
//! assert!(
//!     matches!(&rhs.kind, ExprKind::Probe(probe) if probe.branch == ab
//!         && probe.side == Side::Flow && probe.orientation == Orientation::Forward)
//! );
//! ```
//!
//! # What is resolved
//!
//! - **Natures** (3.6.1): the nature each is derived from (3.6.1.1), and
//!   its access function, units, absolute tolerance and integral and derivative
//!   natures (3.6.1.2). A derived nature inherits its accessor and units.
//!   It can specify its own constant tolerance and select a related nature
//!   for either the integral or the derivative.
//! - **Disciplines** (3.6.2): the natures bound to their potential and to
//!   their flow (3.6.2.1), and their domain (3.6.2.2), continuous unless
//!   declared otherwise.
//! - **Terminals and branches**: the ports of the module header (6.5.1),
//!   with the discipline (6.5.2.1) and the direction (6.5.2.2) declared for
//!   them there or in the body; the nets of the body (3.6.3); the grounds
//!   (3.6.4); the named branches (3.12) and the port branches (5.4.3). An
//!   access function applied to one net names the branch from that net to
//!   the ground, and applied to two nets the branch between them (5.4.1).
//!   Whichever way round such a branch is written, it is lowered to the one
//!   branch, and the accesses differ in orientation alone. A grounded port
//!   retains its direction and its connection to the reference node. All
//!   names for the flow through that port resolve to one port branch.
//! - **Parameters** (3.4), with their defaults evaluated and checked against
//!   their ranges and exclusions (3.4.2), the attributes written before them
//!   kept as they are written (2.9), and **variables** (3.2) of the module and
//!   of its named blocks (5.3.2), with the initial value a declaration gives
//!   typed and converted as an assignment converts it (5.7). A name resolves
//!   to the nearest declaration that precedes it. Accessor imports use the
//!   complete module namespace (3.13.2).
//! - **Analog functions** (4.7): the `input`, `output` and `inout`
//!   declarations of the arguments, in the order they are written; the
//!   `parameter`, `integer` and `real` declarations of the body, which give
//!   the arguments their types (4.7.1); and the statement of the body. The
//!   parameters of the module are visible in a function wherever they are
//!   declared, and no variable, net or branch of the module is (4.7.1).
//!
//! # What is typed
//!
//! Every expression is real or integer (4.2). An arithmetic operator over
//! two integers gives an integer and with a real operand gives a real, the
//! other operand converted to real; the comparisons, the logical operators
//! and `!` give an integer whatever their operands; `%`, the shifts, the
//! case equality operators and the bit-wise operators take integers alone
//! (`%` alone also takes reals, 4.2.4). A constant expression is folded over
//! integers of 32 bits, which wrap where a result does not fit
//! (`integer_binary`): a remainder by zero is reported where it stands, a
//! power by a negative exponent is no constant, and a quotient by zero is
//! zero.
//! The conditional operator gives a real when either of its alternatives is
//! one. An assignment converts an integer to a real variable, and rounds a
//! real to the nearest integer for an integer variable (5.7). Every
//! conversion the stage inserts is a [`ExprKind::Convert`] node.
//!
//! The mathematical functions (4.3), the analog operators `ddt`, `idt`,
//! `limexp`, `absdelay`, `transition` and `slew` (4.5), and `$vt` (clause 9)
//! take real arguments, an integer argument converted, and give a real; the
//! direction of `last_crossing` is an integer, and the second argument of
//! `ddx` is a branch access. A mathematical function is also called with
//! `$` before its keyword, as `$sqrt(x)`, and `log` as `$log10`: the call
//! lowers to the same node as the keyword, in a parameter default as well.
//! `$param_given` (clause 9) takes the name of a parameter and gives an
//! integer. `$port_connected` (clause 9) takes the name of a port of the
//! module and gives an integer, 1 where the simulator connected that port
//! of the instance and 0 where it left it open; like `$mfactor` it is
//! fixed per instance. `$simparam("name" [, default])` (9.15)
//! takes the name of a simulation parameter as a string and an optional
//! default, and gives a real; a call without a default makes the parameter
//! one the simulator shall supply, which the module records. A parameter
//! default may call it: such a default, and one that names it, has no value
//! here ([`Param::simulator`]), and a call in it requires the simulator only
//! where the default is taken. A local parameter may not call it. `$mfactor`
//! (6.3.6, 9.18) takes no argument and gives a real, and is constant through
//! the simulation, so that an analog operator may stand under a condition
//! that reads it; a condition that reads `$simparam` is not constant, as the
//! simulator may change its parameters as it iterates. A call of another
//! number of arguments, or
//! of no function of the language, is reported.
//! `$limit(access, "name", args)` (9.17.3) takes an access function applied
//! to a branch, the name of a built-in limiting function of the simulator as
//! a string, and the arguments that function takes: two for `"pnjlim"`, the
//! step size and the critical voltage, and one for `"fetlim"`, the threshold
//! voltage; it gives a real. The call is [`ExprKind::Limit`], which the
//! lowering writes as a node of its own, as the value it gives may depend on
//! the previous iteration. A first argument that is not an access function,
//! a name that is an identifier (a user-defined analog function), a name
//! other than `"pnjlim"` and `"fetlim"`, another number of arguments, and
//! the form with no name are reported where they stand. The other analog operators,
//! which take arrays of coefficients, are reported as
//! [`Kind::Unsupported`] where they stand. `casex` and `casez` compare bits,
//! so what they compare shall be integers (5.8.3). An `analog initial` block
//! holds no contribution, no access function and no analog operator (5.2.1):
//! it runs once, before the circuit has a solution, and the assignments it
//! holds are kept for the stages after this one, which compute them from the
//! parameters and the temperature when an instance is set up. The initial
//! value of a variable declaration is in place before those blocks run, so
//! it takes what an assignment of those blocks takes, but no variable, no
//! access function and no analog operator either; each is reported where it
//! stands and the variable keeps no initial value. An initial value in the
//! declaration of a net is reported there as well: the interface gives an
//! unknown no starting value.
//!
//! The system task enables are lowered as [`StmtKind::Task`] (9.4, 9.7): the
//! display tasks `$strobe`, `$display` and `$write`, the severity tasks
//! `$info`, `$warning`, `$error` and `$fatal`, `$finish` and `$stop`, and
//! `$discontinuity`, whose optional argument is a constant integer the
//! stage types and does not keep. `$bound_step(expr)` is
//! [`StmtKind::BoundStep`]: the largest time step the simulator may take
//! from where it stands, a real expression.
//! A string argument is literal text with its escape sequences resolved
//! (9.4.2), and a format specification in it (9.4.3) gives the argument
//! after the string its format: `%d`, `%h` and `%o` for an integer and
//! `%e`, `%f` and `%g` for a real, in either case, with the flags, width and
//! precision of C. Width and precision are each limited to 4096. An
//! argument no specification precedes keeps the default format. A real
//! format converts an integer argument to a real; an integer format keeps a
//! real, which the library rounds when it displays it. Calls in the optional
//! diagnostic levels of `$fatal`, `$finish` and `$stop` are inlined before
//! the task, so their assignments are visible to later arguments. A specification
//! the stage does not write, a `%` with none after it, a specification with
//! no argument, and a task the stage does not lower are reported where they
//! stand, and the statement is left out of the HIR.
//! The unary reductions and the arithmetic shifts shall not stand in an
//! analog block (4.2.10, 4.2.11). The second argument of `ddx` is one
//! unknown (4.5.6): the potential of a net, written to the ground or to a
//! net declared as ground whichever way round, or the flow of a branch. A
//! potential across two nets that are not the ground is reported at the
//! access, and the tolerance of `ddt` and `idt` may name a nature (4.5.3,
//! 4.5.4). A constant function evaluated outside its domain is reported
//! (4.3).
//! The blocks of each kind of a module act as one, in the order they are
//! written (5.2.1, 6.2), so a later `analog initial` block reads what an
//! earlier one assigned. An analog operator other than `ddx` shall not stand
//! under a condition that is not constant (4.5.15, 5.8). `abs`, `min` and
//! `max` of integers give an integer (4.3.1).
//!
//! The noise functions `white_noise(pwr [, name])`, `flicker_noise(pwr,
//! exp [, name])`, `noise_table(input [, name])` and
//! `noise_table_log(input [, name])` (4.6.4) add a noise source to the flow
//! of the branch a contribution writes, and to nothing else: in every other
//! analysis the contribution adds its value alone. The value of a
//! contribution is a sum of terms, and a term is either an expression that
//! holds no noise function, or one noise function multiplied by factors
//! alone, before it or after it; its source is the power times the square
//! of the factors. A noise function anywhere else, in an assignment, in
//! another function, multiplied by another noise function, subtracted,
//! negated, divided by or contributed to a potential, is reported where the
//! call stands.
//! The input of a noise table (4.6.4.3, 4.6.4.4) is an assignment
//! pattern `'{f1, p1, f2, p2, ...}` of frequencies in hertz and the powers
//! at them, written inline: each entry is a number, or an expression of
//! numbers alone, evaluated when the model is compiled, so that no value an
//! instance gives can leave the table stale. The pairs are sorted by
//! frequency; an empty pattern, an odd number of entries, a frequency given
//! twice, a negative entry, and a zero one where `noise_table_log` takes its
//! logarithm, are reported where they stand. A file name or an array as the
//! input is reported as not supported.
//!
//! `$table_model` (VAMS-2023 §§4.2.14, 9.21) takes one or two lookup
//! expressions, an inline assignment pattern for each coordinate column,
//! one more for the values, and an optional control string. The module
//! owns the validated columns. Only lookup expressions enter the DAG.
//! Assignment patterns elsewhere are reported where they stand.
//!
//! An analog function shall have at least one argument (4.7.1), each typed
//! by a declaration of its body and declared `input`, `output` or `inout`
//! alone; it shall use no access function, no contribution, no event
//! control and no named block (4.7.1), and no analog operator (4.5.15),
//! each reported where it stands. A call takes one argument per argument of
//! the function (4.7.3), and a variable alone where the argument is an
//! `output` or an `inout` one (4.7.2.2, 4.7.2.3). A function that calls
//! itself, directly or through other analog functions, is reported at the
//! call (4.7.3). A loop (5.9) holds no contribution (5.9) and no analog
//! operator, `ddx` included (4.5.15).
//!
//! An access function gives a real. It applies to a branch whose discipline
//! binds its nature, as potential or as flow (5.5.1); an access function of
//! a nature the discipline does not bind, on a net without a discipline or
//! on nets of two disciplines, is reported. Both ends of a branch supply
//! the side accessed, and a branch nothing contributes to is probed for its
//! potential or for its flow, not both (5.4.2).
//!
//! # Calls and loops
//!
//! Every call of an analog function is inlined into the analog block it
//! stands in, so that the HIR holds none and the stage after this one needs
//! no rule for a call. A call gets a copy of each variable of the function:
//! the arguments are bound to theirs first, in the order they are declared,
//! an `output` argument at zero and an `inout` argument at the value of its
//! variable (4.7.2.2, 4.7.2.3); then the statements of the body run; then
//! the outputs and the inouts assigned on that path are written back.
//! The value of the call is the variable the function returns through
//! (4.7.2.1), which the body assigns to and which starts at zero. What a
//! call needs is written before the statement it stands in, except where
//! that place is read only sometimes. A call in an `else if` condition,
//! a `case` label or a short-circuited operand executes only on the path
//! that reads it (4.2.3, 5.8.3). Logical and conditional expressions
//! containing an analog operator evaluate every operand (4.2.3). Calls in a
//! `repeat` count execute once, and calls in a `while` or `for` condition
//! execute at each test (5.9). A module may have at most 1024 bodies inlined
//! in all, with calls nested at most 32 deep. Inlining also budgets 128
//! levels of combined statement and expression nesting along each path,
//! including space for generated branches and blocks. A call that exceeds
//! a limit is reported at its source span.
//!
//! A loop is typed with its count or its condition, the two assignments of
//! a `for` header as statements (5.9.2), and the statement of each
//! iteration, and is left for [`ad`](crate::ad) to unroll or to run at
//! instance setup.
//!
//! # The HIR
//!
//! The HIR owns what it holds and borrows nothing from the syntax tree.
//! Every expression, statement, access and declaration keeps the [`Span`]
//! of the source it was written in. Each module lists its terminals
//! ([`Node`]), its branches ([`Branch`]), parameters ([`Param`]) and
//! variables ([`Var`]) in tables the HIR refers to by id, so that two
//! accesses of one branch carry the same [`BranchId`] whatever the way they
//! are written, and a named branch stays distinct from an unnamed branch
//! between the same terminals.
//!
//! # Diagnostics
//!
//! What cannot be resolved or typed is reported where it stands and left
//! out of the HIR: an expression as [`ExprKind::Invalid`], of which nothing
//! further is reported, and a statement as [`StmtKind::Invalid`]. One pass
//! records at most [`Options::max_diagnostics`] of them and counts the
//! rest. The render [`Analyzed::render`] names the file, line and column of
//! each. Nothing in a syntax tree makes a pass panic or loop.
//!
//! [`syntax::parse`]: crate::syntax::parse

mod table;

pub use table::{Extrapolation, Table};

use std::collections::HashMap;
use std::mem;
use std::ops::Index;
use std::sync::Arc;

pub use crate::preproc::{
    BytePos, Diagnostic, Diagnostics, FileId, Kind, Loc, Preprocessed, Severity, SourceFile,
    SourceMap, Span,
};
use crate::syntax::{self as ast, Keyword};
pub use crate::syntax::{
    BinaryOp, CaseKind, Direction, Domain, Ident, LoopKind, Number, Side, Type, UnaryOp,
};

/// How many bodies of analog functions one module may have inlined in all.
/// Calls nest: a function that calls two others, each of which calls two
/// more, doubles the bodies at every level, without any recursion for the
/// stage to report. Past this many, a call is reported where it stands and
/// left out.
const MAX_INLINED: usize = 1024;

/// How many calls may be active while expanding a body or its arguments.
const MAX_CALL_DEPTH: usize = 32;

/// Nesting available to the inliner along one path through the caller and
/// its callees. The parser limits each source body separately. Expanding a
/// call adds the height of its body to the nesting at that particular site.
const MAX_INLINE_NESTING: usize = 128;

macro_rules! identifiers {
    ($($(#[$doc:meta])* $name:ident),* $(,)?) => {
        $(
            $(#[$doc])*
            #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
            pub struct $name(pub usize);
        )*
    };
}

identifiers! {
    /// A nature of the compilation unit.
    NatureId,
    /// A discipline of the compilation unit.
    DisciplineId,
    /// A terminal of a module: a port, a net of its body, or a ground.
    NodeId,
    /// A branch of a module, named or unnamed.
    BranchId,
    /// A parameter of a module.
    ParamId,
    /// A variable of a module.
    VarId,
    /// An analog user-defined function of a module.
    FunctionId,
    /// A simulation parameter a module reads through `$simparam`.
    SimParamId,
    /// A set of immutable columns read by `$table_model`.
    TableId,
}

/// A nature as the stage resolved it (Accellera Verilog-AMS LRM, 3.6.1).
#[derive(Clone, Debug, PartialEq)]
pub struct Nature {
    /// The name of the nature.
    pub name: Ident,
    /// From `nature` to `endnature`.
    pub span: Span,
    /// The nature this one is derived from, when it declares one that the
    /// stage found (3.6.1.1).
    pub parent: Option<NatureParent>,
    /// The name of its access function (3.6.1.2): its own, or the one it
    /// takes from the nature it is derived from.
    pub access: Option<Ident>,
    /// The evaluated absolute tolerance, inherited unless overridden (3.6.1.2).
    pub abstol: Option<f64>,
    /// The nature the time derivative of a signal of this nature has.
    pub ddt_nature: Option<NatureId>,
    /// The nature the time integral of a signal of this nature has.
    pub idt_nature: Option<NatureId>,
    /// The attributes as they are written, for the stages after this one.
    pub attributes: Vec<ast::NatureAttribute>,
}

/// What a nature is derived from, resolved (Accellera Verilog-AMS LRM,
/// 3.6.1.1, 3.6.2.6).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NatureParent {
    /// Another nature.
    Nature(NatureId),
    /// The nature a discipline binds to its potential or to its flow.
    Discipline {
        /// The discipline.
        discipline: DisciplineId,
        /// Which of its two natures.
        side: Side,
    },
}

/// A discipline as the stage resolved it (Accellera Verilog-AMS LRM, 3.6.2).
#[derive(Clone, Debug, PartialEq)]
pub struct Discipline {
    /// The name of the discipline.
    pub name: Ident,
    /// From `discipline` to `enddiscipline`.
    pub span: Span,
    /// The nature bound to the potential (3.6.2.1), if any.
    pub potential: Option<NatureId>,
    /// The nature bound to the flow (3.6.2.1), if any.
    pub flow: Option<NatureId>,
    /// The domain of the discipline (3.6.2.2): continuous unless declared.
    pub domain: Domain,
    /// The bindings, the overridden attributes and the attributes as they
    /// are written, for the stages after this one.
    pub items: Vec<ast::DisciplineItem>,
}

/// A module lowered to the HIR.
#[derive(Clone, Debug, PartialEq)]
pub struct Module {
    /// The name of the module.
    pub name: Ident,
    /// From `module` to `endmodule`.
    pub span: Span,
    /// The terminals, the ports of the header first, in the order they are
    /// declared.
    pub nodes: Vec<Node>,
    /// Branches in order of first declaration or access.
    pub branches: Vec<Branch>,
    /// The parameters, in the order they are declared.
    pub params: Vec<Param>,
    /// The variables, in the order they are declared.
    pub vars: Vec<Var>,
    /// The analog user-defined functions, in the order they are declared,
    /// as the stage typed them (4.7).
    pub functions: Vec<AnalogFunction>,
    /// The analog blocks, in the order they are written.
    pub analog: Vec<Analog>,
    /// The simulation parameters the module reads with `$simparam`, in the
    /// order of the first call, whether or not a call gives a default.
    pub sim_params: Vec<SimParam>,
    /// Inline tables in the module, shared by all expansions of a call.
    pub tables: Vec<Arc<Table>>,
}

/// A simulation parameter a module reads through `$simparam` (Accellera
/// Verilog-AMS LRM, 9.15).
#[derive(Clone, Debug, PartialEq)]
pub struct SimParam {
    /// The name asked of the simulator, as written in the string.
    pub param: String,
    /// Whether a call outside a parameter default gives no default, so that
    /// the simulator shall supply the parameter. A parameter default that
    /// reads it needs it only where the default is taken.
    pub required: bool,
    /// Where the name is written, at the first call.
    pub span: Span,
}

/// An analog user-defined function of a module, typed (Accellera Verilog-AMS
/// LRM, 4.7). Its arguments, the variable it returns through and its local
/// variables are variables of the module's table, which the body reads
/// alone: a call gets a copy of each (4.7.3).
#[derive(Clone, Debug, PartialEq)]
pub struct AnalogFunction {
    /// The name of the function, which is also the name of the variable
    /// that holds the value it returns (4.7.2.1).
    pub name: Ident,
    /// The type of the value the function returns.
    pub returns: Type,
    /// From `analog` to `endfunction`.
    pub span: Span,
    /// The arguments, in the order they are declared: a call binds its
    /// arguments to them in this order (4.7.3).
    pub arguments: Vec<FunctionArgument>,
    /// The variable the function returns the last value assigned to
    /// through, which is named after the function (4.7.2.1).
    pub result: VarId,
    /// The variables the body declares apart from its arguments and its
    /// result, in the order they are declared.
    pub locals: Vec<VarId>,
    /// The one statement of the body.
    pub statement: Stmt,
}

/// One argument of an [`AnalogFunction`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FunctionArgument {
    /// The name of the argument.
    pub name: Ident,
    /// Whether the call gives the argument its value, takes one from it,
    /// or both (Accellera Verilog-AMS LRM, 4.7.2.2, 4.7.2.3).
    pub direction: Direction,
    /// The variable the argument is inside the body.
    pub variable: VarId,
}

/// A terminal of a module.
#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    /// The name of the terminal.
    pub name: Ident,
    /// Where the terminal is declared: the port in the header, or the name
    /// in the declaration of the body.
    pub span: Span,
    /// Whether it is a port, a net of the body or a ground.
    pub kind: NodeKind,
    /// Where this terminal is declared as ground (3.6.4), including grounded ports.
    pub ground: Option<Span>,
    /// Its discipline, if one is declared for it.
    pub discipline: Option<DisciplineId>,
}

impl Node {
    /// Whether the terminal is a ground (Accellera Verilog-AMS LRM, 3.6.4),
    /// which no unknown stands for.
    pub(crate) fn is_ground(&self) -> bool {
        self.ground.is_some() || matches!(self.kind, NodeKind::Ground)
    }
}

/// Which kind of terminal a [`Node`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NodeKind {
    /// A port of the module header (Accellera Verilog-AMS LRM, 6.5.1),
    /// with the direction declared for it (6.5.2.2), if any.
    Port {
        /// `inout`, `input` or `output`.
        direction: Option<Direction>,
    },
    /// A net declared in the body (Accellera Verilog-AMS LRM, 3.6.3).
    Internal,
    /// A net declared as the ground (Accellera Verilog-AMS LRM, 3.6.4).
    Ground,
}

/// A branch of a module: a path between two terminals (Accellera Verilog-AMS
/// LRM, 5.4.1).
#[derive(Clone, Debug, PartialEq)]
pub struct Branch {
    /// The first name declared for this branch (3.12), if any.
    pub name: Option<Ident>,
    /// Additional names declared for the same port flow (3.12.1).
    pub aliases: Vec<Ident>,
    /// Where the branch is declared, or where it is first accessed.
    pub span: Span,
    /// Whether it is named, unnamed or a port branch.
    pub kind: BranchKind,
    /// The terminal the branch starts from.
    pub from: Terminal,
    /// The terminal it ends at.
    pub to: Terminal,
}

/// Which kind of branch a [`Branch`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BranchKind {
    /// A branch of a `branch` declaration (Accellera Verilog-AMS LRM,
    /// 3.12).
    Named,
    /// A branch between two terminals, created by the first access function
    /// that names them (Accellera Verilog-AMS LRM, 5.4.1).
    Unnamed,
    /// The branch through a port, written `(<p>)` (Accellera Verilog-AMS
    /// LRM, 5.4.3).
    Port,
}

/// One end of a [`Branch`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Terminal {
    /// A terminal of the module.
    Node(NodeId),
    /// The ground a one-terminal branch ends at.
    Ground,
}

/// A parameter of a module (Accellera Verilog-AMS LRM, 3.4).
#[derive(Clone, Debug, PartialEq)]
pub struct Param {
    /// The name of the parameter.
    pub name: Ident,
    /// From the name to the last range.
    pub span: Span,
    /// The type the parameter is declared with.
    pub ty: Type,
    /// How many blocks the parameter is declared in: 0 in the module itself.
    pub depth: usize,
    /// Whether the parameter is declared with `localparam` (3.4.5).
    pub local: bool,
    /// The other names an `aliasparam` gives the parameter (3.4.7), in the
    /// order they are declared. The module reads it by its own name alone.
    pub aliases: Vec<Ident>,
    /// The default value, typed and converted to the type of the parameter.
    pub default: Expr,
    /// The default value evaluated, when it is a constant the stage can
    /// evaluate.
    pub value: Option<Number>,
    /// Whether the default reads `$simparam`, itself or through a parameter
    /// it names, so that it has a value only when the model is set up.
    pub simulator: bool,
    /// The ranges its value shall lie in and the values and intervals it
    /// shall stay out of, in the order they are written, with typed bounds.
    pub ranges: Vec<ValueRange>,
    /// The attributes written before the declaration the parameter is in,
    /// as they are written (Accellera Verilog-AMS LRM, 2.9), for the stages
    /// after this one.
    pub attributes: Vec<ast::Attribute>,
}

impl Param {
    /// Whether the parameter can be set from outside the module: declared at
    /// module scope, and not with `localparam`. Any other takes the value of
    /// its expression.
    pub fn is_public(&self) -> bool {
        self.depth == 0 && !self.local
    }
}

/// A variable of a module (Accellera Verilog-AMS LRM, 3.2).
#[derive(Clone, Debug, PartialEq)]
pub struct Var {
    /// The name of the variable.
    pub name: Ident,
    /// From the name to the initial value, when there is one.
    pub span: Span,
    /// The type the variable is declared with.
    pub ty: Type,
    /// How many blocks the variable is declared in: 0 in the module itself.
    pub depth: usize,
    /// The value the declaration gives it, typed and converted to its type
    /// (3.2): in place before any `analog initial` block runs, which reads
    /// it and replaces it as it assigns the variable.
    pub initial: Option<Expr>,
    /// The attributes written before the declaration the variable is in,
    /// as they are written (Accellera Verilog-AMS LRM, 2.9).
    pub attributes: Vec<ast::Attribute>,
}

impl Var {
    /// Whether the variable is an output variable (Accellera Verilog-AMS
    /// LRM, 3.2.1): declared at module scope with a `desc` or a `units`
    /// attribute, or both, so that a simulator gives access to its value.
    pub fn is_output(&self) -> bool {
        self.depth == 0
            && self
                .attributes
                .iter()
                .any(|attribute| matches!(attribute.name.name.as_str(), "desc" | "units"))
    }
}

/// An analog block of a module (Accellera Verilog-AMS LRM, 5.2).
#[derive(Clone, Debug, PartialEq)]
pub struct Analog {
    /// Whether the block follows `analog initial` (5.2.1).
    pub initial: bool,
    /// From `analog` to the end of the statement.
    pub span: Span,
    /// The one statement of the block.
    pub statement: Stmt,
}

/// A range of values between two bounds (Accellera Verilog-AMS LRM, 3.4.2),
/// with typed bounds.
#[derive(Clone, Debug, PartialEq)]
pub struct Range {
    /// The lower end.
    pub lo: Bound,
    /// The upper end.
    pub hi: Bound,
    /// From the opening bracket to the closing one.
    pub span: Span,
}

/// One end of a [`Range`] (Accellera Verilog-AMS LRM, 3.4.2).
#[derive(Clone, Debug, PartialEq)]
pub struct Bound {
    /// The value of the end, typed.
    pub value: Expr,
    /// Whether the end belongs to the range: `[` and `]` include it, `(`
    /// and `)` leave it out.
    pub inclusive: bool,
}

/// A range of values a parameter may not take (Accellera Verilog-AMS LRM,
/// 3.4.2): one value after `exclude`, or a range, with typed bounds.
#[derive(Clone, Debug, PartialEq)]
pub enum Exclusion {
    /// One value, as in `exclude 0`.
    Value(Expr),
    /// A range, as in `exclude (10:20)`.
    Range(Range),
}

/// What a parameter's values shall satisfy, or shall not (Accellera
/// Verilog-AMS LRM, 3.4.2), with typed bounds.
#[derive(Clone, Debug, PartialEq)]
pub enum ValueRange {
    /// `from [0:inf)`: the value of the parameter shall lie in the range.
    From(Range),
    /// `exclude 0`: the value of the parameter shall be neither this value
    /// nor in this range.
    Exclude(Exclusion),
}

/// An expression of the HIR, with its type and the span of the source it is
/// written in.
#[derive(Clone, Debug, PartialEq)]
pub struct Expr {
    /// What the expression is.
    pub kind: ExprKind,
    /// The type of its value.
    pub ty: Type,
    /// Where the expression is written.
    pub span: Span,
}

impl Expr {
    /// Whether the expression stands where one was reported: nothing
    /// further is reported of it.
    pub fn is_invalid(&self) -> bool {
        matches!(self.kind, ExprKind::Invalid)
    }
}

/// What an [`Expr`] is.
#[derive(Clone, Debug, PartialEq)]
pub enum ExprKind {
    /// A numeric literal, including `inf` in a parameter range endpoint.
    Const(Number),
    /// A parameter of the module.
    Param(ParamId),
    /// Whether the simulator supplied a named parameter. The inliner uses
    /// this test to guard the statements of a `$simparam` fallback.
    SimParamGiven(SimParamId),
    /// A variable of the module.
    Var(VarId),
    /// An access function applied to a branch (Accellera Verilog-AMS LRM,
    /// 5.5.1).
    Probe(Probe),
    /// A unary operator and its operand, of the type the operator takes.
    Unary {
        /// The operator.
        op: UnaryOp,
        /// What it is applied to.
        operand: Box<Expr>,
    },
    /// A binary operator and its two operands, both of one type.
    Binary {
        /// The operator.
        op: BinaryOp,
        /// The operand on the left.
        lhs: Box<Expr>,
        /// The operand on the right.
        rhs: Box<Expr>,
    },
    /// `condition ? then : otherwise`, both alternatives of one type.
    Conditional {
        /// What chooses between the two.
        condition: Box<Expr>,
        /// The value when the condition holds.
        then: Box<Expr>,
        /// The value when it does not.
        otherwise: Box<Expr>,
    },
    /// A call of an intrinsic function (Accellera Verilog-AMS LRM, 4.3,
    /// 4.5, clause 9), with its arguments typed, or of an analog
    /// user-defined function of the module (4.7.3) between its typing and
    /// its inlining.
    Call {
        /// The function.
        function: Function,
        /// The arguments, in order.
        args: Vec<Expr>,
    },
    /// `$limit(access, "name", args)` (Accellera Verilog-AMS LRM, 9.17.3):
    /// the value of an access function, limited from iteration to iteration
    /// by a built-in function of the simulator.
    Limit(Limit),
    /// A nature given where a tolerance is taken, as the last argument of
    /// `ddt` and `idt` (Accellera Verilog-AMS LRM, 4.5.3, 4.5.4).
    Nature(NatureId),
    /// A conversion the stage inserted: an integer where a real is taken,
    /// or a real rounded to the nearest integer where an integer is taken.
    Convert {
        /// The type converted to, the type of the whole expression.
        to: Type,
        /// What is converted.
        operand: Box<Expr>,
    },
    /// The expression the stage could not type. Its error is reported, and
    /// nothing further is reported of it.
    Invalid,
}

/// An access function applied to a branch, on the left of a contribution or
/// in an expression (Accellera Verilog-AMS LRM, 5.4.1, 5.5.1, 5.6.1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Probe {
    /// The branch accessed.
    pub branch: BranchId,
    /// The nature accessed.
    pub nature: NatureId,
    /// Whether the potential or the flow of the branch is accessed.
    pub side: Side,
    /// Which way round the branch is written here.
    pub orientation: Orientation,
    /// From the access function to the closing parenthesis.
    pub span: Span,
}

/// Which way round an access names a branch, in relation to the terminals
/// the branch is declared with, or is first accessed as.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Orientation {
    /// From the terminal the branch starts from to the one it ends at.
    Forward,
    /// From the terminal the branch ends at to the one it starts from.
    Reverse,
}

/// A statement of the HIR, with the span of the source it is written in.
#[derive(Clone, Debug, PartialEq)]
pub struct Stmt {
    /// What the statement is.
    pub kind: StmtKind,
    /// Where the statement is written.
    pub span: Span,
}

/// What a [`Stmt`] is: the statements of the analog block (Accellera
/// Verilog-AMS LRM, A.6.4).
#[derive(Clone, Debug, PartialEq)]
pub enum StmtKind {
    /// The null statement `;` (A.6.4).
    Null,
    /// A sequential block (5.3.1), with its statements.
    Block(Vec<Stmt>),
    /// The equation of an integral in a message argument and the steps that
    /// supply it. It runs on the enclosing analog path between reports.
    MessageIntegral(Vec<Stmt>),
    /// An assignment to a variable (5.7), with the value converted to the
    /// type of the variable.
    Assignment {
        /// The variable assigned to.
        target: VarId,
        /// The value assigned to it.
        value: Expr,
    },
    /// A contribution to a branch (5.6.1), with its value converted to a
    /// real and the noise sources it adds in a noise analysis (4.6.4).
    Contribution {
        /// The branch signal contributed to.
        target: Probe,
        /// What is added to the signal in every analysis, converted to a
        /// real; `None` when the contribution holds noise sources alone.
        value: Option<Expr>,
        /// The noise sources the contribution adds to the flow of the
        /// branch in a noise analysis, in the order they are written.
        noise: Vec<NoiseSource>,
    },
    /// A conditional statement (5.8.1).
    If {
        /// The `if` first, then each `else if`.
        arms: Vec<IfArm>,
        /// The statement after `else`, when there is one.
        otherwise: Option<Box<Stmt>>,
    },
    /// A case statement (5.8.3), every label converted to the type of the
    /// expression it is compared with.
    Case {
        /// The keyword that opens it.
        kind: CaseKind,
        /// The expression the labels are compared with.
        selector: Expr,
        /// The items, in the order they are written.
        items: Vec<CaseItem>,
    },
    /// A looping statement (5.9, A.6.8): the statement of each iteration
    /// runs the number of times the loop says.
    Loop(LoopStmt),
    /// A system task that reports or ends the simulation (Accellera
    /// Verilog-AMS LRM, 9.4, 9.7) or tells the simulator of a discontinuity:
    /// a display task, a severity task, `$finish`, `$stop` or
    /// `$discontinuity`.
    Task(Task),
    /// A statement under `@(initial_step)` (Accellera Verilog-AMS LRM,
    /// 5.10.2). It holds no contribution, access function or analog
    /// operator; the lowering computes what it assigns when an instance is
    /// set up.
    InitialStep(Box<Stmt>),
    /// `$bound_step(expr)`: the largest time step the simulator may take
    /// from where the statement stands, in seconds (Accellera Verilog-AMS
    /// LRM, clause 9), with its value converted to a real.
    BoundStep {
        /// Inlined calls evaluated with the bound.
        argument_steps: ArgumentSteps,
        /// The maximum time step in seconds.
        value: Expr,
    },
    /// A statement the stage left out: one the parser could not read, one
    /// the parser or this stage does not support yet, or one reported by
    /// this stage. Its error is reported, if there was one to report.
    Invalid,
}

/// A looping statement of the HIR (Accellera Verilog-AMS LRM, 5.9, A.6.8):
/// `repeat (n) s` runs `s` `n` times; `while (c) s` runs `s` again while
/// `c` is not zero; `for (i = a; c; i = b) s` runs its first assignment
/// once, then `s` and its last assignment again while `c` is not zero.
#[derive(Clone, Debug, PartialEq)]
pub struct LoopStmt {
    /// The keyword that opens the loop.
    pub kind: LoopKind,
    /// The assignment a `for` loop starts from (5.9.2), when there is one:
    /// an assignment statement, or one the stage left out.
    pub initial: Option<Box<Stmt>>,
    /// Inlined calls to execute immediately before evaluating the count or condition.
    pub condition_steps: Vec<Stmt>,
    /// How many times a `repeat` loop runs its statement, or whether a
    /// `while` or `for` loop runs it again.
    pub condition: Expr,
    /// The assignment a `for` loop ends each iteration with (5.9.2), when
    /// there is one.
    pub step: Option<Box<Stmt>>,
    /// The statement of each iteration.
    pub body: Box<Stmt>,
}

/// The statements needed to evaluate a task's arguments and the extent of
/// the caller's variable scope before their calls were inlined.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ArgumentSteps {
    /// Calls and captures in evaluation order.
    pub statements: Vec<Stmt>,
    /// Variables below this index belong to the caller. Temporaries created
    /// for the arguments are visible only while evaluating this task.
    pub caller_variables: usize,
}

/// A system task of the analog block that reports a message, ends the
/// simulation or tells the simulator of a discontinuity (Accellera
/// Verilog-AMS LRM, 9.4, 9.7, clause 9).
#[derive(Clone, Debug, PartialEq)]
pub struct Task {
    /// Inlined calls evaluated in this task's execution phase.
    pub argument_steps: ArgumentSteps,
    /// Which task it is.
    pub kind: TaskKind,
    /// The optional diagnostic level of `$finish`, `$stop` or `$fatal`. Its
    /// expression can call a function even though OSDI has no level argument.
    pub finish_number: Option<Box<Expr>>,
    /// What it reports, in order: literal text, and the arguments it
    /// displays with the format each is given.
    pub parts: Vec<Part>,
    /// Whether a newline ends the message: `$write` alone adds none (9.4.1).
    pub newline: bool,
    /// From the name of the task to the semicolon.
    pub span: Span,
}

impl Task {
    /// Numeric arguments in evaluation order, including the finish number.
    pub fn arguments(&self) -> impl Iterator<Item = &Expr> {
        self.finish_number
            .as_deref()
            .into_iter()
            .chain(self.parts.iter().filter_map(|part| match part {
                Part::Text(_) | Part::ModuleName => None,
                Part::Argument { value, .. } => Some(value),
            }))
    }

    fn arguments_mut(&mut self) -> impl Iterator<Item = &mut Expr> {
        self.finish_number
            .as_deref_mut()
            .into_iter()
            .chain(self.parts.iter_mut().filter_map(|part| match part {
                Part::Text(_) | Part::ModuleName => None,
                Part::Argument { value, .. } => Some(value),
            }))
    }
}

/// The system tasks of the analog block that report or end the simulation
/// (Accellera Verilog-AMS LRM, 9.4, 9.7) or tell it of a discontinuity
/// (clause 9).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TaskKind {
    /// `$strobe`: displays when the simulator has converged (9.4.1).
    Strobe,
    /// `$display`: what `$strobe` displays (9.4.1).
    Display,
    /// `$write`: what `$strobe` displays, with no newline (9.4.1).
    Write,
    /// `$info`: a message that carries no severity (9.7.3).
    Info,
    /// `$warning`: a run-time warning (9.7.3).
    Warning,
    /// `$error`: a run-time error (9.7.3).
    Error,
    /// `$fatal`: terminates the simulation (9.7.3).
    Fatal,
    /// `$finish`: exits the simulation (9.7.1).
    Finish,
    /// `$stop`: suspends the simulation (9.7.2).
    Stop,
    /// `$discontinuity`: the model may be discontinuous where the task
    /// stands (Accellera Verilog-AMS LRM, clause 9).
    Discontinuity,
}

impl TaskKind {
    /// The task a system name writes, `None` for one this stage does not
    /// lower.
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "$strobe" => Self::Strobe,
            "$display" => Self::Display,
            "$write" => Self::Write,
            "$info" => Self::Info,
            "$warning" => Self::Warning,
            "$error" => Self::Error,
            "$fatal" => Self::Fatal,
            "$finish" => Self::Finish,
            "$stop" => Self::Stop,
            "$discontinuity" => Self::Discontinuity,
            _ => return None,
        })
    }

    /// The system name the task is written with.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Strobe => "$strobe",
            Self::Display => "$display",
            Self::Write => "$write",
            Self::Info => "$info",
            Self::Warning => "$warning",
            Self::Error => "$error",
            Self::Fatal => "$fatal",
            Self::Finish => "$finish",
            Self::Stop => "$stop",
            Self::Discontinuity => "$discontinuity",
        }
    }

    /// Whether the task ends the simulation rather than reporting alone.
    pub fn ends(self) -> bool {
        matches!(self, Self::Fatal | Self::Finish | Self::Stop)
    }
}

/// One piece of what a task reports (Accellera Verilog-AMS LRM, 9.4.1).
#[derive(Clone, Debug, PartialEq)]
pub enum Part {
    /// Literal text, with its escape sequences resolved (9.4.2).
    Text(String),
    /// The name of the module, which `%m` prints (9.4.3). It is a part of
    /// its own so that the name is not copied for each conversion.
    ModuleName,
    /// An expression argument, and the format it is displayed with (9.4.3).
    Argument { value: Expr, format: Format },
}

/// How an argument of a task is displayed (Accellera Verilog-AMS LRM, 9.4.3,
/// Tables 9-22 and 9-23).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Format {
    /// No format specification stands before the argument: an integer in
    /// decimal, a real as `%g` displays it.
    Default,
    /// An integer format: the conversion of C the specification maps to,
    /// with its flags, width and precision, as `%lld` or `%5llx`.
    Integer(String),
    /// A real format: the specification as C writes it, as `%g` or `%10.3f`.
    Real(String),
}

/// One `if` or `else if` of a conditional statement.
#[derive(Clone, Debug, PartialEq)]
pub struct IfArm {
    /// The condition.
    pub condition: Expr,
    /// The statement that runs when the condition holds.
    pub statement: Stmt,
}

/// One item of a case statement (Accellera Verilog-AMS LRM, A.6.7).
#[derive(Clone, Debug, PartialEq)]
pub enum CaseItem {
    /// `expr { , expr } : statement`.
    Labels {
        /// The expressions, in the order they are written.
        labels: Vec<Expr>,
        /// The statement.
        statement: Stmt,
    },
    /// `default [ : ] statement`.
    Default(Stmt),
}

/// An intrinsic function of the analog language.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Function {
    /// A mathematical function (Accellera Verilog-AMS LRM, 4.3).
    Math(MathFunction),
    /// An analog operator (Accellera Verilog-AMS LRM, 4.5).
    Operator(AnalogOperator),
    /// `$vt`: the thermal voltage, at the temperature of the circuit or at
    /// the one given (Accellera Verilog-AMS LRM, clause 9).
    Vt,
    /// `$temperature`: the ambient temperature (Accellera Verilog-AMS LRM,
    /// 9.15).
    Temperature,
    /// Simulation time in seconds (OSDI v0.3 §5.10.2).
    Abstime,
    /// `$param_given(p)`: whether `p` was given a value from outside the
    /// module (Accellera Verilog-AMS LRM, clause 9).
    ParamGiven(ParamId),
    /// A call of the analog user-defined function of the module
    /// (Accellera Verilog-AMS LRM, 4.7.3), between the typing of the call
    /// and its inlining: the stage inlines every call into the analog
    /// block that stands in it, so the HIR it hands on holds none.
    User(FunctionId),
    /// `$port_connected(p)`: whether the simulator connected the port `p`
    /// of this instance (Accellera Verilog-AMS LRM, clause 9).
    PortConnected(NodeId),
    /// `$mfactor`: the number of identical devices the instance stands for
    /// (Accellera Verilog-AMS LRM, 6.3.6, 9.18).
    Mfactor,
    /// `$simparam("name" [, default])`: a real simulation parameter of the
    /// simulator (Accellera Verilog-AMS LRM, 9.15).
    SimParam(SimParamId),
    /// Interpolate the table at the given lookup coordinates (VAMS-2023 §9.21).
    TableModel(TableId),
}

impl Function {
    /// The keyword or the system name the function is written with.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Math(function) => function.as_str(),
            Self::Operator(operator) => operator.as_str(),
            Self::Vt => "$vt",
            Self::Temperature => "$temperature",
            Self::Abstime => "$abstime",
            Self::ParamGiven(_) => "$param_given",
            Self::User(_) => "an analog function",
            Self::PortConnected(_) => "$port_connected",
            Self::Mfactor => "$mfactor",
            Self::SimParam(_) => "$simparam",
            Self::TableModel(_) => "$table_model",
        }
    }

    /// The fewest arguments the function takes, and the most when the count
    /// is bounded.
    fn arity(self) -> (usize, Option<usize>) {
        match self {
            Self::Math(function) => function.arity(),
            Self::Operator(operator) => operator.arity(),
            Self::Vt => (0, Some(1)),
            Self::Temperature | Self::Abstime => (0, Some(0)),
            Self::ParamGiven(_) => (1, Some(1)),
            Self::User(_) => (0, None),
            Self::PortConnected(_) => (1, Some(1)),
            Self::Mfactor => (0, Some(0)),
            Self::SimParam(_) => (1, Some(2)),
            Self::TableModel(_) => (1, Some(2)),
        }
    }
}

/// A mathematical function (Accellera Verilog-AMS LRM, 4.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MathFunction {
    /// `ln`
    Ln,
    /// `ln1p`
    Ln1p,
    /// `log`
    Log,
    /// `exp`
    Exp,
    /// `expm1`
    Expm1,
    /// `sqrt`
    Sqrt,
    /// `abs`
    Abs,
    /// `floor`
    Floor,
    /// `ceil`
    Ceil,
    /// `min`
    Min,
    /// `max`
    Max,
    /// `pow`
    Pow,
    /// `sin`
    Sin,
    /// `cos`
    Cos,
    /// `tan`
    Tan,
    /// `asin`
    Asin,
    /// `acos`
    Acos,
    /// `atan`
    Atan,
    /// `atan2`
    Atan2,
    /// `hypot`
    Hypot,
    /// `sinh`
    Sinh,
    /// `cosh`
    Cosh,
    /// `tanh`
    Tanh,
    /// `asinh`
    Asinh,
    /// `acosh`
    Acosh,
    /// `atanh`
    Atanh,
}

impl MathFunction {
    fn from_keyword(keyword: Keyword) -> Option<Self> {
        use Keyword::*;
        Some(match keyword {
            Ln => Self::Ln,
            Ln1p => Self::Ln1p,
            Log => Self::Log,
            Exp => Self::Exp,
            Expm1 => Self::Expm1,
            Sqrt => Self::Sqrt,
            Abs => Self::Abs,
            Floor => Self::Floor,
            Ceil => Self::Ceil,
            Min => Self::Min,
            Max => Self::Max,
            Pow => Self::Pow,
            Sin => Self::Sin,
            Cos => Self::Cos,
            Tan => Self::Tan,
            Asin => Self::Asin,
            Acos => Self::Acos,
            Atan => Self::Atan,
            Atan2 => Self::Atan2,
            Hypot => Self::Hypot,
            Sinh => Self::Sinh,
            Cosh => Self::Cosh,
            Tanh => Self::Tanh,
            Asinh => Self::Asinh,
            Acosh => Self::Acosh,
            Atanh => Self::Atanh,
            _ => return None,
        })
    }

    /// The mathematical function a system name writes (Accellera Verilog-AMS
    /// LRM, 4.3): `$log10` for `log`, which takes the decimal logarithm,
    /// and `$` before the keyword of every other one; `None` for any other
    /// name.
    fn from_system_name(name: &str) -> Option<Self> {
        match name {
            "$log10" => Some(Self::Log),
            // Table 4-14 pairs `log` with `$log10` alone.
            "$log" => None,
            _ => Keyword::lookup(name.strip_prefix('$')?).and_then(Self::from_keyword),
        }
    }

    /// The keyword the function is written with.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ln => "ln",
            Self::Ln1p => "ln1p",
            Self::Log => "log",
            Self::Exp => "exp",
            Self::Expm1 => "expm1",
            Self::Sqrt => "sqrt",
            Self::Abs => "abs",
            Self::Floor => "floor",
            Self::Ceil => "ceil",
            Self::Min => "min",
            Self::Max => "max",
            Self::Pow => "pow",
            Self::Sin => "sin",
            Self::Cos => "cos",
            Self::Tan => "tan",
            Self::Asin => "asin",
            Self::Acos => "acos",
            Self::Atan => "atan",
            Self::Atan2 => "atan2",
            Self::Hypot => "hypot",
            Self::Sinh => "sinh",
            Self::Cosh => "cosh",
            Self::Tanh => "tanh",
            Self::Asinh => "asinh",
            Self::Acosh => "acosh",
            Self::Atanh => "atanh",
        }
    }

    fn arity(self) -> (usize, Option<usize>) {
        let count = usize::from(matches!(
            self,
            Self::Min | Self::Max | Self::Pow | Self::Atan2 | Self::Hypot
        )) + 1;
        (count, Some(count))
    }

    /// Whether the function is defined at `x`, and at `y` for one of two
    /// arguments (Accellera Verilog-AMS LRM, Tables 4-14 and 4-15).
    fn in_domain(self, x: f64, y: f64) -> bool {
        match self {
            Self::Ln | Self::Log => x > 0.0,
            Self::Ln1p => x > -1.0,
            Self::Sqrt => x >= 0.0,
            Self::Asin | Self::Acos => x.abs() <= 1.0,
            Self::Acosh => x >= 1.0,
            Self::Atanh => x.abs() < 1.0,
            Self::Pow => x > 0.0 || (x == 0.0 && y > 0.0) || (x < 0.0 && y.fract() == 0.0),
            _ => true,
        }
    }

    /// Evaluates the function with NaN for each missing operand.
    pub(crate) fn apply(self, args: &[f64]) -> f64 {
        let x = args.first().copied().unwrap_or(f64::NAN);
        let y = args.get(1).copied().unwrap_or(f64::NAN);
        match self {
            Self::Ln => x.ln(),
            Self::Ln1p => x.ln_1p(),
            Self::Log => x.log10(),
            Self::Exp => x.exp(),
            Self::Expm1 => x.exp_m1(),
            Self::Sqrt => x.sqrt(),
            Self::Abs => x.abs(),
            Self::Floor => x.floor(),
            Self::Ceil => x.ceil(),
            Self::Min => x.min(y),
            Self::Max => x.max(y),
            Self::Pow => x.powf(y),
            Self::Sin => x.sin(),
            Self::Cos => x.cos(),
            Self::Tan => x.tan(),
            Self::Asin => x.asin(),
            Self::Acos => x.acos(),
            Self::Atan => x.atan(),
            Self::Atan2 => x.atan2(y),
            Self::Hypot => x.hypot(y),
            Self::Sinh => x.sinh(),
            Self::Cosh => x.cosh(),
            Self::Tanh => x.tanh(),
            Self::Asinh => x.asinh(),
            Self::Acosh => x.acosh(),
            Self::Atanh => x.atanh(),
        }
    }
}

/// An analog operator the stage types (Accellera Verilog-AMS LRM, 4.5).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AnalogOperator {
    /// `ddt`: the time derivative of its operand (4.5).
    Ddt,
    /// `ddx`: the derivative of its first operand with respect to the
    /// branch access that is its second (4.5).
    Ddx,
    /// `idt`: the time integral of its operand (4.5).
    Idt,
    /// `absdelay`: its operand delayed in time (4.5).
    AbsDelay,
    /// `transition`: its operand delayed and given finite rise and fall
    /// times (4.5).
    Transition,
    /// `slew`: its operand with its slope bounded (4.5).
    Slew,
    /// `last_crossing`: the time its operand last crossed zero (4.5).
    LastCrossing,
    /// `limexp`: the exponential, limited so that it stays finite at a
    /// large argument (4.5.13).
    Limexp,
}

impl AnalogOperator {
    fn from_keyword(keyword: Keyword) -> Option<Self> {
        use Keyword::*;
        Some(match keyword {
            Ddt => Self::Ddt,
            Ddx => Self::Ddx,
            Idt => Self::Idt,
            AbsDelay => Self::AbsDelay,
            Transition => Self::Transition,
            Slew => Self::Slew,
            LastCrossing => Self::LastCrossing,
            Limexp => Self::Limexp,
            _ => return None,
        })
    }

    /// The keyword the operator is written with.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ddt => "ddt",
            Self::Ddx => "ddx",
            Self::Idt => "idt",
            Self::AbsDelay => "absdelay",
            Self::Transition => "transition",
            Self::Slew => "slew",
            Self::LastCrossing => "last_crossing",
            Self::Limexp => "limexp",
        }
    }

    fn arity(self) -> (usize, Option<usize>) {
        match self {
            Self::Limexp => (1, Some(1)),
            Self::Ddt | Self::LastCrossing => (1, Some(2)),
            Self::Ddx => (2, Some(2)),
            Self::Idt => (1, Some(4)),
            Self::AbsDelay => (2, Some(3)),
            Self::Transition => (1, Some(5)),
            Self::Slew => (1, Some(3)),
        }
    }
}

/// A noise function: a source whose power is added to the flow of a branch
/// in a noise analysis alone (Accellera Verilog-AMS LRM, 4.6.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NoiseFunction {
    /// `white_noise`: a power spectral density that does not depend on
    /// frequency (4.6.4.1).
    White,
    /// `flicker_noise`: the power given at 1 Hz, varying in proportion to
    /// `1/f^exp` (4.6.4.2).
    Flicker,
    /// `noise_table`: the power interpolated linearly in the frequency
    /// between the points of a table (4.6.4.3).
    Table,
    /// `noise_table_log`: the power interpolated linearly in the base-10
    /// logarithms of the power and of the frequency between the points of
    /// a table (4.6.4.4).
    TableLog,
}

impl NoiseFunction {
    fn from_keyword(keyword: Keyword) -> Option<Self> {
        match keyword {
            Keyword::WhiteNoise => Some(Self::White),
            Keyword::FlickerNoise => Some(Self::Flicker),
            Keyword::NoiseTable => Some(Self::Table),
            Keyword::NoiseTableLog => Some(Self::TableLog),
            _ => None,
        }
    }

    /// The keyword the function is written with.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::White => "white_noise",
            Self::Flicker => "flicker_noise",
            Self::Table => "noise_table",
            Self::TableLog => "noise_table_log",
        }
    }

    /// The fewest arguments the function takes, and the most: the name of
    /// the source is the last and may be left out.
    fn arity(self) -> (usize, usize) {
        match self {
            Self::White => (1, 2),
            Self::Flicker => (2, 3),
            Self::Table | Self::TableLog => (1, 2),
        }
    }

    /// Whether the function reads its power from a table.
    pub fn is_table(self) -> bool {
        matches!(self, Self::Table | Self::TableLog)
    }
}

/// One point of a noise table (Accellera Verilog-AMS LRM, 4.6.4.3): the
/// power at a frequency.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NoisePoint {
    /// The frequency, in hertz.
    pub frequency: f64,
    /// The power spectral density at the frequency.
    pub power: f64,
}

/// A noise source a contribution adds to the flow of its branch (Accellera
/// Verilog-AMS LRM, 4.6.4): one call of a noise function, with the factor
/// the source is multiplied by.
#[derive(Clone, Debug, PartialEq)]
pub struct NoiseSource {
    /// The noise function.
    pub function: NoiseFunction,
    /// The name given to the source, a label for the simulator's noise
    /// summary (4.6.4.1), when one was given.
    pub name: Option<String>,
    /// The power: the power spectral density of a white source, and the one
    /// at 1 Hz of a flicker source. `None` for a source whose power a table
    /// gives.
    pub power: Option<Expr>,
    /// The exponent `exp` a flicker source varies in proportion to
    /// `1/f^exp` with (4.6.4.2).
    pub exponent: Option<Expr>,
    /// The table of a `noise_table` or `noise_table_log` source
    /// (4.6.4.3, 4.6.4.4), its points sorted by frequency; empty for any
    /// other source.
    pub table: Vec<NoisePoint>,
    /// The factor the source is multiplied by, converted to a real, when
    /// one is written: the density of the source is its power times the
    /// square of the factor.
    pub factor: Option<Expr>,
    /// From the name of the function to the closing parenthesis.
    pub span: Span,
}

/// A `$limit` call (Accellera Verilog-AMS LRM, 9.17.3): the simulator limits
/// the change of an access function's value from one iteration to the next
/// with a built-in function of its own.
#[derive(Clone, Debug, PartialEq)]
pub struct Limit {
    /// Call identity after preprocessing and function expansion. Separate
    /// calls can share the diagnostic span of one macro invocation.
    pub site: usize,
    /// The built-in limiting function of the simulator the string names.
    pub function: LimitFunction,
    /// The access function whose value is limited, in the orientation it is
    /// written in.
    pub probe: Probe,
    /// The arguments the limiting function takes after its name, converted to
    /// reals: the step size `vte` and the critical voltage `vcrit` for
    /// `pnjlim`, the threshold voltage for `fetlim`.
    pub args: Vec<Expr>,
    /// From the name of the function to the closing parenthesis.
    pub span: Span,
}

/// A built-in limiting function of the simulator that `$limit` names
/// (Accellera Verilog-AMS LRM, 9.17.3), by its string.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LimitFunction {
    /// `"pnjlim"`: limiting the argument of an exponential, as the junction
    /// of a diode; it takes a step size and a critical voltage.
    Pnjlim,
    /// `"fetlim"`: limiting the potential across the oxide of a MOS
    /// transistor; it takes a threshold voltage.
    Fetlim,
}

impl LimitFunction {
    /// The string that names the function in `$limit`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pnjlim => "pnjlim",
            Self::Fetlim => "fetlim",
        }
    }

    /// How many arguments the function takes after its name, and what the
    /// language calls them.
    pub fn arity(self) -> (usize, &'static str) {
        match self {
            Self::Pnjlim => (2, "the step size vte and the critical voltage vcrit"),
            Self::Fetlim => (1, "the threshold voltage"),
        }
    }
}

/// What type an argument of an intrinsic function takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Argument {
    /// A real, an integer converted.
    Real,
    /// An integer alone.
    Integer,
    /// An access function applied to a branch.
    Probe,
}

impl Function {
    /// What the argument at `index` takes.
    fn argument(self, index: usize) -> Argument {
        match self {
            Self::Operator(AnalogOperator::Ddx) if index == 1 => Argument::Probe,
            Self::Operator(AnalogOperator::LastCrossing) if index == 1 => Argument::Integer,
            _ => Argument::Real,
        }
    }
}

/// Settings of a semantic pass.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    /// The greatest number of diagnostics one pass records.
    pub max_diagnostics: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            max_diagnostics: 100,
        }
    }
}

/// What one semantic pass found.
#[derive(Debug)]
pub struct Analyzed {
    natures: Vec<Nature>,
    disciplines: Vec<Discipline>,
    modules: Vec<Module>,
    diags: Diagnostics,
}

impl Analyzed {
    /// The natures, in the order they are written, as far as the stage
    /// could resolve them.
    pub fn natures(&self) -> &[Nature] {
        &self.natures
    }

    /// The disciplines, in the order they are written.
    pub fn disciplines(&self) -> &[Discipline] {
        &self.disciplines
    }

    /// The modules, in the order they are written, each as complete as the
    /// stage could lower it.
    pub fn modules(&self) -> &[Module] {
        &self.modules
    }

    /// The nature `name` declares.
    pub fn nature(&self, name: &str) -> Option<NatureId> {
        find_nature(&self.natures, name)
    }

    /// The discipline `name` declares.
    pub fn discipline(&self, name: &str) -> Option<DisciplineId> {
        find_discipline(&self.disciplines, name)
    }

    /// The units of a nature: those of the base nature it is derived from
    /// (3.6.1.2), when that one declares them.
    pub(crate) fn nature_units(&self, mut id: NatureId) -> Option<&str> {
        while let Some(parent) = self.natures[id.0].parent {
            id = match parent {
                NatureParent::Nature(parent) => parent,
                NatureParent::Discipline { discipline, side } => {
                    let discipline = &self.disciplines[discipline.0];
                    match side {
                        Side::Potential => discipline.potential?,
                        Side::Flow => discipline.flow?,
                    }
                }
            };
        }
        self.natures[id.0].attributes.iter().find_map(|attribute| {
            match (attribute.name.name.as_str(), &attribute.value.kind) {
                ("units", ast::ExprKind::Str(units)) => Some(units.as_str()),
                _ => None,
            }
        })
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

/// The first of `natures` declared as `name`.
fn find_nature(natures: &[Nature], name: &str) -> Option<NatureId> {
    natures
        .iter()
        .position(|nature| nature.name.name == name)
        .map(NatureId)
}

/// The first of `disciplines` declared as `name`.
fn find_discipline(disciplines: &[Discipline], name: &str) -> Option<DisciplineId> {
    disciplines
        .iter()
        .position(|discipline| discipline.name.name == name)
        .map(DisciplineId)
}

impl Index<NatureId> for Analyzed {
    type Output = Nature;

    fn index(&self, id: NatureId) -> &Nature {
        &self.natures[id.0]
    }
}

impl Index<DisciplineId> for Analyzed {
    type Output = Discipline;

    fn index(&self, id: DisciplineId) -> &Discipline {
        &self.disciplines[id.0]
    }
}

impl Module {
    /// The module with no name and nothing in it, which stands in for the
    /// module a pass is not working on.
    fn vacant() -> Self {
        Self {
            name: Ident {
                name: String::new(),
                span: Span::new(BytePos(0), BytePos(0)),
            },
            span: Span::new(BytePos(0), BytePos(0)),
            nodes: Vec::new(),
            branches: Vec::new(),
            params: Vec::new(),
            vars: Vec::new(),
            functions: Vec::new(),
            analog: Vec::new(),
            sim_params: Vec::new(),
            tables: Vec::new(),
        }
    }

    /// The simulation parameter `$simparam` asks for by `name`.
    pub fn sim_param(&self, name: &str) -> Option<SimParamId> {
        self.sim_params
            .iter()
            .position(|param| param.param == name)
            .map(SimParamId)
    }

    /// The terminal `name` declares.
    pub fn node(&self, name: &str) -> Option<NodeId> {
        self.nodes
            .iter()
            .position(|node| node.name.name == name)
            .map(NodeId)
    }

    /// The analog user-defined function `name` declares, the first of that
    /// name in the module.
    pub fn function(&self, name: &str) -> Option<FunctionId> {
        self.functions
            .iter()
            .position(|function| function.name.name == name)
            .map(FunctionId)
    }

    /// The named branch `name` declares.
    pub fn branch(&self, name: &str) -> Option<BranchId> {
        self.branches
            .iter()
            .position(|branch| {
                branch
                    .name
                    .iter()
                    .chain(&branch.aliases)
                    .any(|n| n.name == name)
            })
            .map(BranchId)
    }

    /// The parameter `name` declares, the first of that name in the module.
    pub fn param(&self, name: &str) -> Option<ParamId> {
        self.params
            .iter()
            .position(|param| param.name.name == name)
            .map(ParamId)
    }

    /// The variable `name` declares, the first of that name in the module.
    pub fn var(&self, name: &str) -> Option<VarId> {
        self.vars
            .iter()
            .position(|var| var.name.name == name)
            .map(VarId)
    }

    /// The `analog` blocks of the module, `analog initial` ones apart, in
    /// the order they are written: they act as one block (Accellera
    /// Verilog-AMS LRM, 6.2).
    pub fn analog(&self) -> impl Iterator<Item = &Analog> + '_ {
        self.analog.iter().filter(|block| !block.initial)
    }

    /// The `analog initial` blocks of the module, in the order they are
    /// written: they act as one block (Accellera Verilog-AMS LRM, 5.2.1).
    pub fn analog_initial(&self) -> impl Iterator<Item = &Analog> + '_ {
        self.analog.iter().filter(|block| block.initial)
    }
}

impl Index<NodeId> for Module {
    type Output = Node;

    fn index(&self, id: NodeId) -> &Node {
        &self.nodes[id.0]
    }
}

impl Index<BranchId> for Module {
    type Output = Branch;

    fn index(&self, id: BranchId) -> &Branch {
        &self.branches[id.0]
    }
}

impl Index<ParamId> for Module {
    type Output = Param;

    fn index(&self, id: ParamId) -> &Param {
        &self.params[id.0]
    }
}

impl Index<VarId> for Module {
    type Output = Var;

    fn index(&self, id: VarId) -> &Var {
        &self.vars[id.0]
    }
}

impl Index<FunctionId> for Module {
    type Output = AnalogFunction;

    fn index(&self, id: FunctionId) -> &AnalogFunction {
        &self.functions[id.0]
    }
}

/// Resolves and types the declarations of a parse, and lowers its modules
/// to the HIR. `items` are what [`syntax::parse`] read; the parse's own
/// diagnostics are not repeated, except for a construct the parser reported
/// as unsupported, which this stage reports again where it stands.
///
/// [`syntax::parse`]: crate::syntax::parse
pub fn analyze(items: &[ast::Item], options: &Options) -> Analyzed {
    let mut analyzer = Analyzer {
        diags: Diagnostics::with_limit(options.max_diagnostics),
        natures: Vec::new(),
        nature_parents: Vec::new(),
        nature_states: Vec::new(),
        disciplines: Vec::new(),
        domain_declarations: Vec::new(),
        access: Vec::new(),
        modules: Vec::new(),
        module: Module::vacant(),
        bindings: vec![HashMap::new()],
        in_initial: false,
        in_event: false,
        in_declaration: false,
        in_parameter_expr: false,
        conditional: false,
        in_analog: false,
        in_function: None,
        loops: 0,
        signatures: Vec::new(),
        module_names: HashMap::new(),
        aliases: HashMap::new(),
        usage: HashMap::new(),
        without_discipline: Vec::new(),
    };
    for item in items {
        match item {
            ast::Item::Nature(decl) => analyzer.declare_nature(decl),
            ast::Item::Discipline(decl) => analyzer.declare_discipline(decl),
            ast::Item::Module(_) => {}
        }
    }
    for index in 0..analyzer.disciplines.len() {
        analyzer.resolve_discipline(DisciplineId(index));
    }
    // Resolve every parent first: an integral or derivative override can
    // name a later declaration whose base nature must already be known.
    let mut parent_first = Vec::new();
    for index in 0..analyzer.natures.len() {
        analyzer.resolve_nature(NatureId(index), &mut parent_first);
    }
    for id in parent_first {
        analyzer.resolve_nature_attributes(id);
    }
    for index in 0..analyzer.disciplines.len() {
        analyzer.check_discipline(DisciplineId(index));
    }
    analyzer.collect_access_functions();
    for item in items {
        if let ast::Item::Module(decl) = item {
            analyzer.module(decl);
        }
    }
    let Analyzer {
        natures,
        disciplines,
        modules,
        diags,
        ..
    } = analyzer;
    Analyzed {
        natures,
        disciplines,
        modules,
        diags,
    }
}

/// Whether the parent and the attributes of a nature are resolved yet.
#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    /// Not yet visited.
    Pending,
    /// On the chain of parents being followed.
    Active,
    /// Resolved.
    Done,
}

/// Names reserved across a module when collecting terminal declarations.
#[derive(Clone, Copy)]
enum ModuleName {
    Terminal(NodeId),
    Other,
}

/// What a name declares in a scope: the module's, or a block's.
#[derive(Clone, Copy)]
enum Binding {
    Node(NodeId),
    // An invalid declaration still reserves its name.
    Branch(Option<(BranchId, BranchPath)>),
    Var(VarId),
    Param(ParamId),
    Function(FunctionId),
}

/// An analog function as its declaration names it, before its body is
/// typed: what a call needs to be typed, whichever function is declared
/// first (4.7.3).
#[derive(Clone)]
struct Signature {
    name: Ident,
    returns: Type,
    span: Span,
    /// The arguments with their directions, in the order they are declared.
    arguments: Vec<(Direction, Ident)>,
    /// This function and its callees read no varying inputs apart from their arguments.
    static_with_static_args: bool,
    /// The body or one of its callees reads simulation time.
    reads_abstime: bool,
}

/// A circuit connection in its written orientation. An explicitly named
/// reference node contributes its discipline, even though its terminal
/// is the same as the implicit ground.
#[derive(Clone, Copy)]
struct BranchPath {
    from: Terminal,
    to: Terminal,
    kind: BranchKind,
    from_discipline: DisciplineId,
    to_discipline: Option<DisciplineId>,
}

/// Where a branch is probed, and whether anything contributes to it.
#[derive(Clone, Copy, Default)]
struct Usage {
    potential: Option<Span>,
    flow: Option<Span>,
    source: bool,
}

/// What the value of a contribution adds (Accellera Verilog-AMS LRM,
/// 4.6.4): the sum of its terms that hold no noise function, and the noise
/// sources its other terms are.
struct Added {
    value: Option<Expr>,
    noise: Vec<NoiseSource>,
}

/// One term of the value of a contribution.
enum Term<'a> {
    /// An expression that holds no noise function.
    Plain(&'a ast::Expr),
    /// A noise function, with the factors multiplying it.
    Noise(NoiseTerm<'a>),
    /// Reported already.
    Bad,
}

impl Expr {
    fn number(number: Number, span: Span) -> Self {
        Self {
            kind: ExprKind::Const(number),
            ty: number_type(number),
            span,
        }
    }

    fn zero(ty: Type, span: Span) -> Self {
        Self::number(
            match ty {
                Type::Integer => Number::Int(0),
                Type::Real => Number::Real(0.0),
            },
            span,
        )
    }

    fn variable(id: VarId, ty: Type, span: Span) -> Self {
        Self {
            kind: ExprKind::Var(id),
            ty,
            span,
        }
    }

    fn comparison(op: BinaryOp, lhs: Self, rhs: Self) -> Self {
        let span = lhs.span;
        Self {
            kind: ExprKind::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            },
            ty: Type::Integer,
            span,
        }
    }

    fn contains_call(&self, predicate: fn(Function) -> bool) -> bool {
        let mut found = false;
        InlineNode::Expression(self).visit_calls(|_, function, _, _| found |= predicate(function));
        found
    }

    fn has_analog_operator(&self) -> bool {
        self.contains_call(|function| matches!(function, Function::Operator(_)))
    }

    fn invalid(span: Span) -> Self {
        Self {
            kind: ExprKind::Invalid,
            ty: Type::Real,
            span,
        }
    }
}

struct Analyzer {
    diags: Diagnostics,
    natures: Vec<Nature>,
    nature_parents: Vec<Option<ast::NatureParent>>,
    nature_states: Vec<State>,
    disciplines: Vec<Discipline>,
    domain_declarations: Vec<usize>,
    /// For each access function name, the natures it belongs to.
    access: Vec<(String, Vec<NatureId>)>,
    modules: Vec<Module>,
    module: Module,
    /// The scopes inside one another, the module's first.
    bindings: Vec<HashMap<String, Binding>>,
    in_initial: bool,
    /// Whether the statements being typed stand under `@(initial_step)`.
    in_event: bool,
    /// Whether the expression being typed is the initial value of a variable
    /// declaration, which is in place before any `analog initial` block
    /// runs and shall read no variable.
    in_declaration: bool,
    /// Whether the expression being typed is a parameter default or range.
    in_parameter_expr: bool,
    /// Whether what is being lowered runs under a condition that is not
    /// constant.
    conditional: bool,
    /// Whether what is being lowered stands in an analog block.
    in_analog: bool,
    /// The analog user-defined function whose body is being lowered, when
    /// one is: it reads no variable, net or branch of the module (4.7.1),
    /// and its own name is the variable it returns through (4.7.2.1).
    in_function: Option<FunctionId>,
    /// How many loops what is being lowered stands in.
    loops: usize,
    /// The analog functions of the module, in the order they are declared,
    /// as long as their bodies are being typed.
    signatures: Vec<Signature>,
    /// Module identifiers exclude same-named global accessors even before
    /// the ordinary binding is visible (3.13.2).
    module_names: HashMap<String, ModuleName>,
    /// The `aliasparam` declarations of the module that clash with no other
    /// name, by the name each one gives.
    aliases: HashMap<String, ast::AliasDecl>,
    /// How each branch of the module is used.
    usage: HashMap<BranchId, Usage>,
    /// The terminals already reported to have no discipline, so that the
    /// end of the module does not report a port twice.
    without_discipline: Vec<NodeId>,
}

impl Analyzer {
    fn error(&mut self, kind: Kind, span: Span, message: impl Into<String>) {
        self.diags
            .push(Diagnostic::error(kind, Some(span), message.into()));
    }

    /// The discipline `name` declares, reported where it is not declared.
    fn known_discipline(&mut self, name: &Ident) -> Option<DisciplineId> {
        let discipline = find_discipline(&self.disciplines, &name.name);
        if discipline.is_none() {
            self.error(
                Kind::Undeclared,
                name.span,
                format!("the discipline `{}` is not declared", name.name),
            );
        }
        discipline
    }

    fn declare_nature(&mut self, decl: &ast::NatureDecl) {
        if decl.name.name.is_empty() {
            return;
        }
        if find_nature(&self.natures, &decl.name.name).is_some() {
            self.error(
                Kind::Redeclared,
                decl.name.span,
                format!("the nature `{}` is declared a second time", decl.name.name),
            );
            return;
        }
        self.natures.push(Nature {
            name: decl.name.clone(),
            span: decl.span,
            parent: None,
            access: None,
            abstol: None,
            ddt_nature: None,
            idt_nature: None,
            attributes: decl.attributes.clone(),
        });
        self.nature_parents.push(decl.parent.clone());
        self.nature_states.push(State::Pending);
    }

    fn declare_discipline(&mut self, decl: &ast::DisciplineDecl) {
        if decl.name.name.is_empty() {
            return;
        }
        if find_discipline(&self.disciplines, &decl.name.name).is_some() {
            self.error(
                Kind::Redeclared,
                decl.name.span,
                format!(
                    "the discipline `{}` is declared a second time",
                    decl.name.name
                ),
            );
            return;
        }
        self.disciplines.push(Discipline {
            name: decl.name.clone(),
            span: decl.span,
            potential: None,
            flow: None,
            domain: Domain::Continuous,
            items: decl.items.clone(),
        });
        self.domain_declarations.push(0);
    }

    /// Binds the natures a discipline names to its sides (Accellera
    /// Verilog-AMS LRM, 3.6.2.1) and reads its domain (3.6.2.2).
    fn resolve_discipline(&mut self, id: DisciplineId) {
        let name = self.disciplines[id.0].name.name.clone();
        let count = self.disciplines[id.0].items.len();
        for index in 0..count {
            match &self.disciplines[id.0].items[index] {
                ast::DisciplineItem::Binding { side, nature, span } => {
                    let (side, nature, span) = (*side, nature.clone(), *span);
                    let Some(bound) = self.known_nature(&nature) else {
                        continue;
                    };
                    let slot = match side {
                        Side::Potential => &mut self.disciplines[id.0].potential,
                        Side::Flow => &mut self.disciplines[id.0].flow,
                    };
                    if slot.replace(bound).is_some() {
                        self.error(
                            Kind::Redeclared,
                            span,
                            format!(
                                "the discipline `{}` binds a second nature to its {}",
                                name,
                                side_word(side)
                            ),
                        );
                    }
                }
                ast::DisciplineItem::Domain { value, span } => {
                    let (value, span) = (*value, *span);
                    self.disciplines[id.0].domain = value;
                    self.domain_declarations[id.0] += 1;
                    if self.domain_declarations[id.0] > 1 {
                        self.error(
                            Kind::Redeclared,
                            span,
                            format!("the discipline `{name}` declares its domain a second time"),
                        );
                    }
                }
                _ => {}
            }
        }
    }

    /// The potential and the flow of a discipline are two natures, and a
    /// discrete discipline has neither (Accellera Verilog-AMS LRM,
    /// 3.6.2.1, 3.6.2.2). What cannot be bound is left unbound.
    fn check_discipline(&mut self, id: DisciplineId) {
        let discipline = &self.disciplines[id.0];
        let name = discipline.name.name.clone();
        let span = discipline.name.span;
        let (potential, flow) = (discipline.potential, discipline.flow);
        if discipline.domain == Domain::Discrete && (potential.is_some() || flow.is_some()) {
            self.disciplines[id.0].potential = None;
            self.disciplines[id.0].flow = None;
            self.error(
                Kind::DisciplineMismatch,
                span,
                format!("the discrete discipline `{name}` shall not bind a nature"),
            );
        } else if let (Some(potential), Some(flow)) = (potential, flow) {
            if self.base_nature(potential) == self.base_nature(flow) {
                self.disciplines[id.0].flow = None;
                self.error(
                    Kind::DisciplineMismatch,
                    span,
                    format!(
                        "the discipline `{name}` binds one nature as its potential and its flow"
                    ),
                );
            }
        }
    }

    fn known_nature(&mut self, name: &Ident) -> Option<NatureId> {
        let id = find_nature(&self.natures, &name.name);
        if id.is_none() {
            self.error(
                Kind::Undeclared,
                name.span,
                format!("the nature `{}` is not declared", name.name),
            );
        }
        id
    }

    fn checked_parent(&mut self, id: NatureId) -> Option<NatureParent> {
        match self.nature_parents[id.0].clone()? {
            ast::NatureParent::Nature(name) => self.known_nature(&name).map(NatureParent::Nature),
            ast::NatureParent::Discipline { name, side } => {
                let discipline = self.known_discipline(&name)?;
                let bound = match side {
                    Side::Potential => self.disciplines[discipline.0].potential,
                    Side::Flow => self.disciplines[discipline.0].flow,
                };
                if bound.is_none() {
                    self.error(
                        Kind::Undeclared,
                        name.span,
                        format!(
                            "the discipline `{}` binds no nature to its {}",
                            name.name,
                            side_word(side)
                        ),
                    );
                    return None;
                }
                Some(NatureParent::Discipline { discipline, side })
            }
        }
    }

    /// Resolve the parent chain and record its inheritance order (3.6.1.1).
    /// Report and break a cycle where the chain revisits a nature.
    fn resolve_nature(&mut self, id: NatureId, parent_first: &mut Vec<NatureId>) {
        if self.nature_states[id.0] == State::Done {
            return;
        }
        let mut path = Vec::new();
        let mut next = Some(id);
        while let Some(at) = next {
            match self.nature_states[at.0] {
                State::Done => break,
                State::Active => {
                    let name = self.natures[at.0].name.clone();
                    self.error(
                        Kind::InvalidContext,
                        name.span,
                        format!("the nature `{}` is derived from itself", name.name),
                    );
                    self.natures[at.0].parent = None;
                    break;
                }
                State::Pending => {
                    self.nature_states[at.0] = State::Active;
                    path.push(at);
                    self.natures[at.0].parent = self.checked_parent(at);
                    next = self.parent_nature(at);
                }
            }
        }
        for at in path.into_iter().rev() {
            self.nature_states[at.0] = State::Done;
            parent_first.push(at);
        }
    }

    fn resolve_nature_attributes(&mut self, id: NatureId) {
        let name = self.natures[id.0].name.name.clone();
        let target = self.parent_nature(id);
        let (mut access, mut abstol, mut ddt_nature, mut idt_nature) =
            target.map_or_else(Default::default, |target| {
                let parent = &self.natures[target.0];
                (
                    parent.access.clone(),
                    parent.abstol,
                    parent.ddt_nature,
                    parent.idt_nature,
                )
            });

        if self.nature_parents[id.0].is_none() {
            // A base nature says what it is (3.6.1.2).
            let nature = &self.natures[id.0];
            let span = nature.name.span;
            let missing: Vec<&str> = ["abstol", "access", "units"]
                .into_iter()
                .filter(|wanted| {
                    !nature
                        .attributes
                        .iter()
                        .any(|attribute| attribute.name.name == *wanted)
                })
                .collect();
            for wanted in missing {
                self.error(
                    Kind::InvalidContext,
                    span,
                    format!("the base nature `{name}` declares no `{wanted}`"),
                );
            }
        }

        let count = self.natures[id.0].attributes.len();
        for index in 0..count {
            let (attribute, value) = {
                let attribute = &self.natures[id.0].attributes[index];
                (attribute.name.name.clone(), attribute.value.clone())
            };
            if value.is_missing() {
                continue;
            }
            match attribute.as_str() {
                "access" => match &value.kind {
                    ast::ExprKind::Ident(function) => match &access {
                        Some(inherited) if inherited.name != function.name => self.error(
                            Kind::Redeclared,
                            function.span,
                            format!(
                                "the nature `{name}` is derived from one with the access function `{}`, which it cannot replace",
                                inherited.name
                            ),
                        ),
                        _ => access = Some(function.clone()),
                    },
                    _ => self.error(
                        Kind::TypeMismatch,
                        value.span,
                        format!(
                            "the access attribute of the nature `{name}` shall name a function, as in `access = V;`"
                        ),
                    ),
                },
                "ddt_nature" | "idt_nature" => {
                    if let Some(related) = self.related_nature(id, &attribute, &value) {
                        if attribute == "ddt_nature" {
                            ddt_nature = Some(related);
                        } else {
                            idt_nature = Some(related);
                        }
                    }
                }
                "abstol" => {
                    if let Some(tolerance) = self.nature_tolerance(&name, &value) {
                        abstol = Some(tolerance);
                    }
                }
                "units" if target.is_some() => self.error(
                    Kind::Redeclared,
                    value.span,
                    format!("the nature `{name}` inherits its units from its parent"),
                ),
                "units" if !matches!(value.kind, ast::ExprKind::Str(_)) => self.error(
                    Kind::TypeMismatch,
                    value.span,
                    format!("the units of `{name}` must be a string"),
                ),
                _ => {}
            }
        }
        self.natures[id.0].abstol = abstol;
        self.natures[id.0].access = access;
        self.natures[id.0].ddt_nature = ddt_nature;
        self.natures[id.0].idt_nature = idt_nature;
    }

    fn related_nature(
        &mut self,
        id: NatureId,
        attribute: &str,
        value: &ast::Expr,
    ) -> Option<NatureId> {
        let ast::ExprKind::Ident(name) = &value.kind else {
            self.error(
                Kind::TypeMismatch,
                value.span,
                format!(
                    "the {attribute} attribute of the nature `{}` shall name a nature",
                    self.natures[id.0].name.name
                ),
            );
            return None;
        };
        let related = self.known_nature(name)?;
        if let Some(parent) = self.parent_nature(id) {
            // An unspecified integral or derivative defaults to the nature itself.
            let inherited = match attribute {
                "ddt_nature" => self.natures[parent.0].ddt_nature,
                _ => self.natures[parent.0].idt_nature,
            }
            .unwrap_or(parent);
            if self.base_nature(inherited) != self.base_nature(related) {
                self.error(
                    Kind::InvalidContext,
                    value.span,
                    format!(
                        "the {attribute} of `{}` must share a base nature with `{}`",
                        self.natures[id.0].name.name, self.natures[inherited.0].name.name
                    ),
                );
                return None;
            }
        }
        Some(related)
    }

    fn nature_tolerance(&mut self, name: &str, value: &ast::Expr) -> Option<f64> {
        let expr = convert(Type::Real, self.expr(value));
        if expr.is_invalid() {
            return None;
        }
        let result = evaluate(&[], &expr).map(as_real);
        if let Ok(tolerance) = result {
            if tolerance.is_finite() {
                return Some(tolerance);
            }
        }
        self.error(
            Kind::TypeMismatch,
            result
                .err()
                .flatten()
                .map_or(value.span, |outside| outside.span),
            format!("the abstol of `{name}` must be a finite numeric constant"),
        );
        None
    }

    fn collect_access_functions(&mut self) {
        let accesses: Vec<(String, NatureId)> = self
            .natures
            .iter()
            .enumerate()
            .filter_map(|(index, nature)| {
                nature
                    .access
                    .as_ref()
                    .map(|access| (access.name.clone(), NatureId(index)))
            })
            .collect();
        for (name, id) in accesses {
            let Some(found) = self.access.iter().position(|(known, _)| *known == name) else {
                self.access.push((name, vec![id]));
                continue;
            };
            let first = self.access[found].1[0];
            if self.base_nature(first) == self.base_nature(id) {
                self.access[found].1.push(id);
                continue;
            }
            let span = self.natures[id.0]
                .access
                .as_ref()
                .expect("an access function")
                .span;
            let other = self.natures[first.0].name.name.clone();
            self.error(
                Kind::Redeclared,
                span,
                format!("`{name}` is already the access function of the nature `{other}`"),
            );
        }
    }

    /// The nature `id` is derived from. A chain of these does not close:
    /// one that did is broken as it is resolved.
    fn parent_nature(&self, id: NatureId) -> Option<NatureId> {
        match self.natures[id.0].parent? {
            NatureParent::Nature(parent) => Some(parent),
            NatureParent::Discipline { discipline, side } => match side {
                Side::Potential => self.disciplines[discipline.0].potential,
                Side::Flow => self.disciplines[discipline.0].flow,
            },
        }
    }

    /// The nature at the root of the chain of parents of `id`.
    fn base_nature(&self, mut id: NatureId) -> NatureId {
        while let Some(parent) = self.parent_nature(id) {
            id = parent;
        }
        id
    }

    /// The units of a nature: those of the base nature it is derived from
    /// (3.6.1.2).
    fn units(&self, id: NatureId) -> Option<&str> {
        self.natures[self.base_nature(id).0]
            .attributes
            .iter()
            .find_map(
                |attribute| match (attribute.name.name.as_str(), &attribute.value.kind) {
                    ("units", ast::ExprKind::Str(units)) => Some(units.as_str()),
                    _ => None,
                },
            )
    }

    /// Whether two disciplines may meet on one branch (Accellera
    /// Verilog-AMS LRM, 3.11): one domain, and compatible natures on each
    /// side both of them bind.
    fn compatible(&self, a: DisciplineId, b: DisciplineId) -> bool {
        let (a, b) = (&self.disciplines[a.0], &self.disciplines[b.0]);
        let natures = |a: Option<NatureId>, b: Option<NatureId>| match (a, b) {
            (Some(a), Some(b)) => {
                self.base_nature(a) == self.base_nature(b)
                    || self
                        .units(a)
                        .is_some_and(|units| self.units(b) == Some(units))
            }
            _ => true,
        };
        a.domain == b.domain && natures(a.potential, b.potential) && natures(a.flow, b.flow)
    }

    /// The natures whose access function is `name`.
    fn access_function(&self, name: &str) -> &[NatureId] {
        self.access
            .iter()
            .find(|(known, _)| known == name)
            .map_or(&[], |(_, natures)| natures.as_slice())
    }

    fn access_hidden(&self, name: &str) -> bool {
        self.module_names.contains_key(name) || self.lookup(name).is_some()
    }

    fn lookup(&self, name: &str) -> Option<Binding> {
        self.bindings
            .iter()
            .rev()
            .find_map(|scope| scope.get(name).copied())
    }

    fn taken(&self, name: &str) -> bool {
        self.bindings.last().expect("a scope").contains_key(name)
    }

    /// Reports a name the scope it is declared in already holds.
    fn redeclared(&mut self, name: &Ident) {
        self.error(
            Kind::Redeclared,
            name.span,
            format!(
                "`{}` is declared a second time in the same scope",
                name.name
            ),
        );
    }

    /// Where an expression computed when an instance is set up stands, when
    /// it shall read nothing the solution of the circuit gives: an `analog
    /// initial` block (5.2.1), or the initial value of a variable
    /// declaration (3.2), which is in place before those blocks run.
    fn setup_context(&self) -> Option<&'static str> {
        if self.in_initial {
            Some("in an `analog initial` block")
        } else if self.in_event {
            Some("in an `@(initial_step)` block")
        } else if self.in_declaration {
            Some("in the initial value of a variable declaration")
        } else {
            None
        }
    }

    fn module(&mut self, decl: &ast::ModuleDecl) {
        self.module = Module {
            name: decl.name.clone(),
            span: decl.span,
            nodes: Vec::new(),
            branches: Vec::new(),
            params: Vec::new(),
            vars: Vec::new(),
            functions: Vec::new(),
            analog: Vec::new(),
            sim_params: Vec::new(),
            tables: Vec::new(),
        };
        self.bindings = vec![HashMap::new()];
        self.in_initial = false;
        self.in_event = false;
        self.in_declaration = false;
        self.conditional = false;
        self.without_discipline.clear();
        self.in_analog = false;
        self.in_function = None;
        self.loops = 0;
        self.usage.clear();
        self.module_names.clear();
        self.aliases.clear();
        self.signatures.clear();
        self.collect_module_declarations(decl);
        for port in &decl.ports {
            self.bind_terminal(&port.name);
        }
        for declaration in &decl.parameters {
            self.parameters(declaration);
        }
        let functions: Vec<&ast::AnalogFunction> = decl
            .items
            .iter()
            .filter_map(|item| match item {
                ast::ModuleItem::Function(decl) => Some(decl),
                _ => None,
            })
            .collect();
        // An analog function is known by what a call needs of it before any
        // of them is typed: one may call another declared after it (4.7.3).
        for decl in &functions {
            self.declare_function(decl);
        }
        let mut analogs = Vec::new();
        for item in &decl.items {
            match item {
                ast::ModuleItem::Node(decl) => {
                    for node in &decl.nodes {
                        self.bind_terminal(&node.name);
                    }
                }
                ast::ModuleItem::Ground(decl) => {
                    for node in &decl.nodes {
                        self.bind_terminal(node);
                    }
                }
                ast::ModuleItem::Parameter(declaration) => self.parameters(declaration),
                ast::ModuleItem::Variable(declaration) => self.variables(declaration),
                ast::ModuleItem::Branch(declaration) => self.branch_decl(declaration),
                // An analog block is lowered once the functions are typed:
                // a call in it stands inline.
                ast::ModuleItem::Analog(block) => analogs.push((block, self.bindings.clone())),
                ast::ModuleItem::Port(_)
                | ast::ModuleItem::Alias(_)
                | ast::ModuleItem::Function(_)
                | ast::ModuleItem::Unsupported { .. } => {}
            }
        }
        for item in &decl.items {
            if let ast::ModuleItem::Alias(alias) = item {
                self.alias(alias);
            }
        }
        // The parameters of the module are declared by now, wherever they
        // stand: a function reads them all and no variable of the module.
        for (index, decl) in functions.into_iter().enumerate() {
            self.function(decl, FunctionId(index));
        }
        self.check_function_calls();
        for (block, bindings) in analogs {
            self.bindings = bindings;
            self.analog(block);
        }
        self.bindings = vec![HashMap::new()];
        self.inline_calls();
        self.finish_module();
        self.modules
            .push(mem::replace(&mut self.module, Module::vacant()));
    }

    // A terminal's discipline, direction and ground connection describe the
    // whole module. Determine these before resolving any branch. Its name
    // still enters scope at its declaration, like other ordinary bindings.
    fn collect_module_declarations(&mut self, decl: &ast::ModuleDecl) {
        for port in &decl.ports {
            let named = port.discipline.is_some();
            let discipline = port
                .discipline
                .as_ref()
                .and_then(|name| self.known_discipline(name));
            self.declare_node(
                &port.name,
                port.span,
                discipline,
                NodeKind::Port {
                    direction: port.direction,
                },
            );
            // A discipline the header names and the unit lacks is reported
            // there: the end of the module need not report the port again.
            if named && discipline.is_none() {
                if let Some(ModuleName::Terminal(id)) = self.module_names.get(&port.name.name) {
                    self.without_discipline.push(*id);
                }
            }
        }
        for declaration in &decl.parameters {
            self.reserve_names(declaration.params.iter().map(|param| &param.name));
        }
        for item in &decl.items {
            match item {
                ast::ModuleItem::Port(declaration) => self.port_decl(declaration),
                ast::ModuleItem::Node(declaration) => self.node_decl(declaration),
                ast::ModuleItem::Ground(declaration) => self.ground(declaration),
                ast::ModuleItem::Parameter(declaration) => {
                    self.reserve_names(declaration.params.iter().map(|param| &param.name))
                }
                ast::ModuleItem::Variable(declaration) => {
                    self.reserve_names(declaration.vars.iter().map(|var| &var.name))
                }
                ast::ModuleItem::Branch(declaration) => self.reserve_names(&declaration.names),
                ast::ModuleItem::Function(declaration) => {
                    self.reserve_names(std::iter::once(&declaration.name))
                }
                ast::ModuleItem::Analog(block) => {
                    collect_block_names(&block.statement, &mut self.module_names)
                }
                // Checked below, against every other name.
                ast::ModuleItem::Alias(_) | ast::ModuleItem::Unsupported { .. } => {}
            }
        }
        for item in &decl.items {
            let ast::ModuleItem::Alias(alias) = item else {
                continue;
            };
            let name = &alias.name.name;
            if name.is_empty() {
                continue;
            }
            if self.module_names.contains_key(name) || self.aliases.contains_key(name) {
                self.error(
                    Kind::Redeclared,
                    alias.name.span,
                    format!("`{name}` is declared a second time"),
                );
            } else {
                self.aliases.insert(name.clone(), alias.clone());
            }
        }
    }

    /// Gives a parameter of the module another name (Accellera Verilog-AMS
    /// LRM, 3.4.7), once every declaration of the module is in scope.
    fn alias(&mut self, decl: &ast::AliasDecl) {
        let (name, target) = (&decl.name.name, &decl.target.name);
        if name.is_empty() || target.is_empty() {
            return;
        }
        let problem = if self.aliases.contains_key(target) {
            format!("`{target}` is itself an alias: an alias names a parameter")
        } else {
            match self.bindings[0].get(target).copied() {
                Some(Binding::Param(id)) if self.module.params[id.0].local => format!(
                    "`{target}` is a local parameter, which cannot be set under another name"
                ),
                Some(Binding::Param(id)) => {
                    // A clashing name was reported where the names were
                    // collected, and names nothing.
                    if self.aliases.get(name) == Some(decl) {
                        self.module.params[id.0].aliases.push(decl.name.clone());
                    }
                    return;
                }
                _ => format!("`{target}` is not a parameter of the module"),
            }
        };
        self.error(Kind::Undeclared, decl.target.span, problem);
    }

    /// What to say of a name that no declaration in scope holds, when it is
    /// an alias: the module shall use the parameter's own name (3.4.7).
    fn alias_use(&self, name: &str) -> Option<String> {
        self.aliases.get(name).map(|decl| {
            let target = &decl.target.name;
            format!(
                "`{name}` is an alias of `{target}`, which the module reads by its own name alone"
            )
        })
    }

    fn reserve_names<'a>(&mut self, names: impl IntoIterator<Item = &'a Ident>) {
        for name in names {
            self.module_names
                .entry(name.name.clone())
                .or_insert(ModuleName::Other);
        }
    }

    fn bind_terminal(&mut self, name: &Ident) {
        if let Some(&ModuleName::Terminal(id)) = self.module_names.get(&name.name) {
            self.bindings[0]
                .entry(name.name.clone())
                .or_insert(Binding::Node(id));
        }
    }

    /// Declares a terminal, or gives a port the discipline declared for it
    /// a second time, in the body (Accellera Verilog-AMS LRM, 6.5.2.1).
    fn declare_node(
        &mut self,
        name: &Ident,
        span: Span,
        discipline: Option<DisciplineId>,
        kind: NodeKind,
    ) {
        if name.name.is_empty() {
            return;
        }
        match self.module_names.get(&name.name).copied() {
            Some(ModuleName::Terminal(id)) => {
                let node = &self.module.nodes[id.0];
                let port = matches!(node.kind, NodeKind::Port { .. });
                let nets = matches!(kind, NodeKind::Internal | NodeKind::Ground);
                // A net may be declared the ground before or after it is
                // given its discipline (3.6.4).
                let grounding = matches!(
                    (node.kind, kind),
                    (NodeKind::Internal, NodeKind::Ground) | (NodeKind::Ground, NodeKind::Internal)
                );
                if grounding {
                    self.module.nodes[id.0].kind = NodeKind::Ground;
                } else if !port || !nets {
                    self.error(
                        Kind::Redeclared,
                        name.span,
                        format!("`{}` is declared a second time", name.name),
                    );
                    return;
                }
                if kind == NodeKind::Ground {
                    self.module.nodes[id.0].ground = Some(name.span);
                }
                self.merge_discipline(id, name, discipline);
            }
            Some(_) => self.error(
                Kind::Redeclared,
                name.span,
                format!("`{}` is declared a second time", name.name),
            ),
            None => {
                self.module.nodes.push(Node {
                    name: name.clone(),
                    span,
                    kind,
                    ground: (kind == NodeKind::Ground).then_some(name.span),
                    discipline,
                });
                let id = NodeId(self.module.nodes.len() - 1);
                self.module_names
                    .insert(name.name.clone(), ModuleName::Terminal(id));
            }
        }
    }

    fn merge_discipline(&mut self, id: NodeId, name: &Ident, discipline: Option<DisciplineId>) {
        let Some(discipline) = discipline else {
            return;
        };
        let had = self.module.nodes[id.0].discipline;
        if had == Some(discipline) {
            return;
        }
        if let Some(had) = had {
            let before = self.disciplines[had.0].name.name.clone();
            let now = self.disciplines[discipline.0].name.name.clone();
            self.error(
                Kind::Redeclared,
                name.span,
                format!(
                    "`{}` is declared with the discipline `{now}` after `{before}`",
                    name.name
                ),
            );
            return;
        }
        self.module.nodes[id.0].discipline = Some(discipline);
    }

    fn node_decl(&mut self, decl: &ast::NodeDecl) {
        let discipline = self.known_discipline(&decl.discipline);
        for declarator in &decl.nodes {
            self.declare_node(
                &declarator.name,
                declarator.span,
                discipline,
                NodeKind::Internal,
            );
            if let Some(initial) = &declarator.initial {
                self.error(
                    Kind::Unsupported,
                    initial.span,
                    "the semantic stage does not lower an initial value in the declaration of a net: the interface gives an unknown no starting value, so the solver would never read it",
                );
            }
        }
    }

    fn ground(&mut self, decl: &ast::GroundDecl) {
        let discipline = decl
            .discipline
            .as_ref()
            .and_then(|name| self.known_discipline(name));
        for name in &decl.nodes {
            self.declare_node(name, name.span, discipline, NodeKind::Ground);
        }
    }

    fn port_decl(&mut self, decl: &ast::PortDecl) {
        let discipline = decl
            .discipline
            .as_ref()
            .and_then(|name| self.known_discipline(name));
        for name in &decl.ports {
            if name.name.is_empty() {
                continue;
            }
            match self.module_names.get(&name.name).copied() {
                Some(ModuleName::Terminal(id))
                    if matches!(self.module.nodes[id.0].kind, NodeKind::Port { .. }) =>
                {
                    let had = match self.module.nodes[id.0].kind {
                        NodeKind::Port { direction } => direction,
                        _ => None,
                    };
                    match had {
                        Some(had) if had != decl.direction => self.error(
                            Kind::Redeclared,
                            name.span,
                            format!(
                                "`{}` is declared with the direction `{}` after `{}`",
                                name.name,
                                decl.direction.as_str(),
                                had.as_str()
                            ),
                        ),
                        _ => {
                            if let NodeKind::Port { direction } = &mut self.module.nodes[id.0].kind
                            {
                                *direction = Some(decl.direction);
                            }
                        }
                    }
                    self.merge_discipline(id, name, discipline);
                }
                Some(ModuleName::Terminal(_)) => self.error(
                    Kind::Undeclared,
                    name.span,
                    format!(
                        "`{}` is a net of the module and not a port of its header",
                        name.name
                    ),
                ),
                _ => self.error(
                    Kind::Undeclared,
                    name.span,
                    format!("`{}` is not a port of the module header", name.name),
                ),
            }
        }
    }

    fn variables(&mut self, decl: &ast::VarDecl) {
        let depth = self.bindings.len() - 1;
        for var in &decl.vars {
            if var.name.name.is_empty() {
                continue;
            }
            if self.taken(&var.name.name) {
                self.redeclared(&var.name);
                continue;
            }
            let id = VarId(self.module.vars.len());
            // The variable is bound after its initial value is typed, as a
            // parameter is after its default: the value cannot name the
            // variable it belongs to.
            let initial = match &var.initial {
                // A call is inlined with fresh copies of the variables of
                // the function, which carry no initial value.
                Some(value) if self.in_function.is_some() => {
                    self.error(
                        Kind::Unsupported,
                        value.span,
                        "the semantic stage does not lower an initial value in a variable declaration of an analog function: assign the variable in the body",
                    );
                    None
                }
                value => value
                    .as_ref()
                    .and_then(|value| self.initial_value(value, decl.ty)),
            };
            self.module.vars.push(Var {
                name: var.name.clone(),
                span: var.span,
                ty: decl.ty,
                depth,
                initial,
                attributes: decl.attributes.clone(),
            });
            self.bindings
                .last_mut()
                .expect("a scope")
                .insert(var.name.name.clone(), Binding::Var(id));
        }
    }

    /// The initial value of a variable declaration (Accellera Verilog-AMS
    /// LRM, 3.2), typed and converted to the type of the variable as an
    /// assignment converts it (5.7). It is in place before any `analog
    /// initial` block runs and is computed with one when an instance is set
    /// up, so it takes what an assignment of those blocks takes, but no
    /// variable: no access function, no analog operator (5.2.1). `None`
    /// when it was reported.
    fn initial_value(&mut self, value: &ast::Expr, ty: Type) -> Option<Expr> {
        self.in_declaration = true;
        let value = convert(ty, self.expr(value));
        self.in_declaration = false;
        (!value.is_invalid()).then_some(value)
    }

    /// Declares the parameters of one declaration, types their defaults and
    /// checks them against their ranges (Accellera Verilog-AMS LRM, 3.4).
    fn parameters(&mut self, decl: &ast::ParameterDecl) {
        let depth = self.bindings.len() - 1;
        for param in &decl.params {
            if param.name.name.is_empty() {
                continue;
            }
            if self.taken(&param.name.name) {
                self.redeclared(&param.name);
                continue;
            }
            let id = ParamId(self.module.params.len());
            // The parameter is bound after its default is typed: a default
            // cannot name the parameter it belongs to.
            let branches = self.module.branches.len();
            self.in_parameter_expr = true;
            let mut default = convert(decl.ty, self.expr(&param.default));
            let simulator = reads_simulator(&self.module.params, &default);
            let value = if default.is_invalid() {
                None
            } else if (decl.local || depth > 0) && calls_sim_param(&default) {
                // A local parameter is evaluated where it is read, so the
                // table of a later callback could give it another value.
                let name = &param.name.name;
                self.error(
                    Kind::Unsupported,
                    default.span,
                    format!("the local parameter `{name}` reads `$simparam`: declare a parameter of the module with that default, and read it"),
                );
                None
            } else if simulator && is_simulator_constant(&default) {
                None
            } else {
                match evaluate(&self.module.params, &default) {
                    Ok(value) => Some(value),
                    Err(outside) => {
                        let span = default.span;
                        let name = &param.name.name;
                        self.diags.push(no_value(
                            outside,
                            span,
                            format!("the default of the parameter `{name}` is not a constant expression"),
                        ));
                        None
                    }
                }
            };
            if self.module.branches.len() > branches {
                default = Expr::invalid(default.span);
                self.discard_branches(branches);
            }
            let ranges = param
                .ranges
                .iter()
                .map(|range| self.value_range(range, decl.ty))
                .collect();
            self.in_parameter_expr = false;
            self.module.params.push(Param {
                name: param.name.clone(),
                span: param.span,
                ty: decl.ty,
                depth,
                local: decl.local,
                aliases: Vec::new(),
                default,
                value,
                simulator,
                ranges,
                attributes: decl.attributes.clone(),
            });
            self.bindings
                .last_mut()
                .expect("a scope")
                .insert(param.name.name.clone(), Binding::Param(id));
            check_ranges(&self.module.params, id, &mut self.diags);
        }
    }

    fn value_range(&mut self, range: &ast::ValueRange, param_ty: Type) -> ValueRange {
        let branches = self.module.branches.len();
        let mut lowered = match range {
            ast::ValueRange::From(range) => ValueRange::From(self.range(range, param_ty)),
            ast::ValueRange::Exclude(ast::Exclusion::Value(value)) => ValueRange::Exclude(
                Exclusion::Value(promote_based_literal(param_ty, self.expr(value))),
            ),
            ast::ValueRange::Exclude(ast::Exclusion::Range(range)) => {
                ValueRange::Exclude(Exclusion::Range(self.range(range, param_ty)))
            }
        };
        // A bound that accesses a branch is no constant: report it here, and
        // keep the branch it would have created out of the module.
        if self.module.branches.len() > branches {
            self.discard_branches(branches);
            let values = match &mut lowered {
                ValueRange::From(range) | ValueRange::Exclude(Exclusion::Range(range)) => {
                    vec![&mut range.lo.value, &mut range.hi.value]
                }
                ValueRange::Exclude(Exclusion::Value(value)) => vec![value],
            };
            for value in values {
                if !is_constant(value) {
                    let span = value.span;
                    self.error(
                        Kind::InvalidParameter,
                        span,
                        "a bound of a parameter range is not a constant expression",
                    );
                    *value = Expr::invalid(span);
                }
            }
        }
        lowered
    }

    fn range(&mut self, range: &ast::Range, param_ty: Type) -> Range {
        Range {
            lo: self.range_bound(&range.lo, param_ty),
            hi: self.range_bound(&range.hi, param_ty),
            span: range.span,
        }
    }

    // Syntax 3-2 admits inf and -inf as complete endpoints only.
    fn range_bound(&mut self, bound: &ast::Bound, param_ty: Type) -> Bound {
        let expr = &bound.value;
        let infinity = |span| Expr {
            kind: ExprKind::Const(Number::Real(f64::INFINITY)),
            ty: Type::Real,
            span,
        };
        let value = match &expr.kind {
            ast::ExprKind::Inf => infinity(expr.span),
            ast::ExprKind::Unary {
                op: UnaryOp::Minus,
                operand,
            } if matches!(operand.kind, ast::ExprKind::Inf) => {
                self.unary(UnaryOp::Minus, infinity(operand.span), expr.span)
            }
            _ => promote_based_literal(param_ty, self.expr(expr)),
        };
        Bound {
            value,
            inclusive: bound.inclusive,
        }
    }

    fn net(&mut self, name: &Ident) -> Option<NodeId> {
        match self.lookup(&name.name) {
            Some(Binding::Node(id)) => Some(id),
            Some(_) => {
                self.error(
                    Kind::Undeclared,
                    name.span,
                    format!("`{}` is not a net", name.name),
                );
                None
            }
            None => {
                self.error(
                    Kind::Undeclared,
                    name.span,
                    format!("`{}` is not a declared net or port", name.name),
                );
                None
            }
        }
    }

    /// The port `name` refers to. `not_a_port` words the diagnostic for a
    /// net that is not a port; the other failures read the same everywhere.
    fn port(&mut self, name: &Ident, not_a_port: impl FnOnce(&str) -> String) -> Option<NodeId> {
        match self.lookup(&name.name) {
            Some(Binding::Node(id))
                if matches!(self.module.nodes[id.0].kind, NodeKind::Port { .. }) =>
            {
                Some(id)
            }
            Some(Binding::Node(_)) => {
                self.error(Kind::Undeclared, name.span, not_a_port(&name.name));
                None
            }
            Some(_) => {
                self.error(
                    Kind::Undeclared,
                    name.span,
                    format!("`{}` is not a port", name.name),
                );
                None
            }
            None => {
                self.error(
                    Kind::Undeclared,
                    name.span,
                    format!("`{}` is not a declared port", name.name),
                );
                None
            }
        }
    }

    /// [`Self::port`], worded for a port branch access or declaration.
    fn branch_port(&mut self, name: &Ident) -> Option<NodeId> {
        self.port(name, |n| {
            format!("`{n}` is a net of the module and not a port")
        })
    }

    fn branch_path(
        &mut self,
        from: NodeId,
        to: Option<NodeId>,
        kind: BranchKind,
        span: Span,
    ) -> Option<BranchPath> {
        let from_discipline = self.node_discipline(from)?;
        let to_discipline = if let Some(to) = to {
            let second = self.node_discipline(to)?;
            if !self.compatible(from_discipline, second) {
                self.error(Kind::DisciplineMismatch, span, format!(
                    "no branch runs between `{}` and `{}`: they have the disciplines `{}` and `{}`",
                    self.module[from].name.name, self.module[to].name.name,
                    self.disciplines[from_discipline.0].name.name, self.disciplines[second.0].name.name
                ));
                return None;
            }
            Some(second)
        } else {
            None
        };
        let terminal = |id: NodeId| {
            if self.module[id].ground.is_some() {
                Terminal::Ground
            } else {
                Terminal::Node(id)
            }
        };
        let from = if kind == BranchKind::Port {
            Terminal::Node(from)
        } else {
            terminal(from)
        };
        let to = to.map_or(Terminal::Ground, terminal);
        if from == to {
            self.error(
                Kind::InvalidContext,
                span,
                "a branch runs between two distinct terminals, and both of these are one",
            );
            return None;
        }
        Some(BranchPath {
            from,
            to,
            kind,
            from_discipline,
            to_discipline,
        })
    }

    /// Ordinary branch names denote distinct paths. All port-branch
    /// declarations for a port name the same flow (3.12.1, 5.4.3).
    fn branch_decl(&mut self, decl: &ast::BranchDecl) {
        let path = self.branch_terminals(&decl.terminals);
        for name in &decl.names {
            if name.name.is_empty() {
                continue;
            }
            if self.taken(&name.name) {
                self.redeclared(name);
                continue;
            }
            let reference =
                path.map(|path| (self.intern_branch(path, Some(name), decl.span), path));
            self.bindings[0].insert(name.name.clone(), Binding::Branch(reference));
        }
    }

    fn branch_terminals(&mut self, terminals: &ast::BranchTerminals) -> Option<BranchPath> {
        match terminals {
            ast::BranchTerminals::Nets { from, to } => {
                let first = self.net(from)?;
                let second = match to {
                    Some(name) => Some(self.net(name)?),
                    None => None,
                };
                self.branch_path(first, second, BranchKind::Named, from.span)
            }
            ast::BranchTerminals::Port(name) => {
                let port = self.branch_port(name)?;
                self.branch_path(port, None, BranchKind::Port, name.span)
            }
        }
    }

    fn analog(&mut self, block: &ast::AnalogBlock) {
        self.in_initial = block.initial;
        self.in_analog = true;
        let statement = self.statement(&block.statement);
        self.in_initial = false;
        self.in_analog = false;
        self.module.analog.push(Analog {
            initial: block.initial,
            span: block.span,
            statement,
        });
    }

    /// Declares an analog function by what a call needs of it before any of
    /// them is typed: its name, the type of the value it returns, and its
    /// arguments with their directions, in the order they are declared
    /// (Accellera Verilog-AMS LRM, 4.7.1, 4.7.3). The function shall have
    /// at least one argument (4.7.1).
    fn declare_function(&mut self, decl: &ast::AnalogFunction) {
        let id = FunctionId(self.signatures.len());
        let mut arguments = Vec::with_capacity(decl.arguments.len());
        for argument in &decl.arguments {
            if arguments
                .iter()
                .any(|(_, name): &(Direction, Ident)| name.name == argument.name.name)
            {
                self.redeclared(&argument.name);
                continue;
            }
            arguments.push((argument.direction, argument.name.clone()));
        }
        if arguments.is_empty() && !decl.name.name.is_empty() {
            self.error(
                Kind::InvalidCall,
                decl.name.span,
                format!(
                    "the analog function `{}` shall have at least one argument, as in `input x;` (4.7.1)",
                    decl.name.name
                ),
            );
        }
        if !decl.name.name.is_empty() {
            if self.taken(&decl.name.name) {
                self.redeclared(&decl.name);
            } else {
                self.bindings
                    .last_mut()
                    .expect("a scope")
                    .insert(decl.name.name.clone(), Binding::Function(id));
            }
        }
        self.signatures.push(Signature {
            name: decl.name.clone(),
            returns: decl.returns,
            span: decl.span,
            arguments,
            static_with_static_args: false,
            reads_abstime: false,
        });
    }

    /// The scope the body of an analog function sees of the module: its
    /// parameters and its analog functions, as a function references no
    /// variable, net or branch of the module (Accellera Verilog-AMS LRM,
    /// 4.7.1), and a parameter it declares shadows one of the module.
    fn static_view(&self) -> HashMap<String, Binding> {
        self.bindings[0]
            .iter()
            .filter(|(_, binding)| matches!(binding, Binding::Param(_) | Binding::Function(_)))
            .map(|(name, binding)| (name.clone(), *binding))
            .collect()
    }

    /// Types the body of the analog function `id` (Accellera Verilog-AMS
    /// LRM, 4.7.1): the variable it returns through, which is named after
    /// it and starts at zero (4.7.2.1); its arguments, each typed by the
    /// declaration of the body that names it; its parameters and its local
    /// variables; and its statement, as the statement of an analog block
    /// is typed, apart from what a function shall not use.
    fn function(&mut self, decl: &ast::AnalogFunction, id: FunctionId) {
        let Signature {
            name,
            returns,
            span,
            arguments: declared,
            ..
        } = self.signatures[id.0].clone();
        let view = self.static_view();
        let scopes = mem::replace(&mut self.bindings, vec![view, HashMap::new()]);
        let outer = (
            self.in_analog,
            self.in_initial,
            self.conditional,
            self.loops,
        );
        self.in_analog = true;
        self.in_initial = false;
        self.conditional = false;
        self.loops = 0;
        self.in_function = Some(id);

        let result = VarId(self.module.vars.len());
        self.module.vars.push(Var {
            name: name.clone(),
            span: name.span,
            ty: returns,
            depth: 1,
            initial: None,
            attributes: Vec::new(),
        });
        if !name.name.is_empty() {
            self.bindings
                .last_mut()
                .expect("a scope")
                .insert(name.name.clone(), Binding::Var(result));
        }
        for declaration in &decl.declarations {
            match declaration {
                ast::BlockItem::Parameter(decl) => self.parameters(decl),
                ast::BlockItem::Variable(decl) => self.variables(decl),
            }
        }
        let mut arguments = Vec::with_capacity(declared.len());
        for (direction, formal) in &declared {
            let scope = self.bindings.last().expect("function scope");
            match scope.get(&formal.name).copied() {
                Some(Binding::Var(variable)) if variable == result => self.error(
                    Kind::Redeclared,
                    formal.span,
                    format!(
                        "the argument `{}` has the same name as the result of the analog function (4.7.1)",
                        formal.name
                    ),
                ),
                Some(Binding::Var(variable)) => arguments.push(FunctionArgument {
                    name: formal.clone(),
                    direction: *direction,
                    variable,
                }),
                Some(Binding::Param(_)) => self.error(
                    Kind::InvalidAssignment,
                    formal.span,
                    format!(
                        "the argument `{}` of the analog function `{}` is assigned by a call, and shall be declared as a variable, not as a parameter",
                        formal.name, name.name
                    ),
                ),
                _ => self.error(
                    Kind::Undeclared,
                    formal.span,
                    format!(
                        "the argument `{}` of the analog function `{}` has no declaration in the body giving its type: declare it there, as in `real {}` (4.7.1)",
                        formal.name, name.name, formal.name
                    ),
                ),
            }
        }
        let statement = self.statement(&decl.statement);
        let locals = (result.0 + 1..self.module.vars.len())
            .map(VarId)
            .filter(|var| !arguments.iter().any(|argument| argument.variable == *var))
            .collect();
        self.module.functions.push(AnalogFunction {
            name,
            returns,
            span,
            arguments,
            result,
            locals,
            statement,
        });

        self.bindings = scopes;
        self.in_function = None;
        (
            self.in_analog,
            self.in_initial,
            self.conditional,
            self.loops,
        ) = outer;
    }

    /// Reports every call through which an analog function calls itself,
    /// directly or through other analog functions, and leaves the call out
    /// (Accellera Verilog-AMS LRM, 4.7.3). The same call graph identifies
    /// functions that read simulation inputs behind a guard (4.5.15).
    fn check_function_calls(&mut self) {
        let count = self.module.functions.len();
        let mut calls = vec![Vec::new(); count];
        let mut static_body = vec![true; count];
        let mut reads_abstime = vec![false; count];
        for (index, function) in self.module.functions.iter().enumerate() {
            InlineNode::Statement(&function.statement).visit_calls(|_, callee, arity, _| {
                match callee {
                    Function::User(id) => calls[index].push(id),
                    _ => {
                        static_body[index] &= static_intrinsic(callee, arity);
                        reads_abstime[index] |= callee == Function::Abstime;
                    }
                }
            });
        }
        // `reaches[from][to]`: `from` calls `to`, directly or through others.
        let mut reaches = vec![vec![false; count]; count];
        for from in 0..count {
            let mut stack: Vec<usize> = calls[from].iter().map(|id| id.0).collect();
            while let Some(to) = stack.pop() {
                if reaches[from][to] {
                    continue;
                }
                reaches[from][to] = true;
                stack.extend(calls[to].iter().map(|id| id.0));
            }
        }
        for from in 0..count {
            self.signatures[from].reads_abstime = reads_abstime[from]
                || reaches[from]
                    .iter()
                    .zip(&reads_abstime)
                    .any(|(&calls, &reads)| calls && reads);
            self.signatures[from].static_with_static_args = static_body[from]
                && reaches[from]
                    .iter()
                    .zip(&static_body)
                    .all(|(&called, &fixed)| !called || fixed);
            let vacant = Stmt {
                kind: StmtKind::Null,
                span: self.module.functions[from].span,
            };
            let mut statement = mem::replace(&mut self.module.functions[from].statement, vacant);
            self.break_recursion(FunctionId(from), &mut statement, &reaches);
            self.module.functions[from].statement = statement;
        }
    }

    fn break_recursion(&mut self, from: FunctionId, stmt: &mut Stmt, reaches: &[Vec<bool>]) {
        match &mut stmt.kind {
            StmtKind::Null | StmtKind::Invalid => {}
            StmtKind::Block(statements) | StmtKind::MessageIntegral(statements) => {
                for statement in statements {
                    self.break_recursion(from, statement, reaches);
                }
            }
            StmtKind::InitialStep(statement) => self.break_recursion(from, statement, reaches),
            StmtKind::Assignment { value, .. } => {
                self.break_recursion_in(from, value, reaches);
            }
            StmtKind::Contribution { value, noise, .. } => {
                if let Some(value) = value {
                    self.break_recursion_in(from, value, reaches);
                }
                for source in noise {
                    for part in [&mut source.power, &mut source.exponent, &mut source.factor]
                        .into_iter()
                        .flatten()
                    {
                        self.break_recursion_in(from, part, reaches);
                    }
                }
            }
            StmtKind::If { arms, otherwise } => {
                for arm in arms {
                    self.break_recursion_in(from, &mut arm.condition, reaches);
                    self.break_recursion(from, &mut arm.statement, reaches);
                }
                if let Some(otherwise) = otherwise {
                    self.break_recursion(from, otherwise, reaches);
                }
            }
            StmtKind::Case {
                selector, items, ..
            } => {
                self.break_recursion_in(from, selector, reaches);
                for item in items {
                    match item {
                        CaseItem::Labels { labels, statement } => {
                            for label in labels {
                                self.break_recursion_in(from, label, reaches);
                            }
                            self.break_recursion(from, statement, reaches);
                        }
                        CaseItem::Default(statement) => {
                            self.break_recursion(from, statement, reaches)
                        }
                    }
                }
            }
            StmtKind::Task(task) => {
                for argument in task.arguments_mut() {
                    self.break_recursion_in(from, argument, reaches);
                }
            }
            StmtKind::BoundStep { value, .. } => self.break_recursion_in(from, value, reaches),
            StmtKind::Loop(loop_stmt) => {
                for part in [&mut loop_stmt.initial, &mut loop_stmt.step]
                    .into_iter()
                    .flatten()
                {
                    self.break_recursion(from, part, reaches);
                }
                self.break_recursion_in(from, &mut loop_stmt.condition, reaches);
                self.break_recursion(from, &mut loop_stmt.body, reaches);
            }
        }
    }

    fn break_recursion_in(&mut self, from: FunctionId, expr: &mut Expr, reaches: &[Vec<bool>]) {
        let kind = &mut expr.kind;
        match kind {
            ExprKind::Unary { operand, .. } | ExprKind::Convert { operand, .. } => {
                self.break_recursion_in(from, operand, reaches)
            }
            ExprKind::Binary { lhs, rhs, .. } => {
                self.break_recursion_in(from, lhs, reaches);
                self.break_recursion_in(from, rhs, reaches);
            }
            ExprKind::Conditional {
                condition,
                then,
                otherwise,
            } => {
                self.break_recursion_in(from, condition, reaches);
                self.break_recursion_in(from, then, reaches);
                self.break_recursion_in(from, otherwise, reaches);
            }
            ExprKind::Call { function, args } => {
                for arg in args {
                    self.break_recursion_in(from, arg, reaches);
                }
                if let Function::User(to) = function {
                    if reaches[to.0][from.0] {
                        let me = self.module[from].name.name.clone();
                        let message = if to.0 == from.0 {
                            format!(
                                "the analog function `{me}` calls itself: an analog function shall not call itself, directly or indirectly (4.7.3)"
                            )
                        } else {
                            let other = self.module[*to].name.name.clone();
                            format!(
                                "the analog function `{me}` calls `{other}`, which calls `{me}` again, directly or through other analog functions: an analog function shall not call itself, directly or indirectly (4.7.3)"
                            )
                        };
                        let span = expr.span;
                        self.error(Kind::InvalidCall, span, message);
                        *expr = Expr::invalid(span);
                    }
                }
            }
            ExprKind::Limit(limit) => {
                for arg in &mut limit.args {
                    self.break_recursion_in(from, arg, reaches);
                }
            }
            ExprKind::Const(_)
            | ExprKind::Param(_)
            | ExprKind::SimParamGiven(_)
            | ExprKind::Var(_)
            | ExprKind::Probe(_)
            | ExprKind::Nature(_)
            | ExprKind::Invalid => {}
        }
    }

    /// Replaces every call of an analog function in the analog blocks of
    /// the module by the statements of the body it stands for (Accellera
    /// Verilog-AMS LRM, 4.7.3), so that the HIR hands on no call.
    fn inline_calls(&mut self) {
        let module = &mut self.module;
        // Measure original trees before expanding any of them. Calls in
        // distinct expressions can have the same source span (e.g. noise
        // factors), so key their depths by identity in these borrowed trees.
        let mut call_depths = HashMap::new();
        let mut measure = |statement: &Stmt| {
            InlineNode::Statement(statement).visit_calls(|expr, callee, _, depth| {
                if matches!(callee, Function::User(_)) {
                    call_depths.insert(std::ptr::from_ref(expr), depth);
                }
            })
        };
        // Even an empty body can copy back an inout through a conditional
        // block containing an assignment and a conversion of the formal.
        let body_heights = module
            .functions
            .iter()
            .map(|function| measure(&function.statement).max(5))
            .collect();
        for block in &module.analog {
            measure(&block.statement);
        }
        let mut inliner = Inliner {
            functions: &module.functions,
            vars: &mut module.vars,
            sim_params: &mut module.sim_params,
            body_heights,
            call_depths,
            limit_sites: 0,
            task_argument: None,
            nesting: 1, // `one` may group the analog statement and its calls in a block.
            diags: &mut self.diags,
            expansions: 0,
            calls: 0,
            inout_writes: HashMap::new(),
        };
        for analog in &mut module.analog {
            analog.statement = inliner.one(&analog.statement, &Copies::new(), 0);
        }
    }

    fn finish_module(&mut self) {
        self.check_grounds();
        self.check_branch_usage();
        let undisciplined: Vec<Ident> = self
            .module
            .nodes
            .iter()
            .enumerate()
            .filter(|(index, node)| {
                matches!(node.kind, NodeKind::Port { .. })
                    && node.discipline.is_none()
                    && !self.without_discipline.contains(&NodeId(*index))
            })
            .map(|(_, node)| node.name.clone())
            .collect();
        for name in undisciplined {
            self.error(
                Kind::DisciplineMismatch,
                name.span,
                format!(
                    "the port `{}` has no discipline, and no access function applies to it",
                    name.name
                ),
            );
        }
    }

    /// A net declared as the ground has a continuous discipline (3.6.4).
    fn check_grounds(&mut self) {
        for index in 0..self.module.nodes.len() {
            let node = &self.module.nodes[index];
            if node.ground.is_none() {
                continue;
            }
            let (name, span) = (node.name.name.clone(), node.name.span);
            let message = match node.discipline {
                None if !self.without_discipline.contains(&NodeId(index)) => {
                    self.without_discipline.push(NodeId(index));
                    format!("the ground `{name}` has no discipline, and it needs a continuous one")
                }
                Some(id) if self.disciplines[id.0].domain == Domain::Discrete => {
                    format!("the ground `{name}` has a discrete discipline, and it needs a continuous one")
                }
                _ => continue,
            };
            self.error(Kind::DisciplineMismatch, span, message);
        }
    }

    /// A branch nothing contributes to is a probe, of its potential or of
    /// its flow and not of both (5.4.2.1); a source branch may be read
    /// either way (5.4.2.2).
    fn check_branch_usage(&mut self) {
        let mut both: Vec<Span> = self
            .usage
            .values()
            .filter(|usage| !usage.source)
            .filter_map(|usage| match (usage.potential, usage.flow) {
                (Some(potential), Some(flow)) => Some(if potential.lo > flow.lo {
                    potential
                } else {
                    flow
                }),
                _ => None,
            })
            .collect();
        both.sort_by_key(|span| span.lo);
        for span in both {
            self.error(
                Kind::InvalidContext,
                span,
                "a branch nothing contributes to is a probe of its potential or of its flow, not of both",
            );
        }
    }

    fn probed(&mut self, probe: &Probe) {
        let usage = self.usage.entry(probe.branch).or_default();
        let slot = match probe.side {
            Side::Potential => &mut usage.potential,
            Side::Flow => &mut usage.flow,
        };
        slot.get_or_insert(probe.span);
    }

    /// Drops the branches made after the first `count`, and their uses.
    fn discard_branches(&mut self, count: usize) {
        self.module.branches.truncate(count);
        self.usage.retain(|branch, _| branch.0 < count);
    }

    fn statement(&mut self, stmt: &ast::Stmt) -> Stmt {
        let span = stmt.span;
        let kind = match &stmt.kind {
            ast::StmtKind::Null => StmtKind::Null,
            ast::StmtKind::Block(block) => self.block(block),
            ast::StmtKind::Assignment(assignment) => {
                self.assignment(&assignment.target, &assignment.value)
            }
            ast::StmtKind::Contribution(contribution) => self.contribution(contribution, span),
            ast::StmtKind::If(conditional) => self.conditional_statement(conditional),
            ast::StmtKind::Case(case) => self.case_statement(case),
            ast::StmtKind::Loop(loop_stmt) => {
                self.loops += 1;
                let initial = loop_stmt
                    .initial
                    .as_ref()
                    .map(|assignment| self.header_assignment(assignment));
                let mut condition = self.expr(&loop_stmt.condition);
                if loop_stmt.kind == LoopKind::Repeat {
                    condition = convert(Type::Integer, condition);
                }
                let step = loop_stmt
                    .step
                    .as_ref()
                    .map(|assignment| self.header_assignment(assignment));
                let body = self.statement(&loop_stmt.body);
                self.loops -= 1;
                StmtKind::Loop(LoopStmt {
                    kind: loop_stmt.kind,
                    initial,
                    condition_steps: Vec::new(),
                    condition,
                    step,
                    body: Box::new(body),
                })
            }
            ast::StmtKind::SystemTask(task) => self.task(task, span),
            ast::StmtKind::InitialStep(event) => self.initial_step(event),
            ast::StmtKind::Unsupported(what) => {
                self.error(
                    Kind::Unsupported,
                    span,
                    format!(
                        "the semantic stage does not lower {} yet",
                        unsupported_name(*what)
                    ),
                );
                StmtKind::Invalid
            }
            ast::StmtKind::Invalid => StmtKind::Invalid,
        };
        Stmt { kind, span }
    }

    /// A statement under `@(initial_step)` (Accellera Verilog-AMS LRM,
    /// 5.10.2). The library computes it when an instance is set up, which
    /// does not know the analysis that will run: a list of analyses is
    /// taken only when it names every one of `dc`, `ac`, `noise` and
    /// `tran`, and then means what no list means.
    fn initial_step(&mut self, event: &ast::InitialStep) -> StmtKind {
        let context = if self.in_function.is_some() {
            Some("an analog function")
        } else if self.in_initial {
            Some("an `analog initial` block")
        } else if self.in_event {
            Some("an `@(initial_step)` block")
        } else {
            None
        };
        if let Some(context) = context {
            self.error(
                Kind::InvalidContext,
                event.control,
                format!("an analog event control shall not stand in {context}"),
            );
            return StmtKind::Invalid;
        }
        if let Some(analyses) = &event.analyses {
            let omitted: Vec<String> = ["dc", "ac", "noise", "tran"]
                .iter()
                .filter(|name| !analyses.iter().any(|listed| listed == *name))
                .map(|name| format!("\"{name}\""))
                .collect();
            if !omitted.is_empty() {
                self.error(
                    Kind::Unsupported,
                    event.control,
                    format!(
                        "this `initial_step` list omits {}, and the block is computed when an instance is set up, which does not know which analysis will run: name all of \"dc\", \"ac\", \"noise\" and \"tran\", or write no list",
                        omitted.join(", ")
                    ),
                );
            }
        }
        self.in_event = true;
        let statement = self.statement(&event.statement);
        self.in_event = false;
        StmtKind::InitialStep(Box::new(statement))
    }

    /// An assignment of the header of a `for` loop (Accellera Verilog-AMS
    /// LRM, 5.9.2, A.6.2), as the statement it is.
    fn header_assignment(&mut self, assignment: &ast::Assignment) -> Box<Stmt> {
        let span = Span::new(assignment.target.span.lo, assignment.value.span.hi);
        let kind = self.assignment(&assignment.target, &assignment.value);
        Box::new(Stmt { kind, span })
    }

    /// A system task of the analog block (Accellera Verilog-AMS LRM, 9.4,
    /// 9.7): a display task, a severity task, `$finish`, `$stop` or
    /// `$discontinuity`, or `$bound_step`. For a task that reports, the
    /// arguments are typed; the message is its literal text and its
    /// arguments, each with the format a string before it gives it.
    fn task(&mut self, task: &ast::SystemTask, span: Span) -> StmtKind {
        let name = task.name.name.as_str();
        if name == "$bound_step" {
            return self.bound_step(&task.args, span);
        }
        if name == "$limit" {
            self.error(
                Kind::InvalidCall,
                task.name.span,
                "`$limit` is a system function and stands in an expression, as in `vd = $limit(V(a, c), \"pnjlim\", vte, vcrit);`",
            );
            return StmtKind::Invalid;
        }
        let Some(kind) = TaskKind::from_name(name) else {
            self.error(
                Kind::Unsupported,
                task.name.span,
                format!("the semantic stage does not lower a call of `{name}` yet"),
            );
            return StmtKind::Invalid;
        };
        let mut finish_number = None;
        if kind == TaskKind::Discontinuity {
            return self.discontinuity(&task.args, span);
        }
        // `$finish` and `$stop` take the number of the diagnostics they
        // print. Keep the expression for its effects even though OSDI omits the level.
        if matches!(kind, TaskKind::Finish | TaskKind::Stop) {
            if task.args.len() > 1 {
                self.error(
                    Kind::InvalidCall,
                    span,
                    format!(
                        "`{name}` takes at most 1 argument, the number of the diagnostics, found {}",
                        task.args.len()
                    ),
                );
                return StmtKind::Invalid;
            }
            if let Some(arg) = task.args.first() {
                if matches!(arg.kind, ast::ExprKind::Str(_)) {
                    self.error(
                        Kind::TypeMismatch,
                        arg.span,
                        format!("the argument of `{name}` is the number of the diagnostics, an integer, as in `{name}(1)`"),
                    );
                    return StmtKind::Invalid;
                }
                let number = self.expr(arg);
                if number.is_invalid() {
                    return StmtKind::Invalid;
                }
                finish_number = Some(Box::new(number));
            }
            return StmtKind::Task(Task {
                argument_steps: ArgumentSteps::default(),
                kind,
                finish_number,
                parts: Vec::new(),
                newline: kind != TaskKind::Write,
                span,
            });
        }
        let mut args = &task.args[..];
        if kind == TaskKind::Fatal && !args.is_empty() {
            // The first argument is the finish number, unless the message
            // starts at once (9.7.3).
            if !matches!(args[0].kind, ast::ExprKind::Str(_)) {
                let number = self.expr(&args[0]);
                if number.is_invalid() {
                    return StmtKind::Invalid;
                }
                if number.ty == Type::Real {
                    self.error(
                        Kind::TypeMismatch,
                        args[0].span,
                        "the first argument of `$fatal` is the finish number, 0, 1 or 2",
                    );
                    return StmtKind::Invalid;
                }
                finish_number = Some(Box::new(number));
                args = &args[1..];
            }
        }
        // Each format specification takes its place in the message at once,
        // and the argument after its string fills it: `pending` holds the
        // places yet to fill, in order.
        let mut parts = Vec::new();
        let mut pending = Vec::new();
        for arg in args {
            match &arg.kind {
                ast::ExprKind::Str(text) => {
                    if !self.format(text, arg.span, &mut parts, &mut pending) {
                        return StmtKind::Invalid;
                    }
                }
                _ => {
                    let value = self.expr(arg);
                    if value.is_invalid() {
                        continue;
                    }
                    match pending.first().copied() {
                        None => parts.push(Part::Argument {
                            value,
                            format: Format::Default,
                        }),
                        Some(index) => {
                            pending.remove(0);
                            let Part::Argument {
                                value: place,
                                format,
                            } = &mut parts[index]
                            else {
                                unreachable!("a format specification holds an argument's place")
                            };
                            // A real format displays an integer as a real.
                            *place = match (&*format, value.ty) {
                                (Format::Real(_), Type::Integer) => convert(Type::Real, value),
                                _ => value,
                            };
                        }
                    }
                }
            }
        }
        if let Some(index) = pending.first() {
            let Part::Argument { value, .. } = &parts[*index] else {
                unreachable!("a format specification holds an argument's place")
            };
            self.error(
                Kind::InvalidCall,
                value.span,
                "a format specification has no argument: for each % in a string, an expression follows it",
            );
            return StmtKind::Invalid;
        }
        StmtKind::Task(Task {
            argument_steps: ArgumentSteps::default(),
            kind,
            finish_number,
            parts,
            newline: kind != TaskKind::Write,
            span,
        })
    }

    /// `$discontinuity [ ( n ) ]`: the model may be discontinuous where the
    /// task stands, and `n`, a constant integer, is a hint to the time-step
    /// control of the simulator (Accellera Verilog-AMS LRM, clause 9). The
    /// hint is typed and not kept: OSDI v0.3 has no field or flag that
    /// carries a discontinuity, so the library tells the simulator nothing.
    fn discontinuity(&mut self, args: &[ast::Expr], span: Span) -> StmtKind {
        if args.len() > 1 {
            self.error(
                Kind::InvalidCall,
                span,
                format!(
                    "`$discontinuity` takes at most 1 argument, a constant integer, found {}",
                    args.len()
                ),
            );
            return StmtKind::Invalid;
        }
        if let Some(arg) = args.first() {
            let hint = self.expr(arg);
            if hint.is_invalid() {
                return StmtKind::Invalid;
            }
            if !is_constant(&hint) {
                self.error(
                    Kind::InvalidCall,
                    arg.span,
                    "the argument of `$discontinuity` shall be a constant integer expression, as in `$discontinuity(3)`",
                );
                return StmtKind::Invalid;
            }
            if hint.ty == Type::Real {
                self.error(
                    Kind::TypeMismatch,
                    arg.span,
                    "the argument of `$discontinuity` is a constant integer, found a real",
                );
                return StmtKind::Invalid;
            }
            // The value, with each parameter at its default, is checked
            // before the hint is dropped.
            let invalid = match evaluate(&self.module.params, &hint) {
                Ok(Number::Int(order)) if order < -1 => Some(format!(
                    "the argument of `$discontinuity` is a non-negative integer or -1, found {order}"
                )),
                Err(Some(outside)) => Some(outside.message.to_owned()),
                _ => None,
            };
            if let Some(message) = invalid {
                self.error(Kind::InvalidCall, arg.span, message);
                return StmtKind::Invalid;
            }
        }
        StmtKind::Task(Task {
            argument_steps: ArgumentSteps::default(),
            kind: TaskKind::Discontinuity,
            finish_number: None,
            parts: Vec::new(),
            newline: false,
            span,
        })
    }

    /// `$bound_step(expr)`: the largest time step the simulator may take
    /// from where the statement stands, in seconds (Accellera Verilog-AMS
    /// LRM, clause 9), with its value converted to a real.
    fn bound_step(&mut self, args: &[ast::Expr], span: Span) -> StmtKind {
        let [arg] = args else {
            self.error(
                Kind::InvalidCall,
                span,
                format!(
                    "`$bound_step` takes 1 argument, the largest time step, found {}",
                    args.len()
                ),
            );
            return StmtKind::Invalid;
        };
        let value = convert(Type::Real, self.expr(arg));
        if value.is_invalid() {
            return StmtKind::Invalid;
        }
        // A step the text itself makes negative is an error; one that
        // depends on a parameter or the bias is known only as it runs.
        if evaluate(&[], &value).is_ok_and(|step| as_real(step) < 0.0) {
            self.error(
                Kind::InvalidCall,
                arg.span,
                "the argument of `$bound_step` shall not be negative",
            );
            return StmtKind::Invalid;
        }
        StmtKind::BoundStep {
            argument_steps: ArgumentSteps::default(),
            value,
        }
    }

    /// The text of a string argument of a task (Accellera Verilog-AMS LRM,
    /// 9.4.2, 9.4.3): its literal text, and the format each `%` gives an
    /// argument after the string, which waits in `pending`. A specification
    /// this stage does not write, or none at all after a `%`, is reported
    /// where the string stands, and `false` is given.
    fn format(
        &mut self,
        text: &str,
        span: Span,
        parts: &mut Vec<Part>,
        pending: &mut Vec<usize>,
    ) -> bool {
        let mut literal = String::new();
        let mut rest = text;
        while let Some(at) = rest.find('%') {
            let (before, after) = rest.split_at(at);
            literal.push_str(before);
            let spec = &after[1..];
            if let Some(after) = spec.strip_prefix('%') {
                literal.push('%');
                rest = after;
                continue;
            }
            // `%m` takes no argument (Accellera Verilog-AMS LRM, 9.4.3,
            // Table 9-22). OSDI v0.3 gives a library no way to ask for the
            // name of an instance, so the module's name stands for it.
            if let Some(after) = spec.strip_prefix(['m', 'M']) {
                if !literal.is_empty() {
                    parts.push(Part::Text(std::mem::take(&mut literal)));
                }
                parts.push(Part::ModuleName);
                rest = after;
                continue;
            }
            let flags = spec
                .chars()
                .take_while(|c| matches!(c, '-' | '+' | ' ' | '#' | '0'))
                .count();
            let (width, suffix) = format_digits(&spec[flags..]);
            let (precision, suffix) = match suffix.strip_prefix('.') {
                Some(tail) => format_digits(tail),
                None => ("", suffix),
            };
            // Bound the work of formatting one model-supplied numeric field,
            // including the sizing pass in vsnprintf.
            const MAX_FORMAT_FIELD: u32 = 4096;
            for field in [width, precision] {
                if !field.is_empty() && !field.parse::<u32>().is_ok_and(|n| n <= MAX_FORMAT_FIELD) {
                    self.error(
                        Kind::Unsupported,
                        span,
                        format!("message format width and precision must each be at most {MAX_FORMAT_FIELD}"),
                    );
                    return false;
                }
            }
            let Some(conversion) = suffix.chars().next() else {
                self.error(
                    Kind::InvalidCall,
                    span,
                    "a `%` ends the string, and no format specification follows it",
                );
                return false;
            };
            let modifiers = &spec[..spec.len() - suffix.len()];
            let lower = conversion.to_ascii_lowercase();
            let format = match lower {
                'd' | 'h' | 'o' => Format::Integer(format!(
                    "%{modifiers}{}",
                    match lower {
                        'd' => "lld",
                        'h' => "llx",
                        _ => "llo",
                    }
                )),
                'e'..='g' => Format::Real(format!("%{modifiers}{conversion}")),
                _ => {
                    self.error(
                        Kind::Unsupported,
                        span,
                        format!(
                            "the semantic stage does not write the format specification `%{conversion}` yet: `%d`, `%h`, `%o`, `%e`, `%f` and `%g` are written, in either case, with the flags, width and precision of C, and a bare `%m`"
                        ),
                    );
                    return false;
                }
            };
            if !literal.is_empty() {
                parts.push(Part::Text(std::mem::take(&mut literal)));
            }
            pending.push(parts.len());
            parts.push(Part::Argument {
                value: Expr::invalid(span),
                format,
            });
            rest = &suffix[conversion.len_utf8()..];
        }
        literal.push_str(rest);
        if !literal.is_empty() {
            parts.push(Part::Text(literal));
        }
        true
    }

    /// A sequential block (Accellera Verilog-AMS LRM, 5.3.1): a scope of
    /// its own for the parameters and variables it declares (5.3.2). An
    /// analog function shall not use a named block (4.7.1).
    fn block(&mut self, block: &ast::Block) -> StmtKind {
        if let (Some(_), Some(name)) = (self.in_function, &block.name) {
            self.error(
                Kind::InvalidContext,
                name.span,
                format!(
                    "an analog function shall not use a named block, and `{}` is one (4.7.1)",
                    name.name
                ),
            );
        }
        self.bindings.push(HashMap::new());
        for declaration in &block.declarations {
            match declaration {
                ast::BlockItem::Parameter(decl) => self.parameters(decl),
                ast::BlockItem::Variable(decl) => self.variables(decl),
            }
        }
        let statements = block
            .statements
            .iter()
            .map(|stmt| self.statement(stmt))
            .collect();
        self.bindings.pop();
        StmtKind::Block(statements)
    }

    /// An assignment to a variable (Accellera Verilog-AMS LRM, 5.7).
    fn assignment(&mut self, target: &Ident, value: &ast::Expr) -> StmtKind {
        let variable = match self.lookup(&target.name) {
            Some(Binding::Var(id)) => Some(id),
            Some(Binding::Param(id)) => {
                let what = if self.module.params[id.0].local {
                    "local parameter"
                } else {
                    "parameter"
                };
                self.error(
                    Kind::InvalidAssignment,
                    target.span,
                    format!(
                        "`{}` is a {what} and cannot be assigned to: only a variable can",
                        target.name
                    ),
                );
                None
            }
            Some(Binding::Function(_)) => {
                self.error(
                    Kind::InvalidAssignment,
                    target.span,
                    format!(
                        "`{0}` is an analog function: assign to a variable, and give `{0}` its value inside the function",
                        target.name
                    ),
                );
                None
            }
            Some(Binding::Node(_)) => {
                self.error(
                    Kind::InvalidAssignment,
                    target.span,
                    format!(
                        "`{}` is a net and cannot be assigned to: only a variable can",
                        target.name
                    ),
                );
                None
            }
            Some(Binding::Branch(_)) => {
                self.error(
                    Kind::InvalidAssignment,
                    target.span,
                    format!(
                        "`{}` is a branch and cannot be assigned to: only a variable can",
                        target.name
                    ),
                );
                None
            }
            None => {
                let message = self
                    .alias_use(&target.name)
                    .unwrap_or_else(|| format!("`{}` is not a declared variable", target.name));
                self.error(Kind::Undeclared, target.span, message);
                None
            }
        };
        let value = self.expr(value);
        let Some(variable) = variable else {
            return StmtKind::Invalid;
        };
        let ty = self.module.vars[variable.0].ty;
        StmtKind::Assignment {
            target: variable,
            value: convert(ty, value),
        }
    }

    /// A contribution to a branch (Accellera Verilog-AMS LRM, 5.6.1): its
    /// value, and the noise sources it adds to a flow (4.6.4). It stands
    /// in no `analog initial` block (5.2.1), in no analog function (4.7.1)
    /// and in no loop (5.9).
    fn contribution(&mut self, contribution: &ast::Contribution, span: Span) -> StmtKind {
        let outside = if self.in_initial {
            Some("an `analog initial` block")
        } else if self.in_event {
            Some("an `@(initial_step)` block")
        } else if self.in_function.is_some() {
            Some("an analog function")
        } else if self.loops > 0 {
            Some("a loop")
        } else {
            None
        };
        if let Some(outside) = outside {
            self.error(
                Kind::InvalidContext,
                span,
                format!("a contribution shall not stand in {outside}"),
            );
            return StmtKind::Invalid;
        }
        let target = self.access(
            &contribution.target.function,
            &contribution.target.branch,
            contribution.target.span,
        );
        let added = self.added(&contribution.value);
        let value = added.value.map(|value| convert(Type::Real, value));
        let Some(target) = target else {
            return StmtKind::Invalid;
        };
        if self.module.branches[target.branch.0].kind == BranchKind::Port {
            self.error(
                Kind::InvalidContext,
                target.span,
                "a port branch is a flow probe and takes no contribution",
            );
            return StmtKind::Invalid;
        }
        if !added.noise.is_empty() && target.side != Side::Flow {
            for source in &added.noise {
                self.error(
                    Kind::InvalidContext,
                    source.span,
                    format!(
                        "a noise source is contributed to the flow of a branch, not to its potential: `{}` on the left of `<+` accesses the potential",
                        contribution.target.function.name
                    ),
                );
            }
            return StmtKind::Invalid;
        }
        self.usage.entry(target.branch).or_default().source = true;
        StmtKind::Contribution {
            target,
            value,
            noise: added.noise,
        }
    }

    /// What a contribution adds (Accellera Verilog-AMS LRM, 4.6.4): the sum
    /// of the terms of its value that hold no noise function, and the noise
    /// sources its other terms are. A noise function is added, never
    /// subtracted.
    fn added(&mut self, expr: &ast::Expr) -> Added {
        match &expr.kind {
            ast::ExprKind::Binary {
                op: op @ (BinaryOp::Add | BinaryOp::Sub),
                lhs,
                rhs,
            } => {
                let mut left = self.added(lhs);
                let right = self.added(rhs);
                if *op == BinaryOp::Sub {
                    for source in &right.noise {
                        self.error(
                            Kind::InvalidContext,
                            source.span,
                            "a noise function is added to the flow of a branch and is not subtracted from it",
                        );
                    }
                } else {
                    left.noise.extend(right.noise);
                }
                // A noise-only operand is zero in the residual, but its
                // real type still promotes the other operand at this join.
                left.value = match (left.value, right.value) {
                    (None, None) => None,
                    (Some(value), None) => Some(convert(Type::Real, value)),
                    (None, Some(rhs)) => {
                        let rhs = convert(Type::Real, rhs);
                        if *op == BinaryOp::Sub {
                            Some(self.unary(UnaryOp::Minus, rhs, expr.span))
                        } else {
                            Some(rhs)
                        }
                    }
                    (Some(lhs), Some(rhs)) => Some(self.joined(*op, lhs, rhs, expr.span)),
                };
                left
            }
            _ => match self.term(expr) {
                Term::Plain(term) => Added {
                    value: Some(self.expr(term)),
                    noise: Vec::new(),
                },
                Term::Noise(term) => Added {
                    value: None,
                    noise: self.noise_source(term).into_iter().collect(),
                },
                Term::Bad => Added {
                    value: None,
                    noise: Vec::new(),
                },
            },
        }
    }

    /// One term of the value of a contribution: an expression that holds no
    /// noise function, a noise function with the factors multiplying it, or
    /// one already reported.
    fn term<'a>(&mut self, expr: &'a ast::Expr) -> Term<'a> {
        use ast::ExprKind::{Binary, Unary};
        let noise = |expr: &ast::Expr| noise_term(expr).is_some();
        let reported = match &expr.kind {
            Binary {
                op: BinaryOp::Mul,
                lhs,
                rhs,
            } if noise(lhs) && noise(rhs) => {
                "two noise functions are multiplied: a noise function is multiplied by factors alone"
            }
            Binary {
                op: BinaryOp::Div,
                rhs,
                ..
            } if noise(rhs) => {
                "a noise function stands in a denominator: it is multiplied by factors alone"
            }
            Binary {
                op: BinaryOp::Div,
                lhs,
                ..
            } if noise(lhs) => {
                "a noise function is divided by an expression: multiply it by the reciprocal instead, as in `(1.0 / k) * white_noise(p)`"
            }
            Unary {
                op: UnaryOp::Minus,
                operand,
            } if noise(operand) => {
                "a noise function is negated: its density is the same without the `-`"
            }
            _ => {
                return match noise_term(expr) {
                    Some(term) => Term::Noise(term),
                    None => Term::Plain(expr),
                };
            }
        };
        self.error(Kind::InvalidContext, expr.span, reported);
        Term::Bad
    }

    /// Types the call of a noise function and the factors multiplying it
    /// (Accellera Verilog-AMS LRM, 4.6.4), or reports it and gives `None`.
    fn noise_source(&mut self, term: NoiseTerm<'_>) -> Option<NoiseSource> {
        let NoiseTerm {
            factors,
            function,
            args,
            span,
        } = term;
        let name = function.as_str();
        let (least, most) = function.arity();
        if !(least..=most).contains(&args.len()) {
            self.error(
                Kind::InvalidCall,
                span,
                format!(
                    "`{name}` takes from {least} to {most} arguments, found {}",
                    args.len()
                ),
            );
            return None;
        }
        // The last argument a call may have is the name of the source.
        let (operands, given) = if args.len() == most {
            let (last, rest) = args.split_last().expect("at least one argument");
            let ast::ExprKind::Str(text) = &last.kind else {
                self.error(
                    Kind::TypeMismatch,
                    last.span,
                    format!(
                        "the last argument of `{name}` is the name of the noise source, a string, as in `white_noise(p, \"thermal\")`"
                    ),
                );
                return None;
            };
            (rest, Some(text.clone()))
        } else {
            (args, None)
        };
        let (power, exponent, table) = if function.is_table() {
            // A table gives the power; there is none of its own.
            (None, None, self.noise_table(function, &operands[0])?)
        } else {
            let mut checked = Vec::with_capacity(operands.len());
            for operand in operands {
                let operand = convert(Type::Real, self.expr(operand));
                if operand.is_invalid() {
                    return None;
                }
                checked.push(operand);
            }
            let mut checked = checked.into_iter();
            let power = checked.next().expect("the arity gives a power");
            let exponent = checked.next();
            debug_assert!(checked.next().is_none());
            (Some(power), exponent, Vec::new())
        };
        let mut factor = None;
        for operand in factors {
            let operand = convert(Type::Real, self.expr(operand));
            if operand.is_invalid() {
                return None;
            }
            factor = Some(match factor {
                None => operand,
                Some(lhs) => self.joined(BinaryOp::Mul, lhs, operand, span),
            });
        }
        Some(NoiseSource {
            function,
            name: given,
            power,
            exponent,
            table,
            factor,
            span,
        })
    }

    /// Does this guard depend only on simulation-constant inputs (4.5.15)?
    /// An output actual is a destination and supplies no input value.
    fn is_static(&self, expr: &Expr) -> bool {
        constant_with(expr, |function, args| match function {
            Function::User(id) => {
                let signature = &self.signatures[id.0];
                signature.static_with_static_args
                    && args
                        .iter()
                        .zip(&signature.arguments)
                        .all(|(arg, (direction, _))| {
                            *direction == Direction::Output || self.is_static(arg)
                        })
            }
            _ => {
                static_intrinsic(function, args.len()) && args.iter().all(|arg| self.is_static(arg))
            }
        })
    }

    /// The table a `noise_table` or `noise_table_log` call reads (Accellera
    /// Verilog-AMS LRM, 4.6.4.3, 4.6.4.4): the assignment pattern written
    /// inline, `'{f1, p1, f2, p2, ...}`, as its points sorted by frequency.
    /// `None`, reported where it stands, for any other input, for a pattern
    /// that is empty or holds an odd number of entries, and for one with a
    /// point the compiler refuses. Each entry is evaluated here, so it shall
    /// read no parameter: a table fixed at a default would stay stale under
    /// an override.
    fn noise_table(
        &mut self,
        function: NoiseFunction,
        input: &ast::Expr,
    ) -> Option<Vec<NoisePoint>> {
        let name = function.as_str();
        let ast::ExprKind::List(entries) = &input.kind else {
            if !input.is_missing() {
                let unsupported = if matches!(input.kind, ast::ExprKind::Str(_)) {
                    "a file"
                } else {
                    "an array or another expression"
                };
                self.error(
                    Kind::Unsupported,
                    input.span,
                    format!(
                        "the input of `{name}` shall be a table of frequencies and powers written inline, as in `{name}('{{1.0, 1e-20, 1e3, 1e-22}})` (Accellera Verilog-AMS LRM, 4.6.4.3): the compiler does not support {unsupported} as the input"
                    ),
                );
            }
            return None;
        };
        if entries.is_empty() {
            self.error(
                Kind::InvalidCall,
                input.span,
                format!(
                    "the table of `{name}` is empty: it shall hold a frequency and the power at it, at the least"
                ),
            );
            return None;
        }
        if entries.len() % 2 != 0 {
            self.error(
                Kind::InvalidCall,
                input.span,
                format!(
                    "the table of `{name}` holds {} entries, an odd number: each frequency is followed by the power at it",
                    entries.len()
                ),
            );
            return None;
        }
        let mut points: Vec<(NoisePoint, Span)> = Vec::with_capacity(entries.len() / 2);
        let mut complete = true;
        for pair in entries.chunks(2) {
            let frequency = self.table_entry(function, &pair[0], "frequency");
            let power = self.table_entry(function, &pair[1], "power");
            match (frequency, power) {
                (Some(frequency), Some(power)) => {
                    points.push((NoisePoint { frequency, power }, pair[0].span))
                }
                _ => complete = false,
            }
        }
        if !complete {
            return None;
        }
        // The pairs need not be written in order (4.6.4.3). The sort is
        // stable, so of two equal frequencies the one written later is
        // reported.
        points.sort_by(|a, b| a.0.frequency.total_cmp(&b.0.frequency));
        for neighbours in points.windows(2) {
            if neighbours[0].0.frequency == neighbours[1].0.frequency {
                self.error(
                    Kind::InvalidCall,
                    neighbours[1].1,
                    format!(
                        "the table of `{name}` gives the frequency {:?} twice: each frequency shall be given once",
                        neighbours[1].0.frequency
                    ),
                );
                return None;
            }
        }
        Some(points.into_iter().map(|(point, _)| point).collect())
    }

    /// Evaluate inline data without freezing an instance parameter at its default.
    fn constant_table_entry(
        &mut self,
        entry: &ast::Expr,
        name: &str,
        what: &str,
        clause: &str,
    ) -> Option<f64> {
        let typed = convert(Type::Real, self.expr(entry));
        if typed.is_invalid() {
            return None;
        }
        let value = match evaluate(&[], &typed) {
            Ok(number) => as_real(number),
            Err(reason) => {
                let (span, why) = match reason {
                    Some(outside) => (outside.span, outside.message),
                    None => (
                        entry.span,
                        "reads a parameter, a variable or a signal, whose value an instance or a solution gives",
                    ),
                };
                self.error(
                    Kind::Unsupported,
                    span,
                    format!(
                        "an entry of the table of `{name}` shall be a number, or an expression of numbers alone, as the compiler evaluates the table when it compiles the model (Accellera Verilog-AMS LRM, {clause}): this one {why}"
                    ),
                );
                return None;
            }
        };
        if !value.is_finite() {
            self.error(
                Kind::InvalidCall,
                entry.span,
                format!(
                    "the {what} {value:?} of the table of `{name}` is not a finite number (Accellera Verilog-AMS LRM, {clause})"
                ),
            );
            return None;
        }
        Some(value)
    }

    /// The value of one entry of a noise table (Accellera Verilog-AMS LRM,
    /// 4.6.4.3): a number, or an expression of numbers alone, which the
    /// compiler evaluates when it compiles the model. `None`, reported at
    /// the entry, when it cannot be evaluated then, when it is not finite
    /// or is negative, or when it is zero and `function` interpolates in
    /// its logarithm.
    fn table_entry(
        &mut self,
        function: NoiseFunction,
        entry: &ast::Expr,
        what: &str,
    ) -> Option<f64> {
        let name = function.as_str();
        let value = self.constant_table_entry(entry, name, what, "4.6.4.3")?;
        if value < 0.0 {
            self.error(
                Kind::InvalidCall,
                entry.span,
                format!(
                    "the {what} {value:?} of the table of `{name}` is negative: a frequency and a power shall not be (Accellera Verilog-AMS LRM, 4.6.4.3)"
                ),
            );
            return None;
        }
        if value == 0.0 && function == NoiseFunction::TableLog {
            self.error(
                Kind::InvalidCall,
                entry.span,
                format!(
                    "the {what} {value:?} of the table of `noise_table_log` is zero: the logarithm the table interpolates in is undefined there (Accellera Verilog-AMS LRM, 4.6.4.4)"
                ),
            );
            return None;
        }
        Some(value)
    }

    fn conditional_statement(&mut self, conditional: &ast::IfStmt) -> StmtKind {
        let outer = self.conditional;
        let arms = conditional
            .arms
            .iter()
            .map(|arm| {
                let condition = self.expr(&arm.condition);
                self.conditional |= !self.is_static(&condition);
                IfArm {
                    condition,
                    statement: self.statement(&arm.statement),
                }
            })
            .collect();
        let otherwise = conditional
            .otherwise
            .as_ref()
            .map(|stmt| Box::new(self.statement(stmt)));
        self.conditional = outer;
        StmtKind::If { arms, otherwise }
    }

    /// A case statement (Accellera Verilog-AMS LRM, 5.8.3). `casex` and
    /// `casez` compare bits, so they take integers alone; a real value
    /// compares with no integer expression, as rounding it would change
    /// what it is compared with.
    fn case_statement(&mut self, case: &ast::CaseStmt) -> StmtKind {
        let selector = self.expr(&case.selector);
        let bits = case.kind != CaseKind::Case;
        if bits && selector.ty == Type::Real && !selector.is_invalid() {
            self.error(
                Kind::TypeMismatch,
                selector.span,
                format!(
                    "the expression a `{}` compares with shall be an integer, found a real",
                    case.kind.as_str()
                ),
            );
        }
        // Every label is typed before any statement: whether a statement
        // runs under a constant condition depends on all of them.
        let labelled: Vec<Vec<Expr>> = case
            .items
            .iter()
            .map(|item| match item {
                ast::CaseItem::Labels { labels, .. } => labels
                    .iter()
                    .map(|label| {
                        let label = self.expr(label);
                        if label.is_invalid() || selector.is_invalid() {
                            return label;
                        }
                        if (bits || selector.ty == Type::Integer) && label.ty == Type::Real {
                            self.error(
                                Kind::TypeMismatch,
                                label.span,
                                format!(
                                    "a value a `{}` compares with shall be an integer, found a real",
                                    case.kind.as_str()
                                ),
                            );
                            return Expr::invalid(label.span);
                        }
                        // An integer value compares with a real
                        // expression as a real: that loses nothing.
                        convert(selector.ty, label)
                    })
                    .collect(),
                ast::CaseItem::Default(_) => Vec::new(),
            })
            .collect();
        let outer = self.conditional;
        self.conditional |= !self.is_static(&selector)
            || !labelled.iter().flatten().all(|label| self.is_static(label));
        let mut defaulted = false;
        let mut items = Vec::with_capacity(case.items.len());
        for (item, labels) in case.items.iter().zip(labelled) {
            match item {
                ast::CaseItem::Labels { statement, .. } => items.push(CaseItem::Labels {
                    labels,
                    statement: self.statement(statement),
                }),
                ast::CaseItem::Default(statement) => {
                    let statement = self.statement(statement);
                    if mem::replace(&mut defaulted, true) {
                        self.error(
                            Kind::Redeclared,
                            statement.span,
                            "a case statement takes one `default` item at most",
                        );
                    } else {
                        items.push(CaseItem::Default(statement));
                    }
                }
            }
        }
        self.conditional = outer;
        StmtKind::Case {
            kind: case.kind,
            selector,
            items,
        }
    }

    fn expr(&mut self, expr: &ast::Expr) -> Expr {
        let span = expr.span;
        match &expr.kind {
            ast::ExprKind::Number(Number::Int(value)) if i32::try_from(*value).is_err() => {
                self.error(
                    Kind::MalformedNumber,
                    span,
                    "decimal integer literal is outside the signed 32-bit range",
                );
                Expr::invalid(span)
            }
            ast::ExprKind::Number(number) => Expr::number(*number, span),
            ast::ExprKind::Inf => {
                self.error(
                    Kind::InvalidContext,
                    span,
                    "`inf` is only valid as a parameter range endpoint",
                );
                Expr::invalid(span)
            }
            ast::ExprKind::Str(_) => {
                self.error(
                    Kind::TypeMismatch,
                    span,
                    "a string is not an operand of an analog expression",
                );
                Expr::invalid(span)
            }
            ast::ExprKind::Ident(name) => self.identifier(name),
            // The magnitude of the minimum integer only fits with its minus.
            ast::ExprKind::Unary {
                op: UnaryOp::Minus,
                operand,
            } if matches!(
                operand.kind,
                ast::ExprKind::Number(Number::Int(2_147_483_648))
            ) =>
            {
                Expr {
                    kind: ExprKind::Const(Number::Int(i32::MIN.into())),
                    ty: Type::Integer,
                    span,
                }
            }
            ast::ExprKind::Unary { op, operand } => {
                let operand = self.expr(operand);
                self.unary(*op, operand, span)
            }
            ast::ExprKind::Binary { op, lhs, rhs } => self.binary(*op, lhs, rhs, span),
            ast::ExprKind::Conditional {
                condition,
                then,
                otherwise,
            } => self.conditional(condition, then, otherwise, span),
            ast::ExprKind::Call { callee, args } => self.call(callee, args, span),
            ast::ExprKind::PortAccess(access) => self.port_access(access),
            ast::ExprKind::List(_) => {
                self.error(
                    Kind::Unsupported,
                    span,
                    "an assignment pattern is supported only as inline data for `noise_table`, `noise_table_log` or `$table_model` (VAMS-2023 §4.2.14)",
                );
                Expr::invalid(span)
            }
            ast::ExprKind::Missing => Expr::invalid(span),
        }
    }

    /// A name on its own: a parameter or a variable (Accellera Verilog-AMS
    /// LRM, 3.4, 3.2), or a system function written without its empty
    /// argument list, as `$vt` (clause 9).
    fn identifier(&mut self, name: &Ident) -> Expr {
        let span = name.span;
        if name.name.starts_with('$') {
            return self.system_name(name);
        }
        match self.lookup(&name.name) {
            Some(Binding::Param(id)) => Expr {
                kind: ExprKind::Param(id),
                ty: self.module.params[id.0].ty,
                span,
            },
            Some(Binding::Var(id)) => {
                if self.in_declaration {
                    self.error(
                        Kind::InvalidContext,
                        span,
                        format!(
                            "`{}` is a variable and shall not be read in the initial value of a variable declaration: the value is in place before any assignment runs, so it shall be a constant or parameter expression",
                            name.name
                        ),
                    );
                    return Expr::invalid(span);
                }
                Expr {
                    kind: ExprKind::Var(id),
                    ty: self.module.vars[id.0].ty,
                    span,
                }
            }
            Some(Binding::Function(_)) => {
                self.error(
                    Kind::InvalidCall,
                    span,
                    format!(
                        "`{0}` is an analog function: call it, as in `{0}(x)`",
                        name.name
                    ),
                );
                Expr::invalid(span)
            }
            Some(Binding::Node(_)) => {
                self.error(
                    Kind::TypeMismatch,
                    span,
                    format!(
                        "`{0}` is a net and not a value: access it through an access function, as in `V({0})`",
                        name.name
                    ),
                );
                Expr::invalid(span)
            }
            Some(Binding::Branch(_)) => {
                self.error(
                    Kind::TypeMismatch,
                    span,
                    format!(
                        "`{0}` is a branch and not a value: access it through an access function, as in `V({0})`",
                        name.name
                    ),
                );
                Expr::invalid(span)
            }
            None => {
                if let Some(message) = self.alias_use(&name.name) {
                    self.error(Kind::Undeclared, span, message);
                } else if self.access_hidden(&name.name)
                    || self.access_function(&name.name).is_empty()
                {
                    let scope = if self.in_function.is_some() {
                        ": an analog function reads its arguments, its own variables and the parameters of the module alone (4.7.1)"
                    } else {
                        ""
                    };
                    self.error(
                        Kind::Undeclared,
                        span,
                        format!(
                            "`{}` is not a declared parameter or variable{scope}",
                            name.name
                        ),
                    );
                } else {
                    self.error(
                        Kind::TypeMismatch,
                        span,
                        format!(
                            "`{}` is an access function: apply it to a branch, as in `V(a, b)`",
                            name.name
                        ),
                    );
                }
                Expr::invalid(span)
            }
        }
    }

    fn system_name(&mut self, name: &Ident) -> Expr {
        let function = match name.name.as_str() {
            "$vt" => Some(Function::Vt),
            "$temperature" => Some(Function::Temperature),
            "$abstime" => Some(Function::Abstime),
            "$mfactor" => Some(Function::Mfactor),
            _ => None,
        };
        if let Some(function) = function {
            return self.intrinsic(function, &name.name, &[], name.span);
        }
        let message = match MathFunction::from_system_name(&name.name) {
            Some(function) => {
                let (_, most) = function.arity();
                let arguments = match most {
                    Some(1) => format!("{}(x)", name.name),
                    _ => format!("{}(x, y)", name.name),
                };
                format!(
                    "`{}` takes its argument{} in parentheses, as in `{arguments}`",
                    name.name,
                    if most == Some(1) { "" } else { "s" }
                )
            }
            None => match name.name.as_str() {
                "$param_given" => {
                    "`$param_given` takes the name of a parameter in parentheses, as in `$param_given(r)`"
                        .to_owned()
                }
                "$simparam" => {
                    "`$simparam` takes the name of a simulation parameter in parentheses, as in `$simparam(\"gmin\")`"
                        .to_owned()
                }
                "$port_connected" => {
                    "`$port_connected` takes the name of a port in parentheses, as in `$port_connected(p)`"
                        .to_owned()
                }
                "$bound_step" => {
                    "`$bound_step` is a system task and stands as a statement, as in `$bound_step(1e-6);`"
                        .to_owned()
                }
                "$limit" => {
                    "`$limit` takes its arguments in parentheses, as in `$limit(V(a, c), \"pnjlim\", vte, vcrit)`"
                        .to_owned()
                }
                "$discontinuity" => {
                    "`$discontinuity` is a system task and stands as a statement, as in `$discontinuity;`"
                        .to_owned()
                }
                _ => format!(
                    "`{}` is not a system function the stage reads: `$vt`, `$temperature`, `$abstime`, `$param_given`, `$simparam`, `$mfactor` and `$port_connected` are",
                    name.name
                ),
            },
        };
        self.error(Kind::InvalidCall, name.span, message);
        Expr::invalid(name.span)
    }

    fn unary(&mut self, op: UnaryOp, operand: Expr, span: Span) -> Expr {
        if operand.is_invalid() {
            return Expr::invalid(span);
        }
        let reduction = matches!(
            op,
            UnaryOp::ReduceAnd
                | UnaryOp::Nand
                | UnaryOp::ReduceOr
                | UnaryOp::Nor
                | UnaryOp::ReduceXor
                | UnaryOp::Xnor
        );
        if reduction && self.in_analog {
            return self.not_analog(op.as_str(), span);
        }
        let ty = match op {
            UnaryOp::Plus | UnaryOp::Minus => operand.ty,
            UnaryOp::LogicalNot => Type::Integer,
            UnaryOp::BitNot
            | UnaryOp::ReduceAnd
            | UnaryOp::Nand
            | UnaryOp::ReduceOr
            | UnaryOp::Nor
            | UnaryOp::ReduceXor
            | UnaryOp::Xnor => {
                if operand.ty == Type::Real {
                    self.error(
                        Kind::TypeMismatch,
                        operand.span,
                        format!(
                            "the operand of the unary `{}` shall be an integer, found a real",
                            op.as_str()
                        ),
                    );
                    return Expr::invalid(span);
                }
                Type::Integer
            }
        };
        Expr {
            kind: ExprKind::Unary {
                op,
                operand: Box::new(operand),
            },
            ty,
            span,
        }
    }

    fn not_analog(&mut self, operator: &str, span: Span) -> Expr {
        self.error(
            Kind::InvalidContext,
            span,
            format!("the operator `{operator}` shall not be used in an analog block"),
        );
        Expr::invalid(span)
    }

    fn binary(&mut self, op: BinaryOp, lhs: &ast::Expr, rhs: &ast::Expr, span: Span) -> Expr {
        let lhs = self.expr(lhs);
        let rhs = self.expr(rhs);
        self.joined(op, lhs, rhs, span)
    }

    /// The binary operation `op` over its typed operands `lhs` and `rhs`,
    /// both of one type.
    fn joined(&mut self, op: BinaryOp, lhs: Expr, rhs: Expr, span: Span) -> Expr {
        if lhs.is_invalid() || rhs.is_invalid() {
            return Expr::invalid(span);
        }
        if self.in_analog && matches!(op, BinaryOp::Ashl | BinaryOp::Ashr) {
            return self.not_analog(op.as_str(), span);
        }
        let (kind, ty) = match op {
            BinaryOp::Add
            | BinaryOp::Sub
            | BinaryOp::Mul
            | BinaryOp::Div
            | BinaryOp::Rem
            | BinaryOp::Pow => {
                let ty = unify(lhs.ty, rhs.ty);
                (
                    ExprKind::Binary {
                        op,
                        lhs: Box::new(convert(ty, lhs)),
                        rhs: Box::new(convert(ty, rhs)),
                    },
                    ty,
                )
            }
            BinaryOp::Lt
            | BinaryOp::Le
            | BinaryOp::Gt
            | BinaryOp::Ge
            | BinaryOp::Eq
            | BinaryOp::Ne => {
                let operands = unify(lhs.ty, rhs.ty);
                (
                    ExprKind::Binary {
                        op,
                        lhs: Box::new(convert(operands, lhs)),
                        rhs: Box::new(convert(operands, rhs)),
                    },
                    Type::Integer,
                )
            }
            BinaryOp::LogAnd | BinaryOp::LogOr => (
                ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                Type::Integer,
            ),
            BinaryOp::Shl
            | BinaryOp::Shr
            | BinaryOp::Ashl
            | BinaryOp::Ashr
            | BinaryOp::CaseEq
            | BinaryOp::CaseNe
            | BinaryOp::BitAnd
            | BinaryOp::BitXor
            | BinaryOp::BitXnor
            | BinaryOp::BitOr => {
                let real = if lhs.ty == Type::Real {
                    Some(&lhs)
                } else if rhs.ty == Type::Real {
                    Some(&rhs)
                } else {
                    None
                };
                if let Some(real) = real {
                    self.error(
                        Kind::TypeMismatch,
                        real.span,
                        format!(
                            "the operands of `{}` shall be integers, found a real",
                            op.as_str()
                        ),
                    );
                    return Expr::invalid(span);
                }
                (
                    ExprKind::Binary {
                        op,
                        lhs: Box::new(lhs),
                        rhs: Box::new(rhs),
                    },
                    Type::Integer,
                )
            }
        };
        Expr { kind, ty, span }
    }

    fn conditional(
        &mut self,
        condition: &ast::Expr,
        then: &ast::Expr,
        otherwise: &ast::Expr,
        span: Span,
    ) -> Expr {
        let condition = self.expr(condition);
        let outer = self.conditional;
        self.conditional |= !self.is_static(&condition);
        let then = self.expr(then);
        let otherwise = self.expr(otherwise);
        self.conditional = outer;
        if condition.is_invalid() || then.is_invalid() || otherwise.is_invalid() {
            return Expr::invalid(span);
        }
        let ty = unify(then.ty, otherwise.ty);
        Expr {
            kind: ExprKind::Conditional {
                condition: Box::new(condition),
                then: Box::new(convert(ty, then)),
                otherwise: Box::new(convert(ty, otherwise)),
            },
            ty,
            span,
        }
    }

    fn call(&mut self, callee: &Ident, args: &[ast::Expr], span: Span) -> Expr {
        // A declaration of the module hides an access function (3.13.2).
        if !self.access_function(&callee.name).is_empty() && !self.access_hidden(&callee.name) {
            return self.access_call(callee, args, span);
        }
        // Inside its own body, the name of a function is the variable it
        // returns through (4.7.2.1), and a call of that name calls the
        // function itself.
        let itself = self
            .in_function
            .filter(|id| self.signatures[id.0].name.name == callee.name)
            .map(Binding::Function);
        if let Some(Binding::Function(id)) = itself.or_else(|| self.lookup(&callee.name)) {
            return self.user_call(id, args, span);
        }
        let mut function = None;
        let mut unread = None;
        if let Some(keyword) = Keyword::lookup(&callee.name) {
            if let Some(found) = MathFunction::from_keyword(keyword) {
                function = Some(Function::Math(found));
            } else if let Some(found) = AnalogOperator::from_keyword(keyword) {
                function = Some(Function::Operator(found));
            } else if let Some(found) = NoiseFunction::from_keyword(keyword) {
                // The contributions take noise functions apart, in `added`.
                self.error(
                    Kind::InvalidContext,
                    span,
                    format!(
                        "`{}` is a noise function, which stands in a contribution to a flow alone, added to it or multiplied by factors, as in `I(a, b) <+ k * white_noise(p)`",
                        found.as_str()
                    ),
                );
                return Expr::invalid(span);
            } else if unread_callee(keyword) {
                unread = Some(keyword.as_str());
            }
        }
        // A mathematical function is also called with `$` before its
        // keyword (4.3), and `log` as `$log10`.
        if function.is_none() {
            function = MathFunction::from_system_name(&callee.name).map(Function::Math);
        }
        if function.is_none() && callee.name.starts_with('$') {
            match callee.name.as_str() {
                "$vt" => function = Some(Function::Vt),
                "$temperature" => function = Some(Function::Temperature),
                "$abstime" => function = Some(Function::Abstime),
                "$param_given" => return self.param_given(args, span),
                "$simparam" => return self.sim_param(args, span),
                "$table_model" => return self.table_model(args, span),
                "$mfactor" => function = Some(Function::Mfactor),
                "$port_connected" => return self.port_connected(args, span),
                "$limit" => return self.limit(args, span),
                other => unread = Some(other),
            }
        }
        if let Some(name) = unread {
            self.error(
                Kind::Unsupported,
                span,
                format!("the semantic stage does not lower a call of `{name}` yet"),
            );
            return Expr::invalid(span);
        }
        let Some(function) = function else {
            let what = match self.lookup(&callee.name) {
                Some(Binding::Param(_)) => "is a parameter",
                Some(Binding::Var(_)) => "is a variable",
                Some(Binding::Node(_)) => "is a net",
                Some(Binding::Branch(_)) => "is a branch",
                Some(Binding::Function(_)) => "is an analog function",
                None => "is not a function of the language",
            };
            self.error(
                Kind::InvalidCall,
                callee.span,
                format!(
                    "`{}` {what}: the analog block calls an access function, a mathematical function, an analog operator, a system function or an analog function of the module",
                    callee.name
                ),
            );
            return Expr::invalid(span);
        };
        self.intrinsic(function, &callee.name, args, span)
    }

    /// Types the call of the analog user-defined function `id` of the
    /// module (Accellera Verilog-AMS LRM, 4.7.3): one argument for each of
    /// its arguments, in the order they are declared, and a variable alone
    /// where the argument it binds is an `output` or an `inout` one, which
    /// the function assigns to (4.7.2.2, 4.7.2.3).
    fn user_call(&mut self, id: FunctionId, args: &[ast::Expr], span: Span) -> Expr {
        let Signature {
            name,
            returns,
            arguments,
            ..
        } = self.signatures[id.0].clone();
        // Calls are inlined into analog blocks alone, and an initial value
        // is no part of one.
        if self.in_declaration {
            self.error(
                Kind::InvalidContext,
                span,
                format!(
                    "the analog function `{}` shall not be called in the initial value of a variable declaration: call it in an `analog initial` block",
                    name.name
                ),
            );
            return Expr::invalid(span);
        }
        if self.signatures[id.0].reads_abstime {
            if let Some(context) = self.setup_context() {
                self.error(
                    Kind::InvalidContext,
                    span,
                    format!(
                        "`{}` reads `$abstime`, which is unavailable {context}",
                        name.name
                    ),
                );
                return Expr::invalid(span);
            }
        }
        let miscounted = args.len() != arguments.len();
        if miscounted {
            let expected = arguments.len();
            self.error(
                Kind::InvalidCall,
                span,
                format!(
                    "`{}` takes {expected} argument{}, found {}",
                    name.name,
                    if expected == 1 { "" } else { "s" },
                    args.len()
                ),
            );
        }
        let mut checked = Vec::with_capacity(args.len());
        for (index, ((direction, formal), actual)) in arguments.iter().zip(args).enumerate() {
            if *direction == Direction::Input {
                checked.push(self.expr(actual));
                continue;
            }
            let what = match direction {
                Direction::Output => "output",
                Direction::Inout => "inout",
                Direction::Input => unreachable!("an input argument"),
            };
            match &actual.kind {
                ast::ExprKind::Ident(ident)
                    if matches!(self.lookup(&ident.name), Some(Binding::Var(_))) =>
                {
                    checked.push(self.expr(actual));
                }
                _ => {
                    self.error(
                        Kind::TypeMismatch,
                        actual.span,
                        format!(
                            "argument {} of `{}` is its {what} argument `{}`, which takes a variable alone, as the function assigns to it",
                            index + 1,
                            name.name,
                            formal.name
                        ),
                    );
                    checked.push(Expr::invalid(actual.span));
                }
            }
        }
        if miscounted || checked.iter().any(Expr::is_invalid) {
            return Expr::invalid(span);
        }
        Expr {
            kind: ExprKind::Call {
                function: Function::User(id),
                args: checked,
            },
            ty: returns,
            span,
        }
    }

    /// Types the arguments of an intrinsic call and the call itself, which
    /// the source writes `written`.
    fn intrinsic(
        &mut self,
        function: Function,
        written: &str,
        args: &[ast::Expr],
        span: Span,
    ) -> Expr {
        let (least, most) = function.arity();
        let name = written;
        let miscounted = args.len() < least || most.is_some_and(|most| args.len() > most);
        if miscounted {
            let expected = match most {
                Some(most) if most == least => {
                    format!("{least} argument{}", if least == 1 { "" } else { "s" })
                }
                Some(most) => format!("from {least} to {most} arguments"),
                None => format!(
                    "at least {least} argument{}",
                    if least == 1 { "" } else { "s" }
                ),
            };
            self.error(
                Kind::InvalidCall,
                span,
                format!("`{name}` takes {expected}, found {}", args.len()),
            );
        }
        if function == Function::Abstime {
            if let Some(context) = self.setup_context().or(self
                .in_parameter_expr
                .then_some("in a parameter default or range"))
            {
                self.error(
                    Kind::InvalidContext,
                    span,
                    format!("`$abstime` is unavailable {context}"),
                );
                return Expr::invalid(span);
            }
        }
        // Select the integer or real overload before promoting the arguments.
        let overloaded = matches!(
            function,
            Function::Math(MathFunction::Abs | MathFunction::Min | MathFunction::Max)
        );
        let mut checked = Vec::with_capacity(args.len());
        for (index, arg) in args.iter().enumerate() {
            let tolerance = matches!(
                (function, index),
                (Function::Operator(AnalogOperator::Ddt), 1)
                    | (Function::Operator(AnalogOperator::Idt), 3)
            );
            let nature = match &arg.kind {
                ast::ExprKind::Ident(name) if tolerance && self.lookup(&name.name).is_none() => {
                    find_nature(&self.natures, &name.name)
                }
                _ => None,
            };
            if let Some(nature) = nature {
                checked.push(Expr {
                    kind: ExprKind::Nature(nature),
                    ty: Type::Real,
                    span: arg.span,
                });
                continue;
            }
            let arg = self.expr(arg);
            let arg = if arg.is_invalid() {
                arg
            } else {
                match function.argument(index) {
                    Argument::Real if overloaded => arg,
                    Argument::Real => convert(Type::Real, arg),
                    Argument::Integer if arg.ty == Type::Real => {
                        self.error(
                            Kind::TypeMismatch,
                            arg.span,
                            format!(
                                "argument {} of `{name}` shall be an integer, found a real",
                                index + 1
                            ),
                        );
                        Expr::invalid(arg.span)
                    }
                    Argument::Integer => arg,
                    Argument::Probe if self.across_two_unknowns(&arg) => {
                        self.error(
                            Kind::TypeMismatch,
                            arg.span,
                            format!(
                                "argument {} of `{name}` shall be one unknown, the potential of a net or the flow of a branch, found a potential difference",
                                index + 1
                            ),
                        );
                        Expr::invalid(arg.span)
                    }
                    Argument::Probe if matches!(arg.kind, ExprKind::Probe(_)) => arg,
                    Argument::Probe => {
                        self.error(
                            Kind::TypeMismatch,
                            arg.span,
                            format!(
                                "argument {} of `{name}` shall be an access function applied to a branch, as in `V(a)` or `I(ab)`",
                                index + 1
                            ),
                        );
                        Expr::invalid(arg.span)
                    }
                }
            };
            checked.push(arg);
        }
        if let Function::Operator(operator) = function {
            // An analog operator keeps a state from one evaluation to the
            // next (4.5.15): it stands in an analog block alone, outside
            // every loop, and under a constant condition alone, `ddx`
            // excepted, which keeps no state.
            let context = match self.setup_context() {
                Some(context) => Some(context),
                None if self.in_function.is_some() => Some("in an analog function"),
                None if self.loops > 0 => Some("in a loop"),
                None if self.conditional && operator != AnalogOperator::Ddx => {
                    Some("under a condition that is not constant")
                }
                None => None,
            };
            if let Some(context) = context {
                self.error(
                    Kind::InvalidContext,
                    span,
                    format!("the analog operator `{name}` shall not be used {context}"),
                );
                return Expr::invalid(span);
            }
        }
        if miscounted || checked.iter().any(Expr::is_invalid) {
            return Expr::invalid(span);
        }
        // `abs`, `min` and `max` of integers are integers (4.3.1).
        let mut ty = Type::Real;
        if overloaded {
            ty = checked
                .iter()
                .fold(Type::Integer, |ty, arg| unify(ty, arg.ty));
            checked = checked.into_iter().map(|arg| convert(ty, arg)).collect();
        }
        Expr {
            kind: ExprKind::Call {
                function,
                args: checked,
            },
            ty,
            span,
        }
    }

    /// Whether `expr` is the potential between two nets, neither of them
    /// the ground.
    fn across_two_unknowns(&self, expr: &Expr) -> bool {
        let ExprKind::Probe(probe) = &expr.kind else {
            return false;
        };
        let branch = &self.module.branches[probe.branch.0];
        probe.side == Side::Potential
            && matches!(
                (branch.from, branch.to),
                (Terminal::Node(_), Terminal::Node(_))
            )
    }

    /// `$param_given(p)`: whether `p` was given a value from outside the
    /// module (Accellera Verilog-AMS LRM, clause 9).
    fn param_given(&mut self, args: &[ast::Expr], span: Span) -> Expr {
        let [arg] = args else {
            self.error(
                Kind::InvalidCall,
                span,
                format!(
                    "`$param_given` takes 1 argument, the name of a parameter, found {}",
                    args.len()
                ),
            );
            return Expr::invalid(span);
        };
        let ast::ExprKind::Ident(name) = &arg.kind else {
            self.error(
                Kind::TypeMismatch,
                arg.span,
                "`$param_given` takes the name of a parameter, as in `$param_given(r)`",
            );
            return Expr::invalid(span);
        };
        let param = match self.lookup(&name.name) {
            Some(Binding::Param(id)) => Some(id),
            Some(_) => {
                self.error(
                    Kind::Undeclared,
                    name.span,
                    format!("`{}` is not a parameter", name.name),
                );
                None
            }
            None => {
                let message = self
                    .alias_use(&name.name)
                    .unwrap_or_else(|| format!("`{}` is not a declared parameter", name.name));
                self.error(Kind::Undeclared, name.span, message);
                None
            }
        };
        let Some(param) = param else {
            return Expr::invalid(span);
        };
        Expr {
            kind: ExprKind::Call {
                function: Function::ParamGiven(param),
                args: Vec::new(),
            },
            ty: Type::Integer,
            span,
        }
    }

    /// `$port_connected(p)`: whether the simulator connected the port `p`
    /// of this instance (Accellera Verilog-AMS LRM, clause 9). The argument
    /// names a port of the module header, and nothing else: a net of the
    /// body, a ground, a parameter or a variable is not a port.
    fn port_connected(&mut self, args: &[ast::Expr], span: Span) -> Expr {
        let [arg] = args else {
            self.error(
                Kind::InvalidCall,
                span,
                format!(
                    "`$port_connected` takes 1 argument, the name of a port, found {}",
                    args.len()
                ),
            );
            return Expr::invalid(span);
        };
        let ast::ExprKind::Ident(name) = &arg.kind else {
            self.error(
                Kind::TypeMismatch,
                arg.span,
                "`$port_connected` takes the name of a port, as in `$port_connected(p)`",
            );
            return Expr::invalid(span);
        };
        let Some(port) = self.port(name, |n| {
            format!("`{n}` is not a port: `$port_connected` names a port of the module header")
        }) else {
            return Expr::invalid(span);
        };
        Expr {
            kind: ExprKind::Call {
                function: Function::PortConnected(port),
                args: Vec::new(),
            },
            ty: Type::Integer,
            span,
        }
    }

    /// `$limit(access, "name" [, args])` (Accellera Verilog-AMS LRM,
    /// 9.17.3): the value of an access function, limited from iteration to
    /// iteration by the built-in function of the simulator the string names.
    /// The compiler writes `"pnjlim"`, with its step size and critical
    /// voltage, and `"fetlim"`, with its threshold voltage. The language
    /// leaves the choice to the simulator where no name is given, or a name
    /// it does not know, and lets the name be a user-defined analog
    /// function; OSDI v0.3 identifies a built-in by name and arity,
    /// so those calls are reported rather than written to something the
    /// simulator would not recognise.
    fn limit(&mut self, args: &[ast::Expr], span: Span) -> Expr {
        let Some(access) = args.first() else {
            self.error(
                Kind::InvalidCall,
                span,
                "`$limit` takes an access function, the name of a limiting function of the simulator and its arguments, as in `$limit(V(a, c), \"pnjlim\", vte, vcrit)`",
            );
            return Expr::invalid(span);
        };
        let access = self.expr(access);
        if access.is_invalid() {
            return Expr::invalid(span);
        }
        let ExprKind::Probe(probe) = access.kind else {
            self.error(
                Kind::TypeMismatch,
                args[0].span,
                "the first argument of `$limit` shall be an access function applied to a branch, as in `V(a, c)`",
            );
            return Expr::invalid(span);
        };
        let Some(name) = args.get(1) else {
            self.error(
                Kind::InvalidCall,
                span,
                "`$limit` names the limiting function of the simulator as a string after the access function, as in `$limit(V(a, c), \"pnjlim\", vte, vcrit)`: the language leaves the choice to the simulator where no name is given, and OSDI v0.3 has no entry for a call that names none",
            );
            return Expr::invalid(span);
        };
        let written = name.span;
        let function = match &name.kind {
            ast::ExprKind::Str(name) => match name.as_str() {
                "pnjlim" => LimitFunction::Pnjlim,
                "fetlim" => LimitFunction::Fetlim,
                other => {
                    self.error(
                        Kind::Unsupported,
                        written,
                        format!(
                            "`$limit` names the limiting function `{other}` of the simulator, which the compiler does not write: `\"pnjlim\"` and `\"fetlim\"` are the ones it names"
                        ),
                    );
                    return Expr::invalid(span);
                }
            },
            ast::ExprKind::Ident(_) => {
                self.error(
                    Kind::Unsupported,
                    written,
                    "`$limit` names a built-in limiting function of the simulator as a string, `\"pnjlim\"` or `\"fetlim\"`; a user-defined analog function as the limiting function is not compiled",
                );
                return Expr::invalid(span);
            }
            _ => {
                self.error(
                    Kind::TypeMismatch,
                    written,
                    "`$limit` names a built-in limiting function of the simulator as a string, as in `\"pnjlim\"`",
                );
                return Expr::invalid(span);
            }
        };
        let (expected, what) = function.arity();
        let rest = &args[2..];
        if rest.len() != expected {
            self.error(
                Kind::InvalidCall,
                span,
                format!(
                    "`$limit` with `\"{}\"` takes {expected} argument{} after the name, {what}, found {}",
                    function.as_str(),
                    if expected == 1 { "" } else { "s" },
                    rest.len()
                ),
            );
        }
        let mut checked = Vec::with_capacity(rest.len());
        for arg in rest {
            let arg = convert(Type::Real, self.expr(arg));
            if arg.is_invalid() {
                return Expr::invalid(span);
            }
            checked.push(arg);
        }
        if rest.len() != expected {
            return Expr::invalid(span);
        }
        Expr {
            kind: ExprKind::Limit(Limit {
                site: 0, // Assigned during inlining, before loops are unrolled.
                function,
                probe,
                args: checked,
                span,
            }),
            ty: Type::Real,
            span,
        }
    }

    /// `$simparam("name" [, default])`: the value of a real simulation
    /// parameter of the simulator, or the default where it supplies none
    /// (Accellera Verilog-AMS LRM, 9.15). A call without a default makes
    /// the parameter one the simulator shall supply.
    fn sim_param(&mut self, args: &[ast::Expr], span: Span) -> Expr {
        if !(1..=2).contains(&args.len()) {
            self.error(
                Kind::InvalidCall,
                span,
                format!(
                    "`$simparam` takes 1 or 2 arguments, the name of a simulation parameter and its default, found {}",
                    args.len()
                ),
            );
            return Expr::invalid(span);
        }
        let (name, default) = (&args[0], args.get(1));
        let ast::ExprKind::Str(name) = &name.kind else {
            self.error(
                Kind::TypeMismatch,
                args[0].span,
                "`$simparam` takes the name of a simulation parameter, a string, as in `$simparam(\"gmin\")`",
            );
            return Expr::invalid(span);
        };
        let id = match self.module.sim_params.iter().position(|p| &p.param == name) {
            Some(index) => SimParamId(index),
            None => {
                self.module.sim_params.push(SimParam {
                    param: name.clone(),
                    required: false,
                    span: args[0].span,
                });
                SimParamId(self.module.sim_params.len() - 1)
            }
        };
        let mut checked = Vec::new();
        match default {
            Some(default) => {
                let default = convert(Type::Real, self.expr(default));
                if default.is_invalid() {
                    return Expr::invalid(span);
                }
                checked.push(default);
            }
            // A function body imposes this requirement when inlined, and a
            // parameter default only where it is taken.
            None if self.in_function.is_none() && !self.in_parameter_expr => {
                self.module.sim_params[id.0].required = true
            }
            None => {}
        }
        Expr {
            kind: ExprKind::Call {
                function: Function::SimParam(id),
                args: checked,
            },
            ty: Type::Real,
            span,
        }
    }

    /// A call whose callee is an access function: the arguments name the
    /// branch (Accellera Verilog-AMS LRM, A.8.2).
    fn access_call(&mut self, callee: &Ident, args: &[ast::Expr], span: Span) -> Expr {
        let mut names = Vec::with_capacity(args.len());
        for arg in args {
            match &arg.kind {
                ast::ExprKind::Ident(name) => names.push(name.clone()),
                _ => {
                    self.error(
                        Kind::TypeMismatch,
                        arg.span,
                        format!(
                            "`{}` takes the name of a branch, or of one or two nets, as in `V(a, b)`",
                            callee.name
                        ),
                    );
                    return Expr::invalid(span);
                }
            }
        }
        let branch = match names.as_slice() {
            [one] => ast::AccessBranch::One(one.clone()),
            [from, to] => ast::AccessBranch::Nets {
                from: from.clone(),
                to: to.clone(),
            },
            _ => {
                self.error(
                    Kind::InvalidCall,
                    span,
                    format!(
                        "`{}` takes the name of a branch, or of one or two nets, found {} names",
                        callee.name,
                        names.len()
                    ),
                );
                return Expr::invalid(span);
            }
        };
        let Some(probe) = self.access(callee, &branch, span) else {
            return Expr::invalid(span);
        };
        self.probed(&probe);
        Expr {
            kind: ExprKind::Probe(probe),
            ty: Type::Real,
            span,
        }
    }

    fn port_access(&mut self, access: &ast::SignalAccess) -> Expr {
        let Some(probe) = self.access(&access.function, &access.branch, access.span) else {
            return Expr::invalid(access.span);
        };
        self.probed(&probe);
        Expr {
            kind: ExprKind::Probe(probe),
            ty: Type::Real,
            span: access.span,
        }
    }

    /// Resolves an access function applied to a branch (Accellera
    /// Verilog-AMS LRM, 5.4.1, 5.5.1): the branch, the nature accessed,
    /// the side it is bound to, and which way round the branch is written.
    /// An access function stands in no `analog initial` block (5.2.1) and
    /// in no analog function (4.7.1).
    fn access(
        &mut self,
        function: &Ident,
        branch: &ast::AccessBranch,
        span: Span,
    ) -> Option<Probe> {
        if let Some(context) = self.setup_context() {
            self.error(
                Kind::InvalidContext,
                span,
                format!("an access function shall not be used {context}"),
            );
            return None;
        }
        if self.in_function.is_some() {
            self.error(
                Kind::InvalidContext,
                span,
                "an access function shall not be used in an analog function (4.7.1)",
            );
            return None;
        }
        if self.access_hidden(&function.name) {
            self.error(
                Kind::InvalidCall,
                function.span,
                format!(
                    "`{}` is declared in the module, which hides the access function",
                    function.name
                ),
            );
            return None;
        }
        if self.access_function(&function.name).is_empty() {
            self.error(
                Kind::Undeclared,
                function.span,
                format!(
                    "`{}` is not the access function of a declared nature",
                    function.name
                ),
            );
            return None;
        }
        let (named, path) = self.branch_reference(branch, span)?;
        let natures = self.access_function(&function.name);
        let disciplines = [Some(path.from_discipline), path.to_discipline];
        let bound = disciplines
            .into_iter()
            .flatten()
            .find_map(|id| self.bound_side(id, natures));
        let Some((nature, side)) = bound else {
            let accessed: Vec<&str> = natures
                .iter()
                .map(|id| self.natures[id.0].name.name.as_str())
                .collect();
            self.error(
                Kind::DisciplineMismatch,
                span,
                format!(
                    "`{}` is the access function of {}, which the discipline `{}` of the branch binds to neither its potential nor its flow",
                    function.name,
                    join(&accessed),
                    self.disciplines[path.from_discipline.0].name.name
                ),
            );
            return None;
        };
        for id in disciplines.into_iter().flatten() {
            let discipline = &self.disciplines[id.0];
            let supplied = match side {
                Side::Potential => discipline.potential,
                Side::Flow => discipline.flow,
            };
            if supplied.is_none() {
                self.error(
                    Kind::DisciplineMismatch,
                    span,
                    format!(
                        "the discipline `{}` at this branch endpoint supplies no {} for `{}`",
                        discipline.name.name,
                        side_word(side),
                        function.name
                    ),
                );
                return None;
            }
        }
        if path.kind == BranchKind::Port && side != Side::Flow {
            self.error(
                Kind::InvalidContext,
                span,
                "a port branch is a flow probe: its potential cannot be accessed",
            );
            return None;
        }
        let id = named.unwrap_or_else(|| self.intern_branch(path, None, span));
        let branch = &self.module[id];
        let orientation = if (branch.from, branch.to) == (path.from, path.to) {
            Orientation::Forward
        } else {
            Orientation::Reverse
        };
        Some(Probe {
            branch: id,
            nature,
            side,
            orientation,
            span,
        })
    }

    /// The branch an access names, and the terminals in the order the
    /// access writes them (Accellera Verilog-AMS LRM, 5.4.1, 5.4.3).
    fn branch_reference(
        &mut self,
        branch: &ast::AccessBranch,
        span: Span,
    ) -> Option<(Option<BranchId>, BranchPath)> {
        let (from, to, kind) = match branch {
            ast::AccessBranch::One(name) => match self.lookup(&name.name) {
                Some(Binding::Branch(reference)) => {
                    return reference.map(|(id, path)| (Some(id), path))
                }
                Some(Binding::Node(id)) => (id, None, BranchKind::Unnamed),
                Some(_) => {
                    self.error(
                        Kind::Undeclared,
                        name.span,
                        format!("`{}` is not a branch or a net", name.name),
                    );
                    return None;
                }
                None => {
                    self.error(
                        Kind::Undeclared,
                        name.span,
                        format!("`{}` is neither a declared branch nor a net", name.name),
                    );
                    return None;
                }
            },
            ast::AccessBranch::Nets { from, to } => {
                (self.net(from)?, Some(self.net(to)?), BranchKind::Unnamed)
            }
            ast::AccessBranch::Port(name) => (self.branch_port(name)?, None, BranchKind::Port),
        };
        Some((None, self.branch_path(from, to, kind, span)?))
    }

    fn intern_branch(&mut self, path: BranchPath, name: Option<&Ident>, span: Span) -> BranchId {
        let BranchPath { from, to, kind, .. } = path;
        if kind != BranchKind::Named {
            let found = self
                .module
                .branches
                .iter_mut()
                .enumerate()
                .find(|(_, branch)| {
                    branch.kind == kind
                        && ((branch.from, branch.to) == (from, to)
                            || (branch.from, branch.to) == (to, from))
                });
            if let Some((index, branch)) = found {
                if let Some(name) = name {
                    if branch.name.is_none() {
                        branch.name = Some(name.clone());
                    } else {
                        branch.aliases.push(name.clone());
                    }
                }
                return BranchId(index);
            }
        }
        let id = BranchId(self.module.branches.len());
        self.module.branches.push(Branch {
            name: name.cloned(),
            aliases: Vec::new(),
            span,
            kind,
            from,
            to,
        });
        id
    }

    fn node_discipline(&mut self, id: NodeId) -> Option<DisciplineId> {
        let (name, span) = {
            let node = &self.module.nodes[id.0];
            (node.name.name.clone(), node.name.span)
        };
        let Some(discipline) = self.module.nodes[id.0].discipline else {
            self.without_discipline.push(id);
            self.error(
                Kind::DisciplineMismatch,
                span,
                format!("`{name}` has no discipline, so no access function applies to it"),
            );
            return None;
        };
        Some(discipline)
    }

    /// Which of `natures` the discipline binds, and to which side.
    fn bound_side(
        &self,
        discipline: DisciplineId,
        natures: &[NatureId],
    ) -> Option<(NatureId, Side)> {
        let discipline = &self.disciplines[discipline.0];
        natures.iter().copied().find_map(|nature| {
            if discipline.potential == Some(nature) {
                Some((nature, Side::Potential))
            } else if discipline.flow == Some(nature) {
                Some((nature, Side::Flow))
            } else {
                None
            }
        })
    }
}

/// One node of an original typed tree. Measure nesting without following
/// callees. A call's depth locates it within *this* body, independently of
/// the height of any sibling. Both measurements are reused at every expansion.
enum InlineNode<'a> {
    Statement(&'a Stmt),
    Expression(&'a Expr),
}

impl InlineNode<'_> {
    fn visit_calls(self, mut visit: impl FnMut(&Expr, Function, usize, usize)) -> usize {
        use InlineNode::{Expression, Statement};
        let mut pending = vec![(self, 1)];
        let mut height = 0;
        while let Some((node, depth)) = pending.pop() {
            height = height.max(depth);
            let child = depth + 1;
            match node {
                Expression(expr) => match &expr.kind {
                    ExprKind::Unary { operand, .. } | ExprKind::Convert { operand, .. } => {
                        pending.push((Expression(operand), child));
                    }
                    ExprKind::Binary { op, lhs, rhs } => {
                        pending.push((Expression(lhs), child));
                        // A short-circuited operand can sit inside a generated
                        // branch, its block, and an assignment to the result.
                        let rhs_depth = if matches!(op, BinaryOp::LogAnd | BinaryOp::LogOr) {
                            depth + 3
                        } else {
                            child
                        };
                        pending.push((Expression(rhs), rhs_depth));
                    }
                    ExprKind::Conditional {
                        condition,
                        then,
                        otherwise,
                    } => {
                        pending.push((Expression(condition), child));
                        pending.push((Expression(then), depth + 3));
                        pending.push((Expression(otherwise), depth + 3));
                    }
                    ExprKind::Call { function, args } => {
                        visit(expr, *function, args.len(), depth);
                        // A default's inlined calls can sit inside a presence
                        // check and its block.
                        let arg_depth = if matches!(function, Function::SimParam(_)) {
                            depth + 3
                        } else {
                            child
                        };
                        pending.extend(args.iter().map(|arg| (Expression(arg), arg_depth)));
                    }
                    ExprKind::Limit(limit) => {
                        pending.extend(limit.args.iter().map(|arg| (Expression(arg), child)));
                    }
                    ExprKind::Const(_)
                    | ExprKind::Param(_)
                    | ExprKind::SimParamGiven(_)
                    | ExprKind::Var(_)
                    | ExprKind::Probe(_)
                    | ExprKind::Nature(_)
                    | ExprKind::Invalid => {}
                },
                Statement(statement) => match &statement.kind {
                    StmtKind::Null | StmtKind::Invalid => {}
                    StmtKind::Block(stmts) | StmtKind::MessageIntegral(stmts) => {
                        pending.extend(stmts.iter().map(|stmt| (Statement(stmt), child)));
                    }
                    // `one` may group the statement and its call steps.
                    StmtKind::InitialStep(stmt) => pending.push((Statement(stmt), depth + 2)),
                    StmtKind::Assignment { value, .. } => pending.push((Expression(value), child)),
                    StmtKind::Contribution { value, noise, .. } => {
                        pending.extend(value.iter().map(|expr| (Expression(expr), child)));
                        for source in noise {
                            for expr in source
                                .power
                                .iter()
                                .chain(&source.exponent)
                                .chain(&source.factor)
                            {
                                pending.push((Expression(expr), child));
                            }
                        }
                    }
                    StmtKind::If { arms, otherwise } => {
                        let mut arm_depth = depth;
                        for (index, arm) in arms.iter().enumerate() {
                            // Each effectful later test starts a nested else block.
                            if index > 0
                                && arm
                                    .condition
                                    .contains_call(|f| matches!(f, Function::User(_)))
                            {
                                arm_depth += 2;
                            }
                            pending.push((Expression(&arm.condition), arm_depth + 1));
                            // `one` may group a branch body and its call steps.
                            pending.push((Statement(&arm.statement), arm_depth + 2));
                        }
                        if let Some(stmt) = otherwise {
                            pending.push((Statement(stmt), arm_depth + 2));
                        }
                    }
                    StmtKind::Case {
                        selector, items, ..
                    } => {
                        pending.push((Expression(selector), child));
                        for item in items {
                            let stmt = match item {
                                CaseItem::Labels { labels, statement } => {
                                    // Each guarded label gets its own branch and block.
                                    pending
                                        .extend(labels.iter().map(|e| (Expression(e), depth + 3)));
                                    statement
                                }
                                CaseItem::Default(stmt) => stmt,
                            };
                            pending.push((Statement(stmt), depth + 2));
                        }
                    }
                    StmtKind::Task(task) => {
                        pending.extend(
                            task.argument_steps
                                .statements
                                .iter()
                                .map(|s| (Statement(s), child)),
                        );
                        pending.extend(task.arguments().map(|expr| (Expression(expr), child)));
                    }
                    StmtKind::BoundStep {
                        value,
                        argument_steps,
                    } => {
                        pending.extend(
                            argument_steps
                                .statements
                                .iter()
                                .map(|s| (Statement(s), child)),
                        );
                        pending.push((Expression(value), child));
                    }
                    StmtKind::Loop(loop_stmt) => {
                        pending.push((Expression(&loop_stmt.condition), child));
                        pending.extend(
                            loop_stmt
                                .condition_steps
                                .iter()
                                .map(|s| (Statement(s), child)),
                        );
                        for stmt in [&loop_stmt.initial, &loop_stmt.step].into_iter().flatten() {
                            pending.push((Statement(stmt), depth + 2));
                        }
                        pending.push((Statement(&loop_stmt.body), depth + 2));
                    }
                },
            }
        }
        height
    }
}

/// What the variables of an analog function are in one inlined call.
type Copies = HashMap<VarId, VarId>;

fn copied(copies: &Copies, variable: VarId) -> VarId {
    copies.get(&variable).copied().unwrap_or(variable)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TaskArgument {
    Message,
    BoundStep,
}

/// Inlines the calls of the analog functions of a module into the
/// statements of its analog blocks (Accellera Verilog-AMS LRM, 4.7.3), so
/// that the HIR hands on no call.
struct Inliner<'a> {
    functions: &'a [AnalogFunction],
    vars: &'a mut Vec<Var>,
    sim_params: &'a mut [SimParam],
    /// Maximum nesting within each unexpanded body.
    body_heights: Vec<usize>,
    /// Depth at each call site in its original, immutably borrowed tree.
    call_depths: HashMap<*const Expr, usize>,
    /// Number of distinct limiting calls in the expanded module so far.
    limit_sites: usize,
    /// Capture stateful calls in the task's phase-guarded argument steps.
    task_argument: Option<TaskArgument>,
    /// Depth at which the current body's statements are being inserted.
    nesting: usize,
    diags: &'a mut Diagnostics,
    /// The bodies inlined so far.
    expansions: usize,
    /// The calls being inlined, the outermost included.
    calls: usize,
    /// Each active inout formal has a flag recording assignments on this execution path.
    inout_writes: HashMap<VarId, VarId>,
}

impl<'a> Inliner<'a> {
    fn error(&mut self, span: Span, message: impl Into<String>) {
        self.diags.push(Diagnostic::error(
            Kind::Unsupported,
            Some(span),
            message.into(),
        ));
    }

    /// A variable of the module that stands for `from`, a variable of an
    /// analog function, in one inlined call.
    fn copy(&mut self, from: VarId, span: Span, depth: usize) -> VarId {
        let Var { name, ty, .. } = self.vars[from.0].clone();
        let id = VarId(self.vars.len());
        self.vars.push(Var {
            name,
            span,
            ty,
            depth,
            initial: None,
            attributes: Vec::new(),
        });
        id
    }

    /// Storage for an intermediate value of the given type.
    fn temp(&mut self, name: &str, ty: Type, span: Span, depth: usize) -> VarId {
        let id = VarId(self.vars.len());
        self.vars.push(Var {
            name: Ident {
                name: name.to_owned(),
                span,
            },
            span,
            ty,
            depth,
            initial: None,
            attributes: Vec::new(),
        });
        id
    }

    fn capture(&mut self, name: &str, value: Expr, depth: usize, out: &mut Vec<Stmt>) -> Expr {
        let (ty, span) = (value.ty, value.span);
        let id = self.temp(name, ty, span, depth);
        out.push(Self::assignment(id, value, span));
        Expr::variable(id, ty, span)
    }

    fn assignment(target: VarId, value: Expr, span: Span) -> Stmt {
        Stmt {
            kind: StmtKind::Assignment { target, value },
            span,
        }
    }

    /// A source assignment or a nested copy-back writes the formal. Its
    /// initial copy-in and the inliner's other temporaries do not.
    fn write(&self, target: VarId, value: Expr, span: Span, out: &mut Vec<Stmt>) {
        out.push(Self::assignment(target, value, span));
        if let Some(&flag) = self.inout_writes.get(&target) {
            out.push(Self::assignment(
                flag,
                Expr::number(Number::Int(1), span),
                span,
            ));
        }
    }

    /// The statements of `stmts` in order, with every call inlined.
    fn statements(&mut self, stmts: &[Stmt], copies: &Copies, depth: usize) -> Vec<Stmt> {
        let mut out = Vec::with_capacity(stmts.len());
        for stmt in stmts {
            self.statement(stmt, copies, depth, &mut out);
        }
        out
    }

    /// `stmt` as one statement with every call inlined: a block where the
    /// calls in it need statements before it.
    fn one(&mut self, stmt: &Stmt, copies: &Copies, depth: usize) -> Stmt {
        let span = stmt.span;
        let mut out = Vec::new();
        self.statement(stmt, copies, depth, &mut out);
        match out.len() {
            1 => out.pop().expect("one statement"),
            _ => Stmt {
                kind: StmtKind::Block(out),
                span,
            },
        }
    }

    /// Writes `stmt` to `out` with every call inlined, after the
    /// statements the calls in it need before it.
    fn statement(&mut self, stmt: &Stmt, copies: &Copies, depth: usize, out: &mut Vec<Stmt>) {
        let span = stmt.span;
        match &stmt.kind {
            StmtKind::MessageIntegral(_) => unreachable!("created while inlining a message"),
            StmtKind::Null | StmtKind::Invalid => out.push(stmt.clone()),
            StmtKind::Block(block) => out.push(Stmt {
                kind: StmtKind::Block(self.statements(block, copies, depth + 1)),
                span,
            }),
            StmtKind::InitialStep(statement) => out.push(Stmt {
                kind: StmtKind::InitialStep(Box::new(self.one(statement, copies, depth + 1))),
                span,
            }),
            StmtKind::Assignment { target, value } => {
                let value = self.expression(value, copies, depth, out);
                self.write(copied(copies, *target), value, span, out);
            }
            StmtKind::Contribution {
                target,
                value,
                noise,
            } => {
                // The HIR stores residual and noise operands separately, but
                // they are evaluated together before the contribution is made.
                let operands = value.iter().chain(noise.iter().flat_map(|source| {
                    source
                        .power
                        .iter()
                        .chain(&source.exponent)
                        .chain(&source.factor)
                }));
                let mut values = self
                    .eager_operands(operands, copies, depth, out)
                    .into_iter();
                let mut next = || values.next().expect("one value per contribution operand");
                let value = value.as_ref().map(|_| next());
                let noise = noise
                    .iter()
                    .map(|source| NoiseSource {
                        function: source.function,
                        name: source.name.clone(),
                        power: source.power.as_ref().map(|_| next()),
                        table: source.table.clone(),
                        exponent: source.exponent.as_ref().map(|_| next()),
                        factor: source.factor.as_ref().map(|_| next()),
                        span: source.span,
                    })
                    .collect();
                out.push(Stmt {
                    kind: StmtKind::Contribution {
                        target: target.clone(),
                        value,
                        noise,
                    },
                    span,
                });
            }
            StmtKind::If { arms, otherwise } => {
                self.conditional(arms, otherwise.as_deref(), copies, depth, span, out)
            }
            StmtKind::Case {
                kind,
                selector,
                items,
            } => {
                let kind = self.case(*kind, selector, items, copies, depth, out);
                out.push(Stmt { kind, span });
            }
            StmtKind::Task(source) => {
                let mut task = source.clone();
                task.argument_steps.caller_variables = self.vars.len();
                let outer = self.task_argument.replace(TaskArgument::Message);
                let arguments = self.eager_operands(
                    source.arguments(),
                    copies,
                    depth,
                    &mut task.argument_steps.statements,
                );
                self.task_argument = outer;
                for (argument, value) in task.arguments_mut().zip(arguments) {
                    *argument = value;
                }
                out.push(Stmt {
                    kind: StmtKind::Task(task),
                    span,
                });
            }
            StmtKind::BoundStep { value, .. } => {
                let caller_variables = self.vars.len();
                let outer = self.task_argument.replace(TaskArgument::BoundStep);
                let (statements, value) = self.operand(value, copies, depth);
                self.task_argument = outer;
                out.push(Stmt {
                    kind: StmtKind::BoundStep {
                        argument_steps: ArgumentSteps {
                            statements,
                            caller_variables,
                        },
                        value,
                    },
                    span,
                });
            }
            StmtKind::Loop(loop_stmt) => self.loop_statement(loop_stmt, copies, depth, span, out),
        }
    }

    /// Evaluate labels in source order until one matches (5.8.3). Record
    /// its item number, then dispatch to the original statements. Using an
    /// item number keeps a comma-separated list from duplicating its body.
    fn case(
        &mut self,
        kind: CaseKind,
        selector: &Expr,
        items: &[CaseItem],
        copies: &Copies,
        depth: usize,
        out: &mut Vec<Stmt>,
    ) -> StmtKind {
        let selector = self.expression(selector, copies, depth, out);
        let mut before_labels = Vec::new();
        let mut items: Vec<_> = items
            .iter()
            .map(|item| match item {
                CaseItem::Labels { labels, statement } => CaseItem::Labels {
                    labels: labels
                        .iter()
                        .map(|label| {
                            let (steps, label) = self.operand(label, copies, depth);
                            before_labels.push(steps);
                            label
                        })
                        .collect(),
                    statement: self.one(statement, copies, depth),
                },
                CaseItem::Default(statement) => {
                    CaseItem::Default(self.one(statement, copies, depth))
                }
            })
            .collect();
        if before_labels.iter().all(Vec::is_empty) {
            return StmtKind::Case {
                kind,
                selector,
                items,
            };
        }
        let span = selector.span;
        let selector = self.capture("selector", selector, depth, out);
        let matched = self.temp("matched_item", Type::Integer, span, depth);
        let read_match = Expr::variable(matched, Type::Integer, span);
        let zero = Expr::zero(Type::Integer, span);
        out.push(Self::assignment(matched, zero.clone(), span));
        let mut before_labels = before_labels.into_iter();
        for (index, item) in items.iter_mut().enumerate() {
            let CaseItem::Labels { labels, .. } = item else {
                continue;
            };
            let number = Expr::number(Number::Int(index as i64 + 1), span);
            for label in mem::replace(labels, vec![number.clone()]) {
                let span = label.span;
                let mut steps = before_labels.next().expect("one prelude per label");
                steps.push(Stmt {
                    kind: StmtKind::Case {
                        kind,
                        selector: selector.clone(),
                        items: vec![CaseItem::Labels {
                            labels: vec![label],
                            statement: Self::assignment(matched, number.clone(), span),
                        }],
                    },
                    span,
                });
                let pending = Expr::comparison(BinaryOp::Eq, read_match.clone(), zero.clone());
                out.push(Self::branch(pending, steps, None, span));
            }
        }
        StmtKind::Case {
            kind: CaseKind::Case,
            selector: read_match,
            items,
        }
    }

    fn branch(condition: Expr, taken: Vec<Stmt>, otherwise: Option<Vec<Stmt>>, span: Span) -> Stmt {
        let block = |statements| Stmt {
            kind: StmtKind::Block(statements),
            span,
        };
        Stmt {
            kind: StmtKind::If {
                arms: vec![IfArm {
                    condition,
                    statement: block(taken),
                }],
                otherwise: otherwise.map(|steps| Box::new(block(steps))),
            },
            span,
        }
    }

    /// A conditional statement (5.8.1) with every call inlined. The first
    /// condition is read where the statement stands, and what a call in it
    /// needs is written before it. A later condition is read where the
    /// ones before it fail, so what a call in it needs is written under
    /// them: from there on, the rest of the chain becomes the statement of
    /// the `else` of the arm before it. The arms are followed from the last
    /// one back, so a chain of any length is followed without recursion.
    fn conditional(
        &mut self,
        arms: &[IfArm],
        otherwise: Option<&Stmt>,
        copies: &Copies,
        depth: usize,
        span: Span,
        out: &mut Vec<Stmt>,
    ) {
        let Some((first, rest)) = arms.split_first() else {
            out.push(Stmt {
                kind: StmtKind::Invalid,
                span,
            });
            return;
        };
        let mut tail = Vec::new();
        let mut fallback = otherwise.map(|stmt| Box::new(self.one(stmt, copies, depth)));
        for arm in rest.iter().rev() {
            let (mut head, condition) = self.operand(&arm.condition, copies, depth);
            let statement = self.one(&arm.statement, copies, depth);
            let mut arms = vec![IfArm {
                condition,
                statement,
            }];
            arms.append(&mut tail);
            if head.is_empty() {
                tail = arms;
            } else {
                head.push(Stmt {
                    kind: StmtKind::If {
                        arms,
                        otherwise: fallback,
                    },
                    span,
                });
                fallback = Some(Box::new(Stmt {
                    kind: StmtKind::Block(head),
                    span,
                }));
            }
        }
        let condition = self.expression(&first.condition, copies, depth, out);
        let statement = self.one(&first.statement, copies, depth);
        let mut arms = vec![IfArm {
            condition,
            statement,
        }];
        arms.append(&mut tail);
        out.push(Stmt {
            kind: StmtKind::If {
                arms,
                otherwise: fallback,
            },
            span,
        });
    }

    /// Inline the calls at each position of a loop, keeping a single copy of
    /// the condition's statements even when a call itself contains a loop.
    fn loop_statement(
        &mut self,
        loop_stmt: &LoopStmt,
        copies: &Copies,
        depth: usize,
        span: Span,
        out: &mut Vec<Stmt>,
    ) {
        let initial = loop_stmt
            .initial
            .as_ref()
            .map(|initial| Box::new(self.one(initial, copies, depth)));
        let (condition_steps, condition) = self.operand(&loop_stmt.condition, copies, depth);
        let step = loop_stmt
            .step
            .as_ref()
            .map(|step| Box::new(self.one(step, copies, depth)));
        let body = Box::new(self.one(&loop_stmt.body, copies, depth));
        out.push(Stmt {
            kind: StmtKind::Loop(LoopStmt {
                kind: loop_stmt.kind,
                initial,
                condition_steps,
                condition,
                step,
                body,
            }),
            span,
        });
    }

    /// Keep the statements for an operand with its value until the caller
    /// places them on the control-flow path where that operand is read.
    fn operand(&mut self, expr: &Expr, copies: &Copies, depth: usize) -> (Vec<Stmt>, Expr) {
        let mut steps = Vec::new();
        let value = self.expression(expr, copies, depth, &mut steps);
        (steps, value)
    }

    /// Evaluate an operand before selecting the result. In a logical or
    /// conditional expression containing an analog operator (4.2.3), this
    /// also puts state updates and integer checks on the enclosing path.
    fn capture_operand(
        &mut self,
        expr: &Expr,
        copies: &Copies,
        depth: usize,
        out: &mut Vec<Stmt>,
    ) -> Box<Expr> {
        let value = self.expression(expr, copies, depth, out);
        Box::new(self.capture("operand", value, depth, out))
    }

    /// Evaluate the operands in order, saving earlier values before later
    /// calls can change their variables. After the last call, the remaining
    /// expressions can be read directly by the enclosing operation.
    fn eager_operands<'e>(
        &mut self,
        exprs: impl IntoIterator<Item = &'e Expr>,
        copies: &Copies,
        depth: usize,
        out: &mut Vec<Stmt>,
    ) -> Vec<Expr> {
        let operands: Vec<_> = exprs
            .into_iter()
            .map(|e| self.operand(e, copies, depth))
            .collect();
        let last_effect = operands
            .iter()
            .rposition(|(steps, _)| !steps.is_empty())
            .unwrap_or(0);
        operands
            .into_iter()
            .enumerate()
            .map(|(i, (steps, value))| {
                out.extend(steps);
                if i < last_effect {
                    self.capture("operand", value, depth, out)
                } else {
                    value
                }
            })
            .collect()
    }

    /// `expr` with every call inlined, after the statements the calls in
    /// it need before it.
    fn expression(
        &mut self,
        expr: &Expr,
        copies: &Copies,
        depth: usize,
        out: &mut Vec<Stmt>,
    ) -> Expr {
        let span = expr.span;
        // Keep the whole integrand (including inlined calls and limiters)
        // in source order, under any enclosing statement or missing-default
        // guard. Only the message's reporting schedule is suspended.
        if self.task_argument == Some(TaskArgument::Message)
            && matches!(
                expr.kind,
                ExprKind::Call {
                    function: Function::Operator(AnalogOperator::Idt),
                    ..
                }
            )
        {
            let outer = self.task_argument.take();
            let (mut steps, integral) = self.operand(expr, copies, depth);
            self.task_argument = outer;
            let read = self.capture("integral", integral, depth, &mut steps);
            out.push(Stmt {
                kind: StmtKind::MessageIntegral(steps),
                span,
            });
            return read;
        }
        let kind = match &expr.kind {
            ExprKind::Const(_)
            | ExprKind::Param(_)
            | ExprKind::SimParamGiven(_)
            | ExprKind::Probe(_)
            | ExprKind::Nature(_)
            | ExprKind::Invalid => expr.kind.clone(),
            ExprKind::Var(variable) => ExprKind::Var(copied(copies, *variable)),
            ExprKind::Unary { op, operand } => ExprKind::Unary {
                op: *op,
                operand: Box::new(self.expression(operand, copies, depth, out)),
            },
            ExprKind::Convert { to, operand } => ExprKind::Convert {
                to: *to,
                operand: Box::new(self.expression(operand, copies, depth, out)),
            },
            ExprKind::Binary {
                op: op @ (BinaryOp::LogAnd | BinaryOp::LogOr),
                lhs,
                rhs,
            } if expr.has_analog_operator() => ExprKind::Binary {
                op: *op,
                lhs: self.capture_operand(lhs, copies, depth, out),
                rhs: self.capture_operand(rhs, copies, depth, out),
            },
            ExprKind::Binary { op, lhs, rhs } => {
                let mut lhs = self.expression(lhs, copies, depth, out);
                let (steps, rhs) = self.operand(rhs, copies, depth);
                if !steps.is_empty() {
                    if matches!(op, BinaryOp::LogAnd | BinaryOp::LogOr) {
                        let zero = Expr::zero(rhs.ty, rhs.span);
                        let rhs = (steps, Expr::comparison(BinaryOp::Ne, rhs, zero));
                        let short = (
                            Vec::new(),
                            Expr::number(Number::Int(i64::from(*op == BinaryOp::LogOr)), span),
                        );
                        let (taken, skipped) = if *op == BinaryOp::LogAnd {
                            (rhs, short)
                        } else {
                            (short, rhs)
                        };
                        return self.select_value(lhs, taken, skipped, depth, span, out);
                    }
                    lhs = self.capture("lhs", lhs, depth, out);
                    out.extend(steps);
                }
                ExprKind::Binary {
                    op: *op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                }
            }
            ExprKind::Conditional {
                condition,
                then,
                otherwise,
            } if expr.has_analog_operator() => ExprKind::Conditional {
                condition: self.capture_operand(condition, copies, depth, out),
                then: self.capture_operand(then, copies, depth, out),
                otherwise: self.capture_operand(otherwise, copies, depth, out),
            },
            ExprKind::Conditional {
                condition,
                then,
                otherwise,
            } => {
                let condition = self.expression(condition, copies, depth, out);
                let taken = self.operand(then, copies, depth);
                let skipped = self.operand(otherwise, copies, depth);
                return self.select_value(condition, taken, skipped, depth, span, out);
            }
            ExprKind::Call {
                function: Function::User(id),
                ..
            } => return self.inline(*id, expr, copies, depth, out),
            ExprKind::Call {
                function: Function::SimParam(id),
                args,
            } => {
                let default = args.first().map(|arg| {
                    let (steps, value) = self.operand(arg, copies, depth);
                    if !steps.is_empty() {
                        let present = Expr {
                            kind: ExprKind::SimParamGiven(*id),
                            ty: Type::Integer,
                            span,
                        };
                        out.push(Self::branch(present, Vec::new(), Some(steps), span));
                    }
                    value
                });
                if default.is_none() {
                    self.sim_params[id.0].required = true;
                }
                ExprKind::Call {
                    function: Function::SimParam(*id),
                    args: default.into_iter().collect(),
                }
            }
            ExprKind::Call { function, args } => ExprKind::Call {
                function: *function,
                args: self.eager_operands(args, copies, depth, out),
            },
            ExprKind::Limit(limit) => {
                let args = self.eager_operands(&limit.args, copies, depth, out);
                self.limit_sites += 1;
                ExprKind::Limit(Limit {
                    site: self.limit_sites,
                    function: limit.function,
                    probe: limit.probe.clone(),
                    args,
                    span: limit.span,
                })
            }
        };
        let value = Expr {
            kind,
            ty: expr.ty,
            span,
        };
        // Other stateful task arguments follow the task's phase.
        if self.task_argument.is_some() {
            match value.kind {
                ExprKind::Limit(_) => return self.capture("limited", value, depth, out),
                ExprKind::Call {
                    function: Function::Operator(AnalogOperator::Idt),
                    ..
                } => {
                    return self.capture("integral", value, depth, out);
                }
                _ => {}
            }
        }
        value
    }

    /// Test the condition once, before either alternative can change it.
    /// Pure alternatives stay expressions. Otherwise the selected branch
    /// executes its calls and assigns the common result (4.2.3).
    fn select_value(
        &mut self,
        condition: Expr,
        (mut taken, then): (Vec<Stmt>, Expr),
        (mut skipped, otherwise): (Vec<Stmt>, Expr),
        depth: usize,
        span: Span,
        out: &mut Vec<Stmt>,
    ) -> Expr {
        let ty = then.ty;
        if taken.is_empty() && skipped.is_empty() {
            return Expr {
                kind: ExprKind::Conditional {
                    condition: Box::new(condition),
                    then: Box::new(then),
                    otherwise: Box::new(otherwise),
                },
                ty,
                span,
            };
        }
        let result = self.temp("selected", ty, span, depth);
        taken.push(Self::assignment(result, then, span));
        skipped.push(Self::assignment(result, otherwise, span));
        out.push(Self::branch(condition, taken, Some(skipped), span));
        Expr::variable(result, ty, span)
    }

    /// The call of the analog function `id` with the arguments `args`
    /// (Accellera Verilog-AMS LRM, 4.7.3), written to `out`: a variable of
    /// the module for each variable of the function; the arguments bound
    /// to theirs first, in the order they are declared, an `output`
    /// argument at zero and an `inout` argument at the value of its
    /// variable (4.7.2.2, 4.7.2.3); then the body; then the `output` and
    /// assigned `inout` arguments copied back in declaration order. The
    /// value of the call is the variable the function returns through.
    fn inline(
        &mut self,
        id: FunctionId,
        call: &Expr,
        copies: &Copies,
        depth: usize,
        out: &mut Vec<Stmt>,
    ) -> Expr {
        let ExprKind::Call { args, .. } = &call.kind else {
            unreachable!("a call: {call:?}")
        };
        let (args, span, ty) = (args.as_slice(), call.span, call.ty);
        let body_depth = self.nesting + self.call_depths[&std::ptr::from_ref(call)];
        self.calls += 1;
        let over = if self.calls > MAX_CALL_DEPTH {
            Some(format!(
                "the calls of analog functions nest more than {MAX_CALL_DEPTH} levels deep here, deeper than the stage inlines"
            ))
        } else if self.expansions == MAX_INLINED {
            Some(format!(
                "the calls of analog functions in the module expand to more than {MAX_INLINED} bodies in all, more than the stage inlines"
            ))
        } else if body_depth + self.body_heights[id.0] > MAX_INLINE_NESTING {
            Some(format!(
                "inlining `{}` here would exceed the combined nesting limit of {MAX_INLINE_NESTING} levels",
                self.functions[id.0].name.name
            ))
        } else {
            None
        };
        if let Some(message) = over {
            self.error(span, message);
            // The body is unavailable, but argument evaluations belong to
            // the caller. Nested calls still obey all three limits.
            for actual in args {
                self.expression(actual, copies, depth, out);
            }
            self.calls -= 1;
            return Expr::invalid(span);
        }
        self.expansions += 1;
        let function = &self.functions[id.0];
        let mut inner: Copies = HashMap::new();
        let result = self.copy(function.result, span, depth);
        inner.insert(function.result, result);
        // A loop can execute this site repeatedly. The implicit return
        // variable starts at zero on every invocation (4.7.2.1).
        out.push(Self::assignment(result, Expr::zero(ty, span), span));
        for local in &function.locals {
            let copy = self.copy(*local, span, depth);
            inner.insert(*local, copy);
        }
        let mut back = Vec::new();
        for (argument, actual) in function.arguments.iter().zip(args) {
            let formal = self.copy(argument.variable, span, depth);
            inner.insert(argument.variable, formal);
            let at = self.vars[argument.variable.0].ty;
            let variable = match &actual.kind {
                ExprKind::Var(variable) if argument.direction != Direction::Input => {
                    Some(copied(copies, *variable))
                }
                _ => None,
            };
            let value = match argument.direction {
                Direction::Input | Direction::Inout => {
                    convert(at, self.expression(actual, copies, depth, out))
                }
                Direction::Output => Expr::zero(at, span),
            };
            out.push(Self::assignment(formal, value, span));
            if let Some(variable) = variable {
                if argument.direction == Direction::Inout {
                    let written = self.temp("written", Type::Integer, span, depth);
                    out.push(Self::assignment(
                        written,
                        Expr::zero(Type::Integer, span),
                        span,
                    ));
                    self.inout_writes.insert(formal, written);
                }
                back.push((variable, formal));
            }
        }
        let caller_depth = mem::replace(&mut self.nesting, body_depth);
        match &function.statement.kind {
            StmtKind::Null => {}
            StmtKind::Block(statements) => out.extend(self.statements(statements, &inner, depth)),
            _ => self.statement(&function.statement, &inner, depth, out),
        }
        self.nesting = caller_depth;
        for (variable, formal) in back {
            let (at, of_formal) = (self.vars[variable.0].ty, self.vars[formal.0].ty);
            let value = convert(at, Expr::variable(formal, of_formal, span));
            if let Some(written) = self.inout_writes.remove(&formal) {
                // LRM 4.7.2.3: an unwritten inout leaves the actual untouched,
                // including writes made while evaluating the other arguments.
                let mut steps = Vec::new();
                self.write(variable, value, span, &mut steps);
                out.push(Self::branch(
                    Expr::variable(written, Type::Integer, span),
                    steps,
                    None,
                    span,
                ));
            } else {
                self.write(variable, value, span, out);
            }
        }
        self.calls -= 1;
        Expr::variable(result, ty, span)
    }
}
/// Named blocks introduce identifiers in their enclosing scope. Within a
/// named block, further declarations belong to that block (5.3.2).
fn collect_block_names(stmt: &ast::Stmt, names: &mut HashMap<String, ModuleName>) {
    match &stmt.kind {
        ast::StmtKind::Block(block) => {
            if let Some(name) = &block.name {
                names.entry(name.name.clone()).or_insert(ModuleName::Other);
            } else {
                for statement in &block.statements {
                    collect_block_names(statement, names);
                }
            }
        }
        ast::StmtKind::If(conditional) => {
            for arm in &conditional.arms {
                collect_block_names(&arm.statement, names);
            }
            if let Some(otherwise) = &conditional.otherwise {
                collect_block_names(otherwise, names);
            }
        }
        ast::StmtKind::Case(case) => {
            for item in &case.items {
                let statement = match item {
                    ast::CaseItem::Labels { statement, .. } | ast::CaseItem::Default(statement) => {
                        statement
                    }
                };
                collect_block_names(statement, names);
            }
        }
        ast::StmtKind::Loop(loop_stmt) => collect_block_names(&loop_stmt.body, names),
        ast::StmtKind::InitialStep(event) => collect_block_names(&event.statement, names),
        ast::StmtKind::Null
        | ast::StmtKind::Assignment(_)
        | ast::StmtKind::Contribution(_)
        | ast::StmtKind::SystemTask(_)
        | ast::StmtKind::Unsupported(_)
        | ast::StmtKind::Invalid => {}
    }
}

/// Preserve the literal's numeric value when a real context consumes it,
/// including comparisons against a real parameter's bounds.
fn promote_based_literal(to: Type, mut expr: Expr) -> Expr {
    if let (Type::Real, ExprKind::Const(Number::WideBased(value))) = (to, &expr.kind) {
        expr.kind = ExprKind::Const(Number::Real(*value as f64));
        expr.ty = Type::Real;
    }
    expr
}

/// Converts `expr` to `to` when its type differs: an integer becomes a
/// real, a real is rounded to the nearest integer (Accellera Verilog-AMS
/// LRM, 4.2, 5.7). An invalid expression is returned as it is.
fn convert(to: Type, expr: Expr) -> Expr {
    let expr = promote_based_literal(to, expr);
    if expr.ty == to || expr.is_invalid() {
        return expr;
    }
    let span = expr.span;
    Expr {
        kind: ExprKind::Convert {
            to,
            operand: Box::new(expr),
        },
        ty: to,
        span,
    }
}

/// The type two operands of one type are converted to: real when either is.
fn unify(lhs: Type, rhs: Type) -> Type {
    if lhs == Type::Real || rhs == Type::Real {
        Type::Real
    } else {
        Type::Integer
    }
}

fn number_type(number: Number) -> Type {
    match number {
        Number::Int(_) | Number::WideBased(_) => Type::Integer,
        Number::Real(_) => Type::Real,
    }
}

fn as_real(number: Number) -> f64 {
    match number {
        Number::Int(value) | Number::WideBased(value) => value as f64,
        Number::Real(value) => value,
    }
}

fn within(value: f64, lo: f64, lo_inclusive: bool, hi: f64, hi_inclusive: bool) -> bool {
    (value > lo || (lo_inclusive && value == lo)) && (value < hi || (hi_inclusive && value == hi))
}

/// Split the decimal width or precision from the rest of a format specification.
fn format_digits(text: &str) -> (&str, &str) {
    let count = text.bytes().take_while(u8::is_ascii_digit).count();
    text.split_at(count)
}

/// Whether `expr` is a constant expression (Accellera Verilog-AMS LRM,
/// 4.2): made of numbers, parameters and mathematical functions of them
/// alone, whichever of its parts an evaluation reaches.
fn is_constant(expr: &Expr) -> bool {
    constant_with(expr, |function, args| {
        matches!(function, Function::Math(_)) && args.iter().all(is_constant)
    })
}

/// A simulation-constant guard may also depend on parameter presence, on
/// the connection of a port of the instance, or on thermal voltage at an explicitly supplied, fixed temperature (9.15).
fn static_intrinsic(function: Function, arity: usize) -> bool {
    match function {
        Function::Math(_)
        | Function::TableModel(_)
        | Function::ParamGiven(_)
        | Function::PortConnected(_)
        | Function::Mfactor => true,
        Function::Vt => arity == 1,
        _ => false,
    }
}

fn constant_with(expr: &Expr, permits: impl Fn(Function, &[Expr]) -> bool + Copy) -> bool {
    let constant = |part: &Expr| constant_with(part, permits);
    match &expr.kind {
        ExprKind::Const(_) | ExprKind::Param(_) => true,
        ExprKind::Convert { operand, .. } | ExprKind::Unary { operand, .. } => constant(operand),
        ExprKind::Binary { lhs, rhs, .. } => constant(lhs) && constant(rhs),
        ExprKind::Conditional {
            condition,
            then,
            otherwise,
        } => constant(condition) && constant(then) && constant(otherwise),
        ExprKind::Call { function, args } => permits(*function, args),
        _ => false,
    }
}

/// Whether `expr` is a constant expression but for the calls of `$simparam`
/// in it: what a parameter default may be.
fn is_simulator_constant(expr: &Expr) -> bool {
    constant_with(expr, |function, args| {
        matches!(function, Function::Math(_) | Function::SimParam(_))
            && args.iter().all(is_simulator_constant)
    })
}

/// Whether a part of the constant expression `expr` satisfies `test`.
fn any_part(expr: &Expr, test: &impl Fn(&Expr) -> bool) -> bool {
    let any = |part: &Expr| any_part(part, test);
    test(expr)
        || match &expr.kind {
            ExprKind::Convert { operand, .. } | ExprKind::Unary { operand, .. } => any(operand),
            ExprKind::Binary { lhs, rhs, .. } => any(lhs) || any(rhs),
            ExprKind::Conditional {
                condition,
                then,
                otherwise,
            } => any(condition) || any(then) || any(otherwise),
            ExprKind::Call { args, .. } => args.iter().any(any),
            _ => false,
        }
}

/// Whether `expr` calls `$simparam`.
fn calls_sim_param(expr: &Expr) -> bool {
    any_part(expr, &|part| {
        matches!(
            part.kind,
            ExprKind::Call {
                function: Function::SimParam(_),
                ..
            }
        )
    })
}

/// Whether the value of `expr` depends on what the simulator supplies to
/// `$simparam`, directly or through a parameter.
fn reads_simulator(params: &[Param], expr: &Expr) -> bool {
    calls_sim_param(expr)
        || any_part(expr, &|part| match part.kind {
            ExprKind::Param(id) => params.get(id.0).is_some_and(|param| param.simulator),
            _ => false,
        })
}

/// Why a constant expression of the HIR has no value, and where it was
/// found: a function or a power outside its domain, or an integer remainder
/// by zero.
#[derive(Clone, Copy)]
struct Outside {
    span: Span,
    message: &'static str,
}

/// The value of a constant expression of the HIR: `None` when it is not a
/// constant expression, or has no value. `Err` holds where a function or a
/// power was evaluated outside its domain, or an integer remainder by zero,
/// when that is why there is no value.
fn evaluate(params: &[Param], expr: &Expr) -> Result<Number, Option<Outside>> {
    if !is_constant(expr) {
        return Err(None);
    }
    let mut outside = None;
    fold(params, expr, &mut outside).ok_or(outside)
}

const OUTSIDE_DOMAIN: &str = "a constant function or power is evaluated outside its domain";
const BY_ZERO: &str = "an integer remainder is taken by zero";

/// The diagnostic of a constant expression without a value: what `outside`
/// says of it, or that it is no constant expression.
fn no_value(outside: Option<Outside>, span: Span, not_constant: String) -> Diagnostic {
    match outside {
        Some(Outside {
            span: found,
            message,
        }) => Diagnostic::error(Kind::InvalidParameter, Some(found), message),
        None => Diagnostic::error(Kind::InvalidParameter, Some(span), not_constant),
    }
}

/// Convert a real at an integer assignment or default. Ties round away from
/// zero and overflow saturates. The runtime uses the lower endpoint for NaN,
/// matching `compactc_to_int` in generated C.
pub(crate) fn real_to_integer(value: f64) -> i32 {
    if value.is_nan() {
        i32::MIN
    } else {
        value.round() as i32
    }
}

fn fold(params: &[Param], expr: &Expr, outside: &mut Option<Outside>) -> Option<Number> {
    match &expr.kind {
        ExprKind::Const(Number::WideBased(value)) => Some(Number::Int(i64::from(*value as i32))),
        ExprKind::Const(number) => Some(*number),
        ExprKind::Param(id) => params.get(id.0).and_then(|param| param.value),
        ExprKind::Convert { to, operand } => match (fold(params, operand, outside)?, to) {
            (Number::Int(value), Type::Real) => Some(Number::Real(value as f64)),
            (Number::Real(value), Type::Integer) if value.is_finite() => {
                Some(Number::Int(real_to_integer(value).into()))
            }
            (Number::Real(_), Type::Integer) => None,
            (value, _) => Some(value),
        },
        ExprKind::Unary { op, operand } => eval_unary(*op, fold(params, operand, outside)?),
        ExprKind::Binary { op, lhs, rhs } => {
            let lhs = fold(params, lhs, outside)?;
            // The logical operators stop at the operand that settles them
            // (4.2.3).
            match op {
                BinaryOp::LogAnd if as_real(lhs) == 0.0 => Some(Number::Int(0)),
                BinaryOp::LogOr if as_real(lhs) != 0.0 => Some(Number::Int(1)),
                _ => {
                    let rhs = fold(params, rhs, outside)?;
                    let (x, y) = (as_real(lhs), as_real(rhs));
                    // A negative power of an integer is not this rule's.
                    let real = expr.ty == Type::Real;
                    if *op == BinaryOp::Pow && real && !MathFunction::Pow.in_domain(x, y) {
                        outside.get_or_insert(Outside {
                            span: expr.span,
                            message: OUTSIDE_DOMAIN,
                        });
                        return None;
                    }
                    match (lhs, rhs) {
                        (Number::Int(a), Number::Int(b)) => {
                            let (Ok(a), Ok(b)) = (i32::try_from(a), i32::try_from(b)) else {
                                return None;
                            };
                            let value = integer_binary(*op, a, b);
                            if value.is_none() && *op == BinaryOp::Rem {
                                outside.get_or_insert(Outside {
                                    span: expr.span,
                                    message: BY_ZERO,
                                });
                            }
                            value.map(|value| Number::Int(value.into()))
                        }
                        _ => real_binary(*op, lhs, rhs),
                    }
                }
            }
        }
        ExprKind::Conditional {
            condition,
            then,
            otherwise,
        } => {
            let condition = as_real(fold(params, condition, outside)?) != 0.0;
            fold(params, if condition { then } else { otherwise }, outside)
        }
        ExprKind::Call {
            function: Function::Math(function),
            args,
        } => {
            let mut values = Vec::with_capacity(args.len());
            for arg in args {
                values.push(as_real(fold(params, arg, outside)?));
            }
            let x = *values.first()?;
            let y = values.get(1).copied().unwrap_or(0.0);
            let value = function.apply(&values);
            if !function.in_domain(x, y) || value.is_nan() {
                outside.get_or_insert(Outside {
                    span: expr.span,
                    message: OUTSIDE_DOMAIN,
                });
                return None;
            }
            match expr.ty {
                // `abs`, `min` and `max` of integers, which wrap as the
                // negation does: `abs(-2147483648)` is `-2147483648`.
                Type::Integer => Some(Number::Int((value as i64 as i32).into())),
                Type::Real => Some(Number::Real(value)),
            }
        }
        _ => None,
    }
}

fn eval_unary(op: UnaryOp, value: Number) -> Option<Number> {
    use UnaryOp::*;
    Some(match (op, value) {
        (Plus, value) => value,
        // The sum, the difference and the product of integers wrap
        // (Accellera Verilog-AMS LRM, 3.2), and so does the negation.
        (Minus, Number::Int(value)) => Number::Int((value as i32).wrapping_neg().into()),
        (Minus, Number::Real(value)) => Number::Real(-value),
        (LogicalNot, value) => Number::Int((as_real(value) == 0.0) as i64),
        (BitNot, Number::Int(value)) => Number::Int(!value),
        (ReduceAnd, Number::Int(value)) => Number::Int((value == -1).into()),
        (Nand, Number::Int(value)) => Number::Int((value != -1).into()),
        (ReduceOr, Number::Int(value)) => Number::Int((value != 0).into()),
        (Nor, Number::Int(value)) => Number::Int((value == 0).into()),
        (ReduceXor | Xnor, Number::Int(value)) => {
            let odd = (value as u32).count_ones() % 2 == 1;
            Number::Int((odd == (op == ReduceXor)).into())
        }
        _ => return None,
    })
}

/// An operator over two integers of the language, which are 32 bits wide
/// and two's complement (Accellera Verilog-AMS LRM, 3.2, 4.2): the sum, the
/// difference, the product and the power wrap where the result does not
/// fit; the quotient and the remainder truncate toward zero (4.2.4), and
/// `-2147483648 / -1` wraps as every other result does, with the remainder
/// zero. The count of a shift is unsigned, and one past the width shifts
/// every bit out (4.2.11); the logical shift fills with zeros, the
/// arithmetic one with the sign. `None` where the language gives no value:
/// a remainder by zero, which is an error (4.2.4), and a power by a
/// negative exponent. A quotient by zero, which the language gives no
/// result for either, is zero: [`crate::ad`] and the generated C give the
/// same. Both operands stand for integers; the lowering takes each as one.
pub(crate) fn integer_binary(op: BinaryOp, a: i32, b: i32) -> Option<i32> {
    use BinaryOp::*;
    let count = b as u32;
    Some(match op {
        Add => a.wrapping_add(b),
        Sub => a.wrapping_sub(b),
        Mul => a.wrapping_mul(b),
        Div => match b {
            0 => 0,
            -1 => a.wrapping_neg(),
            _ => a / b,
        },
        Rem => {
            return match b {
                0 => None,
                -1 => Some(0),
                _ => Some(a % b),
            }
        }
        Pow => return integer_pow(a, b),
        Lt => (a < b).into(),
        Le => (a <= b).into(),
        Gt => (a > b).into(),
        Ge => (a >= b).into(),
        Eq | CaseEq => (a == b).into(),
        Ne | CaseNe => (a != b).into(),
        Shl | Ashl => (a as u32).checked_shl(count).unwrap_or(0) as i32,
        Shr => (a as u32).checked_shr(count).unwrap_or(0) as i32,
        Ashr => a >> count.min(31),
        BitAnd => a & b,
        BitOr => a | b,
        BitXor => a ^ b,
        BitXnor => !(a ^ b),
        LogAnd => (a != 0 && b != 0).into(),
        LogOr => (a != 0 || b != 0).into(),
    })
}

/// `a ** b` over the integers, by squaring, with the product wrapping: the
/// same result as `b` products would give. A negative exponent has no
/// integer value.
fn integer_pow(a: i32, b: i32) -> Option<i32> {
    if b < 0 {
        return None;
    }
    let (mut result, mut base, mut exponent) = (1u32, a as u32, b as u32);
    while exponent != 0 {
        if exponent & 1 != 0 {
            result = result.wrapping_mul(base);
        }
        base = base.wrapping_mul(base);
        exponent >>= 1;
    }
    Some(result as i32)
}

/// An operator over two reals, or over an integer and a real: the integer
/// converted. The comparisons and the logical operators give an integer.
fn real_binary(op: BinaryOp, lhs: Number, rhs: Number) -> Option<Number> {
    use BinaryOp::*;
    let (a, b) = (as_real(lhs), as_real(rhs));
    let flag = |holds: bool| Some(Number::Int(holds.into()));
    Some(Number::Real(match op {
        Add => a + b,
        Sub => a - b,
        Mul => a * b,
        Div => a / b,
        Rem if b != 0.0 => a % b,
        Pow => a.powf(b),
        Lt => return flag(a < b),
        Le => return flag(a <= b),
        Gt => return flag(a > b),
        Ge => return flag(a >= b),
        Eq => return flag(a == b),
        Ne => return flag(a != b),
        LogAnd => return flag(a != 0.0 && b != 0.0),
        LogOr => return flag(a != 0.0 || b != 0.0),
        _ => return None,
    }))
}

/// Reports what is wrong with the ranges of the parameter `id`, each
/// failure where it stands and an aggregate one about its `from` ranges
/// last, recording each in `diags` as it is found.
fn check_ranges(params: &[Param], id: ParamId, diags: &mut Diagnostics) {
    let param = &params[id.0];
    let name = param.name.name.as_str();
    // The value shall lie in one of the `from` ranges (3.4.2).
    let mut froms = Vec::new();
    let mut inside_one = false;
    for range in &param.ranges {
        let (bounds, violated) = match range {
            ValueRange::From(range) => (range, false),
            ValueRange::Exclude(Exclusion::Range(range)) => (range, true),
            ValueRange::Exclude(Exclusion::Value(excluded)) => {
                if excluded.is_invalid() {
                    continue;
                }
                if is_constant(excluded) && reads_simulator(params, excluded) {
                    continue;
                }
                let (span, excluded) = (excluded.span, evaluate(params, excluded));
                let excluded = match excluded {
                    Ok(excluded) => excluded,
                    Err(outside) => {
                        diags.push(no_value(
                            outside,
                            span,
                            format!("the value `{name}` excludes is not a constant expression"),
                        ));
                        continue;
                    }
                };
                let Some(value) = param.value else {
                    continue;
                };
                if as_real(value) == as_real(excluded) {
                    diags.push(Diagnostic::error(
                        Kind::OutOfRange,
                        Some(span),
                        format!(
                            "the default {} of `{name}` is a value it excludes",
                            show_number(value)
                        ),
                    ));
                }
                continue;
            }
        };
        let Some((lo, hi)) = bounds_of(params, bounds, name, diags) else {
            continue;
        };
        let Some(value) = param.value else {
            continue;
        };
        let inside = within(
            as_real(value),
            lo,
            bounds.lo.inclusive,
            hi,
            bounds.hi.inclusive,
        );
        if !violated {
            froms.push(bounds);
            inside_one |= inside;
        } else if inside {
            diags.push(Diagnostic::error(
                Kind::OutOfRange,
                Some(bounds.span),
                format!(
                    "the default {} of `{name}` lies in a range it excludes {}",
                    show_number(value),
                    show_range(bounds, params)
                ),
            ));
        }
    }
    let from_count = param
        .ranges
        .iter()
        .filter(|range| matches!(range, ValueRange::From(_)))
        .count();
    if let (Some(value), Some(first), false) = (param.value, froms.first(), inside_one) {
        // A range without constant, ordered bounds is reported already, and
        // might have held the value.
        if froms.len() == from_count {
            let shown: Vec<String> = froms
                .iter()
                .map(|range| show_range(range, params))
                .collect();
            diags.push(Diagnostic::error(
                Kind::OutOfRange,
                Some(first.span),
                format!(
                    "the default {} of `{name}` lies outside its range {}",
                    show_number(value),
                    shown.join(" and ")
                ),
            ));
        }
    }
}

/// The values of the two bounds of `range`, when both are constants and the
/// lower one is below the upper one (Accellera Verilog-AMS LRM, 3.4.2).
fn bounds_of(
    params: &[Param],
    range: &Range,
    name: &str,
    diags: &mut Diagnostics,
) -> Option<(f64, f64)> {
    let lo = bound(params, &range.lo, name, "lower", diags);
    let hi = bound(params, &range.hi, name, "upper", diags);
    let (Some(lo), Some(hi)) = (lo, hi) else {
        return None;
    };
    if lo.partial_cmp(&hi) != Some(std::cmp::Ordering::Less) {
        diags.push(Diagnostic::error(
            Kind::InvalidParameter,
            Some(range.span),
            format!("the lower bound of the range of `{name}` is not below its upper bound"),
        ));
        return None;
    }
    Some((lo, hi))
}

fn bound(
    params: &[Param],
    bound: &Bound,
    name: &str,
    which: &str,
    diags: &mut Diagnostics,
) -> Option<f64> {
    // A bound that depends on the simulator is checked when the model is
    // set up.
    if bound.value.is_invalid()
        || (is_constant(&bound.value) && reads_simulator(params, &bound.value))
    {
        return None;
    }
    match evaluate(params, &bound.value) {
        Ok(value) => Some(as_real(value)),
        Err(outside) => {
            diags.push(no_value(
                outside,
                bound.value.span,
                format!("the {which} bound of the range of `{name}` is not a constant expression"),
            ));
            None
        }
    }
}

fn show_number(number: Number) -> String {
    match number {
        Number::Int(value) | Number::WideBased(value) => value.to_string(),
        Number::Real(value) => value.to_string(),
    }
}

/// A range as it is written, with its bounds evaluated: `[0:inf)`.
fn show_range(range: &Range, params: &[Param]) -> String {
    let show =
        |bound: &Bound| evaluate(params, &bound.value).map_or_else(|_| "_".to_owned(), show_number);
    format!(
        "{}{}:{}{}",
        if range.lo.inclusive { "[" } else { "(" },
        show(&range.lo),
        show(&range.hi),
        if range.hi.inclusive { "]" } else { ")" }
    )
}

fn side_word(side: Side) -> &'static str {
    match side {
        Side::Potential => "potential",
        Side::Flow => "flow",
    }
}

fn unsupported_name(what: ast::Unsupported) -> &'static str {
    use ast::Unsupported::*;
    match what {
        Forever => "a `forever` loop",
        EventControl => "an analog event control",
        IndirectContribution => "an indirect contribution",
        ArrayElement => "an access to an element of an array",
        Return => "a `return` statement",
    }
}

/// Whether the keyword names an analog operator the stage does not type:
/// one that takes arrays of coefficients, an analysis function, or the
/// generic `potential` and `flow`.
fn unread_callee(keyword: Keyword) -> bool {
    use Keyword::*;
    matches!(
        keyword,
        IdtMod
            | LaplaceNd
            | LaplaceNp
            | LaplaceZd
            | LaplaceZp
            | ZiNd
            | ZiNp
            | ZiZd
            | ZiZp
            | Analysis
            | AcStim
            | Potential
            | Flow
    )
}

/// A noise function with the factors multiplying it, in a term of the value
/// of a contribution (Accellera Verilog-AMS LRM, 4.6.4): `white_noise(p)`,
/// `k * flicker_noise(a, e)`, `white_noise(p) * k` or `a * (b *
/// white_noise(p))`.
struct NoiseTerm<'a> {
    /// The factors, as they are written from the noise function outward.
    factors: Vec<&'a ast::Expr>,
    /// The function.
    function: NoiseFunction,
    /// The arguments of the call.
    args: &'a [ast::Expr],
    /// From the name of the function to the closing parenthesis.
    span: Span,
}

/// The noise function `expr` is, with the factors multiplying it; `None`
/// when `expr` is not a noise function multiplied by factors alone.
fn noise_term(expr: &ast::Expr) -> Option<NoiseTerm<'_>> {
    match &expr.kind {
        ast::ExprKind::Call { callee, args } => {
            let function = Keyword::lookup(&callee.name).and_then(NoiseFunction::from_keyword)?;
            Some(NoiseTerm {
                factors: Vec::new(),
                function,
                args,
                span: expr.span,
            })
        }
        ast::ExprKind::Binary {
            op: BinaryOp::Mul,
            lhs,
            rhs,
        } => match (noise_term(lhs), noise_term(rhs)) {
            (Some(mut term), None) => {
                term.factors.push(rhs);
                Some(term)
            }
            (None, Some(mut term)) => {
                term.factors.push(lhs);
                Some(term)
            }
            _ => None,
        },
        _ => None,
    }
}

/// `a`, `a and b`, or `a, b and c`.
fn join(names: &[&str]) -> String {
    match names {
        [one] => format!("nature `{one}`"),
        [first, second] => format!("natures `{first}` and `{second}`"),
        _ => {
            let (last, rest) = names.split_last().expect("at least one name");
            let rest: Vec<String> = rest.iter().map(|name| format!("`{name}`")).collect();
            format!("natures {} and `{last}`", rest.join(", "))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preproc::{preprocess_source, Options as SourceOptions};
    use crate::syntax;

    /// A module with the parameter declarations `declarations`, lowered.
    fn parameters(declarations: &str) -> Analyzed {
        let text = format!(
            concat!(
                "`include \"disciplines.vams\"\n",
                "module m(p);\n",
                "  inout p;\n",
                "  electrical p;\n",
                "{}",
                "endmodule\n",
            ),
            declarations
        );
        let out =
            preprocess_source("test.va", &text, &SourceOptions::default()).expect("no include");
        let parsed = syntax::parse(&out, &syntax::Options::default());
        assert!(!parsed.has_errors(), "{}", parsed.render(&out));
        analyze(parsed.items(), &Options::default())
    }

    fn value(analyzed: &Analyzed, name: &str) -> Option<Number> {
        let module = &analyzed.modules[0];
        module[module.param(name).expect("the parameter")].value
    }

    fn kinds(analyzed: &Analyzed) -> Vec<Kind> {
        analyzed.diagnostics().iter().map(|d| d.kind).collect()
    }

    #[test]
    fn integer_arithmetic_stays_integral_and_real_arithmetic_does_not() {
        let analyzed = parameters(concat!(
            "  parameter real a = 7 / 2;\n",
            "  parameter real b = 7.0 / 2;\n",
            "  parameter integer c = -7 / 2;\n",
            "  parameter integer d = 7 % 3;\n",
            "  parameter integer e = 2 ** 10;\n",
            "  parameter real f = 2.0 ** -1;\n",
            "  parameter integer g = 1 << 4 >> 1;\n",
            "  parameter integer h = ~0 & 255;\n",
            "  parameter integer i = 1 | 6 ^ 5;\n",
            "  parameter integer j = !0 + (1 < 2) + (2 == 2) + (3 != 3);\n",
        ));
        assert_eq!(kinds(&analyzed), []);
        assert_eq!(
            [
                value(&analyzed, "a"),
                value(&analyzed, "b"),
                value(&analyzed, "c"),
                value(&analyzed, "d"),
                value(&analyzed, "e"),
                value(&analyzed, "f"),
                value(&analyzed, "g"),
                value(&analyzed, "h"),
                value(&analyzed, "i"),
                value(&analyzed, "j"),
            ],
            [
                Some(Number::Real(3.0)),
                Some(Number::Real(3.5)),
                Some(Number::Int(-3)),
                Some(Number::Int(1)),
                Some(Number::Int(1024)),
                Some(Number::Real(0.5)),
                Some(Number::Int(8)),
                Some(Number::Int(255)),
                // `^` binds tighter than `|`: 1 | (6 ^ 5).
                Some(Number::Int(3)),
                Some(Number::Int(3)),
            ]
        );
    }

    #[test]
    fn a_real_is_rounded_to_the_nearest_integer_for_an_integer_parameter() {
        let analyzed = parameters(concat!(
            "  parameter integer a = 2.4;\n",
            "  parameter integer b = 2.5;\n",
            "  parameter integer c = 3.5;\n",
            "  parameter integer d = -2.5;\n",
            "  parameter integer e = -2.4;\n",
            "  parameter integer f = -(2.0 + 1.0);\n",
            "  parameter real g = 3;\n",
        ));
        assert_eq!(kinds(&analyzed), []);
        assert_eq!(
            [
                value(&analyzed, "a"),
                value(&analyzed, "b"),
                value(&analyzed, "c"),
                value(&analyzed, "d"),
                value(&analyzed, "e"),
                value(&analyzed, "f"),
                value(&analyzed, "g"),
            ],
            [
                Some(Number::Int(2)),
                Some(Number::Int(3)),
                Some(Number::Int(4)),
                Some(Number::Int(-3)),
                Some(Number::Int(-2)),
                Some(Number::Int(-3)),
                Some(Number::Real(3.0)),
            ]
        );
    }

    #[test]
    fn the_mathematical_functions_evaluate_over_constants() {
        let analyzed = parameters(concat!(
            "  parameter real a = min(1, 2) + max(1, 2) + pow(2, 3) + hypot(3, 4);\n",
            "  parameter real b = 4 * atan2(1, 1);\n",
            "  parameter real c = ln(exp(1)) + log(100) + sqrt(16) + abs(-2);\n",
            "  parameter real d = floor(2.7) + ceil(2.1) + ln1p(0) + expm1(0);\n",
            "  parameter real e = (1 < 2) ? 1.5 : 2.5;\n",
            "  parameter real f = (1 > 2) ? 1.5 : 2.5;\n",
            "  parameter real g = hypot(3, 4) from [5:6];\n",
        ));
        assert_eq!(kinds(&analyzed), []);
        let close = |name: &str, expected: f64| {
            let Some(Number::Real(found)) = value(&analyzed, name) else {
                panic!("{name} is a real")
            };
            assert!(
                (found - expected).abs() < 1e-12,
                "{name}: {found} vs {expected}"
            );
        };
        close("a", 16.0);
        close("b", std::f64::consts::PI);
        close("c", 1.0 + 2.0 + 4.0 + 2.0);
        close("d", 5.0);
        close("e", 1.5);
        close("f", 2.5);
        assert_eq!(value(&analyzed, "g"), Some(Number::Real(5.0)));
    }

    #[test]
    fn what_the_stage_cannot_evaluate_is_not_a_constant() {
        // Two out-of-range literals, two remainders by zero and a negative
        // integer exponent.
        let analyzed = parameters(concat!(
            "  parameter integer a = 3037000500 * 3037000500;\n",
            "  parameter integer c = 1 % 0;\n",
            "  parameter integer c2 = 7 % (3 - 3);\n",
            "  parameter integer d = 2 ** -1;\n",
        ));
        assert_eq!(
            kinds(&analyzed),
            [
                Kind::MalformedNumber,
                Kind::MalformedNumber,
                Kind::InvalidParameter,
                Kind::InvalidParameter,
                Kind::InvalidParameter,
            ],
            "{}",
            analyzed
                .diagnostics()
                .iter()
                .map(|d| d.message.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        );
        for name in ["a", "c", "c2", "d"] {
            assert_eq!(value(&analyzed, name), None, "{name}");
        }
        // The remainder by zero is said where the remainder stands.
        let messages: Vec<&str> = analyzed
            .diagnostics()
            .iter()
            .map(|d| d.message.as_str())
            .collect();
        assert!(messages[0].contains("signed 32-bit"), "{messages:?}");
        assert_eq!(messages[1], messages[0]);
        assert_eq!(messages[2], "an integer remainder is taken by zero");
        assert_eq!(messages[3], "an integer remainder is taken by zero");
        assert!(
            messages[4].contains("not a constant expression"),
            "{messages:?}"
        );
        let spans: Vec<Option<Span>> = analyzed.diagnostics().iter().map(|d| d.span).collect();
        let module = &analyzed.modules[0];
        let default = module[module.param("c").expect("the parameter")]
            .default
            .span;
        assert_eq!(spans[2], Some(default), "anchored at the remainder");
    }

    #[test]
    fn integer_arithmetic_wraps_and_a_quotient_by_zero_is_zero() {
        // The sum, the difference, the product and the power wrap where the
        // result does not fit (Accellera Verilog-AMS LRM, 3.2); the quotient
        // and the remainder truncate toward zero, the quotient that does not
        // fit wraps, and a quotient by zero is zero.
        let analyzed = parameters(concat!(
            "  parameter integer a = 2147483647 + 1;\n",
            "  parameter integer b = 2147483647 * 2147483647;\n",
            "  parameter integer c = -7 / 3;\n",
            "  parameter integer d = -7 % 3;\n",
            "  parameter integer e = -2147483648 / -1;\n",
            "  parameter integer f = -2147483648 % -1;\n",
            "  parameter integer g = 1 / 0;\n",
            "  parameter integer h = 2 ** 31;\n",
            "  parameter integer i = -(-2147483648);\n",
            "  parameter integer j = 1 << 31;\n",
            "  parameter integer k = -1 >> 1;\n",
            "  parameter integer l = 5 === 5;\n",
            "  parameter integer m = 5 !== 5;\n",
            "  parameter integer n = -2147483648 - 1;\n",
            "  parameter integer o = 3 ** 21;\n",
            "  parameter integer q = 2 ** 0;\n",
        ));
        assert_eq!(kinds(&analyzed), []);
        assert_eq!(
            ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "q"]
                .map(|name| value(&analyzed, name)),
            [
                Some(Number::Int(i32::MIN as i64)),
                Some(Number::Int(1)),
                Some(Number::Int(-2)),
                Some(Number::Int(-1)),
                Some(Number::Int(i32::MIN as i64)),
                Some(Number::Int(0)),
                Some(Number::Int(0)),
                Some(Number::Int(i32::MIN as i64)),
                Some(Number::Int(i32::MIN as i64)),
                Some(Number::Int(i32::MIN as i64)),
                Some(Number::Int(i32::MAX as i64)),
                Some(Number::Int(1)),
                Some(Number::Int(0)),
                Some(Number::Int(i32::MAX as i64)),
                Some(Number::Int(3i64.pow(21) as i32 as i64)),
                Some(Number::Int(1)),
            ]
        );
    }

    #[test]
    fn a_value_is_within_a_range_by_the_inclusiveness_of_its_ends() {
        let inf = f64::INFINITY;
        assert!(within(0.0, 0.0, true, inf, false));
        assert!(!within(0.0, 0.0, false, inf, false));
        assert!(within(1.0, 0.0, true, 1.0, true));
        assert!(!within(1.0, 0.0, true, 1.0, false));
        assert!(within(0.5, 0.0, false, 1.0, false));
        assert!(!within(0.0, 0.0, false, 1.0, false));
        assert!(!within(f64::NAN, 0.0, true, inf, false));
        assert!(within(3.0, 3.0, true, 3.0, true));
    }

    #[test]
    fn names_are_joined_for_a_message() {
        assert_eq!(join(&["A"]), "nature `A`");
        assert_eq!(join(&["A", "B"]), "natures `A` and `B`");
        assert_eq!(join(&["A", "B", "C"]), "natures `A`, `B` and `C`");
    }

    #[test]
    fn every_intrinsic_has_the_arity_it_is_given_by() {
        for keyword in [
            Keyword::Ln,
            Keyword::Ln1p,
            Keyword::Log,
            Keyword::Exp,
            Keyword::Expm1,
            Keyword::Sqrt,
            Keyword::Abs,
            Keyword::Floor,
            Keyword::Ceil,
            Keyword::Sin,
            Keyword::Cos,
            Keyword::Tan,
            Keyword::Asin,
            Keyword::Acos,
            Keyword::Atan,
            Keyword::Sinh,
            Keyword::Cosh,
            Keyword::Tanh,
            Keyword::Asinh,
            Keyword::Acosh,
            Keyword::Atanh,
        ] {
            let function = Function::Math(MathFunction::from_keyword(keyword).expect("a function"));
            assert_eq!(function.as_str(), keyword.as_str());
            assert_eq!(function.arity(), (1, Some(1)));
        }
        for keyword in [
            Keyword::Min,
            Keyword::Max,
            Keyword::Pow,
            Keyword::Atan2,
            Keyword::Hypot,
        ] {
            let function = Function::Math(MathFunction::from_keyword(keyword).expect("a function"));
            assert_eq!(function.as_str(), keyword.as_str());
            assert_eq!(function.arity(), (2, Some(2)));
        }
        for keyword in [
            Keyword::Ddt,
            Keyword::Ddx,
            Keyword::Idt,
            Keyword::AbsDelay,
            Keyword::Transition,
            Keyword::Slew,
            Keyword::LastCrossing,
            Keyword::Limexp,
        ] {
            let function =
                Function::Operator(AnalogOperator::from_keyword(keyword).expect("an operator"));
            assert_eq!(function.as_str(), keyword.as_str());
            let (least, Some(most)) = function.arity() else {
                panic!("a bounded arity")
            };
            assert!(least >= 1 && most >= least);
            for index in 0..most {
                assert!(
                    !matches!(function.argument(index), Argument::Probe) || keyword == Keyword::Ddx
                );
            }
        }
        assert_eq!(Function::Vt.arity(), (0, Some(1)));
        assert_eq!(Function::Vt.as_str(), "$vt");
        assert_eq!(Function::Temperature.arity(), (0, Some(0)));
        assert_eq!(Function::ParamGiven(ParamId(0)).as_str(), "$param_given");
    }

    #[test]
    fn a_text_without_a_module_lowers_to_nothing() {
        let text = "`include \"disciplines.vams\"\n";
        let out =
            preprocess_source("test.va", text, &SourceOptions::default()).expect("no include");
        let parsed = syntax::parse(&out, &syntax::Options::default());
        let analyzed = analyze(parsed.items(), &Options::default());
        assert!(!analyzed.has_errors());
        assert!(analyzed.modules().is_empty());
        assert_eq!(analyzed.natures().len(), 6);
        assert_eq!(analyzed.disciplines().len(), 4);
        assert_eq!(analyzed.natures()[0].name.name, "Charge");
        assert_eq!(analyzed.disciplines()[0].name.name, "electrical");
        let charge = analyzed.nature("Charge").expect("Charge");
        assert_eq!(analyzed[charge].ddt_nature, analyzed.nature("Current"));
        assert_eq!(analyzed[charge].idt_nature, None);
        let voltage = analyzed.nature("Voltage").expect("Voltage");
        assert_eq!(
            analyzed[voltage].access.as_ref().map(|a| a.name.as_str()),
            Some("V")
        );
        assert_eq!(analyzed[voltage].idt_nature, analyzed.nature("Flux"));
    }
}
