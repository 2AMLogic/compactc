//! Differentiation input: the static and the dynamic expressions of a module.
//!
//! [`lower`] takes one module of the typed HIR that [`sema::analyze`] makes
//! and writes every contribution of its analog block as two expressions over
//! the unknowns of the circuit: a static expression, which stands on its
//! own, and a charge, whose time derivative the simulator adds. Both share
//! one directed acyclic graph of nodes, in which equivalent subexpressions
//! are one node. The clauses cited are those of the published Accellera
//! Verilog-AMS LRM, with the clause numbers of Accellera Std VAMS-2023 and
//! of version 2.4, which agree for every clause cited.
//!
//! ```
//! use compactc::ad::{self, Input, NodeKind};
//! use compactc::preproc::{preprocess_source, Options as SourceOptions};
//! use compactc::sema::{self, Side};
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
//! let [module] = analyzed.modules() else { panic!("one module") };
//!
//! let lowered = ad::lower(module, &ad::Options::default());
//! assert!(!lowered.has_errors(), "{}", lowered.render(&out));
//!
//! let ab = module.branch("ab").expect("the named branch");
//! let contribution = lowered.contribution(ab).expect("the branch is contributed to");
//! // The potential is contributed and no charge is stored: a resistor.
//! assert_eq!((contribution.side, contribution.charge), (Side::Potential, None));
//! // r * I(ab): a product of the parameter and of the flow the branch is read for.
//! let NodeKind::Binary { lhs, rhs, .. } = lowered[contribution.static_part.unwrap()].kind
//! else {
//!     panic!("a product")
//! };
//! assert!(matches!(lowered[lhs].kind, NodeKind::Input(Input::Param(_))));
//! assert!(matches!(
//!     lowered[rhs].kind,
//!     NodeKind::Input(Input::Probe { branch, side: Side::Flow }) if branch == ab
//! ));
//! assert!(lowered.inputs().contains(&Input::Probe { branch: ab, side: Side::Flow }));
//! ```
//!
//! # What becomes of a contribution
//!
//! `I(a, b) <+ e;` adds `e` to the flow of the branch from `a` to `b`, and
//! `V(a, b) <+ e;` to its potential (5.6.1). The lowering splits `e` into a
//! static part `s` and a charge `q`, so that `e` is `s + ddt(q)`. `ddt` is
//! the time derivative (4.5.3), which is linear: `ddt(x) + ddt(y)` is the
//! derivative of `x + y`, and a factor that stays constant in time passes
//! through it, so `c * ddt(v)` is the derivative of `c * v` when `c` depends
//! on nothing but parameters and the temperature. The contributions to one
//! branch signal add. A contribution written the other way round,
//! `I(b, a) <+ e;`, contributes `-e` to the branch as it is declared, and an
//! access written the other way round, `I(b, a)`, reads the negative of the
//! branch signal (5.4.1).
//!
//! What cannot be written that way is reported where it stands and left out:
//! a `ddt` of an expression that holds `ddt`, a `ddt` multiplied or divided
//! by an expression that depends on the bias, a `ddt` under a condition that
//! depends on the bias, and a function or a comparison of a `ddt`. None of
//! these is moved into a charge: `g * ddt(q)` is not written as the
//! derivative of `g * q`, which differs from it by `q * ddt(g)`.
//!
//! # Variables and control flow
//!
//! An assignment names the value of its expression (5.7), so a variable is
//! replaced by the expression last assigned to it, and a variable nothing
//! has assigned yet stands at zero. An `if` statement (5.8.1) runs one of
//! its arms: after it, a variable an arm assigns holds the value of the arm
//! that ran, and a variable an arm does not assign keeps the value it had.
//! Each is a selection, `condition ? then : otherwise`, over the values of
//! the two paths. A `case` statement (5.8.3) is a chain of the same
//! selections, each over the equality of the selector with one of its
//! labels, with its `default` item last. A contribution inside an arm
//! contributes its value where the arm runs and nothing elsewhere.
//!
//! A selection evaluates its condition and the one alternative it chooses,
//! and nothing of the other (4.2), so an arm that does not run is not
//! evaluated whatever its domain: the `sqrt` the diode evaluates below its
//! built-in potential is not evaluated above it, where its argument is
//! negative. The logical operators (4.2) are lowered the same way, as each
//! stops at the operand that settles it.
//!
//! # The DAG
//!
//! Every node is one operation over the nodes it reads, and the nodes it
//! reads come before it. Two nodes are one node when they are the same
//! operation over the same nodes and the same constants, with the operands
//! of a commutative operation taken in one order; nothing else is rewritten,
//! so no node gives way to an algebraic identity that `inf`, `nan` or a
//! signed zero would tell apart. `exp` and `limexp` (4.5.13) are different
//! nodes, and `**` and `pow` are one function (4.2, 4.3.1). Every node keeps
//! the span of the source it was first written in and says whether it
//! depends on no branch signal, which is what lets a factor pass through
//! `ddt`.
//!
//! The inputs are the branch signals the model reads, its parameters, the
//! circuit temperature (`$temperature`, 9.15) and whether a parameter was
//! given (`$param_given`, clause 9); `$vt` is a node over the temperature it
//! is given, or over the circuit temperature (clause 9). Every node has a
//! real value. An integer expression of the language is a real here whose
//! integer division truncates and whose conversion to an integer rounds to
//! the nearest integer (4.2).
//!
//! # Diagnostics
//!
//! What the lowering does not take is reported where it stands: a statement
//! or an expression the semantic stage left out, `analog initial` (5.2.1),
//! whose values persist between evaluations; `casex` and `casez`, which
//! compare bits; the analog operators other than `ddt` and `limexp`; the
//! integer operators; a branch contributed to on both of its sides; and a
//! contributed signal read back. One pass records at most
//! [`Options::max_diagnostics`] of them and counts the rest. Nothing in a HIR
//! makes a pass panic or loop.
//!
//! [`sema::analyze`]: crate::sema::analyze

use std::collections::HashMap;
use std::ops::Index;

pub use crate::preproc::{Diagnostic, Diagnostics, Kind, Preprocessed, Span};
use crate::sema::{
    AnalogOperator, BinaryOp, BranchId, CaseItem, CaseKind, Expr, ExprKind, Function, MathFunction,
    Module, Number, Orientation, ParamId, Probe, Side, Stmt, StmtKind, Type, UnaryOp,
};

