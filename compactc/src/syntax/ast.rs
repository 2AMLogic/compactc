//! The declarations and the analog statements a parse finds, each keeping
//! the source it was written in.
//!
//! Every node holds a [`Span`]: the exact bytes of the source it was written
//! in. A span lies in one file unless an expanded `include` runs through
//! the node, in which case its two ends are still real positions, in the
//! two files.

use crate::preproc::Span;

use super::token::Number;

/// A name as it is written in the source, with the span it has there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ident {
    /// The name itself, without the backslash an escaped identifier is
    /// written with (Accellera Verilog-AMS LRM, 2.8.1).
    pub name: String,
    /// Where the name is written.
    pub span: Span,
}

/// An expression, with the exact span of the source it is written in.
///
/// Parentheses are not kept as nodes of their own: the span of the
/// expression they group covers them, so that `(1 + 2) * 3` is a
/// multiplication of an addition written as `(1 + 2)` by `3`.
#[derive(Clone, Debug, PartialEq)]
pub struct Expr {
    /// What the expression is.
    pub kind: ExprKind,
    /// Where the expression is written.
    pub span: Span,
}

impl Expr {
    /// The expression that stands where the parser expected one and found
    /// none: it keeps the declarations around it whole.
    pub fn missing(span: Span) -> Self {
        Self {
            kind: ExprKind::Missing,
            span,
        }
    }

    /// Whether the parser found no expression here.
    pub fn is_missing(&self) -> bool {
        self.kind == ExprKind::Missing
    }
}

/// What an [`Expr`] is. The operators are those of Accellera Verilog-AMS
/// LRM, 4.2, a literal is a number (2.6) or a string (2.7).
#[derive(Clone, Debug, PartialEq)]
pub enum ExprKind {
    /// A number as it is written.
    Number(Number),
    /// A string literal, with its escape sequences resolved.
    Str(String),
    /// A name: a parameter, a variable, a net, or a system function such
    /// as `$vt` written without its parentheses.
    Ident(Ident),
    /// The keyword `inf`, infinity (Accellera Verilog-AMS LRM, 3.4.2). A
    /// negative infinity is [`Unary`](Self::Unary) minus of it.
    Inf,
    /// A unary operator and its operand.
    Unary {
        /// The operator.
        op: UnaryOp,
        /// What it is applied to.
        operand: Box<Expr>,
    },
    /// A binary operator and its two operands.
    Binary {
        /// The operator.
        op: BinaryOp,
        /// The operand on the left.
        lhs: Box<Expr>,
        /// The operand on the right.
        rhs: Box<Expr>,
    },
    /// `condition ? then : otherwise`.
    Conditional {
        /// What chooses between the two.
        condition: Box<Expr>,
        /// The value when the condition holds.
        then: Box<Expr>,
        /// The value when it does not.
        otherwise: Box<Expr>,
    },
    /// A call `callee(arguments)`. The callee is an identifier, a keyword
    /// the language names a function by, such as `exp`, or a system name.
    Call {
        /// The name of the function.
        callee: Ident,
        /// The arguments, in order.
        args: Vec<Expr>,
    },
    /// An access function applied to a port between angle brackets, as in
    /// `I(<p>)`: the flow into the module through the port (Accellera
    /// Verilog-AMS LRM, 5.4.3, A.8.2).
    PortAccess(Box<SignalAccess>),
    /// An assignment pattern `'{ a, b, ... }` (Accellera Verilog-AMS LRM,
    /// 4.6.4.3): its entries as a flat list, in the order they are written.
    /// The inline table `noise_table` and `noise_table_log` read is one.
    List(Vec<Expr>),
    /// The expression the parser expected and did not find.
    Missing,
}

/// A unary operator (Accellera Verilog-AMS LRM, 4.2, Table 4-1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UnaryOp {
    /// `+`
    Plus,
    /// `-`
    Minus,
    /// `!`
    LogicalNot,
    /// `~`
    BitNot,
    /// `&`
    ReduceAnd,
    /// `~&`
    Nand,
    /// `|`
    ReduceOr,
    /// `~|`
    Nor,
    /// `^`
    ReduceXor,
    /// `~^` and `^~`
    Xnor,
}

impl UnaryOp {
    /// The symbol the operator is written with.
    /// [`UnaryOp::Xnor`] is given as `~^`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Plus => "+",
            Self::Minus => "-",
            Self::LogicalNot => "!",
            Self::BitNot => "~",
            Self::ReduceAnd => "&",
            Self::Nand => "~&",
            Self::ReduceOr => "|",
            Self::Nor => "~|",
            Self::ReduceXor => "^",
            Self::Xnor => "~^",
        }
    }
}

/// A binary operator (Accellera Verilog-AMS LRM, 4.2, Table 4-1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BinaryOp {
    /// `+`
    Add,
    /// `-`
    Sub,
    /// `*`
    Mul,
    /// `/`
    Div,
    /// `%`
    Rem,
    /// `**`
    Pow,
    /// `<<`
    Shl,
    /// `>>`
    Shr,
    /// `<<<`
    Ashl,
    /// `>>>`
    Ashr,
    /// `<`
    Lt,
    /// `<=`
    Le,
    /// `>`
    Gt,
    /// `>=`
    Ge,
    /// `==`
    Eq,
    /// `!=`
    Ne,
    /// `===`
    CaseEq,
    /// `!==`
    CaseNe,
    /// `&`
    BitAnd,
    /// `^`
    BitXor,
    /// `^~` and `~^`
    BitXnor,
    /// `|`
    BitOr,
    /// `&&`
    LogAnd,
    /// `||`
    LogOr,
}

impl BinaryOp {
    /// The symbol the operator is written with.
    /// [`BinaryOp::BitXnor`] is given as `~^`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Add => "+",
            Self::Sub => "-",
            Self::Mul => "*",
            Self::Div => "/",
            Self::Rem => "%",
            Self::Pow => "**",
            Self::Shl => "<<",
            Self::Shr => ">>",
            Self::Ashl => "<<<",
            Self::Ashr => ">>>",
            Self::Lt => "<",
            Self::Le => "<=",
            Self::Gt => ">",
            Self::Ge => ">=",
            Self::Eq => "==",
            Self::Ne => "!=",
            Self::CaseEq => "===",
            Self::CaseNe => "!==",
            Self::BitAnd => "&",
            Self::BitXor => "^",
            Self::BitXnor => "~^",
            Self::BitOr => "|",
            Self::LogAnd => "&&",
            Self::LogOr => "||",
        }
    }
}

/// One `name = value` of an attribute instance (Accellera Verilog-AMS LRM,
/// 2.9).
#[derive(Clone, Debug, PartialEq)]
pub struct Attribute {
    /// The name of the attribute.
    pub name: Ident,
    /// The value assigned to it, or `None` when none is, in which case the
    /// LRM takes the value of the attribute to be 1.
    pub value: Option<Expr>,
    /// Where the attribute is written, from its name to its value.
    pub span: Span,
}

/// The direction of a port (Accellera Verilog-AMS LRM, 6.5.2.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Direction {
    /// `inout`
    Inout,
    /// `input`
    Input,
    /// `output`
    Output,
}

impl Direction {
    /// The keyword the direction is written with.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Inout => "inout",
            Self::Input => "input",
            Self::Output => "output",
        }
    }
}

/// Whether a nature is bound to the potential or to the flow of a
/// discipline (Accellera Verilog-AMS LRM, 3.6.2.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Side {
    /// `potential`
    Potential,
    /// `flow`
    Flow,
}

/// The domain of a discipline (Accellera Verilog-AMS LRM, 3.6.2.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Domain {
    /// `continuous`
    Continuous,
    /// `discrete`
    Discrete,
}

/// A nature attribute and the value assigned to it (Accellera Verilog-AMS
/// LRM, 3.6.1).
#[derive(Clone, Debug, PartialEq)]
pub struct NatureAttribute {
    /// The attribute: `abstol`, `access`, `ddt_nature`, `idt_nature`,
    /// `units`, or one the model defines (3.6.1.3).
    pub name: Ident,
    /// The value assigned to it.
    pub value: Expr,
    /// Where the attribute is written, from its name to the semicolon.
    pub span: Span,
}

/// What a nature is derived from (Accellera Verilog-AMS LRM, 3.6.1.1,
/// 3.6.2.6).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NatureParent {
    /// Another nature.
    Nature(Ident),
    /// The nature a discipline binds to its potential or to its flow, as
    /// in `ttl.flow`.
    Discipline {
        /// The discipline.
        name: Ident,
        /// Which of its two natures.
        side: Side,
    },
}

/// A `nature` declaration (Accellera Verilog-AMS LRM, 3.6.1).
#[derive(Clone, Debug, PartialEq)]
pub struct NatureDecl {
    /// The name of the nature.
    pub name: Ident,
    /// The nature this one is derived from, if any.
    pub parent: Option<NatureParent>,
    /// The attributes, in the order they are written.
    pub attributes: Vec<NatureAttribute>,
    /// From `nature` to `endnature`.
    pub span: Span,
}