/// The Boltzmann constant, in J/K: `P_K` of `constants.vams`, exact in the
/// SI. `$vt` multiplies a temperature by it (Accellera Verilog-AMS LRM,
/// clause 9).
const P_K: f64 = 1.380649e-23;

/// The elementary charge, in C: `P_Q` of `constants.vams`, exact in the SI.
/// `$vt` divides by it (Accellera Verilog-AMS LRM, clause 9).
const P_Q: f64 = 1.602176634e-19;

/// Settings of a lowering pass.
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

/// A node of the expression DAG. The nodes a node reads have smaller ids.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NodeId(pub usize);

/// An input of the DAG: a value the circuit or the instance supplies.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Input {
    /// The potential or the flow of a branch, in the orientation the branch
    /// is declared in (Accellera Verilog-AMS LRM, 5.4.1).
    Probe { branch: BranchId, side: Side },
    /// A parameter of the module (Accellera Verilog-AMS LRM, 3.4).
    Param(ParamId),
    /// The circuit temperature, `$temperature` (Accellera Verilog-AMS LRM,
    /// 9.15), in kelvin.
    Temperature,
    /// Whether a parameter was given a value from outside the module,
    /// `$param_given` (Accellera Verilog-AMS LRM, clause 9): 1 or 0.
    Given(ParamId),
}

/// What a node of the DAG is.
#[derive(Clone, Debug, PartialEq)]
pub enum NodeKind {
    /// A constant.
    Const(f64),
    /// An input of the circuit or of the instance.
    Input(Input),
    /// The unary `-`, or the logical `!` of a real, over its operand
    /// (Accellera Verilog-AMS LRM, 4.2).
    Unary {
        /// The operator.
        op: UnaryOp,
        /// What it is applied to.
        operand: NodeId,
    },
    /// A binary operator over its two operands (Accellera Verilog-AMS LRM,
    /// 4.2): the arithmetic operators, `%` and the comparisons. `**` is
    /// [`NodeKind::Function`] with `pow`, as the language makes them one
    /// function.
    Binary {
        /// The operator.
        op: BinaryOp,
        /// The operand on the left.
        lhs: NodeId,
        /// The operand on the right.
        rhs: NodeId,
    },
    /// `condition ? then : otherwise` (Accellera Verilog-AMS LRM, 4.2), and
    /// the selection a conditional statement makes. Its value is `then` when
    /// the condition is not zero and `otherwise` when it is zero; the
    /// alternative not chosen is not evaluated.
    Select {
        /// What chooses between the two.
        condition: NodeId,
        /// The value when the condition is not zero.
        then: NodeId,
        /// The value when the condition is zero.
        otherwise: NodeId,
    },
    /// A mathematical function (Accellera Verilog-AMS LRM, 4.3).
    Function {
        /// The function.
        function: MathFunction,
        /// The arguments, in order.
        args: Vec<NodeId>,
    },
    /// `limexp`, kept apart from `exp` (Accellera Verilog-AMS LRM, 4.5.13).
    Limexp(NodeId),
    /// `$vt`: the thermal voltage at the temperature given, or at the
    /// circuit temperature when none is (Accellera Verilog-AMS LRM, clause
    /// 9).
    Vt {
        /// The temperature, in kelvin, when the model gives one.
        temp: Option<NodeId>,
    },
    /// Its operand rounded to the nearest integer: a real converted to an
    /// integer (Accellera Verilog-AMS LRM, 4.2).
    Round(NodeId),
    /// The integer part of its operand, toward zero: the quotient of an
    /// integer division (Accellera Verilog-AMS LRM, 4.2).
    Trunc(NodeId),
}

impl NodeKind {
    /// The nodes this node reads, in the order they are written.
    pub fn operands(&self) -> Vec<NodeId> {
        use NodeKind::*;
        match self {
            Const(_) | Input(_) => Vec::new(),
            Unary { operand, .. } | Limexp(operand) | Round(operand) | Trunc(operand) => {
                vec![*operand]
            }
            Binary { lhs, rhs, .. } => vec![*lhs, *rhs],
            Select {
                condition,
                then,
                otherwise,
            } => vec![*condition, *then, *otherwise],
            Function { args, .. } => args.clone(),
            Vt { temp } => temp.iter().copied().collect(),
        }
    }

    fn key(&self) -> Key {
        use NodeKind::*;
        match self {
            Const(value) => Key::Const(value.to_bits()),
            Input(input) => Key::Input(*input),
            Unary { op, operand } => Key::Unary(*op, *operand),
            Binary { op, lhs, rhs } => Key::Binary(*op, *lhs, *rhs),
            Select {
                condition,
                then,
                otherwise,
            } => Key::Select(*condition, *then, *otherwise),
            Function { function, args } => Key::Function(*function, args.clone()),
            Limexp(operand) => Key::Limexp(*operand),
            Vt { temp } => Key::Vt(*temp),
            Round(operand) => Key::Round(*operand),
            Trunc(operand) => Key::Trunc(*operand),
        }
    }
}

/// What tells two nodes apart: a node's kind with its constant by its bits.
#[derive(Hash, PartialEq, Eq)]
enum Key {
    Const(u64),
    Input(Input),
    Unary(UnaryOp, NodeId),
    Binary(BinaryOp, NodeId, NodeId),
    Select(NodeId, NodeId, NodeId),
    Function(MathFunction, Vec<NodeId>),
    Limexp(NodeId),
    Vt(Option<NodeId>),
    Round(NodeId),
    Trunc(NodeId),
}

/// One node of the DAG.
#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    /// What the node is.
    pub kind: NodeKind,
    /// Whether the node depends on no branch signal, so that it depends on
    /// parameters and the temperature alone and stays constant in time.
    pub time_invariant: bool,
    /// Where the node was first written.
    pub span: Span,
}

/// What one branch signal accumulates (Accellera Verilog-AMS LRM, 5.6.1):
/// the static expression, plus the time derivative of the charge.
#[derive(Clone, Debug, PartialEq)]
pub struct Contribution {
    /// The side of the branch contributed to.
    pub side: Side,
    /// The static part, in the orientation the branch is declared in.
    pub static_part: Option<NodeId>,
    /// The charge whose time derivative is added: a charge for a flow, a
    /// flux for a potential.
    pub charge: Option<NodeId>,
}

/// What one lowering pass made of a module.
#[derive(Debug)]
pub struct Lowered {
    nodes: Vec<Node>,
    inputs: Vec<Input>,
    contributions: Vec<Option<Contribution>>,
    diags: Diagnostics,
}