impl NatureDecl {
    /// The attribute called `name`, or `None` when the nature defines no
    /// such attribute.
    pub fn attribute(&self, name: &str) -> Option<&NatureAttribute> {
        self.attributes
            .iter()
            .find(|attribute| attribute.name.name == name)
    }
}

/// One item of a `discipline` declaration (Accellera Verilog-AMS LRM,
/// 3.6.2).
#[derive(Clone, Debug, PartialEq)]
pub enum DisciplineItem {
    /// A nature binding, `potential Voltage;` or `flow Current;`
    /// (3.6.2.1).
    Binding {
        /// Whether the nature is bound to the potential or to the flow.
        side: Side,
        /// The nature.
        nature: Ident,
        /// From `potential` or `flow` to the semicolon.
        span: Span,
    },
    /// A domain binding, `domain continuous;` or `domain discrete;`
    /// (3.6.2.2).
    Domain {
        /// The domain.
        value: Domain,
        /// From `domain` to the semicolon.
        span: Span,
    },
    /// An attribute of the bound nature overridden, as in
    /// `flow.abstol = 10u;` (3.6.2.5).
    Override {
        /// Whether the nature is bound to the potential or to the flow.
        side: Side,
        /// The attribute overridden, such as `abstol`.
        attribute: Ident,
        /// The value given to it.
        value: Expr,
        /// From `potential` or `flow` to the semicolon.
        span: Span,
    },
    /// An attribute the model defines for the discipline (3.6.2.7).
    Attribute {
        /// The name of the attribute.
        name: Ident,
        /// The value assigned to it.
        value: Expr,
        /// From the name to the semicolon.
        span: Span,
    },
}

/// A `discipline` declaration (Accellera Verilog-AMS LRM, 3.6.2).
#[derive(Clone, Debug, PartialEq)]
pub struct DisciplineDecl {
    /// The name of the discipline.
    pub name: Ident,
    /// The bindings and attributes, in the order they are written.
    pub items: Vec<DisciplineItem>,
    /// From `discipline` to `enddiscipline`.
    pub span: Span,
}

impl DisciplineDecl {
    /// The nature bound to the potential, if any.
    pub fn potential(&self) -> Option<&Ident> {
        self.items.iter().find_map(|item| match item {
            DisciplineItem::Binding {
                side: Side::Potential,
                nature,
                ..
            } => Some(nature),
            _ => None,
        })
    }

    /// The nature bound to the flow, if any.
    pub fn flow(&self) -> Option<&Ident> {
        self.items.iter().find_map(|item| match item {
            DisciplineItem::Binding {
                side: Side::Flow,
                nature,
                ..
            } => Some(nature),
            _ => None,
        })
    }

    /// The domain declared, if any.
    pub fn domain(&self) -> Option<Domain> {
        self.items.iter().find_map(|item| match item {
            DisciplineItem::Domain { value, .. } => Some(*value),
            _ => None,
        })
    }
}

/// A port of the module header (Accellera Verilog-AMS LRM, 6.5.1).
#[derive(Clone, Debug, PartialEq)]
pub struct Port {
    /// The name of the port.
    pub name: Ident,
    /// The attributes written before the port, or before the declaration
    /// of the ports it continues.
    pub attributes: Vec<Attribute>,
    /// The direction the header declares the port with, if it declares
    /// one (6.5.2.2); otherwise the module body declares it.
    pub direction: Option<Direction>,
    /// The discipline the header declares the port with, if it declares
    /// one (6.5.2.1).
    pub discipline: Option<Ident>,
    /// From the direction or the name of the port to its name.
    pub span: Span,
}

/// The declaration of a module's ports by direction (Accellera
/// Verilog-AMS LRM, 6.5.2.2), such as `inout electrical a, b;`.
#[derive(Clone, Debug, PartialEq)]
pub struct PortDecl {
    /// The attributes written before the declaration.
    pub attributes: Vec<Attribute>,
    /// The direction of every port of the declaration.
    pub direction: Direction,
    /// The discipline of the ports, if the declaration names one.
    pub discipline: Option<Ident>,
    /// The ports, in the order they are written.
    pub ports: Vec<Ident>,
    /// From the direction to the semicolon.
    pub span: Span,
}

/// One net or variable of a declaration, with the value it starts from
/// when the declaration gives one (Accellera Verilog-AMS LRM, 3.2, 3.6.3).
#[derive(Clone, Debug, PartialEq)]
pub struct Declarator {
    /// The name of the net or the variable.
    pub name: Ident,
    /// The value assigned to it in the declaration, if any.
    pub initial: Option<Expr>,
    /// From the name to the value.
    pub span: Span,
}