impl Lowered {
    /// The nodes of the DAG, each after every node it reads.
    pub fn nodes(&self) -> &[Node] {
        &self.nodes
    }

    /// The inputs the DAG reads, in the order they are first met.
    pub fn inputs(&self) -> &[Input] {
        &self.inputs
    }

    /// The contributions to the branches of the module, in the order of the
    /// branches, with the id of each branch contributed to.
    pub fn contributions(&self) -> impl Iterator<Item = (BranchId, &Contribution)> {
        self.contributions
            .iter()
            .enumerate()
            .filter_map(|(index, contribution)| {
                contribution
                    .as_ref()
                    .map(|contribution| (BranchId(index), contribution))
            })
    }

    /// What the branch accumulates, or `None` when nothing contributes to it.
    pub fn contribution(&self, branch: BranchId) -> Option<&Contribution> {
        self.contributions.get(branch.0).and_then(|c| c.as_ref())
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

    /// The DAG evaluated at `inputs`, from its contributions. A node the
    /// evaluation does not reach, because a selection passes it over, has
    /// no value.
    pub fn evaluate(&self, inputs: &Inputs) -> Evaluated {
        let mut values: Vec<Option<f64>> = vec![None; self.nodes.len()];
        let roots = self
            .contributions
            .iter()
            .flatten()
            .flat_map(|contribution| {
                [contribution.static_part, contribution.charge]
                    .into_iter()
                    .flatten()
            });
        let mut stack: Vec<Visit> = roots.map(Visit::Enter).collect();
        while let Some(visit) = stack.pop() {
            let NodeId(index) = visit.node();
            if values[index].is_some() {
                continue;
            }
            match visit {
                Visit::Enter(_) => match &self.nodes[index].kind {
                    NodeKind::Select { condition, .. } => {
                        stack.push(Visit::Choose(NodeId(index)));
                        stack.push(Visit::Enter(*condition));
                    }
                    kind => {
                        stack.push(Visit::Compute(NodeId(index)));
                        stack.extend(kind.operands().into_iter().rev().map(Visit::Enter));
                    }
                },
                Visit::Choose(_) => {
                    if let NodeKind::Select {
                        condition,
                        then,
                        otherwise,
                    } = self.nodes[index].kind
                    {
                        let chosen = if values[condition.0] == Some(0.0) {
                            otherwise
                        } else {
                            then
                        };
                        stack.push(Visit::Compute(NodeId(index)));
                        stack.push(Visit::Enter(chosen));
                    }
                }
                Visit::Compute(_) => {
                    values[index] = Some(self.compute(index, &values, inputs));
                }
            }
        }
        Evaluated { values }
    }

    fn compute(&self, index: usize, values: &[Option<f64>], inputs: &Inputs) -> f64 {
        let value = |id: NodeId| values[id.0].unwrap_or(f64::NAN);
        match &self.nodes[index].kind {
            NodeKind::Const(value) => *value,
            NodeKind::Input(input) => inputs.get(*input),
            NodeKind::Unary { op, operand } => {
                let x = value(*operand);
                match op {
                    UnaryOp::Minus => -x,
                    UnaryOp::LogicalNot => f64::from(x == 0.0),
                    _ => f64::NAN,
                }
            }
            NodeKind::Binary { op, lhs, rhs } => binary(*op, value(*lhs), value(*rhs)),
            NodeKind::Select {
                condition,
                then,
                otherwise,
            } => {
                if value(*condition) == 0.0 {
                    value(*otherwise)
                } else {
                    value(*then)
                }
            }
            NodeKind::Function { function, args } => {
                let args: Vec<f64> = args.iter().map(|id| value(*id)).collect();
                math(*function, &args)
            }
            NodeKind::Limexp(operand) => limexp(value(*operand)),
            NodeKind::Vt { temp } => {
                let temperature = match temp {
                    Some(temp) => value(*temp),
                    None => inputs.get(Input::Temperature),
                };
                P_K * temperature / P_Q
            }
            NodeKind::Round(operand) => value(*operand).round(),
            NodeKind::Trunc(operand) => value(*operand).trunc(),
        }
    }
}

impl Index<NodeId> for Lowered {
    type Output = Node;

    fn index(&self, id: NodeId) -> &Node {
        &self.nodes[id.0]
    }
}

/// A step of the evaluation of a node.
#[derive(Clone, Copy)]
enum Visit {
    Enter(NodeId),
    Choose(NodeId),
    Compute(NodeId),
}

impl Visit {
    fn node(self) -> NodeId {
        match self {
            Self::Enter(id) | Self::Choose(id) | Self::Compute(id) => id,
        }
    }
}

/// The values the inputs of a DAG take at one evaluation.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Inputs {
    values: HashMap<Input, f64>,
}

impl Inputs {
    /// The inputs of an evaluation, none set yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets `input` to `value`.
    pub fn set(&mut self, input: Input, value: f64) {
        self.values.insert(input, value);
    }

    /// The value of `input`: `nan` when nothing has set it, so that it shows
    /// in every output that reads it.
    pub fn get(&self, input: Input) -> f64 {
        self.values.get(&input).copied().unwrap_or(f64::NAN)
    }
}

/// A DAG evaluated at one set of inputs.
#[derive(Clone, Debug, PartialEq)]
pub struct Evaluated {
    values: Vec<Option<f64>>,
}

impl Evaluated {
    /// The value of the node, or `None` when the evaluation did not reach it.
    pub fn value(&self, node: NodeId) -> Option<f64> {
        self.values.get(node.0).copied().flatten()
    }

    /// The static part and the charge of what `branch` accumulates, as
    /// evaluated: `None` when nothing contributes to the branch.
    pub fn contribution(
        &self,
        lowered: &Lowered,
        branch: BranchId,
    ) -> Option<(Option<f64>, Option<f64>)> {
        lowered.contribution(branch).map(|contribution| {
            (
                contribution.static_part.and_then(|node| self.value(node)),
                contribution.charge.and_then(|node| self.value(node)),
            )
        })
    }
}

/// Lowers the analog block of `module` to its static and charge expressions.
/// A module the semantic stage reported is lowered as far as it goes, and
/// what was left out is reported again where it stands.
pub fn lower(module: &Module, options: &Options) -> Lowered {
    let mut builder = Builder::new(module, options);
    builder.run();
    builder.finish()
}

/// The values an expression of the analog block splits into: a static part
/// and a charge, either of which may be absent.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Form {
    static_part: Option<NodeId>,
    charge: Option<NodeId>,
}

impl Form {
    const fn zero() -> Self {
        Self {
            static_part: None,
            charge: None,
        }
    }

    fn of(node: NodeId) -> Self {
        Self {
            static_part: Some(node),
            charge: None,
        }
    }

    fn maybe(node: Option<NodeId>) -> Self {
        Self {
            static_part: node,
            charge: None,
        }
    }
}

/// What a conditional statement that is not taken adds to a contribution.
#[derive(Clone, Copy)]
struct Guard {
    condition: NodeId,
    when_true: bool,
}

/// The value each variable holds at one point of the analog block.
type Env = Vec<Option<Form>>;

struct Builder<'a> {
    module: &'a Module,
    nodes: Vec<Node>,
    keys: HashMap<Key, NodeId>,
    inputs: Vec<Input>,
    zero: NodeId,
    one: NodeId,
    contributions: Vec<Option<Contribution>>,
    probed: HashMap<(BranchId, Side), Span>,
    guards: Vec<Guard>,
    diags: Diagnostics,
}

impl<'a> Builder<'a> {
    fn new(module: &'a Module, options: &Options) -> Self {
        let mut builder = Self {
            module,
            nodes: Vec::new(),
            keys: HashMap::new(),
            inputs: Vec::new(),
            zero: NodeId(0),
            one: NodeId(0),
            contributions: vec![None; module.branches.len()],
            probed: HashMap::new(),
            guards: Vec::new(),
            diags: Diagnostics::with_limit(options.max_diagnostics),
        };
        builder.zero = builder.constant(&Number::Real(0.0), module.span);
        builder.one = builder.constant(&Number::Real(1.0), module.span);
        builder
    }

    fn run(&mut self) {
        for block in self.module.analog_initial() {
            if !is_noop(&block.statement) {
                self.unsupported(
                    block.span,
                    "the lowering does not support `analog initial` yet: the values it sets persist between evaluations, which neither a static expression nor a charge carries",
                );
            }
        }
        let mut env: Env = vec![None; self.module.vars.len()];
        for block in self.module.analog() {
            self.statement(&block.statement, &mut env);
        }
        for branch in 0..self.contributions.len() {
            let read = self.contributions[branch]
                .as_ref()
                .and_then(|contribution| {
                    self.probed
                        .get(&(BranchId(branch), contribution.side))
                        .map(|span| (*span, contribution.side))
                });
            if let Some((span, side)) = read {
                self.unsupported(
                    span,
                    format!(
                        "the branch is contributed to and read back as its {side}, which the lowering does not support yet",
                        side = side_word(side)
                    ),
                );
            }
        }
    }

    fn finish(self) -> Lowered {
        Lowered {
            nodes: self.nodes,
            inputs: self.inputs,
            contributions: self.contributions,
            diags: self.diags,
        }
    }

    fn unsupported(&mut self, span: Span, message: impl Into<String>) {
        self.diags
            .push(Diagnostic::error(Kind::Unsupported, Some(span), message));
    }

    fn intern(&mut self, kind: NodeKind, span: Span) -> NodeId {
        let key = kind.key();
        if let Some(&id) = self.keys.get(&key) {
            return id;
        }
        let time_invariant = match &kind {
            NodeKind::Const(_) => true,
            NodeKind::Input(Input::Probe { .. }) => false,
            NodeKind::Input(_) => true,
            NodeKind::Unary { operand, .. }
            | NodeKind::Limexp(operand)
            | NodeKind::Round(operand)
            | NodeKind::Trunc(operand) => self.nodes[operand.0].time_invariant,
            NodeKind::Binary { lhs, rhs, .. } => {
                self.nodes[lhs.0].time_invariant && self.nodes[rhs.0].time_invariant
            }
            NodeKind::Select {
                condition,
                then,
                otherwise,
            } => {
                self.nodes[condition.0].time_invariant
                    && self.nodes[then.0].time_invariant
                    && self.nodes[otherwise.0].time_invariant
            }
            NodeKind::Function { args, .. } => {
                args.iter().all(|arg| self.nodes[arg.0].time_invariant)
            }
            NodeKind::Vt { temp } => temp.is_none_or(|temp| self.nodes[temp.0].time_invariant),
        };
        if let NodeKind::Input(input) = kind {
            self.inputs.push(input);
        }
        let id = NodeId(self.nodes.len());
        self.nodes.push(Node {
            kind,
            time_invariant,
            span,
        });
        self.keys.insert(key, id);
        id
    }

    fn constant(&mut self, number: &Number, span: Span) -> NodeId {
        let value = match number {
            Number::Int(value) => *value as f64,
            Number::Real(value) => *value,
        };
        self.intern(NodeKind::Const(value), span)
    }

    fn binary(&mut self, op: BinaryOp, lhs: NodeId, rhs: NodeId, span: Span) -> NodeId {
        let commutative = matches!(
            op,
            BinaryOp::Add | BinaryOp::Mul | BinaryOp::Eq | BinaryOp::Ne
        );
        let (lhs, rhs) = if commutative && lhs > rhs {
            (rhs, lhs)
        } else {
            (lhs, rhs)
        };
        self.intern(NodeKind::Binary { op, lhs, rhs }, span)
    }

    fn select(&mut self, condition: NodeId, then: NodeId, otherwise: NodeId, span: Span) -> NodeId {
        self.intern(
            NodeKind::Select {
                condition,
                then,
                otherwise,
            },
            span,
        )
    }

    fn probe(&mut self, probe: &Probe) -> NodeId {
        let input = self.intern(
            NodeKind::Input(Input::Probe {
                branch: probe.branch,
                side: probe.side,
            }),
            probe.span,
        );
        self.probed
            .entry((probe.branch, probe.side))
            .or_insert(probe.span);
        match probe.orientation {
            Orientation::Forward => input,
            Orientation::Reverse => self.intern(
                NodeKind::Unary {
                    op: UnaryOp::Minus,
                    operand: input,
                },
                probe.span,
            ),
        }
    }