/// A declaration of nets of a discipline (Accellera Verilog-AMS LRM,
/// 3.6.3), such as `electrical n1, n2;`. A net used by the analog behavior
/// is an internal node of the module.
#[derive(Clone, Debug, PartialEq)]
pub struct NodeDecl {
    /// The attributes written before the declaration.
    pub attributes: Vec<Attribute>,
    /// The discipline of every net of the declaration.
    pub discipline: Ident,
    /// The nets, in the order they are written.
    pub nodes: Vec<Declarator>,
    /// From the discipline to the semicolon.
    pub span: Span,
}

/// A declaration of nets as the global reference node (Accellera
/// Verilog-AMS LRM, 3.6.4), such as `ground gnd;`.
#[derive(Clone, Debug, PartialEq)]
pub struct GroundDecl {
    /// The attributes written before the declaration.
    pub attributes: Vec<Attribute>,
    /// The discipline of the nets, if the declaration names one.
    pub discipline: Option<Ident>,
    /// The nets, in the order they are written.
    pub nodes: Vec<Ident>,
    /// From `ground` to the semicolon.
    pub span: Span,
}

/// The type of a parameter or of a variable (Accellera Verilog-AMS LRM,
/// 3.2, 3.4.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Type {
    /// `integer`
    Integer,
    /// `real`
    Real,
}

impl Type {
    /// The keyword the type is written with.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Integer => "integer",
            Self::Real => "real",
        }
    }
}

/// One end of a [`Range`] (Accellera Verilog-AMS LRM, 3.4.2).
#[derive(Clone, Debug, PartialEq)]
pub struct Bound {
    /// The value of the end, an expression or `inf`.
    pub value: Expr,
    /// Whether the end belongs to the range: `[` and `]` include it, `(`
    /// and `)` leave it out.
    pub inclusive: bool,
}

/// A range of values between two bounds, written `[lo:hi]`, `(lo:hi]`,
/// `[lo:hi)` or `(lo:hi)` (Accellera Verilog-AMS LRM, 3.4.2).
#[derive(Clone, Debug, PartialEq)]
pub struct Range {
    /// The lower end.
    pub lo: Bound,
    /// The upper end.
    pub hi: Bound,
    /// From the opening bracket to the closing one.
    pub span: Span,
}

/// A range of values a parameter may not take (Accellera Verilog-AMS LRM,
/// 3.4.2): one value after `exclude`, or a range written as after `from`.
#[derive(Clone, Debug, PartialEq)]
pub enum Exclusion {
    /// One value, as in `exclude 0`.
    Value(Expr),
    /// A range, as in `exclude (10:20)`.
    Range(Range),
}

/// What a parameter's values shall satisfy, or shall not (Accellera
/// Verilog-AMS LRM, 3.4.2).
#[derive(Clone, Debug, PartialEq)]
pub enum ValueRange {
    /// `from [0:inf)`: the value of the parameter shall lie in the range.
    From(Range),
    /// `exclude 0`: the value of the parameter shall be neither this
    /// value nor in this range.
    Exclude(Exclusion),
}

/// One parameter of a `parameter` declaration (Accellera Verilog-AMS LRM,
/// 3.4).
#[derive(Clone, Debug, PartialEq)]
pub struct Parameter {
    /// The name of the parameter.
    pub name: Ident,
    /// The default value of the parameter.
    pub default: Expr,
    /// The ranges its value shall lie in and the values it shall not take,
    /// in the order they are written.
    pub ranges: Vec<ValueRange>,
    /// From the name to the last range.
    pub span: Span,
}

/// A `parameter` or `localparam` declaration (Accellera Verilog-AMS LRM,
/// 3.4, 3.4.5).
#[derive(Clone, Debug, PartialEq)]
pub struct ParameterDecl {
    /// The attributes written before the declaration.
    pub attributes: Vec<Attribute>,
    /// Whether the declaration is a `localparam`, whose parameters cannot be
    /// set from outside the module (3.4.5).
    pub local: bool,
    /// The type of every parameter of the declaration.
    pub ty: Type,
    /// The parameters, in the order they are written.
    pub params: Vec<Parameter>,
    /// From `parameter` or `localparam` to the semicolon, or to the end of
    /// the list the declaration stands in.
    pub span: Span,
}

/// An `aliasparam` declaration, `aliasparam name = target;` (Accellera
/// Verilog-AMS LRM, 3.4.7): another name a parameter is set by.
#[derive(Clone, Debug, PartialEq)]
pub struct AliasDecl {
    /// The attributes written before the declaration.
    pub attributes: Vec<Attribute>,
    /// The other name.
    pub name: Ident,
    /// The parameter it names.
    pub target: Ident,
    /// From `aliasparam` to the semicolon.
    pub span: Span,
}