    fn statement(&mut self, stmt: &Stmt, env: &mut Env) {
        match &stmt.kind {
            StmtKind::Null => {}
            StmtKind::Block(statements) => {
                for statement in statements {
                    self.statement(statement, env);
                }
            }
            StmtKind::Assignment { target, value } => {
                let form = self.expr(value, env);
                env[target.0] = Some(form);
            }
            StmtKind::Contribution { target, value } => {
                let form = self.expr(value, env);
                self.contribute(target, form, stmt.span);
            }
            StmtKind::If { arms, otherwise } => {
                let mut conditions = Vec::with_capacity(arms.len());
                let mut branches = Vec::with_capacity(arms.len());
                for arm in arms {
                    let condition = self.expr(&arm.condition, env);
                    if let Some(condition) = self.plain(
                        condition,
                        "is the condition of an `if` statement",
                        arm.condition.span,
                    ) {
                        conditions.push(condition);
                        branches.push(&arm.statement);
                    }
                }
                self.choose(&conditions, &branches, otherwise.as_deref(), env, stmt.span);
            }
            StmtKind::Case {
                kind,
                selector,
                items,
            } => {
                if *kind != CaseKind::Case {
                    self.unsupported(
                        stmt.span,
                        format!(
                            "the lowering does not support a `{}` statement yet, which compares bits",
                            kind.as_str()
                        ),
                    );
                    return;
                }
                let form = self.expr(selector, env);
                let Some(selected) =
                    self.plain(form, "is the selector of a `case` statement", selector.span)
                else {
                    return;
                };
                let mut conditions = Vec::with_capacity(items.len());
                let mut branches = Vec::with_capacity(items.len());
                let mut fallback = None;
                for item in items {
                    match item {
                        CaseItem::Default(statement) => fallback = Some(statement),
                        CaseItem::Labels { labels, statement } => {
                            let mut condition = None;
                            for label in labels {
                                let form = self.expr(label, env);
                                let Some(value) = self.plain(
                                    form,
                                    "is a label of a `case` statement",
                                    label.span,
                                ) else {
                                    continue;
                                };
                                let equal = self.binary(BinaryOp::Eq, selected, value, label.span);
                                condition = Some(match condition {
                                    None => equal,
                                    Some(condition) => {
                                        self.select(condition, self.one, equal, label.span)
                                    }
                                });
                            }
                            if let Some(condition) = condition {
                                conditions.push(condition);
                                branches.push(statement);
                            }
                        }
                    }
                }
                self.choose(&conditions, &branches, fallback, env, stmt.span);
            }
            StmtKind::Invalid => {
                self.unsupported(
                    stmt.span,
                    "a statement the semantic stage left out is not lowered",
                );
            }
        }
    }

    /// The arms of a conditional statement, taken in order: the first whose
    /// condition holds runs, and `otherwise` runs when none does. The arms
    /// are taken one after the other, so a chain of any length is followed.
    fn choose(
        &mut self,
        conditions: &[NodeId],
        branches: &[&Stmt],
        otherwise: Option<&Stmt>,
        env: &mut Env,
        span: Span,
    ) {
        let depth = self.guards.len();
        let mut path: Vec<(NodeId, Env)> = Vec::with_capacity(conditions.len());
        for (condition, first) in conditions.iter().zip(branches) {
            let condition = *condition;
            let mut taken = env.clone();
            self.guards.push(Guard {
                condition,
                when_true: true,
            });
            self.statement(first, &mut taken);
            self.guards.pop();
            path.push((condition, taken));
            self.guards.push(Guard {
                condition,
                when_true: false,
            });
        }
        let mut skipped = env.clone();
        if let Some(stmt) = otherwise {
            self.statement(stmt, &mut skipped);
        }
        self.guards.truncate(depth);
        // The value after the last arm that could have run is merged back
        // through the arms before it, each with the value of its own arm.
        for (condition, taken) in path.into_iter().rev() {
            let mut merged = skipped.clone();
            self.merge(condition, taken, skipped, &mut merged, span);
            skipped = merged;
        }
        *env = skipped;
    }

    fn merge(&mut self, condition: NodeId, taken: Env, skipped: Env, env: &mut Env, span: Span) {
        for (slot, (a, b)) in env.iter_mut().zip(taken.into_iter().zip(skipped)) {
            *slot = match (a, b) {
                (Some(a), Some(b)) if a == b => Some(a),
                (Some(a), Some(b)) => Some(self.selected(condition, a, b, span)),
                (Some(a), None) => Some(self.selected(condition, a, Form::zero(), span)),
                (None, Some(b)) => Some(self.selected(condition, Form::zero(), b, span)),
                (None, None) => None,
            };
        }
    }

    /// The value a variable takes after a conditional statement: the value of
    /// the arm that ran.
    fn selected(&mut self, condition: NodeId, then: Form, otherwise: Form, span: Span) -> Form {
        let static_part = match (then.static_part, otherwise.static_part) {
            (None, None) => None,
            (a, b) => Some(self.select(
                condition,
                a.unwrap_or(self.zero),
                b.unwrap_or(self.zero),
                span,
            )),
        };
        let charge = match (then.charge, otherwise.charge) {
            (None, None) => None,
            (a, b) if self.nodes[condition.0].time_invariant => Some(self.select(
                condition,
                a.unwrap_or(self.zero),
                b.unwrap_or(self.zero),
                span,
            )),
            _ => {
                self.unsupported(
                    span,
                    "a variable that holds `ddt` is assigned under a condition that depends on the bias, and cannot be written as the time derivative of a charge",
                );
                None
            }
        };
        Form {
            static_part,
            charge,
        }
    }

    fn contribute(&mut self, target: &Probe, value: Form, span: Span) {
        if self.contributions[target.branch.0]
            .as_ref()
            .is_some_and(|contribution| contribution.side != target.side)
        {
            self.unsupported(
                span,
                "the branch takes contributions to its potential and to its flow, which the lowering does not support",
            );
            return;
        }
        let static_part = value.static_part.map(|node| self.guarded(node, span));
        let conditional = self
            .guards
            .iter()
            .any(|guard| !self.nodes[guard.condition.0].time_invariant);
        let charge = value.charge.and_then(|node| {
            if conditional {
                self.unsupported(
                    span,
                    "a contribution with `ddt` stands under a condition that depends on the bias, and cannot be written as the time derivative of a charge",
                );
                None
            } else {
                Some(self.guarded(node, span))
            }
        });
        let (static_part, charge) = match target.orientation {
            Orientation::Forward => (static_part, charge),
            Orientation::Reverse => (
                static_part.map(|node| self.negated(node, span)),
                charge.map(|node| self.negated(node, span)),
            ),
        };
        let (had_static, had_charge) = match &self.contributions[target.branch.0] {
            Some(contribution) => (contribution.static_part, contribution.charge),
            None => (None, None),
        };
        let static_sum = self.sum(had_static, static_part, span);
        let charge_sum = self.sum(had_charge, charge, span);
        let contribution = self.contributions[target.branch.0].get_or_insert(Contribution {
            side: target.side,
            static_part: None,
            charge: None,
        });
        contribution.static_part = static_sum;
        contribution.charge = charge_sum;
    }

    /// What a contribution adds under the conditions that lead to it: its
    /// value where each holds, and nothing elsewhere.
    fn guarded(&mut self, node: NodeId, span: Span) -> NodeId {
        let mut node = node;
        for index in 0..self.guards.len() {
            let guard = self.guards[index];
            node = if guard.when_true {
                self.select(guard.condition, node, self.zero, span)
            } else {
                self.select(guard.condition, self.zero, node, span)
            };
        }
        node
    }

    fn sum(&mut self, a: Option<NodeId>, b: Option<NodeId>, span: Span) -> Option<NodeId> {
        match (a, b) {
            (None, b) => b,
            (a, None) => a,
            (Some(a), Some(b)) => Some(self.binary(BinaryOp::Add, a, b, span)),
        }
    }

    fn negated(&mut self, node: NodeId, span: Span) -> NodeId {
        self.intern(
            NodeKind::Unary {
                op: UnaryOp::Minus,
                operand: node,
            },
            span,
        )
    }

    fn expr(&mut self, expr: &Expr, env: &Env) -> Form {
        let span = expr.span;
        match &expr.kind {
            ExprKind::Const(number) => Form::of(self.constant(number, span)),
            ExprKind::Param(id) => Form::of(self.intern(NodeKind::Input(Input::Param(*id)), span)),
            ExprKind::Var(id) => match env.get(id.0).copied().flatten() {
                Some(form) => form,
                None => Form::of(self.zero),
            },
            ExprKind::Probe(probe) => Form::of(self.probe(probe)),
            ExprKind::Unary { op, operand } => {
                let operand = self.expr(operand, env);
                self.unary(*op, operand, span)
            }
            ExprKind::Binary { op, lhs, rhs } => {
                let lhs = self.expr(lhs, env);
                let rhs = self.expr(rhs, env);
                self.binary_form(*op, lhs, rhs, expr.ty, span)
            }
            ExprKind::Conditional {
                condition,
                then,
                otherwise,
            } => {
                let condition = self.expr(condition, env);
                let then = self.expr(then, env);
                let otherwise = self.expr(otherwise, env);
                self.conditional(condition, then, otherwise, span)
            }
            ExprKind::Call { function, args } => self.call(*function, args, span, env),
            ExprKind::Nature(_) => {
                self.unsupported(
                    span,
                    "a nature stands where the lowering takes an expression alone",
                );
                Form::zero()
            }
            ExprKind::Convert { to, operand } => {
                let operand = self.expr(operand, env);
                self.converted(*to, operand, span)
            }
            ExprKind::Invalid => {
                self.unsupported(
                    span,
                    "an expression the semantic stage left out is not lowered",
                );
                Form::zero()
            }
        }
    }

    /// The static part of a form that holds no charge, or `None` when it
    /// holds one: an expression that holds `ddt` cannot be `phrase`.
    fn plain(&mut self, form: Form, phrase: &str, span: Span) -> Option<NodeId> {
        if form.charge.is_some() {
            self.unsupported(
                span,
                format!(
                    "an expression that holds `ddt` {phrase}, which cannot be written as a static expression plus the time derivative of a charge"
                ),
            );
            return None;
        }
        Some(form.static_part.unwrap_or(self.zero))
    }

    /// The static parts of two forms that hold no charge.
    fn pair(&mut self, lhs: Form, rhs: Form, phrase: &str, span: Span) -> Option<(NodeId, NodeId)> {
        let phrase = format!("is the operand of `{phrase}`");
        let lhs = self.plain(lhs, &phrase, span)?;
        let rhs = self.plain(rhs, &phrase, span)?;
        Some((lhs, rhs))
    }

    fn unary(&mut self, op: UnaryOp, operand: Form, span: Span) -> Form {
        match op {
            UnaryOp::Plus => operand,
            UnaryOp::Minus => Form {
                static_part: operand.static_part.map(|node| self.negated(node, span)),
                charge: operand.charge.map(|node| self.negated(node, span)),
            },
            UnaryOp::LogicalNot => {
                let Some(operand) = self.plain(operand, "is the operand of `!`", span) else {
                    return Form::zero();
                };
                Form::of(self.intern(
                    NodeKind::Unary {
                        op: UnaryOp::LogicalNot,
                        operand,
                    },
                    span,
                ))
            }
            _ => {
                self.unsupported(
                    span,
                    format!(
                        "the lowering does not support the unary `{}` operator yet",
                        unary_word(op)
                    ),
                );
                Form::zero()
            }
        }
    }

    fn binary_form(&mut self, op: BinaryOp, lhs: Form, rhs: Form, ty: Type, span: Span) -> Form {
        match op {
            BinaryOp::Add => self.added(lhs, rhs, span),
            BinaryOp::Sub => Form {
                static_part: self.difference(lhs.static_part, rhs.static_part, span),
                charge: self.difference(lhs.charge, rhs.charge, span),
            },
            BinaryOp::Mul => self.product(lhs, rhs, span),
            BinaryOp::Div => self.quotient(lhs, rhs, ty, span),
            BinaryOp::Rem => {
                let operands = self.pair(lhs, rhs, "%", span);
                Form::maybe(operands.map(|(a, b)| self.binary(op, a, b, span)))
            }
            BinaryOp::Pow => {
                let operands = self.pair(lhs, rhs, "**", span);
                Form::maybe(operands.map(|(a, b)| {
                    let power = self.intern(
                        NodeKind::Function {
                            function: MathFunction::Pow,
                            args: vec![a, b],
                        },
                        span,
                    );
                    match ty {
                        Type::Integer => self.rounded(power, span),
                        Type::Real => power,
                    }
                }))
            }
            BinaryOp::Lt
            | BinaryOp::Le
            | BinaryOp::Gt
            | BinaryOp::Ge
            | BinaryOp::Eq
            | BinaryOp::Ne => {
                let operands = self.pair(lhs, rhs, binary_word(op), span);
                Form::maybe(operands.map(|(a, b)| self.binary(op, a, b, span)))
            }
            BinaryOp::LogAnd | BinaryOp::LogOr => {
                let operands = self.pair(lhs, rhs, binary_word(op), span);
                Form::maybe(operands.map(|(a, b)| {
                    let a = self.nonzero(a, span);
                    let b = self.nonzero(b, span);
                    match op {
                        BinaryOp::LogAnd => self.select(a, b, self.zero, span),
                        _ => self.select(a, self.one, b, span),
                    }
                }))
            }
            _ => {
                self.unsupported(
                    span,
                    format!(
                        "the lowering does not support the binary `{}` operator yet",
                        binary_word(op)
                    ),
                );
                Form::zero()
            }
        }
    }