/// A declaration of `integer` or `real` variables (Accellera Verilog-AMS
/// LRM, 3.2).
#[derive(Clone, Debug, PartialEq)]
pub struct VarDecl {
    /// The attributes written before the declaration.
    pub attributes: Vec<Attribute>,
    /// The type of every variable of the declaration.
    pub ty: Type,
    /// The variables, in the order they are written.
    pub vars: Vec<Declarator>,
    /// From the type to the semicolon.
    pub span: Span,
}

/// The terminals of a named branch (Accellera Verilog-AMS LRM, 3.12).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BranchTerminals {
    /// A branch from one net to another, or from the net to the ground
    /// when `to` is `None`.
    Nets {
        /// The net the branch starts from.
        from: Ident,
        /// The net the branch ends at, when a second one is given.
        to: Option<Ident>,
    },
    /// A branch between the two sides of a port, as in `branch (<p>)`. It
    /// gives access to the flow into the module through the port (3.12.1).
    Port(Ident),
}

/// A declaration of named branches (Accellera Verilog-AMS LRM, 3.12), such
/// as `branch (a, b) ab;`.
#[derive(Clone, Debug, PartialEq)]
pub struct BranchDecl {
    /// The attributes written before the declaration.
    pub attributes: Vec<Attribute>,
    /// The nets, or the port, the branches stand between.
    pub terminals: BranchTerminals,
    /// The names of the branches, in the order they are written.
    pub names: Vec<Ident>,
    /// From `branch` to the semicolon.
    pub span: Span,
}

/// The analog behavior of a module: `analog` followed by one statement
/// (Accellera Verilog-AMS LRM, 5.2, A.6.2).
#[derive(Clone, Debug, PartialEq)]
pub struct AnalogBlock {
    /// The attributes written before `analog`.
    pub attributes: Vec<Attribute>,
    /// Whether `initial` follows `analog`: the block then runs once, to set
    /// its variables up, and not at every point (5.2.1).
    pub initial: bool,
    /// The one statement of the block, a single statement or a sequential
    /// block.
    pub statement: Stmt,
    /// From `analog` to the end of the statement.
    pub span: Span,
}

/// One analog statement, with the exact span of the source it is written
/// in.
#[derive(Clone, Debug, PartialEq)]
pub struct Stmt {
    /// What the statement is.
    pub kind: StmtKind,
    /// Where the statement is written: from its first keyword, or the name
    /// it assigns to, to the semicolon that ends it or the `end`,
    /// `endcase` or `else` that closes it.
    pub span: Span,
    /// The attributes written before the statement (Accellera Verilog-AMS
    /// LRM, A.6.4).
    pub attributes: Vec<Attribute>,
}

/// What a [`Stmt`] is: the statements of the analog block (Accellera
/// Verilog-AMS LRM, A.6.4).
#[derive(Clone, Debug, PartialEq)]
pub enum StmtKind {
    /// The null statement `;` (A.6.4, `analog_statement_or_null`).
    Null,
    /// A sequential block, `begin ... end` (5.3.1).
    Block(Block),
    /// An assignment to a variable, `x = expr;` (5.7).
    Assignment(Assignment),
    /// A contribution to a branch, `I(a, b) <+ expr;` (5.6.1).
    Contribution(Contribution),
    /// A conditional statement, `if`, its `else if`s and its `else`
    /// (5.8.1).
    If(IfStmt),
    /// A case statement, `case ... endcase` (5.8.3).
    Case(CaseStmt),
    /// A looping statement, `repeat`, `while` or `for` (5.9, A.6.8).
    Loop(LoopStmt),
    /// A system task enable, `$strobe("x is %g", x);` (A.6.9).
    SystemTask(SystemTask),
    /// A statement under `@(initial_step)` (5.10.2, A.6.5).
    InitialStep(InitialStep),
    /// A construct of the language the parser does not read yet. It is
    /// reported where it stands and kept in the tree.
    Unsupported(Unsupported),
    /// A statement the parser could not read. Its errors are reported, and
    /// it is kept in the tree.
    Invalid,
}

/// `@(initial_step) statement`, with or without a list of analyses
/// (Accellera Verilog-AMS LRM, 5.10.2, A.6.5).
#[derive(Clone, Debug, PartialEq)]
pub struct InitialStep {
    /// The names of the analysis list, their escapes resolved; `None` when
    /// none is written.
    pub analyses: Option<Vec<String>>,
    /// From `@` to the `)` that closes the event expression.
    pub control: Span,
    /// The statement the event guards.
    pub statement: Box<Stmt>,
}