    fn added(&mut self, lhs: Form, rhs: Form, span: Span) -> Form {
        Form {
            static_part: self.sum(lhs.static_part, rhs.static_part, span),
            charge: self.sum(lhs.charge, rhs.charge, span),
        }
    }

    /// `a - b` where either may be absent: the negative of `b` where `a` is.
    fn difference(&mut self, a: Option<NodeId>, b: Option<NodeId>, span: Span) -> Option<NodeId> {
        match (a, b) {
            (None, b) => b.map(|node| self.negated(node, span)),
            (a, None) => a,
            (Some(a), Some(b)) => Some(self.binary(BinaryOp::Sub, a, b, span)),
        }
    }

    /// `c * ddt(q)` is the derivative of `c * q` when `c` stays constant in
    /// time; a factor that depends on the bias cannot pass through `ddt`.
    fn scaled(
        &mut self,
        charge: NodeId,
        factor: Option<NodeId>,
        span: Span,
        verb: &str,
    ) -> Option<NodeId> {
        let factor = factor?;
        if !self.nodes[factor.0].time_invariant {
            self.unsupported(
                span,
                format!(
                    "a `ddt` is {verb} an expression that depends on the bias, and cannot be written as the time derivative of a charge"
                ),
            );
            return None;
        }
        Some(self.binary(BinaryOp::Mul, factor, charge, span))
    }

    fn product(&mut self, lhs: Form, rhs: Form, span: Span) -> Form {
        let static_part = match (lhs.static_part, rhs.static_part) {
            (Some(a), Some(b)) => Some(self.binary(BinaryOp::Mul, a, b, span)),
            _ => None,
        };
        let charge = match (lhs.charge, rhs.charge) {
            (None, None) => None,
            (Some(charge), None) => self.scaled(charge, rhs.static_part, span, "multiplied by"),
            (None, Some(charge)) => self.scaled(charge, lhs.static_part, span, "multiplied by"),
            (Some(_), Some(_)) => {
                self.unsupported(
                    span,
                    "two `ddt` are multiplied, which cannot be written as a static expression plus the time derivative of a charge",
                );
                None
            }
        };
        Form {
            static_part,
            charge,
        }
    }

    fn quotient(&mut self, lhs: Form, rhs: Form, ty: Type, span: Span) -> Form {
        if rhs.charge.is_some() {
            self.unsupported(
                span,
                "a `ddt` stands in a denominator, which cannot be written as a static expression plus the time derivative of a charge",
            );
            return Form::zero();
        }
        let Some(denominator) = rhs.static_part else {
            return Form::zero();
        };
        let static_part = lhs
            .static_part
            .map(|numerator| self.divided(numerator, denominator, ty, span));
        let charge = lhs.charge.and_then(|charge| {
            if self.nodes[denominator.0].time_invariant {
                Some(self.divided(charge, denominator, Type::Real, span))
            } else {
                self.unsupported(
                    span,
                    "a `ddt` is divided by an expression that depends on the bias, and cannot be written as the time derivative of a charge",
                );
                None
            }
        });
        Form {
            static_part,
            charge,
        }
    }

    /// The quotient, of the whole numbers when the language divides integers.
    fn divided(&mut self, numerator: NodeId, denominator: NodeId, ty: Type, span: Span) -> NodeId {
        let quotient = self.binary(BinaryOp::Div, numerator, denominator, span);
        match ty {
            Type::Integer => self.intern(NodeKind::Trunc(quotient), span),
            Type::Real => quotient,
        }
    }

    fn rounded(&mut self, node: NodeId, span: Span) -> NodeId {
        self.intern(NodeKind::Round(node), span)
    }

    /// `x != 0`: the truth of an operand of a logical operator (Accellera
    /// Verilog-AMS LRM, 4.2).
    fn nonzero(&mut self, node: NodeId, span: Span) -> NodeId {
        self.binary(BinaryOp::Ne, node, self.zero, span)
    }

    fn conditional(&mut self, condition: Form, then: Form, otherwise: Form, span: Span) -> Form {
        let Some(condition) = self.plain(condition, "is the condition of `? :`", span) else {
            return Form::zero();
        };
        self.selected(condition, then, otherwise, span)
    }

    fn call(&mut self, function: Function, args: &[Expr], span: Span, env: &Env) -> Form {
        match function {
            Function::Math(math) => {
                let operands = self.arguments(args, math.as_str(), env);
                Form::maybe(operands.map(|args| {
                    self.intern(
                        NodeKind::Function {
                            function: math,
                            args,
                        },
                        span,
                    )
                }))
            }
            Function::Operator(operator) => match operator {
                AnalogOperator::Ddt => match args.first() {
                    Some(operand) => {
                        let operand = self.expr(operand, env);
                        self.ddt(operand, span)
                    }
                    None => {
                        self.unsupported(span, "`ddt` is applied to no expression");
                        Form::zero()
                    }
                },
                AnalogOperator::Limexp => {
                    let operand = self.argument(args, "limexp", env);
                    Form::maybe(operand.map(|operand| self.intern(NodeKind::Limexp(operand), span)))
                }
                _ => {
                    self.unsupported(
                        span,
                        format!(
                            "the lowering does not support the analog operator `{}` yet",
                            operator.as_str()
                        ),
                    );
                    Form::zero()
                }
            },
            Function::Vt => {
                let temp = match args.first() {
                    Some(arg) => {
                        let form = self.expr(arg, env);
                        self.plain(form, "is an argument of `$vt`", arg.span)
                    }
                    None => None,
                };
                Form::of(self.intern(NodeKind::Vt { temp }, span))
            }
            Function::Temperature => {
                Form::of(self.intern(NodeKind::Input(Input::Temperature), span))
            }
            Function::ParamGiven(id) => {
                Form::of(self.intern(NodeKind::Input(Input::Given(id)), span))
            }
        }
    }