/// A sequential block, named or not (Accellera Verilog-AMS LRM, 5.3.1,
/// A.6.3).
#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    /// The name after `begin :`, when the block has one.
    pub name: Option<Ident>,
    /// The parameters and variables declared after the name (A.2.8). The
    /// LRM permits them in a named block alone (5.3.2); in a block without
    /// a name they are reported and still read.
    pub declarations: Vec<BlockItem>,
    /// The statements, in the order they are written.
    pub statements: Vec<Stmt>,
}

/// One declaration a sequential block holds (Accellera Verilog-AMS LRM,
/// A.2.8).
#[derive(Clone, Debug, PartialEq)]
pub enum BlockItem {
    /// A `parameter` declaration.
    Parameter(ParameterDecl),
    /// A declaration of `integer` or `real` variables.
    Variable(VarDecl),
}

impl BlockItem {
    /// Where the declaration is written, from its keyword to its semicolon.
    pub fn span(&self) -> Span {
        match self {
            Self::Parameter(declaration) => declaration.span,
            Self::Variable(declaration) => declaration.span,
        }
    }
}

/// An assignment to a variable, `x = expr;` (Accellera Verilog-AMS LRM,
/// 5.7, A.6.2).
#[derive(Clone, Debug, PartialEq)]
pub struct Assignment {
    /// The variable assigned to.
    pub target: Ident,
    /// The value assigned to it.
    pub value: Expr,
}

/// A contribution to a branch, `I(a, b) <+ expr;` (Accellera Verilog-AMS
/// LRM, 5.6.1, A.6.10).
#[derive(Clone, Debug, PartialEq)]
pub struct Contribution {
    /// The branch signal contributed to.
    pub target: SignalAccess,
    /// What is added to the signal.
    pub value: Expr,
}

/// An access function applied to a branch (Accellera Verilog-AMS LRM,
/// 5.5.1, A.8.2). On the left of a contribution it names the branch
/// contributed to; `I(<p>)`, the flow into the module through a port
/// (5.4.3), is a probe alone and stands only in an expression.
#[derive(Clone, Debug, PartialEq)]
pub struct SignalAccess {
    /// The access function: the `access` attribute of a nature, or
    /// `potential` or `flow` (A.8.2).
    pub function: Ident,
    /// The branch it is applied to.
    pub branch: AccessBranch,
    /// From the function to the closing parenthesis.
    pub span: Span,
}

/// The branch an access function is applied to (Accellera Verilog-AMS LRM,
/// 5.4.1, A.8.2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AccessBranch {
    /// One name: a named branch or, when no branch of that name is
    /// declared, a net or a port and the ground, as resolution finds.
    One(Ident),
    /// Two nets or ports: the unnamed branch from the first to the second.
    Nets {
        /// The net or port the branch starts from.
        from: Ident,
        /// The net or port it ends at.
        to: Ident,
    },
    /// A port between angle brackets: the flow into the module through it
    /// (5.4.3).
    Port(Ident),
}

/// A system task enable (Accellera Verilog-AMS LRM, A.6.9): the task by
/// its system name, with its arguments where it takes any.
#[derive(Clone, Debug, PartialEq)]
pub struct SystemTask {
    /// The task, `$strobe`.
    pub name: Ident,
    /// The arguments, in order.
    pub args: Vec<Expr>,
}

/// A conditional statement: each `if` or `else if` with its condition and
/// its statement, then the `else` when there is one (Accellera Verilog-AMS
/// LRM, 5.8.1, A.6.6). An `else if` is another arm of the same statement,
/// and an `else` belongs to the nearest `if` that lacks one (5.8.2).
#[derive(Clone, Debug, PartialEq)]
pub struct IfStmt {
    /// The `if` first, then each `else if`, in the order they are written.
    pub arms: Vec<IfArm>,
    /// The statement after `else`, when there is one.
    pub otherwise: Option<Box<Stmt>>,
}

/// One `if` or `else if` of an [`IfStmt`].
#[derive(Clone, Debug, PartialEq)]
pub struct IfArm {
    /// The condition.
    pub condition: Expr,
    /// The statement that runs when the condition holds.
    pub statement: Stmt,
}

/// A case statement (Accellera Verilog-AMS LRM, 5.8.3, A.6.7).
#[derive(Clone, Debug, PartialEq)]
pub struct CaseStmt {
    /// The keyword that opens it.
    pub kind: CaseKind,
    /// The expression the labels are compared with.
    pub selector: Expr,
    /// The items, in the order they are written.
    pub items: Vec<CaseItem>,
}

/// The keyword that opens a case statement (Accellera Verilog-AMS LRM,
/// A.6.7).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CaseKind {
    /// `case`
    Case,
    /// `casex`
    Casex,
    /// `casez`
    Casez,
}