    /// The first argument of a call, when it holds no `ddt`: `None` when it
    /// does or when the call has no argument.
    fn argument(&mut self, args: &[Expr], name: &str, env: &Env) -> Option<NodeId> {
        let arg = args.first()?;
        let form = self.expr(arg, env);
        self.plain(form, &format!("is an argument of `{name}`"), arg.span)
    }

    /// The arguments of a call, when none holds `ddt`.
    fn arguments(&mut self, args: &[Expr], name: &str, env: &Env) -> Option<Vec<NodeId>> {
        let mut operands = Vec::with_capacity(args.len());
        for arg in args {
            let form = self.expr(arg, env);
            operands.push(self.plain(form, &format!("is an argument of `{name}`"), arg.span)?);
        }
        Some(operands)
    }

    /// `ddt(e)`: the charge is the whole of `e`, which holds no `ddt` of its
    /// own: a second derivative is not the derivative of a charge.
    fn ddt(&mut self, operand: Form, span: Span) -> Form {
        if operand.charge.is_some() {
            self.unsupported(
                span,
                "`ddt` is applied to an expression that holds `ddt`, and a second time derivative is neither a static expression nor the time derivative of a charge",
            );
            return Form::zero();
        }
        Form {
            static_part: None,
            charge: Some(operand.static_part.unwrap_or(self.zero)),
        }
    }

    fn converted(&mut self, to: Type, operand: Form, span: Span) -> Form {
        match to {
            Type::Real => operand,
            Type::Integer => {
                let Some(operand) = self.plain(operand, "is rounded to an integer", span) else {
                    return Form::zero();
                };
                Form::of(self.rounded(operand, span))
            }
        }
    }
}

fn is_noop(stmt: &Stmt) -> bool {
    match &stmt.kind {
        StmtKind::Null => true,
        StmtKind::Block(statements) => statements.iter().all(is_noop),
        _ => false,
    }
}

fn side_word(side: Side) -> &'static str {
    match side {
        Side::Potential => "potential",
        Side::Flow => "flow",
    }
}

fn binary_word(op: BinaryOp) -> &'static str {
    use BinaryOp::*;
    match op {
        Add => "+",
        Sub => "-",
        Mul => "*",
        Div => "/",
        Rem => "%",
        Pow => "**",
        Shl => "<<",
        Shr => ">>",
        Ashl => "<<<",
        Ashr => ">>>",
        Lt => "<",
        Le => "<=",
        Gt => ">",
        Ge => ">=",
        Eq => "==",
        Ne => "!=",
        CaseEq => "===",
        CaseNe => "!==",
        BitAnd => "&",
        BitXor => "^",
        BitXnor => "~^",
        BitOr => "|",
        LogAnd => "&&",
        LogOr => "||",
    }
}

fn unary_word(op: UnaryOp) -> &'static str {
    use UnaryOp::*;
    match op {
        Plus => "+",
        Minus => "-",
        LogicalNot => "!",
        BitNot => "~",
        ReduceAnd => "&",
        Nand => "~&",
        ReduceOr => "|",
        Nor => "~|",
        ReduceXor => "^",
        Xnor => "~^",
    }
}

fn binary(op: BinaryOp, lhs: f64, rhs: f64) -> f64 {
    match op {
        BinaryOp::Add => lhs + rhs,
        BinaryOp::Sub => lhs - rhs,
        BinaryOp::Mul => lhs * rhs,
        BinaryOp::Div => lhs / rhs,
        BinaryOp::Rem => lhs % rhs,
        BinaryOp::Pow => lhs.powf(rhs),
        BinaryOp::Lt => f64::from(lhs < rhs),
        BinaryOp::Le => f64::from(lhs <= rhs),
        BinaryOp::Gt => f64::from(lhs > rhs),
        BinaryOp::Ge => f64::from(lhs >= rhs),
        BinaryOp::Eq => f64::from(lhs == rhs),
        BinaryOp::Ne => f64::from(lhs != rhs),
        BinaryOp::LogAnd => f64::from(lhs != 0.0 && rhs != 0.0),
        BinaryOp::LogOr => f64::from(lhs != 0.0 || rhs != 0.0),
        _ => f64::NAN,
    }
}

/// The mathematical functions (Accellera Verilog-AMS LRM, 4.3).
fn math(function: MathFunction, args: &[f64]) -> f64 {
    let x = args.first().copied().unwrap_or(f64::NAN);
    let y = args.get(1).copied().unwrap_or(f64::NAN);
    match function {
        MathFunction::Ln => x.ln(),
        MathFunction::Ln1p => x.ln_1p(),
        MathFunction::Log => x.log10(),
        MathFunction::Exp => x.exp(),
        MathFunction::Expm1 => x.exp_m1(),
        MathFunction::Sqrt => x.sqrt(),
        MathFunction::Abs => x.abs(),
        MathFunction::Floor => x.floor(),
        MathFunction::Ceil => x.ceil(),
        MathFunction::Min => x.min(y),
        MathFunction::Max => x.max(y),
        MathFunction::Pow => x.powf(y),
        MathFunction::Sin => x.sin(),
        MathFunction::Cos => x.cos(),
        MathFunction::Tan => x.tan(),
        MathFunction::Asin => x.asin(),
        MathFunction::Acos => x.acos(),
        MathFunction::Atan => x.atan(),
        MathFunction::Atan2 => x.atan2(y),
        MathFunction::Hypot => x.hypot(y),
        MathFunction::Sinh => x.sinh(),
        MathFunction::Cosh => x.cosh(),
        MathFunction::Tanh => x.tanh(),
        MathFunction::Asinh => x.asinh(),
        MathFunction::Acosh => x.acosh(),
        MathFunction::Atanh => x.atanh(),
    }
}

/// `limexp`: the exponential up to the logarithm of the largest finite real,
/// and beyond it a line of the slope the exponential has there, so that it
/// stays finite where `exp` overflows (Accellera Verilog-AMS LRM, 4.5.13).
fn limexp(x: f64) -> f64 {
    let limit = f64::MAX.ln();
    if x < limit {
        x.exp()
    } else {
        (x - limit + 1.0) * limit.exp()
    }
}