impl CaseKind {
    /// The keyword the case statement opens with.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Case => "case",
            Self::Casex => "casex",
            Self::Casez => "casez",
        }
    }
}

/// One item of a [`CaseStmt`] (Accellera Verilog-AMS LRM, A.6.7).
#[derive(Clone, Debug, PartialEq)]
pub enum CaseItem {
    /// `expr { , expr } : statement`: the statement runs when the selector
    /// equals one of the expressions.
    Labels {
        /// The expressions, in the order they are written.
        labels: Vec<Expr>,
        /// The statement.
        statement: Stmt,
    },
    /// `default [ : ] statement`.
    Default(Stmt),
}

/// A looping statement: `repeat (n) s`, `while (c) s` or `for (i = a; c; i
/// = b) s` (Accellera Verilog-AMS LRM, 5.9, A.6.8). `forever` is no
/// analog loop statement: it is reported as [`Unsupported::Forever`].
#[derive(Clone, Debug, PartialEq)]
pub struct LoopStmt {
    /// The keyword that opens the loop.
    pub kind: LoopKind,
    /// The first assignment of the header of a `for` loop, which runs once
    /// before the loop (5.9.2); `None` for the other loops.
    pub initial: Option<Assignment>,
    /// How many times a `repeat` loop runs its statement, or whether a
    /// `while` or `for` loop runs it again.
    pub condition: Expr,
    /// The last assignment of the header of a `for` loop, which runs after
    /// each iteration (5.9.2); `None` for the other loops.
    pub step: Option<Assignment>,
    /// The statement of each iteration.
    pub body: Box<Stmt>,
}

/// The keyword that opens a looping statement (Accellera Verilog-AMS LRM,
/// A.6.8).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LoopKind {
    /// `repeat`
    Repeat,
    /// `while`
    While,
    /// `for`
    For,
}

impl LoopKind {
    /// The keyword the loop opens with.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Repeat => "repeat",
            Self::While => "while",
            Self::For => "for",
        }
    }
}

/// A construct of the analog language the parser does not read yet. It is
/// reported where it stands and kept in the tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Unsupported {
    /// A `forever` loop, which the analog statements do not include
    /// (Accellera Verilog-AMS LRM, 5.9, A.6.8).
    Forever,
    /// An analog event control other than `@(initial_step)`, `@(...)`
    /// (5.10, A.6.5).
    EventControl,
    /// An indirect contribution, `V(out): V(in) == 0;` (5.6.7, A.6.10).
    IndirectContribution,
    /// An element of an array, assigned or read (A.8.5).
    ArrayElement,
    /// A `return` statement, which only Accellera Std VAMS-2023 adds to
    /// the analog statements (A.6.4, 4.7.2.2).
    Return,
}

/// An `analog function` declaration (Accellera Verilog-AMS LRM, 4.7.1,
/// A.2.6): a user-defined function of the analog behavior.
#[derive(Clone, Debug, PartialEq)]
pub struct AnalogFunction {
    /// The attributes written before `analog function`.
    pub attributes: Vec<Attribute>,
    /// The type of the value the function returns: `real` unless the
    /// declaration writes `integer` (4.7.1).
    pub returns: Type,
    /// The name of the function, which is also the name of the variable
    /// that holds the value it returns (4.7.2.1).
    pub name: Ident,
    /// The arguments, in the order their direction declarations are
    /// written: a call binds its arguments to them in this order (4.7.3).
    pub arguments: Vec<FunctionArgument>,
    /// The declarations of the function body, in the order they are
    /// written: the parameters and the `integer` and `real` variables,
    /// which give the arguments their types and declare the local
    /// variables (A.2.6, A.2.8).
    pub declarations: Vec<BlockItem>,
    /// The one statement of the body.
    pub statement: Stmt,
    /// From `analog` to `endfunction`.
    pub span: Span,
}

/// One argument of an [`AnalogFunction`]: a name and the direction it is
/// declared with (Accellera Verilog-AMS LRM, 4.7.1, A.2.1.2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FunctionArgument {
    /// Whether the call gives the argument a value, takes one from it, or
    /// both.
    pub direction: Direction,
    /// The name of the argument.
    pub name: Ident,
    /// From the direction keyword to the name.
    pub span: Span,
}

/// One declaration inside a module.
#[derive(Clone, Debug, PartialEq)]
pub enum ModuleItem {
    /// A declaration of ports by direction (Accellera Verilog-AMS LRM,
    /// 6.5.2.2).
    Port(PortDecl),
    /// A declaration of nets of a discipline (3.6.3).
    Node(NodeDecl),
    /// A declaration of the ground nets (3.6.4).
    Ground(GroundDecl),
    /// A `parameter` or `localparam` declaration (3.4).
    Parameter(ParameterDecl),
    /// An `aliasparam` declaration (3.4.7).
    Alias(AliasDecl),
    /// A declaration of `integer` or `real` variables (3.2).
    Variable(VarDecl),
    /// A declaration of named branches (3.12).
    Branch(BranchDecl),
    /// The analog behavior of the module (5.2).
    Analog(AnalogBlock),
    /// An analog user-defined function (4.7).
    Function(AnalogFunction),
    /// A construct of the analog language the parser does not read yet. It
    /// is reported where it stands and kept in the tree.
    Unsupported {
        /// The attributes written before the construct.
        attributes: Vec<Attribute>,
        /// What the construct is.
        what: Unsupported,
        /// From the first keyword of the construct to the last.
        span: Span,
    },
}

/// A `module` declaration (Accellera Verilog-AMS LRM, 6.2).
#[derive(Clone, Debug, PartialEq)]
pub struct ModuleDecl {
    /// The attributes written before the declaration.
    pub attributes: Vec<Attribute>,
    /// The name of the module.
    pub name: Ident,
    /// The parameters declared in the module header, as in
    /// `#(parameter real w = 1)`, in the order they are written.
    pub parameters: Vec<ParameterDecl>,
    /// The ports of the module header, in the order they are written.
    pub ports: Vec<Port>,
    /// The declarations of the module body, in the order they are written.
    pub items: Vec<ModuleItem>,
    /// From `module` to `endmodule`.
    pub span: Span,
}

/// One declaration at the top level of a source text. Natures and
/// disciplines are declared at the same level as modules (Accellera
/// Verilog-AMS LRM, 3.13.1).
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    /// A `nature` declaration (Accellera Verilog-AMS LRM, 3.6.1).
    Nature(NatureDecl),
    /// A `discipline` declaration (3.6.2).
    Discipline(DisciplineDecl),
    /// A `module` declaration (6.2).
    Module(ModuleDecl),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preproc::BytePos;

    fn ident(name: &str, at: usize) -> Ident {
        Ident {
            name: name.to_owned(),
            span: Span::new(BytePos(at), BytePos(at + name.len())),
        }
    }

    fn nature_attribute(name: &str, at: usize) -> NatureAttribute {
        NatureAttribute {
            name: ident(name, at),
            value: Expr::missing(Span::new(BytePos(at), BytePos(at))),
            span: Span::new(BytePos(at), BytePos(at + name.len())),
        }
    }

    #[test]
    fn a_nature_finds_its_attributes_by_name() {
        let nature = NatureDecl {
            name: ident("Voltage", 0),
            parent: None,
            attributes: vec![
                nature_attribute("units", 10),
                nature_attribute("access", 20),
            ],
            span: Span::new(BytePos(0), BytePos(30)),
        };
        assert_eq!(
            nature.attribute("units").map(|a| a.name.name.as_str()),
            Some("units")
        );
        assert_eq!(nature.attribute("abstol"), None);
        assert_eq!(nature.attribute("Units"), None);
    }

    #[test]
    fn a_discipline_finds_its_bindings_and_its_domain() {
        let side = |side, name: &str| DisciplineItem::Binding {
            side,
            nature: ident(name, 0),
            span: Span::new(BytePos(0), BytePos(1)),
        };
        let discipline = DisciplineDecl {
            name: ident("electrical", 0),
            items: vec![
                DisciplineItem::Domain {
                    value: Domain::Continuous,
                    span: Span::new(BytePos(0), BytePos(1)),
                },
                side(Side::Potential, "Voltage"),
                side(Side::Flow, "Current"),
            ],
            span: Span::new(BytePos(0), BytePos(2)),
        };
        assert_eq!(
            discipline.potential().map(|n| n.name.as_str()),
            Some("Voltage")
        );
        assert_eq!(discipline.flow().map(|n| n.name.as_str()), Some("Current"));
        assert_eq!(discipline.domain(), Some(Domain::Continuous));

        let signal_flow = DisciplineDecl {
            name: ident("current", 0),
            items: discipline.items[2..].to_vec(),
            span: Span::new(BytePos(0), BytePos(2)),
        };
        assert_eq!(signal_flow.potential(), None);
        assert_eq!(signal_flow.domain(), None);
    }

    #[test]
    fn a_missing_expression_is_known_by_its_kind() {
        let span = Span::new(BytePos(3), BytePos(3));
        assert!(Expr::missing(span).is_missing());
        assert!(!Expr {
            kind: ExprKind::Inf,
            span
        }
        .is_missing());
    }
}
