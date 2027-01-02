//! The C source of an OSDI v0.3 device library.
//!
//! [`library`] writes one library from the [`Model`]s the code generation
//! made of the modules of a compilation unit: the declarations of the
//! interface (OSDI v0.3 §5), and for each module its data, its descriptor
//! and the routines §3 asks for, all in standalone C99 that needs nothing
//! but the platform C runtime and libm.
//!
//! The analog behavior is the expression DAG of [`crate::ad`], differentiated
//! and stamped. [`Model::lower`] runs that pass, then adds the default of
//! every parameter and the bound of every one of its ranges to the DAG, as a
//! simulator evaluates those when it sets a model or an instance up. Every
//! node of the DAG the library reads becomes one C variable, computed in the
//! order of the DAG, with the nodes under an arm of a selection written
//! under an `if` that states the arm was chosen ([`super::dag`]). The
//! mathematical functions are those of libm, which give the values the Rust
//! evaluation does; `limexp` has a helper of its own.
//!
//! `eval` keeps the values in an array. What its residuals, its Jacobian and
//! the checks of the analog block read is computed in order, each value under
//! an `if` that states exactly when it is read ([`super::dag`]). A value
//! read otherwise, or ahead of its place in that order, has a function that
//! computes it the first time it is asked for. A call per value costs more
//! than most values do, so the order is what a large model's speed rests on.
//!
//! The operators over integers of 32 bits (Accellera Verilog-AMS LRM, 3.2,
//! 4.2) have helpers of their own too, the `compactc_*` functions of the
//! prelude, which wrap where a result does not fit through unsigned
//! arithmetic alone. A remainder by zero and a power by a negative exponent
//! have no value: the node holds `nan`, and the block that writes it sets a
//! flag when a guarded check from the operator's source site holds NaN.
//! Instance setup and evaluation report `OSDI_EVAL_FATAL` (§6.6.2).
//! `setup_model` reports the
//! parameter whose default or bound holds such a node as out of bounds
//! (§5.8, §6.8.1).
//!
//! The values the variables are declared with (Accellera Verilog-AMS LRM,
//! 3.2) and the `analog initial` blocks of a module (5.2.1) supply initial
//! values to the analog block. On fresh instance storage,
//! `setup_instance` computes the values needed by the analog outputs after
//! setting the effective parameters and temperature. Each call to `eval`
//! reads the values stored in that instance.
//!
//! An output variable of the module (Accellera Verilog-AMS LRM, 3.2.1) is an
//! entry of the table after every parameter (§5.1.14-5.1.15), with a field
//! of the instance data that `access` gives the address of and `eval` writes
//! under `CALC_OP` (§6.5.6).
//!
//! Voltage rows sum the currents leaving each node. A current row enforces
//! the equation of its branch. Each Jacobian entry is the derivative of a
//! row with respect to an independent voltage or current (OSDI v0.3 §2.4).
//! The SPICE right-hand side loads give `J x` minus the stored residual.
//!
//! The value of each `idt` call (4.5.4) is an unknown with a row of its own
//! ([`crate::ad::Integral`]). Its initial value holds in an evaluation that
//! has neither `ANALYSIS_AC` nor `ANALYSIS_NOISE` and either lacks
//! `ANALYSIS_TRAN` or has `abstime` zero.
//!
//! A noise source a contribution adds (Accellera Verilog-AMS LRM, 4.6.4) is
//! one entry of the descriptor's table, attached to the branch current row
//! if one exists or to the two terminal rows
//! (§5.1.10-5.1.11, §5.2). `eval` calculates its argument, the power times
//! the square of its factor, when the flags ask for the noise sources
//! (§6.5.5), and `load_noise` writes the density of each source at the
//! frequency it is given into `noise_dens` (§3.5): the argument of a white
//! source, and the argument of a flicker source over `freq^exp`. A source
//! whose power a table gives (4.6.4.3, 4.6.4.4) has the square of its
//! factor alone for argument; its table is a constant array of the library,
//! and its density is that argument times the table interpolated at the
//! frequency by `compactc_noise_table`, a helper of the prelude. The
//! natural logarithm of each density goes into `ln_noise_dens` only when
//! [`Options::log_noise_density`] is set, as ngspice 42 and 47 pass no array
//! there (measured, 2026-12-27).
//!
//! Every descriptor declares the instance parameter `m`, the multiplier of
//! the instance (Accellera Verilog-AMS LRM, 6.3.6): ngspice 47 sets it
//! through `access` from the `m=` of the instance line and scales nothing
//! itself (measured, 2026-12-28), so `eval` multiplies by it the currents,
//! the charges and the noise it stores, as 6.3.6 asks, and `$mfactor` reads
//! it. The simulation parameters of §5.11 reach `$simparam` through the
//! table the setup routines and `eval` are given; a call without a default
//! whose parameter the simulator does not supply fails the setup by the
//! fatal flag of §6.6.2 and a message that names the parameter, as no init
//! error of §6.8 carries a name.
//!
//! `$port_connected(p)` (Accellera Verilog-AMS LRM, clause 9) reads whether
//! the simulator connected the port: `setup_instance` is told how many
//! terminals the instance has, and the port at position `k` of the module
//! header is connected when `k` is below that count (§3.3, §5.1.3); the
//! instance keeps a flag per port the model asks about. `$bound_step(expr)`
//! (clause 9) is the step bound of §5.1.20: a descriptor whose module holds
//! one names the `double` of the instance data that `eval` stores the
//! largest allowed step to, and a module without one leaves the offset
//! unused. `eval` starts every evaluation with no bound and, in a
//! time-domain analysis (`ANALYSIS_TRAN`, 9.17.2), takes the smallest step
//! among the calls whose conditions hold, so an evaluation that runs none
//! binds nothing; a negative step binds nothing either. `$discontinuity` is typed by the semantic
//! stage and written to nothing: the interface has no field or flag that
//! carries it.
//!
//! The tasks that report a message (Accellera Verilog-AMS LRM, 9.4, 9.7)
//! format their text in C and send it through `osdi_log` (§4.1.1) with the
//! level of its task (§6.7). The interface has no flag that says an
//! iteration was accepted. The first repeat of `abstime` and every local
//! unknown (node voltage or branch current) enables ordinary tasks. Distinct sweep
//! points can share those local values. `$fatal` logs immediately and latches the fatal flag
//! (§6.6.2) for the instance. `$finish` and `$stop` add their flags
//! (§6.6.3, §6.6.4) on the first repeat.
//!
//! The callbacks whose bodies read nothing of the module come once per
//! library, not once per module, and every descriptor that needs one names
//! it: the limiting right-hand side of a module without a `$limit` function,
//! and `load_noise` of a module without a noise source ([`no_ops`]).
//!
//! `$limit(access, "name", args)` (Accellera Verilog-AMS LRM, 9.17.3) is
//! one entry of the library's `OSDI_LIM_TABLE` (§4.2, §5.12), with the
//! string that names the function and the number of its arguments, and one
//! state slot of the instance (§5.1.18-§5.1.19): the simulator writes the
//! callback into the entry at load time and keeps the value of the access
//! function from the iteration before in the slot. A library that uses none
//! exports no table and names no slot. `eval` computes each call once, in
//! a block of its own ahead of the expressions that read it and where the
//! conditions that lead to it hold. With `ENABLE_LIM` (§6.5.9) and a
//! callback the simulator wrote, the call gives the callback the value of
//! the access function, then the value of the slot, then exactly the
//! arguments named by the entry (§5.12.2),
//! with `INIT_LIM` (§6.5.10) as its `init`: the order of the worked
//! example of §8, which ngspice 47 reads, where the prose of §4.2 names the
//! stored value first (measured, 2026-12-28: in that order the same diode
//! comes to an operating point its equations do not satisfy). What the
//! callback returns is written to the slot of `next_state` and is what
//! every expression reads, and the flag `OSDI_EVAL_LIM` is added when the
//! callback says it limited (§6.6.1).
//! Without the flag or without a callback the call gives the value of the
//! access function and touches no state: the simulator prints a warning and
//! leaves the pointer null for a function it does not know (§4.2.2).
//!
//! The model is evaluated at the limited value, and the SPICE right-hand
//! side of §2.4 is taken from there: besides `J x` minus the residual,
//! `load_spice_rhs_dc` and `load_spice_rhs_tran` add, for every call, the
//! derivative of the residual of the row with respect to the call times the
//! change the limiting function made, resistive as it stands and reactive
//! times `alpha` (§3.10-§3.11); `load_limit_rhs_resist` and
//! `load_limit_rhs_react` add those terms alone through the node mapping
//! (§3.8-§3.9), from what `eval` stored under `CALC_RESIST_LIM_RHS` and
//! `CALC_REACT_LIM_RHS` (§6.5.7-§6.5.8) at the offsets of §5.4.6-§5.4.7.
//! The Jacobian entries are the ones the model has at the limited value.
//! A call that did not run has a change of zero and adds nothing.
//!
//! [`crate::ad`]: crate::ad
//! [`Options::log_noise_density`]: super::Options::log_noise_density
//! [`no_ops`]: no_ops

mod batch;
mod table;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use crate::ad::{
    self, Differentiated, Input, LoopTest, Lowered, Message, MessagePart, NodeId, NodeKind,
    Residual, SlopeReader, Unknown,
};
use crate::preproc::{Diagnostic, Kind, Span};
use crate::sema::{
    Analyzed, BinaryOp, Branch, Exclusion, MathFunction, Module, NatureId, NodeId as CircuitNode,
    NodeKind as CircuitNodeKind, Orientation, ParamId, Side, Terminal, Type, UnaryOp, ValueRange,
};
use crate::sema::{Format, TaskKind};
use crate::syntax as ast;

use super::dag::{self, Arm, Item, Schedule};

/// The Boltzmann constant, in J/K: `P_K` of `constants.vams`, exact in the
/// SI. `$vt` multiplies a temperature by it (Accellera Verilog-AMS LRM,
/// clause 9); it is the constant [`crate::ad`] evaluates `$vt` with.
const P_K: f64 = 1.380649e-23;

/// The elementary charge, in C: `P_Q` of `constants.vams`, exact in the SI.
/// `$vt` divides by it.
const P_Q: f64 = 1.602176634e-19;

/// Whether a parameter is set on a model line or on an instance line
/// (OSDI v0.3 §6.2.6-6.2.7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scope {
    /// A model parameter (§6.2.6).
    Model,
    /// An instance parameter (§6.2.7).
    Instance,
}

/// One range of a parameter, or one exclusion, as nodes of the DAG
/// (Accellera Verilog-AMS LRM, 3.4.2).
#[derive(Debug)]
enum Bound {
    /// `from lo:hi`, with whether each end belongs to the range.
    From {
        /// The lower end.
        lo: NodeId,
        /// Whether `lo` belongs to the range.
        lo_inclusive: bool,
        /// The upper end.
        hi: NodeId,
        /// Whether `hi` belongs to the range.
        hi_inclusive: bool,
    },
    /// `exclude value`.
    Value(NodeId),
    /// `exclude lo:hi`, with whether each end belongs to it.
    Range {
        /// The lower end.
        lo: NodeId,
        /// Whether `lo` belongs to the range.
        lo_inclusive: bool,
        /// The upper end.
        hi: NodeId,
        /// Whether `hi` belongs to the range.
        hi_inclusive: bool,
    },
}

/// The value and constraints of a parameter, lowered into the model DAG.
#[derive(Debug)]
struct ParameterDefault {
    node: NodeId,
    /// Checks evaluated only when setup needs the default.
    checks: Vec<NodeId>,
    /// Checks for the ranges and exclusions, evaluated even for an override.
    bound_checks: Vec<NodeId>,
    /// Its ranges and exclusions, in the order they are written.
    bounds: Vec<Bound>,
}

/// A parameter of a module, as the library needs it.
#[derive(Debug)]
struct Parameter {
    /// The parameter.
    id: ParamId,
    /// The type it is declared with.
    ty: Type,
    /// The name exposed by the OSDI descriptor.
    name: String,
    /// The other names it is exposed by, one per `aliasparam`.
    aliases: Vec<String>,
    /// The base of its C name: `p_<base>` holds the value, `given_<base>`
    /// whether it was set from outside the module.
    c_name: String,
    /// Whether it is set on a model line or on an instance line.
    scope: Scope,
    /// Whether its default depends on what the simulator supplies to
    /// `$simparam`, so that the model keeps a `missing_<c_name>` field.
    simulator: bool,
    /// Its initializer and the bounds checked during setup.
    default: ParameterDefault,
    /// The `desc` attribute, when it has one.
    description: Option<String>,
    /// The `units` attribute, when it has one.
    units: Option<String>,
}

/// An entry of the descriptor's table of parameters (OSDI v0.3 §5.1.15).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TableEntry {
    /// A parameter the module declares.
    Param(ParamId),
    /// The multiplier of the instance, `m` (Accellera Verilog-AMS LRM,
    /// 6.3.6), which every module declares as an instance parameter: the
    /// simulator sets it from the `m=` of the instance line through
    /// `access`, and ngspice 47 reads nothing else into a library.
    Multiplier,
    /// An output variable of the module, by its position in
    /// [`Model::opvars`]: these entries follow every parameter (OSDI v0.3
    /// §5.1.14-5.1.15).
    Opvar(usize),
}

/// How the value of an output variable is scaled for reporting, which its
/// `multiplicity` attribute says (Accellera Verilog-AMS LRM, clause 2,
/// standard attributes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Multiplicity {
    /// `"none"`, and a variable without the attribute.
    None,
    /// `"multiply"`: by `$mfactor`.
    Multiply,
    /// `"divide"`: by `$mfactor`.
    Divide,
}

/// An output variable of a module (Accellera Verilog-AMS LRM, 3.2.1), as
/// the library needs it.
#[derive(Debug)]
struct Opvar {
    /// The type it is declared with.
    ty: Type,
    /// The name exposed by the OSDI descriptor.
    name: String,
    /// The value at the end of the analog block, as a node of the DAG.
    value: NodeId,
    /// How the value is scaled by the multiplier.
    multiplicity: Multiplicity,
    /// The `desc` attribute, when it has one.
    description: Option<String>,
    /// The `units` attribute, when it has one.
    units: Option<String>,
}

/// One module, lowered, differentiated and stamped, ready to be written.
#[derive(Debug)]
pub(super) struct Model<'a> {
    /// Descriptor index, also used to name file-scope data in setup and eval.
    index: usize,
    /// The `$table_model` calls whose data the routines written so far read.
    read_tables: RefCell<BTreeSet<usize>>,
    /// The module of the HIR.
    source: &'a Module,
    /// Its DAG with the derivatives, the defaults and the bounds.
    dag: Differentiated,
    /// Module-scope parameters, in declaration order for defaults.
    params: Vec<Parameter>,
    /// Local parameters with bounds to check after instance overrides.
    local_bounds: Vec<ParameterDefault>,
    /// Its parameters in the order of the descriptor's table: the instance
    /// parameters, then the multiplier `m`, then the model parameters, then
    /// the output variables (OSDI v0.3 §5.1.15).
    table: Vec<TableEntry>,
    /// Its output variables, in the order they are declared.
    opvars: Vec<Opvar>,
    /// Descriptor index of each solver unknown, in the same order as the stamp.
    nodes: BTreeMap<Unknown, usize>,
    /// The units of the flow and of the potential of each branch.
    branch_units: Vec<(String, String)>,
    /// Whether `load_noise` writes the logarithm of each density into
    /// `ln_noise_dens` (§3.5).
    log_noise_density: bool,
}

/// The scope the `type` attribute of `param` gives it: a model parameter
/// unless it says `instance`. Another value, or one that is not a string,
/// is reported where the attribute is written.
fn scope(param: &crate::sema::Param) -> Result<Scope, Diagnostic> {
    let Some(attribute) = param
        .attributes
        .iter()
        .find(|attribute| attribute.name.name == "type")
    else {
        return Ok(Scope::Model);
    };
    let found = match attribute.value.as_ref().map(|value| &value.kind) {
        Some(ast::ExprKind::Str(found)) => found.clone(),
        _ => String::new(),
    };
    match found.as_str() {
        "model" => Ok(Scope::Model),
        "instance" => Ok(Scope::Instance),
        _ => Err(Diagnostic::error(
            Kind::Unsupported,
            Some(attribute.span),
            format!(
                "the attribute `type` of the parameter `{}` is `{found}`, and the code generation writes `model` and `instance` parameters",
                param.name.name
            ),
        )),
    }
}

/// The string value of the attribute `name` of the `kind` (a parameter or a
/// variable) called `of`, when it has that attribute: that of the last
/// definition, when there is more than one (Accellera Verilog-AMS LRM, 2.9).
/// Each value that is not a string is reported where it is written.
fn text_attribute(
    attributes: &[ast::Attribute],
    name: &str,
    kind: &str,
    of: &str,
    reported: &mut Vec<Diagnostic>,
) -> Option<String> {
    let mut found = None;
    for attribute in attributes.iter().filter(|a| a.name.name == name) {
        found = Some(match attribute.value.as_ref().map(|value| &value.kind) {
            Some(ast::ExprKind::Str(text)) => text.clone(),
            _ => {
                reported.push(Diagnostic::error(
                    Kind::Unsupported,
                    Some(attribute.span),
                    format!("the attribute `{name}` of the {kind} `{of}` is not a string"),
                ));
                String::new()
            }
        });
    }
    found
}

/// The `multiplicity` attribute of the output variable `var`, read as
/// [`text_attribute`] reads one. Each value that is none of the three is
/// reported where it is written.
fn multiplicity(var: &crate::sema::Var, reported: &mut Vec<Diagnostic>) -> Multiplicity {
    let mut found = Multiplicity::None;
    for attribute in var
        .attributes
        .iter()
        .filter(|attribute| attribute.name.name == "multiplicity")
    {
        found = match attribute.value.as_ref().map(|value| &value.kind) {
            Some(ast::ExprKind::Str(text)) if text == "none" => Multiplicity::None,
            Some(ast::ExprKind::Str(text)) if text == "multiply" => Multiplicity::Multiply,
            Some(ast::ExprKind::Str(text)) if text == "divide" => Multiplicity::Divide,
            _ => {
                reported.push(Diagnostic::error(
                    Kind::Unsupported,
                    Some(attribute.span),
                    format!(
                        "the attribute `multiplicity` of the variable `{}` is not `multiply`, `divide` or `none`",
                        var.name.name
                    ),
                ));
                Multiplicity::None
            }
        };
    }
    found
}

/// The output variables of `module`, with the names they are exported under.
/// `names` holds the lower-case names the table already has. A simulator may
/// compare names without regard to case (ngspice does), so a variable whose
/// name is then `m`, that of a parameter or that of a variable before it is
/// exported as `va_<name>`, with `_` appended until that is free.
fn opvars(
    module: &Module,
    lowered: &Lowered,
    mut names: BTreeSet<String>,
    reported: &mut Vec<Diagnostic>,
) -> Vec<Opvar> {
    names.insert("m".to_owned());
    // The variables that can keep their names take them first, so that a
    // renamed one cannot take the name another is declared with.
    let outputs: Vec<_> = lowered
        .output_variables()
        .map(|(var, value)| {
            let var = &module[var];
            let kept = names.insert(var.name.name.to_ascii_lowercase());
            (var, value, kept)
        })
        .collect();
    outputs
        .into_iter()
        .map(|(var, value, kept)| {
            let declared = &var.name.name;
            let mut name = declared.clone();
            if !kept {
                name = format!("va_{declared}");
                while !names.insert(name.to_ascii_lowercase()) {
                    name.push('_');
                }
            }
            let mut text = |attribute| {
                text_attribute(&var.attributes, attribute, "variable", declared, reported)
            };
            let (description, units) = (text("desc"), text("units"));
            Opvar {
                ty: var.ty,
                name,
                value,
                multiplicity: multiplicity(var, reported),
                description,
                units,
            }
        })
        .collect()
}

/// The base of the C name of a parameter or of a variable: its name when
/// that is a C identifier, and its position in the source otherwise.
fn c_name(name: &str, span: Span) -> String {
    let plain = !name.is_empty()
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if plain {
        name.to_owned()
    } else {
        span.lo.0.to_string()
    }
}

/// The units of the flow and of the potential of `branch`, which its
/// discipline gives (Accellera Verilog-AMS LRM, 3.6.2.1); empty where it
/// gives none.
fn branch_units(analyzed: &Analyzed, module: &Module, branch: &Branch) -> (String, String) {
    let discipline = [&branch.from, &branch.to]
        .into_iter()
        .find_map(|terminal| match terminal {
            Terminal::Node(node) => module[*node].discipline,
            Terminal::Ground => None,
        })
        .map(|id| &analyzed.disciplines()[id.0]);
    let units = |nature: Option<NatureId>| {
        nature
            .and_then(|id| analyzed.nature_units(id))
            .unwrap_or_default()
            .to_owned()
    };
    (
        units(discipline.and_then(|d| d.flow)),
        units(discipline.and_then(|d| d.potential)),
    )
}

/// The diagnostics of a pass that reported errors.
fn collect(diags: &crate::preproc::Diagnostics, reported: &mut Vec<Diagnostic>) {
    if diags.has_errors() {
        reported.extend(diags.iter().cloned());
    }
}

impl<'a> Model<'a> {
    /// Lowers, differentiates and stamps `source`, and gathers what the
    /// library needs of its parameters. What a pass reports, or what the code
    /// generation cannot write, is the error, in the order it was found.
    pub(super) fn lower(
        index: usize,
        analyzed: &Analyzed,
        source: &'a Module,
        options: &ad::Options,
        log_noise_density: bool,
    ) -> Result<Self, Vec<Diagnostic>> {
        let mut reported = Vec::new();
        let lowered = ad::lower(source, options);
        collect(lowered.diagnostics(), &mut reported);
        let dag = lowered.differentiate(source, options);
        collect(dag.jacobian().diagnostics(), &mut reported);

        // A port the model declares as ground has no voltage to solve for,
        // and the interface has no terminal for it (§5.1.3, §5.1.4).
        for node in &source.nodes {
            if let Some(ground) = node.ground {
                if matches!(node.kind, CircuitNodeKind::Port { .. }) {
                    reported.push(Diagnostic::error(
                        Kind::Unsupported,
                        Some(ground),
                        format!(
                            "the port `{}` is declared as ground, and the code generation does not write a terminal the reference node stands for yet",
                            node.name.name
                        ),
                    ));
                }
            }
        }

        // Setup needs the public defaults and all range checks. An unbounded
        // local already has its initializer in the evaluation DAG.
        let mut expressions = Vec::new();
        let setup_params = source
            .params
            .iter()
            .enumerate()
            .filter(|(_, param)| param.is_public() || !param.ranges.is_empty());
        for (_, param) in setup_params.clone() {
            expressions.push(&param.default);
            for range in &param.ranges {
                match range {
                    ValueRange::From(range) => {
                        expressions.push(&range.lo.value);
                        expressions.push(&range.hi.value);
                    }
                    ValueRange::Exclude(Exclusion::Value(value)) => expressions.push(value),
                    ValueRange::Exclude(Exclusion::Range(range)) => {
                        expressions.push(&range.lo.value);
                        expressions.push(&range.hi.value);
                    }
                }
            }
        }
        if !reported.is_empty() {
            return Err(reported);
        }
        let (dag, nodes) = dag.with_checked_expressions(source, &expressions);
        collect(dag.lowered().diagnostics(), &mut reported);
        if !reported.is_empty() {
            return Err(reported);
        }

        // Take the node of each expression back, in the order they were given.
        let mut nodes = nodes.into_iter();
        // ngspice sets the implicit multiplier through the public name m.
        // A Verilog-A parameter m is a distinct declaration (LRM 6.3.6).
        let mut names: BTreeSet<_> = source
            .params
            .iter()
            .filter(|param| param.is_public())
            .flat_map(|param| std::iter::once(&param.name).chain(&param.aliases))
            .map(|name| name.name.to_ascii_lowercase())
            .collect();
        let mut params = Vec::new();
        let mut local_bounds = Vec::new();
        for (index, param) in setup_params {
            // The default came first, then the bounds: take them back in
            // that order.
            let (node, checks) = nodes.next().expect("the default");
            let mut bound_checks = Vec::new();
            let mut next = || {
                let (node, checks) = nodes.next().expect("the bound");
                bound_checks.extend(checks);
                node
            };
            let bounds = param
                .ranges
                .iter()
                .map(|range| match range {
                    ValueRange::From(range) => Bound::From {
                        lo: next(),
                        lo_inclusive: range.lo.inclusive,
                        hi: next(),
                        hi_inclusive: range.hi.inclusive,
                    },
                    ValueRange::Exclude(Exclusion::Value(_)) => Bound::Value(next()),
                    ValueRange::Exclude(Exclusion::Range(range)) => Bound::Range {
                        lo: next(),
                        lo_inclusive: range.lo.inclusive,
                        hi: next(),
                        hi_inclusive: range.hi.inclusive,
                    },
                })
                .collect();
            let default = ParameterDefault {
                node,
                checks,
                bound_checks,
                bounds,
            };
            if !param.is_public() {
                local_bounds.push(default);
                continue;
            }
            let mut text = |attribute| {
                text_attribute(
                    &param.attributes,
                    attribute,
                    "parameter",
                    &param.name.name,
                    &mut reported,
                )
            };
            let (description, units) = (text("desc"), text("units"));
            let mut exported = |declared: &str| {
                let mut name = declared.to_owned();
                if name.eq_ignore_ascii_case("m") {
                    name = "va_m".to_owned();
                    while !names.insert(name.clone()) {
                        name.push('_');
                    }
                }
                name
            };
            let name = exported(&param.name.name);
            let aliases = param
                .aliases
                .iter()
                .map(|alias| exported(&alias.name))
                .collect();
            match scope(param) {
                Ok(scope) => params.push(Parameter {
                    id: ParamId(index),
                    ty: param.ty,
                    c_name: c_name(&name, param.name.span),
                    name,
                    aliases,
                    scope,
                    simulator: param.simulator,
                    default,
                    description,
                    units,
                }),
                Err(diagnostic) => reported.push(diagnostic),
            }
        }
        let opvars = opvars(source, dag.lowered(), names, &mut reported);
        if !reported.is_empty() {
            return Err(reported);
        }
        let table = params
            .iter()
            .filter(|param| param.scope == Scope::Instance)
            .map(|param| TableEntry::Param(param.id))
            .chain(std::iter::once(TableEntry::Multiplier))
            .chain(
                params
                    .iter()
                    .filter(|param| param.scope == Scope::Model)
                    .map(|param| TableEntry::Param(param.id)),
            )
            .chain((0..opvars.len()).map(TableEntry::Opvar))
            .collect();
        // The unknowns of the descriptor: the terminals first, in the order
        // of the source, then the internal nodes (§5.1.4); a ground is none.
        let voltages = source
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, node)| !node.is_ground())
            .map(|(index, _)| Unknown::Voltage(CircuitNode(index)));
        let currents = dag
            .jacobian()
            .residuals()
            .map(|(row, _)| row)
            .filter(|row| matches!(row, Unknown::Current(_) | Unknown::Integral(_)));
        let nodes = voltages
            .chain(currents)
            .enumerate()
            .map(|(i, unknown)| (unknown, i))
            .collect();
        let branch_units = source
            .branches
            .iter()
            .map(|branch| branch_units(analyzed, source, branch))
            .collect();
        Ok(Self {
            index,
            read_tables: RefCell::default(),
            branch_units,
            source,
            dag,
            params,
            local_bounds,
            table,
            opvars,
            nodes,
            log_noise_density,
        })
    }

    /// The name of the module.
    pub(super) fn name(&self) -> &str {
        &self.source.name.name
    }

    /// The parameter of the module.
    fn param(&self, id: ParamId) -> &Parameter {
        let index = self
            .params
            .binary_search_by_key(&id.0, |param| param.id.0)
            .expect("a module-scope parameter");
        &self.params[index]
    }

    /// The index of the parameter in the descriptor's table (§5.1.15).
    fn table_id(&self, id: ParamId) -> usize {
        self.table
            .iter()
            .position(|&entry| entry == TableEntry::Param(id))
            .expect("in the table")
    }

    /// How many entries of the table are set on an instance: the instance
    /// parameters of the module and the multiplier (§5.1.13).
    fn instance_params(&self) -> usize {
        self.table
            .iter()
            .filter(|entry| match entry {
                TableEntry::Multiplier => true,
                TableEntry::Param(id) => self.param(*id).scope == Scope::Instance,
                TableEntry::Opvar(_) => false,
            })
            .count()
    }

    /// The name of the parameter an entry of the table declares.
    fn entry_name(&self, entry: &TableEntry) -> &str {
        match entry {
            TableEntry::Param(id) => &self.param(*id).name,
            TableEntry::Multiplier => "m",
            TableEntry::Opvar(index) => &self.opvars[*index].name,
        }
    }

    /// The other names of an entry of the table.
    fn entry_aliases(&self, entry: &TableEntry) -> &[String] {
        match entry {
            TableEntry::Param(id) => &self.param(*id).aliases,
            TableEntry::Multiplier | TableEntry::Opvar(_) => &[],
        }
    }

    /// Descriptor order is ports, internal voltages, branch currents, then
    /// the values of the `idt` calls (§5.1.4).
    fn unknowns(&self) -> impl Iterator<Item = (usize, Unknown)> + '_ {
        self.nodes.iter().map(|(&node, &index)| (index, node))
    }

    fn terminals(&self) -> usize {
        self.source
            .nodes
            .iter()
            .filter(|node| matches!(node.kind, CircuitNodeKind::Port { .. }))
            .count()
    }

    fn unknown(&self, node: impl Into<Unknown>) -> Option<usize> {
        self.nodes.get(&node.into()).copied()
    }

    fn unknown_name(&self, unknown: Unknown) -> String {
        match unknown {
            Unknown::Integral(index) => self.integral_name(index),
            Unknown::Voltage(node) => self.source[node].name.name.clone(),
            Unknown::Current(branch) => {
                let path = &self.source[branch];
                match &path.name {
                    Some(name) => format!("I({})", name.name),
                    None => format!(
                        "I({},{})",
                        self.terminal_name(&path.from),
                        self.terminal_name(&path.to)
                    ),
                }
            }
        }
    }

    /// `idt(k)`, with a suffix where a net of the model is already called
    /// that: an escaped identifier can hold parentheses. The comparison
    /// ignores case, as the names of ngspice do.
    fn integral_name(&self, index: usize) -> String {
        let base = format!("idt({index})");
        let mut name = base.clone();
        let mut suffix = 0;
        while self
            .source
            .nodes
            .iter()
            .any(|node| node.name.name.eq_ignore_ascii_case(&name))
        {
            suffix += 1;
            name = format!("{base}_{suffix}");
        }
        name
    }

    /// The noise sources of the module, in the order they are written.
    fn noise(&self) -> &[ad::NoiseSource] {
        self.lowered().noise_sources()
    }

    /// Whether the analog block holds a `$bound_step`, so that the
    /// descriptor names a step bound (§5.1.20) and `eval` stores one.
    fn has_bound_step(&self) -> bool {
        self.lowered().has_bound_step()
    }

    /// The `$limit` calls of the module, in the order of their state slots.
    fn limits(&self) -> &[ad::LimitCall] {
        self.lowered().limits()
    }

    /// Whether the analog block holds a `$limit`: the descriptor then names
    /// state slots, and limiting loads of the module's own.
    fn has_limits(&self) -> bool {
        self.lowered().has_limits()
    }

    fn has_integral_ic(&self) -> bool {
        self.lowered()
            .inputs()
            .contains(&Input::HoldsInitialCondition)
    }

    /// The base of the C name of the setup value of `var`: its name when it
    /// is a module variable whose name is a C identifier. A variable of a
    /// named block may shadow another, and one macro use gives its escaped
    /// identifiers one span, so any other is named by its id, which starts
    /// with a digit as no identifier does.
    fn setup_name(&self, var: crate::sema::VarId) -> String {
        let declared = &self.source[var];
        let name = &declared.name.name;
        if declared.depth == 0 && c_name(name, declared.name.span) == *name {
            name.clone()
        } else {
            format!("{}_", var.0)
        }
    }

    /// The values the declarations and the `analog initial` blocks give the
    /// analog block (Accellera Verilog-AMS LRM, 3.2, 5.2.1), in the order
    /// the variables are declared: the node of each, and the base of the C
    /// name of its variable, `s_<base>` in the instance holding the value.
    fn setup(&self) -> Vec<(NodeId, String)> {
        self.lowered()
            .setup_values()
            .map(|(var, node)| (node, self.setup_name(var)))
            .collect()
    }

    /// The ports the model asks `$port_connected` about, in the order the
    /// DAG first reads them, with the position of each among the terminals
    /// (§5.1.3) and the base of the C name of its flag, `connected_<base>`
    /// in the instance.
    fn connected_ports(&self) -> Vec<(usize, String)> {
        let mut found: Vec<(usize, String)> = Vec::new();
        for input in self.lowered().inputs() {
            let Input::Connected(port) = input else {
                continue;
            };
            let node = &self.source.nodes[port.0];
            let name = c_name(&node.name.name, node.name.span);
            let position = self
                .source
                .nodes
                .iter()
                .enumerate()
                .filter(|(_, node)| matches!(node.kind, CircuitNodeKind::Port { .. }))
                .position(|(index, _)| index == port.0)
                .expect("`$port_connected` names a port of the module header");
            if found.iter().all(|(taken, _)| *taken != position) {
                found.push((position, name));
            }
        }
        found
    }

    /// The node of a noise source a terminal of its branch stands for
    /// (§5.2.2): the index of the unknown, and `UINT32_MAX` for the
    /// reference node, which is no unknown.
    fn descriptor_node(&self, terminal: &Terminal) -> u32 {
        match terminal {
            Terminal::Ground => u32::MAX,
            Terminal::Node(node) => self.unknown(*node).map_or(u32::MAX, |index| index as u32),
        }
    }

    /// The name of a terminal of a branch, for a comment.
    fn terminal_name(&self, terminal: &Terminal) -> &str {
        match terminal {
            Terminal::Ground => "<ground>",
            Terminal::Node(node) => &self.source[*node].name.name,
        }
    }

    /// The DAG of the module.
    fn lowered(&self) -> &Lowered {
        self.dag.lowered()
    }
}

/// Model text, such as an identifier, made safe to stand in a C comment:
/// every character that could end the comment, or start a trigraph or a line
/// splice, is replaced.
fn c_comment(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            c if c.is_ascii_alphanumeric() => c,
            ' ' | '_' | '.' | '$' | '<' | '>' | '[' | ']' | '-' => c,
            _ => '_',
        })
        .collect()
}

/// The text of a C string literal, with its content escaped.
fn c_string(text: &str) -> String {
    let mut out = String::from("\"");
    for byte in text.bytes() {
        match byte {
            b'"' => out.push_str("\\\""),
            b'\\' => out.push_str("\\\\"),
            // Two of them would start a C99 trigraph.
            b'?' => out.push_str("\\?"),
            0x20..=0x7e => out.push(byte as char),
            _ => {
                let _ = write!(out, "\\{byte:03o}");
            }
        }
    }
    out.push('"');
    out
}

/// A real as a C literal: the shortest decimal that reads back to it, and
/// the macros of `<math.h>` for the values that have none.
fn literal(value: f64) -> String {
    if value.is_nan() {
        "NAN".to_owned()
    } else if value == f64::INFINITY {
        "INFINITY".to_owned()
    } else if value == f64::NEG_INFINITY {
        "-INFINITY".to_owned()
    } else {
        format!("{value:?}")
    }
}

/// The declarations of the interface (OSDI v0.3 §5, §6) and the helpers,
/// as standalone C.
fn prelude() -> String {
    format!(
        r#"/* The OSDI v0.3 interface: Open Source Device Interface, Specification,
   Working Draft, Version 0.3 (SemiMod GmbH, July 27, 2022), sections 5 and 6. */

#include <math.h>
#include <stdbool.h>
#include <stdarg.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

/* On arm64 Clang can divide before testing the guard and raise an exception
   on the skipped path. Upstream Clang 12 added the exceptions clause. Apple
   numbers its releases differently, and has it from Apple Clang 13. */
#if defined(__clang__) && (defined(__apple_build_version__) \
    ? __clang_major__ >= 13 : __clang_major__ >= 12)
#pragma clang fp exceptions(maytrap)
#endif

/* §6.1 */
#define OSDI_VERSION_MAJOR_CURR 0u
#define OSDI_VERSION_MINOR_CURR 3u
/* §5.1.20, §5.4.4-5.4.7, §5.5.2: an offset that is present but unused. */
#define OSDI_NO_OFFSET UINT32_MAX

/* §6.2 */
#define OSDI_PARAM_TY_REAL 0u
#define OSDI_PARAM_TY_INT 1u
#define OSDI_PARAM_KIND_MODEL 0u
#define OSDI_PARAM_KIND_INSTANCE 0x40000000u
#define OSDI_PARAM_KIND_OPVAR 0x80000000u

/* §6.3 */
#define OSDI_ACCESS_SET 1u
#define OSDI_ACCESS_INSTANCE 4u

/* §6.4 */
#define OSDI_JACOBIAN_RESIST_CONST 1u
#define OSDI_JACOBIAN_REACT_CONST 2u
#define OSDI_JACOBIAN_RESIST 4u
#define OSDI_JACOBIAN_REACT 8u

/* §6.5 */
#define OSDI_CALC_RESIST_RESIDUAL 1u
#define OSDI_CALC_REACT_RESIDUAL 2u
#define OSDI_CALC_RESIST_JACOBIAN 4u
#define OSDI_CALC_REACT_JACOBIAN 8u
#define OSDI_CALC_NOISE 16u
#define OSDI_CALC_OP 32u
#define OSDI_ANALYSIS_NOISE 1024u
#define OSDI_ANALYSIS_DC 2048u
#define OSDI_ANALYSIS_AC 4096u
#define OSDI_ANALYSIS_TRAN 8192u
#define OSDI_ANALYSIS_IC 16384u
#define OSDI_INIT_LIM 512u

/* §6.6, §6.8 */
#define OSDI_EVAL_FINISH 4u
#define OSDI_EVAL_STOP 8u
#define OSDI_EVAL_FATAL 2u
#define OSDI_INIT_OUT_OF_BOUNDS 1u

/* §6.7 */
#define OSDI_LOG_LVL_DISPLAY 1u
#define OSDI_LOG_LVL_INFO 2u
#define OSDI_LOG_LVL_WARN 3u
#define OSDI_LOG_LVL_ERR 4u
#define OSDI_LOG_LVL_FATAL 5u
#define OSDI_LOG_FMT_ERR 16u

/* §5.6 */
typedef struct OsdiNodePair {{
    uint32_t node_1;
    uint32_t node_2;
}} OsdiNodePair;

/* §5.2 */
typedef struct OsdiNoiseSource {{
    const char *name;
    OsdiNodePair nodes;
}} OsdiNoiseSource;

/* §5.4 */
typedef struct OsdiNode {{
    const char *name;
    const char *units;
    const char *residual_units;
    uint32_t resist_residual_off;
    uint32_t react_residual_off;
    uint32_t resist_limit_rhs_off;
    uint32_t react_limit_rhs_off;
    bool is_flow;
}} OsdiNode;

/* §5.5 */
typedef struct OsdiJacobianEntry {{
    OsdiNodePair nodes;
    uint32_t react_ptr_off;
    uint32_t flags;
}} OsdiJacobianEntry;

/* §5.3 */
typedef struct OsdiParamOpvar {{
    const char *const *name;
    uint32_t num_alias;
    const char *description;
    const char *units;
    uint32_t flags;
    uint32_t len;
}} OsdiParamOpvar;

/* §5.9 */
typedef union OsdiInitErrorPayload {{
    uint32_t parameter_id;
}} OsdiInitErrorPayload;

/* §5.8 */
typedef struct OsdiInitError {{
    uint32_t code;
    OsdiInitErrorPayload payload;
}} OsdiInitError;

/* §5.7 */
typedef struct OsdiInitInfo {{
    uint32_t flags;
    uint32_t num_errors;
    OsdiInitError *errors;
}} OsdiInitInfo;

/* §5.11 */
typedef struct OsdiSimParas {{
    char **names;
    double *vals;
    char **names_str;
    char **vals_str;
}} OsdiSimParas;

/* §5.10 */
typedef struct OsdiSimInfo {{
    OsdiSimParas paras;
    double abstime;
    double *prev_solve;
    double *prev_state;
    double *next_state;
    uint32_t flags;
}} OsdiSimInfo;

/* §5.1, in the order of its fields. */
typedef struct OsdiDescriptor {{
    const char *name;
    uint32_t num_nodes;
    uint32_t num_terminals;
    const OsdiNode *nodes;
    uint32_t num_jacobian_entries;
    const OsdiJacobianEntry *jacobian_entries;
    uint32_t num_collapsible;
    const OsdiNodePair *collapsible;
    uint32_t collapsed_offset;
    const OsdiNoiseSource *noise_sources;
    uint32_t num_noise_src;
    uint32_t num_params;
    uint32_t num_instance_params;
    uint32_t num_opvars;
    const OsdiParamOpvar *param_opvar;
    uint32_t node_mapping_offset;
    uint32_t jacobian_ptr_resist_offset;
    uint32_t num_states;
    uint32_t state_idx_off;
    uint32_t bound_step_offset;
    uint32_t instance_size;
    uint32_t model_size;
    void *(*access)(void *inst, void *model, uint32_t id, uint32_t flags);
    void (*setup_model)(void *handle, void *model, OsdiSimParas *sim_params, OsdiInitInfo *res);
    void (*setup_instance)(void *handle, void *inst, void *model, double temperature,
        uint32_t num_terminals, OsdiSimParas *sim_params, OsdiInitInfo *res);
    uint32_t (*eval)(void *handle, void *inst, void *model, OsdiSimInfo *info);
    void (*load_noise)(void *inst, void *model, double freq, double *noise_dens,
        double *ln_noise_dens);
    void (*load_residual_resist)(void *inst, void *model, double *dst);
    void (*load_residual_react)(void *inst, void *model, double *dst);
    void (*load_limit_rhs_resist)(void *inst, void *model, double *dst);
    void (*load_limit_rhs_react)(void *inst, void *model, double *dst);
    void (*load_spice_rhs_dc)(void *inst, void *model, double *dst, const double *prev_solve);
    void (*load_spice_rhs_tran)(void *inst, void *model, double *dst, const double *prev_solve,
        double alpha);
    void (*load_jacobian_resist)(void *inst, void *model);
    void (*load_jacobian_react)(void *inst, void *model, double alpha);
    void (*load_jacobian_tran)(void *inst, void *model, double alpha);
}} OsdiDescriptor;

/* Fills `res` with `count` errors, in an array the simulator frees (§5.7.3).
   An array that cannot be had is fatal (§6.6.2). */
static void compactc_report(OsdiInitInfo *res, const OsdiInitError *errors, uint32_t count) {{
    res->flags = 0u;
    res->num_errors = count;
    res->errors = 0;
    if (count == 0u) {{
        return;
    }}
    res->errors = calloc(count, sizeof(OsdiInitError));
    if (res->errors == 0) {{
        res->flags = OSDI_EVAL_FATAL;
        res->num_errors = 0u;
        return;
    }}
    memcpy(res->errors, errors, (size_t)count * sizeof(OsdiInitError));
}}

/* A model uses only a subset of these internal inline helpers. */
#if defined(__GNUC__) || defined(__clang__)
#define COMPACTC_INLINE static inline __attribute__((__unused__))
#else
#define COMPACTC_INLINE static inline
#endif

/* The functions of eval's values in a large model stay apart: a C compiler
   that inlined them into one another would make one function of the whole
   model again. */
#if defined(__GNUC__) || defined(__clang__)
#define COMPACTC_NOINLINE __attribute__((__noinline__))
#else
#define COMPACTC_NOINLINE
#endif

/* limexp: the exponential up to the logarithm of the largest finite real,
   and beyond it a line of the slope the exponential has there, so that it
   stays finite where exp overflows (Accellera Verilog-AMS LRM, 4.5.13). */
COMPACTC_INLINE double compactc_limexp(double x) {{
    const double limit = {limit};
    return (x < limit) ? exp(x) : (x - limit + 1.0) * {slope};
}}

/* The power a noise table gives at a frequency (Accellera Verilog-AMS LRM,
   4.6.4.3, 4.6.4.4): `table` holds `pairs` of a frequency in hertz and the
   power there, sorted by frequency. Below the lowest frequency the power is
   the one there, and above the highest the one there; at a point of the
   table it is the one written. Between two neighbours (f1, p1) and (f2, p2)
   it is interpolated linearly in the frequency, p1 + (p2 - p1) (freq - f1)
   / (f2 - f1), or, for noise_table_log, linearly in the base-10 logarithm
   of both, 10^(log p1 + (log p2 - log p1) (log freq - log f1) / (log f2 -
   log f1)), which `logarithmic` asks for. */
COMPACTC_INLINE double compactc_noise_table(const double *table, uint32_t pairs, double freq, int logarithmic) {{
    uint32_t below = 0u;
    while (below + 1u < pairs && freq > table[2u * below + 2u]) {{
        below++;
    }}
    const double f1 = table[2u * below];
    const double p1 = table[2u * below + 1u];
    if (below + 1u == pairs || freq <= f1) {{
        return p1;
    }}
    const double f2 = table[2u * below + 2u];
    const double p2 = table[2u * below + 3u];
    if (freq >= f2) {{
        return p2;
    }}
    if (logarithmic) {{
        const double lg = log10(freq);
        const double l1 = log10(f1);
        const double l2 = log10(f2);
        const double q1 = log10(p1);
        const double q2 = log10(p2);
        return pow(10.0, q1 + (q2 - q1) * (lg - l1) / (l2 - l1));
    }}
    return p1 + (p2 - p1) * (freq - f1) / (f2 - f1);
}}

/* A real of the language converted to an integer of 32 bits, which saturates
   where the value has no such integer (Accellera Verilog-AMS LRM, 3.2). */
COMPACTC_INLINE int32_t compactc_to_int(double value) {{
    if (!(value > -2147483648.5)) {{
        return INT32_MIN;
    }}
    if (!(value < 2147483647.5)) {{
        return INT32_MAX;
    }}
    return (int32_t)round(value);
}}

/* The integers of the language are 32 bits wide and two's complement
    (Accellera Verilog-AMS LRM, 3.2): a result that does not fit wraps. The
    helpers below reach that through unsigned arithmetic alone, which C
    defines, and never through a signed overflow, a conversion C leaves to
    the implementation, or a shift of a negative value. */

/* The integer whose bits are `bits`. */
COMPACTC_INLINE int32_t compactc_bits(uint32_t bits) {{
    return bits < 0x80000000u ? (int32_t)bits : (int32_t)(bits - 0x80000000u) - 0x7fffffff - 1;
}}

/* A real that stands for an integer of the language, as 32 bits: truncated
    toward zero, zero where it is not a number, and saturating where no
    integer of 32 bits holds it. */
COMPACTC_INLINE int32_t compactc_int(double value) {{
    if (value != value) {{
        return 0;
    }}
    if (!(value > -2147483649.0)) {{
        return INT32_MIN;
    }}
    if (!(value < 2147483648.0)) {{
        return INT32_MAX;
    }}
    return (int32_t)value;
}}

/* The integer operators, over the reals that stand for their operands: the
    sum, the difference, the product, the negation and the bit-wise
    complement, which wrap (4.2). */
COMPACTC_INLINE double compactc_neg(double a) {{
    return (double)compactc_bits(0u - (uint32_t)compactc_int(a));
}}

COMPACTC_INLINE double compactc_not(double a) {{
    return (double)compactc_bits(~(uint32_t)compactc_int(a));
}}

COMPACTC_INLINE double compactc_add(double a, double b) {{
    return (double)compactc_bits((uint32_t)compactc_int(a) + (uint32_t)compactc_int(b));
}}

COMPACTC_INLINE double compactc_sub(double a, double b) {{
    return (double)compactc_bits((uint32_t)compactc_int(a) - (uint32_t)compactc_int(b));
}}

COMPACTC_INLINE double compactc_mul(double a, double b) {{
    return (double)compactc_bits((uint32_t)compactc_int(a) * (uint32_t)compactc_int(b));
}}

/* The integer quotient truncates toward zero (4.2.4). The one quotient that
    does not fit, -2147483648 / -1, wraps; a quotient by zero, which the
    language gives no result for, is zero. */
COMPACTC_INLINE double compactc_div(double a, double b) {{
    int32_t x = compactc_int(a);
    int32_t y = compactc_int(b);
    if (y == 0) {{
        return 0.0;
    }}
    if (y == -1) {{
        return (double)compactc_bits(0u - (uint32_t)x);
    }}
    return (double)(x / y);
}}

/* The integer remainder, of the sign of the dividend, with the quotient
    truncated toward zero (4.2.4); the remainder of -2147483648 by -1 is
    zero. A remainder by zero is an error (4.2.4): the value is `nan`,
    which the block that holds the node reports where the evaluation of the
    DAG reaches it. */
COMPACTC_INLINE double compactc_rem(double a, double b) {{
    int32_t x = compactc_int(a);
    int32_t y = compactc_int(b);
    if (y == 0) {{
        return NAN;
    }}
    if (y == -1) {{
        return 0.0;
    }}
    return (double)(x % y);
}}

/* The integer power a ** b, with b not negative, by squaring: the product
    wraps as compactc_mul does. A negative exponent has no integer value, an
    error as a remainder by zero is: the value is `nan`. */
COMPACTC_INLINE double compactc_pow(double a, double b) {{
    uint32_t base = (uint32_t)compactc_int(a);
    int32_t exponent = compactc_int(b);
    uint32_t result = 1u;
    if (exponent < 0) {{
        return NAN;
    }}
    while (exponent != 0) {{
        if ((exponent & 1) != 0) {{
            result *= base;
        }}
        base *= base;
        exponent >>= 1;
    }}
    return (double)compactc_bits(result);
}}

/* The logical shifts (4.2.11): the count is unsigned, and a count at or
    above the width shifts every bit out. */
COMPACTC_INLINE double compactc_shl(double a, double b) {{
    uint32_t count = (uint32_t)compactc_int(b);
    return count >= 32u ? 0.0 : (double)compactc_bits((uint32_t)compactc_int(a) << count);
}}

COMPACTC_INLINE double compactc_shr(double a, double b) {{
    uint32_t count = (uint32_t)compactc_int(b);
    return count >= 32u ? 0.0 : (double)compactc_bits((uint32_t)compactc_int(a) >> count);
}}

COMPACTC_INLINE double compactc_and(double a, double b) {{
    return (double)compactc_bits((uint32_t)compactc_int(a) & (uint32_t)compactc_int(b));
}}

COMPACTC_INLINE double compactc_or(double a, double b) {{
    return (double)compactc_bits((uint32_t)compactc_int(a) | (uint32_t)compactc_int(b));
}}

COMPACTC_INLINE double compactc_xor(double a, double b) {{
    return (double)compactc_bits((uint32_t)compactc_int(a) ^ (uint32_t)compactc_int(b));
}}

COMPACTC_INLINE double compactc_xnor(double a, double b) {{
    return (double)compactc_bits(~((uint32_t)compactc_int(a) ^ (uint32_t)compactc_int(b)));
}}

/* The case equality over integers, which have no unknown value to tell
    from a known one: the exact equality (Accellera Verilog-AMS LRM, 4.2.9). */
COMPACTC_INLINE double compactc_eq(double a, double b) {{
    return (double)(compactc_int(a) == compactc_int(b));
}}

COMPACTC_INLINE double compactc_ne(double a, double b) {{
    return (double)(compactc_int(a) != compactc_int(b));
}}

/* §4.1.1: the simulator installs its message handler here. */
void (*osdi_log)(void *handle, char *msg, unsigned int lvl) = 0;

/* A message for the slot of §4.1.1. `msg` is allocated for the simulator
    to free; where it could not be formatted, the constant `fallback` goes
    instead with FMT_ERR set (§6.7.8), and the simulator frees nothing. A
    simulator that installed no handler leaves the freeing here. */
COMPACTC_INLINE void compactc_log(void *handle, char *msg, unsigned int lvl, const char *fallback) {{
    if (osdi_log == 0) {{
        free(msg);
        return;
    }}
    if (msg == 0) {{
        osdi_log(handle, (char *)fallback, lvl | OSDI_LOG_FMT_ERR);
        return;
    }}
    osdi_log(handle, msg, lvl);
}}

/* The message of a task starts as a copy of its first text; null when the
    copy cannot be had (§4.1.1). */
COMPACTC_INLINE char *compactc_text(const char *text) {{
    const size_t len = strlen(text);
    char *msg = malloc(len + 1u);
    if (msg != 0) {{
        memcpy(msg, text, len + 1u);
    }}
    return msg;
}}

/* `text` appended to `msg`, which gives way to the result: null when either
    cannot be had. */
COMPACTC_INLINE char *compactc_more(char *msg, const char *text) {{
    const size_t len = (msg == 0) ? 0u : strlen(msg);
    const size_t add = strlen(text);
    char *grown;
    if (msg == 0) {{
        return 0;
    }}
    grown = realloc(msg, len + add + 1u);
    if (grown == 0) {{
        free(msg);
        return 0;
    }}
    memcpy(grown + len, text, add + 1u);
    return grown;
}}

/* `value` as the format of C `spec` prints it, appended to `msg` (Accellera
    Verilog-AMS LRM, 9.4.3). A piece longer than any buffer is still whole. */
COMPACTC_INLINE char *compactc_format(char *msg, const char *spec, ...) {{
    va_list args;
    va_start(args, spec);
    const int len = vsnprintf(0, 0u, spec, args);
    va_end(args);
    if (len < 0) {{
        free(msg);
        return 0;
    }}
    char *text = malloc((size_t)len + 1u);
    if (text == 0) {{
        free(msg);
        return 0;
    }}
    va_start(args, spec);
    vsnprintf(text, (size_t)len + 1u, spec, args);
    va_end(args);
    msg = compactc_more(msg, text);
    free(text);
    return msg;
}}

/* A table entry can hold any double, including NAN (§5.11). */
COMPACTC_INLINE const double *compactc_find_param(const OsdiSimParas *params, const char *name) {{
    if (params != 0 && params->names != 0 && params->vals != 0) {{
        for (size_t i = 0u; params->names[i] != 0; i++) {{
            if (strcmp(params->names[i], name) == 0) {{
                return &params->vals[i];
            }}
        }}
    }}
    return 0;
}}

/* A parameter default records in `missing` a name the simulator does not
   supply, as one more than its index: 0 is none. The first is kept. */
COMPACTC_INLINE void compactc_note_missing(int name, int *missing) {{
    if (*missing == 0) {{
        *missing = name;
    }}
}}

COMPACTC_INLINE double compactc_default_sim_param(const OsdiSimParas *params, const char *name, int index, int *missing) {{
    const double *entry = compactc_find_param(params, name);
    if (entry) {{
        return *entry;
    }}
    compactc_note_missing(index, missing);
    return NAN;
}}

COMPACTC_INLINE double compactc_sim_param(const OsdiSimParas *params, const char *name) {{
    const double *entry = compactc_find_param(params, name);
    return entry ? *entry : NAN;
}}

"#,
        limit = literal(f64::MAX.ln()),
        slope = literal(f64::MAX.ln().exp()),
    )
}

/// What a block of the DAG read while it was written.
#[derive(Debug, Default)]
struct Used {
    /// A task argument reads the fatal latch as it stood at entry to eval.
    before_fatal: bool,
    /// The local voltages and branch currents the block reads.
    nodes: BTreeSet<usize>,
    /// Simulation parameters whose runtime read conditions this block records.
    required_sim_params: BTreeSet<usize>,
    /// Whether the block reads the data of the model.
    model: bool,
}

/// The OSDI callback containing a block of the DAG.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Callback {
    Setup(Scope),
    Eval,
}

impl Callback {
    fn scope(self) -> Scope {
        match self {
            Self::Setup(scope) => scope,
            Self::Eval => Scope::Instance,
        }
    }

    fn sim_params(self) -> &'static str {
        match self {
            Self::Setup(_) => "sim_params",
            Self::Eval => "&c->info->paras",
        }
    }
}

/// Maximum number of scheduled values and guard comparisons combined in one
/// value helper. Each arm costs one comparison when its guard is written.
const CHUNK: usize = 256;

/// The most values a module has whose functions the C compiler may inline
/// into one another. Above it, inlining could join them into one function
/// too large to optimize in reasonable time.
const INLINE_LIMIT: usize = 1024;

/// A guarded statement such as `$bound_step` takes several lines of C.
const STATEMENTS_PER_CHUNK: usize = 32;

/// Where `eval` keeps the value of a node of the DAG.
#[derive(Clone, Copy)]
struct Slot {
    /// Its place in the arrays `value` and `computed` of `eval`.
    index: usize,
    /// Whether every evaluation has computed it once the values are, so
    /// that any reader after them takes it from the array.
    eager: bool,
    /// Whether a reader calls the function that computes it on demand.
    lazy: bool,
    /// Whether that function can be called before the values are all
    /// computed, so that it can take none of them from the array unasked.
    early: bool,
}

/// The values of `eval`: every node it can read has one, whichever block of
/// the evaluation reads it. A constant and an input are written where they
/// are read and have none, except a simulation parameter that must be there,
/// whose read is recorded as it is computed.
struct Layout {
    /// The prefix of the C names of the module.
    prefix: String,
    /// The slots, in the order of the DAG.
    slots: BTreeMap<NodeId, Slot>,
    /// What `eval` computes in order.
    order: Order,
}

/// What `eval` computes in order, ahead of every reader of an output: the
/// values the residuals, the Jacobian and the checks of the analog block
/// read, each with when it is read.
///
/// A value can be read under alternative conditions, one of which reads the
/// value in turn, as in two branches that share a term while one of their
/// conditions depends on the other's result. It then has an entry for the
/// alternatives whose conditions are there, and a later one for each of the
/// others, so that no condition is computed ahead of its place for it.
struct Order {
    /// The entries, in the order they are computed: a value and when this
    /// entry computes it.
    entries: Vec<(NodeId, dag::Guard)>,
    /// For each node of the DAG, the places of its entries, ascending.
    places: Vec<Vec<usize>>,
}

impl Order {
    /// Whether the entries before place `before` have computed `node` for
    /// every evaluation that `guard` describes: all of its entries are among
    /// them, or each conjunction of `guard` implies one of those that are.
    fn has(&self, node: NodeId, before: usize, guard: &[Vec<Arm>]) -> bool {
        let places = &self.places[node.0];
        match places.last() {
            None => false,
            Some(&last) if last < before => true,
            Some(_) => {
                !guard.is_empty() && guard.iter().all(|term| self.covers(node, before, term))
            }
        }
    }

    /// Whether an entry before place `before` computes `node` wherever the
    /// arms of `term` were chosen.
    fn covers(&self, node: NodeId, before: usize, term: &[Arm]) -> bool {
        self.places[node.0]
            .iter()
            .take_while(|&&place| place < before)
            .flat_map(|&place| &self.entries[place].1)
            .any(|held| held.iter().all(|arm| term.contains(arm)))
    }

    fn push(&mut self, node: NodeId, guard: dag::Guard) {
        self.places[node.0].push(self.entries.len());
        self.entries.push((node, guard));
    }
}

impl Layout {
    /// Keep short sequences in place. For longer ones, call helpers in
    /// source order under the same guard, accumulating their status flags.
    fn statements<T>(
        &self,
        name: &str,
        items: &[T],
        functions: &mut String,
        calls: &mut String,
        mut emit: impl FnMut(&[T], &mut String) -> Result<(), Diagnostic>,
    ) -> Result<(), Diagnostic> {
        if items.len() <= STATEMENTS_PER_CHUNK {
            return emit(items, calls);
        }
        let p = &self.prefix;
        for (index, chunk) in items.chunks(STATEMENTS_PER_CHUNK).enumerate() {
            let _ = writeln!(
                functions,
                "\nstatic COMPACTC_NOINLINE uint32_t {p}{name}_{index}({p}Eval *c) {{"
            );
            let _ = writeln!(functions, "    uint32_t flags = 0u;");
            let _ = writeln!(functions, "    (void)c;");
            emit(chunk, functions)?;
            let _ = writeln!(functions, "    return flags;\n}}");
            let _ = writeln!(calls, "    flags |= {p}{name}_{index}(c);");
        }
        Ok(())
    }
}

/// Writes C for nodes of the DAG: for the setup routines the statements that
/// compute what a set of roots reaches, and for `eval` the functions that
/// compute its values.
struct Block<'a> {
    /// The module.
    model: &'a Model<'a>,
    /// The callback supplies the parameter table and determines the scope.
    callback: Callback,
    /// The values of `eval`; `None` in the setup routines.
    layout: Option<&'a Layout>,
    /// The places of [`Order::entries`] whose values are there to take from
    /// the array, those before this one: the place being written while those
    /// values are, `usize::MAX` once all are, when only what every
    /// evaluation reads is known to be among them, and zero where none is.
    before: usize,
    /// When the statement being written in order runs; empty elsewhere.
    guard: dag::Guard,
    /// The prefix of the C names of the nodes.
    prefix: &'a str,
    /// The indentation of every line.
    indent: String,
    /// What the block read.
    used: Used,
    /// Whether the block reads a parameter default or its range, and records
    /// in the C variable `missing` what the simulator does not supply.
    notes_missing: bool,
}

impl<'a> Block<'a> {
    /// Schedule the outputs and the guarded checks together so shared operands
    /// are computed once. A check holding NaN runs the caller's failure action.
    fn write(
        mut self,
        roots: &[NodeId],
        checks: &[NodeId],
        on_failure: &str,
    ) -> Result<(String, Used), Diagnostic> {
        if roots.is_empty() && checks.is_empty() {
            return Ok((String::new(), self.used));
        }
        let lowered = self.model.lowered();
        let roots = [roots, checks].concat();
        let schedule = dag::schedule(lowered, &roots);
        let mut out = String::new();
        // The arms of the `if` still open, which consecutive values share.
        let mut open: Vec<Arm> = Vec::new();
        let mut run: Vec<NodeId> = Vec::new();
        for group in &schedule.groups {
            if !group.cyclic {
                if let Item::Value(node) = group.items[0] {
                    // A constant or an input is written where it is read,
                    // unless a root.
                    if self.inline(node) && !roots.contains(&node) {
                        continue;
                    }
                    if schedule.is_exact(node) {
                        if schedule.arms(node) != open {
                            self.write_run(&open, &run, &mut out)?;
                            open = schedule.arms(node).to_vec();
                            run.clear();
                        }
                        run.push(node);
                        continue;
                    }
                }
            }
            self.write_run(&open, &run, &mut out)?;
            open.clear();
            run.clear();
            if group.cyclic {
                self.write_cycle(&schedule, &group.items, &mut out)?;
                continue;
            }
            match group.items[0] {
                Item::Demand(node) => {
                    let demand = self.readers_demand(&schedule, node, &BTreeSet::new())?;
                    let _ = writeln!(
                        out,
                        "{}const bool read_{} = {demand};",
                        self.indent,
                        self.name(node)
                    );
                }
                Item::Value(node) => {
                    let name = self.name(node);
                    let expression = self.expression(node)?;
                    let indent = &self.indent;
                    let _ = writeln!(out, "{indent}double {name} = 0.0;");
                    let _ = writeln!(out, "{indent}if (read_{name}) {{");
                    let _ = writeln!(out, "{indent}    {name} = {expression};");
                    let _ = writeln!(out, "{indent}}}");
                }
            }
        }
        self.write_run(&open, &run, &mut out)?;
        for &check in checks {
            let log = if lowered.checks().table_errors.contains(&check) {
                " compactc_table_error(handle);"
            } else {
                ""
            };
            let _ = writeln!(
                out,
                "{}if (isnan({})) {{ {on_failure};{log} }}",
                self.indent,
                self.name(check)
            );
        }
        Ok((out, self.used))
    }

    /// Write values computed under the same arms.
    fn write_run(
        &mut self,
        arms: &[Arm],
        nodes: &[NodeId],
        out: &mut String,
    ) -> Result<(), Diagnostic> {
        if nodes.is_empty() {
            return Ok(());
        }
        if arms.is_empty() {
            for &node in nodes {
                let expression = self.expression(node)?;
                let _ = writeln!(
                    out,
                    "{}double {} = {expression};",
                    self.indent,
                    self.name(node)
                );
            }
            return Ok(());
        }
        // The arm may not be chosen, so the variable starts at zero: it is
        // read only under the arm that computes it.
        for &node in nodes {
            let _ = writeln!(out, "{}double {} = 0.0;", self.indent, self.name(node));
        }
        let condition = self.condition(arms)?;
        let _ = writeln!(out, "{}if ({condition}) {{", self.indent);
        for &node in nodes {
            let expression = self.expression(node)?;
            let _ = writeln!(
                out,
                "    {}{} = {expression};",
                self.indent,
                self.name(node)
            );
        }
        let _ = writeln!(out, "{}}}", self.indent);
        Ok(())
    }

    /// Write items that read one another: repeat them, each once what it
    /// reads under the arms chosen is there, until none is left to do.
    fn write_cycle(
        &mut self,
        schedule: &Schedule,
        items: &[Item],
        out: &mut String,
    ) -> Result<(), Diagnostic> {
        let indent = self.indent.clone();
        let pending: BTreeSet<NodeId> = items
            .iter()
            .filter_map(|item| match *item {
                Item::Value(node) => Some(node),
                Item::Demand(_) => None,
            })
            .collect();
        for item in items {
            let _ = match *item {
                Item::Demand(node) => {
                    writeln!(out, "{indent}bool read_{} = false;", self.name(node))
                }
                Item::Value(node) => {
                    let name = self.name(node);
                    writeln!(
                        out,
                        "{indent}double {name} = 0.0;\n{indent}bool have_{name} = false;"
                    )
                }
            };
        }
        let _ = writeln!(out, "{indent}for (bool progress = true; progress;) {{");
        let _ = writeln!(out, "{indent}    progress = false;");
        for item in items {
            let (done, ready, assign) = match *item {
                Item::Demand(node) => {
                    let done = format!("read_{}", self.name(node));
                    let ready = self.readers_demand(schedule, node, &pending)?;
                    (done, format!("({ready})"), None)
                }
                Item::Value(node) => {
                    let name = self.name(node);
                    let mut ready = vec![self.demand(schedule, node, &pending)?];
                    ready.extend(self.operands_ready(node, &pending)?);
                    let assign = format!("{name} = {};", self.expression(node)?);
                    (format!("have_{name}"), ready.join(" && "), Some(assign))
                }
            };
            let _ = writeln!(out, "{indent}    if (!{done} && {ready}) {{");
            if let Some(assign) = assign {
                let _ = writeln!(out, "{indent}        {assign}");
            }
            let _ = writeln!(out, "{indent}        {done} = true;");
            let _ = writeln!(out, "{indent}        progress = true;");
            let _ = writeln!(out, "{indent}    }}");
        }
        let _ = writeln!(out, "{indent}}}");
        Ok(())
    }

    /// The conditions under which the operands `node` reads are computed,
    /// for those in `pending`. A selection waits only for the one it chooses.
    fn operands_ready(
        &mut self,
        node: NodeId,
        pending: &BTreeSet<NodeId>,
    ) -> Result<Vec<String>, Diagnostic> {
        let have = |operand: NodeId| {
            if pending.contains(&operand) {
                format!("have_{}{}", self.prefix, operand.0)
            } else {
                "true".to_owned()
            }
        };
        Ok(match self.model.lowered()[node].kind {
            NodeKind::Select {
                condition,
                then,
                otherwise,
            } => {
                let (computed, then, otherwise) = (have(condition), have(then), have(otherwise));
                let value = self.value(condition)?;
                vec![
                    computed,
                    format!("(({value} != 0.0) ? {then} : {otherwise})"),
                ]
            }
            ref kind => dag::operands(kind).into_iter().map(have).collect(),
        })
    }

    /// Whether any reader selects `node`.
    fn demand(
        &mut self,
        schedule: &Schedule,
        node: NodeId,
        pending: &BTreeSet<NodeId>,
    ) -> Result<String, Diagnostic> {
        if !schedule.is_exact(node) {
            return Ok(format!("read_{}", self.name(node)));
        }
        let arms = schedule.arms(node);
        if arms.is_empty() {
            return Ok("true".to_owned());
        }
        let mut parts = Vec::new();
        for &arm in arms {
            if pending.contains(&arm.condition) {
                parts.push(format!("have_{}", self.name(arm.condition)));
            }
            parts.push(self.condition(&[arm])?);
        }
        Ok(format!("({})", parts.join(" && ")))
    }

    /// The demand of a node that is not exact, from those of its readers.
    fn readers_demand(
        &mut self,
        schedule: &Schedule,
        node: NodeId,
        pending: &BTreeSet<NodeId>,
    ) -> Result<String, Diagnostic> {
        let mut guards = Vec::new();
        for &(user, arm) in schedule.readers(node) {
            let mut guard = vec![self.demand(schedule, user, pending)?];
            if let Some(arm) = arm {
                if pending.contains(&arm.condition) {
                    guard.push(format!("have_{}", self.name(arm.condition)));
                }
                guard.push(self.condition(&[arm])?);
            }
            guards.push(match guard.as_slice() {
                [only] => only.clone(),
                _ => format!("({})", guard.join(" && ")),
            });
        }
        Ok(guards.join(" || "))
    }

    /// The C name of the value of `node`.
    fn name(&self, node: NodeId) -> String {
        format!("{}{}", self.prefix, node.0)
    }

    /// Whether `node` is written where it is read rather than in a variable.
    fn inline(&self, node: NodeId) -> bool {
        dag::inline(&self.model.lowered()[node].kind)
    }

    /// The value of `node` as written where it is read: the node itself for
    /// a constant or an input, and its variable otherwise. In `eval`, the
    /// element of `value` that holds a value every evaluation
    /// has computed, and the call that computes any other. A simulation
    /// parameter is read by that call, which records the read.
    fn value(&mut self, node: NodeId) -> Result<String, Diagnostic> {
        match self.layout {
            Some(layout) => match layout.slots.get(&node) {
                Some(slot)
                    if !self.inline(node)
                        && layout.order.has(node, self.before, &self.guard)
                        && (self.before < usize::MAX || slot.eager) =>
                {
                    Ok(format!("c->value[{}]", slot.index))
                }
                Some(_) => Ok(format!("{}v{}(c)", layout.prefix, node.0)),
                None => self.expression(node),
            },
            None if self.inline(node) => self.expression(node),
            None => Ok(self.name(node)),
        }
    }

    /// Where the callback finds the data of the model, of the instance and
    /// of the simulator: `eval` through the context its functions are given.
    fn context(&self) -> &'static str {
        match self.callback {
            Callback::Setup(_) => "",
            Callback::Eval => "c->",
        }
    }

    /// The simulation parameter whose read `node` records, when it is one
    /// that must be there.
    fn required_sim_param(&self, node: NodeId) -> Option<usize> {
        match self.model.lowered()[node].kind {
            NodeKind::Input(Input::SimParam(id)) if self.model.source.sim_params[id.0].required => {
                Some(id.0)
            }
            _ => None,
        }
    }

    /// Writes the functions of `eval`. What every evaluation reads is
    /// computed in the order of its schedule, in functions of at most
    /// [`CHUNK`] values and guard comparisons combined. A value another
    /// reader may ask for has a function of its own, which computes it the
    /// first time. Returns the calls of the scheduled functions in order.
    fn functions(&mut self, out: &mut String) -> Result<String, Diagnostic> {
        let Some(layout) = self.layout else {
            return Ok(String::new());
        };
        let p = &layout.prefix;
        let linkage = if layout.slots.len() > INLINE_LIMIT {
            "static COMPACTC_NOINLINE"
        } else {
            "static inline"
        };
        // A function reads only nodes before its own, so each is defined
        // before its callers.
        for (&node, slot) in layout.slots.iter().filter(|(_, slot)| slot.lazy) {
            let index = slot.index;
            self.before = if slot.early { 0 } else { usize::MAX };
            let expression = self.expression(node)?;
            let _ = writeln!(out);
            let _ = writeln!(out, "{linkage} double {p}v{}({p}Eval *c) {{", node.0);
            let _ = writeln!(out, "    if (!c->computed[{index}]) {{");
            let _ = writeln!(out, "        c->value[{index}] = {expression};");
            let _ = writeln!(out, "        c->computed[{index}] = true;");
            if let Some(id) = self.required_sim_param(node) {
                self.used.required_sim_params.insert(id);
                let _ = writeln!(out, "        c->need_sim_{id} = true;");
            }
            let _ = writeln!(out, "    }}");
            let _ = writeln!(out, "    return c->value[{index}];");
            let _ = writeln!(out, "}}");
        }
        // Consecutive values read at the same times share an `if`.
        let mut first = 0;
        let mut work = 0;
        let mut body = String::new();
        let mut calls = String::new();
        let mut chunk = 0;
        let mut flush = |body: &mut String| {
            if !body.is_empty() {
                let _ = writeln!(out, "\n{linkage} void {p}values_{chunk}({p}Eval *c) {{");
                out.push_str(body);
                let _ = writeln!(out, "}}");
                let _ = writeln!(calls, "    {p}values_{chunk}(c);");
                body.clear();
                chunk += 1;
            }
        };
        for run in layout.order.entries.chunk_by(|(_, a), (_, b)| a == b) {
            let comparisons = run[0].1.iter().map(Vec::len).sum::<usize>();
            // A guard that leaves no room for its value was already omitted
            // from the schedule, so even a single guarded value fits.
            for part in run.chunks(CHUNK - comparisons) {
                let cost = part.len() + comparisons;
                if work + cost > CHUNK {
                    flush(&mut body);
                    work = 0;
                }
                self.write_in_order(layout, first, part, &mut body)?;
                first += part.len();
                work += cost;
            }
        }
        flush(&mut body);
        self.before = 0;
        self.guard.clear();
        Ok(calls)
    }

    /// Writes entries of [`Order::entries`] with the same guard, the first of
    /// which is at place `first`.
    fn write_in_order(
        &mut self,
        layout: &Layout,
        first: usize,
        run: &[(NodeId, dag::Guard)],
        out: &mut String,
    ) -> Result<(), Diagnostic> {
        let guard = match run.first() {
            Some((_, guard)) => guard.as_slice(),
            None => return Ok(()),
        };
        // A constant or an input is read where it stands.
        if run.iter().all(|(node, _)| !layout.slots.contains_key(node)) {
            return Ok(());
        }
        let guarded = !guard.iter().any(Vec::is_empty);
        let mut indent = "    ";
        if guarded {
            self.before = first;
            self.guard.clear();
            // Parentheses only where they group: compilers warn of a
            // comparison in two pairs of them.
            let alone = guard.len() == 1;
            let mut terms = Vec::with_capacity(guard.len());
            for term in guard {
                let mut arms = Vec::with_capacity(term.len());
                for (at, arm) in term.iter().enumerate() {
                    let relation = if arm.then { "!=" } else { "==" };
                    let value = self.tested(layout, first, &term[..at], arm.condition)?;
                    let comparison = format!("{value} {relation} 0.0");
                    arms.push(if term.len() == 1 {
                        comparison
                    } else {
                        format!("({comparison})")
                    });
                }
                let conjunction = arms.join(" && ");
                terms.push(if alone || term.len() == 1 {
                    conjunction
                } else {
                    format!("({conjunction})")
                });
            }
            let condition = terms.join(" || ");
            let _ = writeln!(out, "    if ({condition}) {{");
            indent = "        ";
        }
        self.guard = guard.to_vec();
        for (place, &(node, _)) in (first..).zip(run) {
            let Some(&slot) = layout.slots.get(&node) else {
                continue;
            };
            self.before = place;
            let expression = self.expression(node)?;
            let _ = writeln!(out, "{indent}c->value[{}] = {expression};", slot.index);
            if slot.lazy {
                let _ = writeln!(out, "{indent}c->computed[{}] = true;", slot.index);
            }
            if let Some(id) = self.required_sim_param(node) {
                self.used.required_sim_params.insert(id);
                let _ = writeln!(out, "{indent}c->need_sim_{id} = true;");
            }
        }
        if guarded {
            let _ = writeln!(out, "    }}");
        }
        Ok(())
    }

    /// A condition as a guard of [`Order::entries`] tests it, after the arms
    /// `tested`, in statements from place `first` on. It is taken from the
    /// array where those arms show that it has been computed, and otherwise
    /// only `eval` can tell.
    fn tested(
        &mut self,
        layout: &Layout,
        first: usize,
        tested: &[Arm],
        node: NodeId,
    ) -> Result<String, Diagnostic> {
        let there = layout.order.covers(node, first, tested);
        match layout.slots.get(&node) {
            // `value` cannot be asked: it knows the guard of the statement,
            // not these arms, and would call a function that is not written
            // for a condition with a later entry.
            Some(slot) if !self.inline(node) => Ok(if there {
                format!("c->value[{}]", slot.index)
            } else {
                format!(
                    "(c->computed[{0}] ? c->value[{0}] : {1}v{2}(c))",
                    slot.index, layout.prefix, node.0
                )
            }),
            _ => self.value(node),
        }
    }

    /// Sets the fatal flag where one of `checks` holds no value.
    fn write_checks(
        &mut self,
        checks: &[NodeId],
        indent: &str,
        out: &mut String,
    ) -> Result<(), Diagnostic> {
        for &check in checks {
            let value = self.value(check)?;
            let report = if self.model.lowered().checks().table_errors.contains(&check) {
                " c->table_error = true;"
            } else {
                ""
            };
            let _ = writeln!(
                out,
                "{indent}if (isnan({value})) {{ flags |= OSDI_EVAL_FATAL;{report} }}"
            );
        }
        Ok(())
    }

    /// The condition that every arm of `arms` was chosen: each condition is
    /// not zero for its `then`, and zero for its `otherwise`.
    fn condition(&mut self, arms: &[Arm]) -> Result<String, Diagnostic> {
        let parts = arms
            .iter()
            .map(|arm| {
                let condition = self.value(arm.condition)?;
                Ok(format!(
                    "({condition} {} 0.0)",
                    if arm.then { "!=" } else { "==" }
                ))
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(parts.join(" && "))
    }

    /// What parameter `id` misses of the simulator where this block reads
    /// it: nothing where it was given, else what its default misses.
    fn missing(&mut self, id: ParamId) -> String {
        self.used.model = true;
        let param = self.model.param(id);
        let (context, name) = (self.context(), &param.c_name);
        match (self.callback.scope(), param.scope) {
            (Scope::Instance, Scope::Instance) => {
                format!("({context}in->given_{name} ? 0 : {context}m->missing_{name})")
            }
            _ => format!("{context}m->missing_{name}"),
        }
    }

    /// The home of parameter `id` in this block: the data that holds it, and
    /// whether that is the model's.
    fn home(&mut self, id: ParamId) -> String {
        let data = match (self.callback.scope(), self.model.param(id).scope) {
            (Scope::Model, _) | (Scope::Instance, Scope::Model) => {
                self.used.model = true;
                "m"
            }
            (Scope::Instance, Scope::Instance) => "in",
        };
        format!("{}{data}", self.context())
    }

    /// The value of an input of the DAG, as C.
    fn input(&mut self, input: &Input, span: Span) -> Result<String, Diagnostic> {
        let c = self.context();
        match input {
            Input::TaskPhase(phase) => Ok(match phase {
                ad::TaskPhase::FirstRepeat => format!("{c}first_repeat"),
                ad::TaskPhase::Transient => {
                    format!("(({c}info->flags & OSDI_ANALYSIS_TRAN) != 0u)")
                }
                ad::TaskPhase::BeforeFatal => {
                    self.used.before_fatal = true;
                    format!("{c}before_fatal")
                }
            }),
            // Only the equations of `eval` read these two.
            Input::Integral(index) => {
                let index = self.model.unknown(Unknown::Integral(*index)).ok_or_else(|| {
                    Diagnostic::error(
                        Kind::Unsupported,
                        Some(span),
                        "the value of `idt` is read outside the device equations",
                    )
                })?;
                self.used.nodes.insert(index);
                Ok(format!("c->n[{index}]"))
            }
            // An operating point holds an integrator at its initial value
            // (4.5.4). A small-signal analysis does not, though ngspice 47
            // flags its evaluation as `ANALYSIS_DC` too. The operating point
            // of its transient analysis has `ANALYSIS_TRAN` alone, at time
            // zero (measured, 2026-12-29).
            Input::HoldsInitialCondition => Ok(format!(
                "(({c}info->flags & (OSDI_ANALYSIS_AC | OSDI_ANALYSIS_NOISE)) == 0u && (({c}info->flags & OSDI_ANALYSIS_TRAN) == 0u || {c}info->abstime == 0.0))"
            )),
            Input::SeedingHistory => Ok(format!("{c}seeding_history")),
            Input::InitialStepSize => Ok(format!("{c}initial_step_size")),
            Input::Probe { branch, side } => {
                if self.callback.scope() == Scope::Model {
                    return Err(Diagnostic::error(
                        Kind::Unsupported,
                        Some(span),
                        "a branch signal is read where the parameters are set up, which no constant expression does",
                    ));
                }
                if *side == Side::Flow {
                    let index = self.model.unknown(Unknown::Current(*branch)).ok_or_else(||
                        Diagnostic::error(Kind::Unsupported, Some(span), "a branch current is read outside the device equations")
                    )?;
                    self.used.nodes.insert(index);
                    return Ok(format!("c->n[{index}]"));
                }
                let branch = &self.model.source.branches[branch.0];
                let voltage = |this: &mut Self, terminal: &Terminal| match terminal {
                    Terminal::Ground => Ok("0.0".to_owned()),
                    Terminal::Node(node) => match this.model.unknown(*node) {
                        Some(index) => {
                            this.used.nodes.insert(index);
                            Ok(format!("c->n[{index}]"))
                        }
                        None => Err(Diagnostic::error(
                            Kind::Unsupported,
                            Some(span),
                            "a branch runs to a terminal that is no unknown of the device",
                        )),
                    },
                };
                let (from, to) = (voltage(self, &branch.from)?, voltage(self, &branch.to)?);
                Ok(match (&branch.from, &branch.to) {
                    (Terminal::Ground, _) => format!("(-{to})"),
                    (_, Terminal::Ground) => from,
                    _ => format!("({from} - {to})"),
                })
            }
            Input::Param(id) => {
                let home = self.home(*id);
                let name = &self.model.param(*id).c_name;
                let value = match self.model.param(*id).ty {
                    Type::Integer => format!("(double)({home}->p_{name})"),
                    Type::Real => format!("{home}->p_{name}"),
                };
                Ok(if self.notes_missing && self.model.param(*id).simulator {
                    let missing = self.missing(*id);
                    format!("(compactc_note_missing({missing}, &missing), {value})")
                } else {
                    value
                })
            }
            Input::Given(id) => {
                let home = self.home(*id);
                let name = &self.model.param(*id).c_name;
                Ok(format!("(double)({home}->given_{name})"))
            }
            Input::Connected(port) => match self.callback.scope() {
                Scope::Instance => {
                    let node = &self.model.source.nodes[port.0];
                    Ok(format!(
                        "(double)({c}in->connected_{})",
                        c_name(&node.name.name, node.name.span)
                    ))
                }
                Scope::Model => Err(Diagnostic::error(
                    Kind::Unsupported,
                    Some(span),
                    "$port_connected is read where the parameters of a model are set up: it tells of the terminals of an instance, which no constant expression of a model names",
                )),
            },
            Input::Setup(var) => match self.callback.scope() {
                Scope::Instance => Ok(format!("{c}in->s_{}", self.model.setup_name(*var))),
                Scope::Model => Err(Diagnostic::error(
                    Kind::Unsupported,
                    Some(span),
                    "a value the `analog initial` blocks give is read where the model is set up, which no constant expression does",
                )),
            },
            // The local is declared only where `setup_instance` runs the loop.
            Input::LoopStart { id, var } => match self.callback {
                Callback::Setup(Scope::Instance) => Ok(format!("lv{id}_{}", var.0)),
                Callback::Setup(Scope::Model) | Callback::Eval => Err(Diagnostic::error(
                    Kind::Unsupported,
                    Some(span),
                    "a value inside a loop that runs at setup is read outside that loop",
                )),
            },
            Input::LoopValue { id, var } => match self.callback.scope() {
                Scope::Instance => Ok(format!("{c}in->loop_{id}_{}", var.0)),
                Scope::Model => Err(Diagnostic::error(
                    Kind::Unsupported,
                    Some(span),
                    "the value a loop computes is read where the model is set up, which no constant expression does",
                )),
            },
            Input::Abstime => match self.callback {
                Callback::Eval => Ok("((c->info->flags & (OSDI_ANALYSIS_TRAN | OSDI_ANALYSIS_DC | OSDI_ANALYSIS_AC | OSDI_ANALYSIS_NOISE)) == OSDI_ANALYSIS_TRAN ? c->info->abstime : 0.0)".to_owned()),
                Callback::Setup(_) => Err(Diagnostic::error(
                    Kind::Unsupported, Some(span), "`$abstime` is unavailable during setup",
                )),
            },
            Input::Temperature => match self.callback.scope() {
                Scope::Instance => Ok(format!("{c}in->temperature")),
                Scope::Model => Err(Diagnostic::error(
                    Kind::Unsupported,
                    Some(span),
                    "the temperature is read where the parameters are set up, which no constant expression does",
                )),
            },
            Input::Mfactor => match self.callback.scope() {
                Scope::Instance => Ok(format!("{c}in->p_m")),
                Scope::Model => Err(Diagnostic::error(
                    Kind::Unsupported,
                    Some(span),
                    "$mfactor is read where the parameters of a model are set up: it is the multiplier of an instance, which no constant expression of a model names",
                )),
            },
            Input::SimParam(id) => {
                let table = self.callback.sim_params();
                let name = c_string(&self.model.source.sim_params[id.0].param);
                Ok(if self.notes_missing {
                    format!(
                        "compactc_default_sim_param({table}, {name}, {}, &missing)",
                        id.0 + 1
                    )
                } else {
                    format!("compactc_sim_param({table}, {name})")
                })
            }
        }
    }

    /// The leading arguments of a lookup helper: the data and the coordinates.
    fn table_lookup(&mut self, table: ad::TableId, args: &[NodeId]) -> Result<String, Diagnostic> {
        self.model.read_tables.borrow_mut().insert(table.0);
        let first = self.value(args[0])?;
        let second = match args.get(1) {
            Some(&arg) => self.value(arg)?,
            None => "0.0".to_owned(),
        };
        let index = self.model.index;
        Ok(format!("&m{index}_table_{}, {first}, {second}", table.0))
    }

    /// The operation of `node` over the values of the nodes it reads, as C.
    fn expression(&mut self, node: NodeId) -> Result<String, Diagnostic> {
        let lowered = self.model.lowered();
        let kind = &lowered[node].kind;
        let span = lowered[node].span;
        let unsupported =
            |message: String| Err(Diagnostic::error(Kind::Unsupported, Some(span), message));
        match kind {
            NodeKind::Const(value) => Ok(literal(*value)),
            NodeKind::Input(input) => self.input(input, span),
            NodeKind::SimParamGiven(id) => Ok(format!(
                "(compactc_find_param({}, {}) != 0)",
                self.callback.sim_params(),
                c_string(&self.model.source.sim_params[id.0].param)
            )),
            NodeKind::Unary { op, operand } => match op {
                UnaryOp::Minus => Ok(format!("(-({}))", self.value(*operand)?)),
                UnaryOp::LogicalNot => Ok(format!("((double)({} == 0.0))", self.value(*operand)?)),
                _ => unsupported(format!(
                    "the unary `{}` operator is not written to C",
                    op.as_str()
                )),
            },
            NodeKind::IntUnary { op, operand } => {
                let function = match op {
                    UnaryOp::Minus => "compactc_neg",
                    UnaryOp::BitNot => "compactc_not",
                    _ => {
                        return unsupported(format!(
                            "the unary `{}` operator is not written to C",
                            op.as_str()
                        ))
                    }
                };
                Ok(format!("{function}({})", self.value(*operand)?))
            }
            NodeKind::IntBinary { op, lhs, rhs } => {
                let function = match op {
                    BinaryOp::Add => "compactc_add",
                    BinaryOp::Sub => "compactc_sub",
                    BinaryOp::Mul => "compactc_mul",
                    BinaryOp::Div => "compactc_div",
                    // The remainder and the power may have no value, which
                    // is `nan`: a pure value, which [`Block::write`] reports
                    // where the evaluation reaches the node.
                    BinaryOp::Rem => "compactc_rem",
                    BinaryOp::Pow => "compactc_pow",
                    BinaryOp::Shl => "compactc_shl",
                    BinaryOp::Shr => "compactc_shr",
                    BinaryOp::CaseEq => "compactc_eq",
                    BinaryOp::CaseNe => "compactc_ne",
                    BinaryOp::BitAnd => "compactc_and",
                    BinaryOp::BitOr => "compactc_or",
                    BinaryOp::BitXor => "compactc_xor",
                    BinaryOp::BitXnor => "compactc_xnor",
                    _ => {
                        return unsupported(format!(
                            "the binary `{}` operator is not written to C",
                            op.as_str()
                        ))
                    }
                };
                let (lhs, rhs) = (self.value(*lhs)?, self.value(*rhs)?);
                Ok(format!("{function}({lhs}, {rhs})"))
            }
            NodeKind::Binary { op, lhs, rhs } => {
                let (lhs, rhs) = (self.value(*lhs)?, self.value(*rhs)?);
                let word = match op {
                    BinaryOp::Add => Some("+"),
                    BinaryOp::Sub => Some("-"),
                    BinaryOp::Mul => Some("*"),
                    BinaryOp::Div => Some("/"),
                    BinaryOp::Lt => Some("<"),
                    BinaryOp::Le => Some("<="),
                    BinaryOp::Gt => Some(">"),
                    BinaryOp::Ge => Some(">="),
                    BinaryOp::Eq => Some("=="),
                    BinaryOp::Ne => Some("!="),
                    _ => None,
                };
                match (op, word) {
                    (BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div, Some(word)) => {
                        Ok(format!("({lhs} {word} {rhs})"))
                    }
                    (BinaryOp::Rem, _) => Ok(format!("fmod({lhs}, {rhs})")),
                    (BinaryOp::Pow, _) => Ok(format!("pow({lhs}, {rhs})")),
                    (_, Some(word)) => Ok(format!("((double)({lhs} {word} {rhs}))")),
                    _ => unsupported(format!(
                        "the binary `{}` operator is not written to C",
                        op.as_str()
                    )),
                }
            }
            NodeKind::Select {
                condition,
                then,
                otherwise,
            } => Ok(format!(
                "(({} != 0.0) ? {} : {})",
                self.value(*condition)?,
                self.value(*then)?,
                self.value(*otherwise)?
            )),
            NodeKind::Function { function, args } => {
                let args = args
                    .iter()
                    .map(|arg| self.value(*arg))
                    .collect::<Result<Vec<_>, _>>()?
                    .join(", ");
                Ok(format!("{}({args})", c_function(*function)))
            }
            NodeKind::Limexp(operand) => Ok(format!("compactc_limexp({})", self.value(*operand)?)),
            NodeKind::TableModel {
                table,
                args,
                partial,
            } => {
                let lookup = self.table_lookup(*table, args)?;
                Ok(format!(
                    "compactc_table_model({lookup}, {}, {})",
                    partial[0], partial[1]
                ))
            }
            NodeKind::TableRange { table, args, slope } => {
                let lookup = self.table_lookup(*table, args)?;
                Ok(format!("compactc_table_range({lookup}, {slope})"))
            }
            // Computed once per evaluation in the block of its call, which
            // runs ahead of every other.
            NodeKind::Limit { .. } => Ok(format!("{}lim{}", self.context(), node.0)),
            NodeKind::Vt { temp } => {
                let temperature = match temp {
                    Some(temp) => self.value(*temp)?,
                    None => self.input(&Input::Temperature, span)?,
                };
                Ok(format!(
                    "(({} * {temperature}) / {})",
                    literal(P_K),
                    literal(P_Q)
                ))
            }
            NodeKind::Round(operand) => Ok(format!("round({})", self.value(*operand)?)),
            NodeKind::ToInteger(operand) => Ok(format!(
                "(double)compactc_to_int({})",
                self.value(*operand)?
            )),
        }
    }
}

/// The C names of the mathematical functions (Accellera Verilog-AMS LRM,
/// 4.3), which are those of libm.
fn c_function(function: MathFunction) -> &'static str {
    match function {
        MathFunction::Ln => "log",
        MathFunction::Ln1p => "log1p",
        MathFunction::Log => "log10",
        MathFunction::Exp => "exp",
        MathFunction::Expm1 => "expm1",
        MathFunction::Sqrt => "sqrt",
        MathFunction::Abs => "fabs",
        MathFunction::Floor => "floor",
        MathFunction::Ceil => "ceil",
        MathFunction::Min => "fmin",
        MathFunction::Max => "fmax",
        MathFunction::Pow => "pow",
        MathFunction::Sin => "sin",
        MathFunction::Cos => "cos",
        MathFunction::Tan => "tan",
        MathFunction::Asin => "asin",
        MathFunction::Acos => "acos",
        MathFunction::Atan => "atan",
        MathFunction::Atan2 => "atan2",
        MathFunction::Hypot => "hypot",
        MathFunction::Sinh => "sinh",
        MathFunction::Cosh => "cosh",
        MathFunction::Tanh => "tanh",
        MathFunction::Asinh => "asinh",
        MathFunction::Acosh => "acosh",
        MathFunction::Atanh => "atanh",
    }
}

/// Formats arguments already evaluated inside the task's execution guard.
fn write_task_text(message: &Message, level: &str, p: &str, indent: &str, out: &mut String) {
    let (first, remaining) = match message.parts.as_slice() {
        [MessagePart::Text(text), rest @ ..] => (text.as_str(), rest),
        parts => ("", parts),
    };
    let _ = writeln!(
        out,
        "{indent}char *msg = compactc_text({});",
        c_string(first)
    );
    for part in remaining {
        match part {
            MessagePart::Text(text) => {
                let _ = writeln!(out, "{indent}msg = compactc_more(msg, {});", c_string(text));
            }
            MessagePart::ModuleName => {
                let _ = writeln!(out, "{indent}msg = compactc_more(msg, {p}module_name);");
            }
            MessagePart::Argument {
                node,
                format,
                integer,
            } => {
                let value = format!("a{}", node.0);
                let (spec, value) = match format {
                    Format::Integer(spec) if !spec.ends_with('d') => (
                        spec.as_str(),
                        format!("(unsigned long long)(uint32_t)compactc_to_int({value})"),
                    ),
                    Format::Integer(spec) => (
                        spec.as_str(),
                        format!("(long long)compactc_to_int({value})"),
                    ),
                    Format::Default if *integer => {
                        ("%lld", format!("(long long)compactc_to_int({value})"))
                    }
                    Format::Real(spec) => (spec.as_str(), value),
                    Format::Default => ("%g", value),
                };
                let _ = writeln!(
                    out,
                    "{indent}msg = compactc_format(msg, {}, {value});",
                    c_string(spec)
                );
            }
        }
    }
    if message.newline {
        let _ = writeln!(out, "{indent}msg = compactc_more(msg, \"\\n\");");
    }
    let fallback = format!(
        "compactc: the message of {} could not be formatted\n",
        message.kind.as_str()
    );
    let _ = writeln!(
        out,
        "{indent}compactc_log(handle, msg, {level}, {});",
        c_string(&fallback)
    );
}

/// The C type of the value of a parameter of the HIR.
fn c_type(ty: Type) -> &'static str {
    match ty {
        Type::Integer => "int32_t",
        Type::Real => "double",
    }
}

/// The C text of the library: the modules of `models`, compiled from `source`.
pub(super) fn library(
    models: &[Model<'_>],
    source: &str,
    experimental_batch: bool,
) -> Result<String, Vec<Diagnostic>> {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "/* Generated by compactc from {}. Do not edit: change the model and compile it again. */",
        source.replace("*/", "* /")
    );
    let _ = writeln!(out);
    out.push_str(&prelude());
    if models.iter().any(|model| !model.source.tables.is_empty()) {
        out.push_str(table::HELPERS);
    }
    no_ops(&mut out, models);
    lim_table(&mut out, models);
    // Where the block of each module starts in the table of `lim_table`.
    let mut lim_base = 0;
    for model in models {
        model.write(lim_base, &mut out)?;
        if experimental_batch {
            model
                .write_batch(model.index, &mut out)
                .map_err(|d| vec![d])?;
        }
        lim_base += model.limits().len();
    }
    exports(&mut out, models);
    Ok(out)
}

/// Writes the callbacks whose bodies read neither the model nor the
/// instance, once for the library rather than once per module. Both
/// limiting slots of the descriptor of a module without a `$limit` function
/// name one no-op (§3.8, §3.9), written when there is such a module; a
/// library where every module has a `$limit` has none to name it. The
/// `load_noise` of a module without a noise source (§3.5) writes nothing,
/// so the descriptors of those modules name one no-op, written only when
/// there is such a module. A module with sources has a `load_noise` of its
/// own, which writes its densities.
fn no_ops(out: &mut String, models: &[Model<'_>]) {
    let _ = writeln!(out);
    // Every module with a `$limit` names limiting loads of its own: the
    // no-op is written for the modules without one, and by no library
    // where there is none.
    if models.iter().any(|model| !model.has_limits()) {
        let _ = writeln!(
            out,
            "/* The limiting right-hand side (§3.8, §3.9): {}. */",
            if models.iter().any(Model::has_limits) {
                "for a module without a $limit function"
            } else {
                "no device has a $limit function"
            }
        );
        let _ = writeln!(
            out,
            "static void compactc_no_limit(void *inst, void *model, double *dst) {{"
        );
        let _ = writeln!(out, "    (void)inst;");
        let _ = writeln!(out, "    (void)model;");
        let _ = writeln!(out, "    (void)dst;");
        let _ = writeln!(out, "}}");
    }
    if models.iter().any(|model| model.noise().is_empty()) {
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "/* The load_noise of a module without a noise source (§3.5). */"
        );
        let _ = writeln!(
            out,
            "static void compactc_no_noise(void *inst, void *model, double freq, double *noise_dens, double *ln_noise_dens) {{"
        );
        let _ = writeln!(out, "    (void)inst;");
        let _ = writeln!(out, "    (void)model;");
        let _ = writeln!(out, "    (void)freq;");
        let _ = writeln!(out, "    (void)noise_dens;");
        let _ = writeln!(out, "    (void)ln_noise_dens;");
        let _ = writeln!(out, "}}");
    }
}

/// Writes the built-in `$limit` functions the library uses (§4.2, §5.12),
/// once for the library: the table has one entry per call of every module,
/// in the order of the modules and of the state slots within each, with the
/// string that names the function, the number of its arguments and a
/// pointer the simulator fills in at load time, null until then. A library
/// that uses none exports nothing of it: a simulator takes a missing length
/// as zero (§4.2.1).
fn lim_table(out: &mut String, models: &[Model<'_>]) {
    let mut entries = Vec::new();
    for model in models {
        for call in model.limits() {
            let NodeKind::Limit { function, args, .. } = &model.lowered()[call.node].kind else {
                unreachable!("a `$limit` call is a Limit node")
            };
            entries.push(format!(
                "    {{ {}, {}u, 0 }}, /* {} */",
                c_string(function.as_str()),
                args.len(),
                c_comment(model.name())
            ));
        }
    }
    if entries.is_empty() {
        return;
    }
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "/* §6.5, §6.6: the flags of the limiting right-hand side. */"
    );
    for (name, value) in [
        ("OSDI_EVAL_LIM", "1u"),
        ("OSDI_CALC_RESIST_LIM_RHS", "64u"),
        ("OSDI_CALC_REACT_LIM_RHS", "128u"),
        ("OSDI_ENABLE_LIM", "256u"),
    ] {
        let _ = writeln!(out, "#define {name} {value}");
    }
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "/* §5.12.2: num_args determines the callback signature. */"
    );
    let _ = writeln!(out, "typedef double (*OsdiLimFn1)(bool init, bool *limit, double new_val, double old_val, double arg1);");
    let _ = writeln!(out, "typedef double (*OsdiLimFn2)(bool init, bool *limit, double new_val, double old_val, double arg1, double arg2);");
    let _ = writeln!(out);
    let _ = writeln!(out, "/* §5.12 */");
    let _ = writeln!(out, "typedef struct OsdiLimFunction {{");
    let _ = writeln!(out, "    const char *name;");
    let _ = writeln!(out, "    uint32_t num_args;");
    let _ = writeln!(out, "    void *func_ptr;");
    let _ = writeln!(out, "}} OsdiLimFunction;");
    let _ = writeln!(out);
    let _ = writeln!(out, "/* §4.2.1, §4.2.2 */");
    let _ = writeln!(out, "uint32_t OSDI_LIM_TABLE_LEN = {}u;", entries.len());
    let _ = writeln!(
        out,
        "OsdiLimFunction OSDI_LIM_TABLE[{}] = {{",
        entries.len()
    );
    for entry in entries {
        out.push_str(&entry);
        out.push('\n');
    }
    let _ = writeln!(out, "}};");
}

/// Writes the exported symbols: the version, the count and the descriptors
/// of the modules (§2.1), in the order of the source. The message slot of
/// §4.1.1 stands in the prelude, ahead of the helpers that call it: ngspice
/// 47 refuses to instantiate a device of a library that lacks it (measured,
/// 2026-12-27), although the interface leaves it optional.
fn exports(out: &mut String, models: &[Model<'_>]) {
    let _ = writeln!(out);
    let _ = writeln!(out, "/* §2.1 */");
    let _ = writeln!(
        out,
        "uint32_t OSDI_VERSION_MAJOR = OSDI_VERSION_MAJOR_CURR;"
    );
    let _ = writeln!(
        out,
        "uint32_t OSDI_VERSION_MINOR = OSDI_VERSION_MINOR_CURR;"
    );
    let _ = writeln!(out, "uint32_t OSDI_NUM_DESCRIPTORS = {}u;", models.len());
    let _ = writeln!(
        out,
        "OsdiDescriptor OSDI_DESCRIPTORS[{}] = {{",
        models.len()
    );
    for (index, model) in models.iter().enumerate() {
        let p = format!("m{index}_");
        let nodes = model.unknowns().count();
        let entries = model.dag.jacobian().entries().len();
        let noise = model.noise().len();
        let offset = |field: &str, count: usize| {
            if count == 0 {
                "OSDI_NO_OFFSET".to_owned()
            } else {
                format!("(uint32_t)offsetof({p}Instance, {field})")
            }
        };
        let list = |name: &str, count: usize, ty: &str| {
            if count == 0 {
                format!("(const {ty} *)0")
            } else {
                format!("{p}{name}")
            }
        };
        let load_noise = if noise == 0 {
            "compactc_no_noise".to_owned()
        } else {
            format!("{p}load_noise")
        };
        // A module with a `$bound_step` stores the step bound of §5.1.20
        // in its instance data; one without leaves the offset unused.
        let bound_step = if model.has_bound_step() {
            format!("(uint32_t)offsetof({p}Instance, bound_step)")
        } else {
            "OSDI_NO_OFFSET".to_owned()
        };
        // A module with a `$limit` keeps one state slot per call, at the
        // indices the simulator writes into its instance data (§5.1.18-§5.1.19),
        // and loads the limiting right-hand side from what `eval` stored;
        // one without names the no-op of the library.
        let (states, state_idx, state_comment) = if model.has_limits() {
            (
                format!("{}u", model.limits().len()),
                format!("(uint32_t)offsetof({p}Instance, state_idx)"),
                "",
            )
        } else {
            ("0u".to_owned(), "OSDI_NO_OFFSET".to_owned(), ": no state")
        };
        let limit_loads = if model.has_limits() {
            format!("{p}load_limit_rhs_resist, {p}load_limit_rhs_react")
        } else {
            "compactc_no_limit, compactc_no_limit".to_owned()
        };
        let _ = writeln!(out, "    /* {} */", c_comment(model.name()));
        let _ = writeln!(out, "    {{");
        let _ = writeln!(out, "        {}, /* §5.1.1 */", c_string(model.name()));
        let _ = writeln!(
            out,
            "        {nodes}u, {}u, /* §5.1.2, §5.1.3 */",
            model.terminals()
        );
        let _ = writeln!(
            out,
            "        {}, /* §5.1.4 */",
            list("nodes", nodes, "OsdiNode")
        );
        let _ = writeln!(out, "        {entries}u, /* §5.1.5 */");
        let _ = writeln!(
            out,
            "        {}, /* §5.1.6 */",
            list("jacobian", entries, "OsdiJacobianEntry")
        );
        let pairs = model.lowered().collapsible().len();
        if pairs == 0 {
            let _ = writeln!(
                out,
                "        0u, (const OsdiNodePair *)0, OSDI_NO_OFFSET, /* §5.1.7-5.1.9: no pair collapses */"
            );
        } else {
            let _ = writeln!(
                out,
                "        {pairs}u, {p}collapsible, (uint32_t)offsetof({p}Instance, collapsed), /* §5.1.7-5.1.9 */"
            );
        }
        let _ = writeln!(
            out,
            "        {}, {noise}u, /* §5.1.10, §5.1.11 */",
            list("noise", noise, "OsdiNoiseSource")
        );
        let _ = writeln!(
            out,
            "        {}u, {}u, {}u, /* §5.1.12-5.1.14: the table counts the multiplier `m` among the instance parameters */",
            model.table.len() - model.opvars.len(),
            model.instance_params(),
            model.opvars.len()
        );
        let _ = writeln!(
            out,
            "        {}, /* §5.1.15 */",
            list("param_opvar", model.table.len(), "OsdiParamOpvar")
        );
        let _ = writeln!(
            out,
            "        {}, /* §5.1.16 */",
            offset("node_mapping", nodes)
        );
        let _ = writeln!(
            out,
            "        {}, /* §5.1.17 */",
            offset("jacobian_ptr_resist", entries)
        );
        let _ = writeln!(
            out,
            "        {states}, {state_idx}, /* §5.1.18, §5.1.19{state_comment} */"
        );
        let _ = writeln!(
            out,
            "        {bound_step}, /* §5.1.20: the step bound of $bound_step, or none */"
        );
        let _ = writeln!(
            out,
            "        (uint32_t)sizeof({p}Instance), (uint32_t)sizeof({p}Model), /* §5.1.21, §5.1.22 */"
        );
        let _ = writeln!(
            out,
            "        {p}access, {p}setup_model, {p}setup_instance, {p}eval, /* §5.1.23-5.1.26 */"
        );
        let _ = writeln!(
            out,
            "        {load_noise}, {p}load_residual_resist, {p}load_residual_react, /* §5.1.27-5.1.29 */"
        );
        let _ = writeln!(out, "        {limit_loads}, /* §5.1.31, §5.1.32 */");
        let _ = writeln!(
            out,
            "        {p}load_spice_rhs_dc, {p}load_spice_rhs_tran, /* §5.1.30, §5.1.33 */"
        );
        let _ = writeln!(
            out,
            "        {p}load_jacobian_resist, {p}load_jacobian_react, {p}load_jacobian_tran, /* §5.1.34-5.1.36 */"
        );
        let _ = writeln!(out, "    }},");
    }
    let _ = writeln!(out, "}};");
}

impl Model<'_> {
    /// Mark the roots and all their dependencies, including both arms of a selection.
    fn mark_dependencies(&self, seen: &mut BTreeSet<NodeId>, mut pending: Vec<NodeId>) {
        while let Some(node) = pending.pop() {
            if seen.insert(node) {
                pending.extend(self.lowered()[node].kind.operands());
            }
        }
    }

    /// The slots of the values of `eval`, over everything any evaluation can
    /// read. A residual, a Jacobian entry or a check of the analog block is
    /// read by every evaluation: what those read is scheduled, each value
    /// under the arms that select it.
    fn layout(&self, prefix: &str) -> Layout {
        let lowered = self.lowered();
        let jacobian = self.dag.jacobian();
        let checks = lowered.checks();
        let always: Vec<NodeId> = self
            .unknowns()
            .filter_map(|(_, node)| jacobian.residual(node))
            .flat_map(|residual| [residual.static_part, residual.charge])
            .chain(
                jacobian
                    .entries()
                    .iter()
                    .flat_map(|entry| [entry.static_part, entry.charge]),
            )
            .flatten()
            .chain(checks.analog.iter().copied())
            .chain((0..self.limits().len()).flat_map(|slot| {
                self.unknowns()
                    .filter_map(move |(_, row)| jacobian.limit_gradient(slot, row))
                    .flat_map(|gradient| [gradient.static_part, gradient.charge])
                    .flatten()
            }))
            .collect();
        let mut some = always.clone();
        some.extend(self.limits().iter().map(|call| call.node));
        for call in self.limits() {
            some.extend(call.conditions.iter().map(|&(condition, _)| condition));
        }
        for source in self.noise() {
            some.push(source.argument);
            some.extend(source.exponent);
        }
        some.extend(&checks.noise);
        some.extend(checks.slopes.iter().map(|&(_, check)| check));
        some.extend(self.opvars.iter().map(|opvar| opvar.value));
        some.extend(lowered.task_roots());
        let mut reached = BTreeSet::new();
        self.mark_dependencies(&mut reached, some.clone());
        let order = self.order(&always);
        // An unconditional entry is the only one of its value.
        let eager = |node: NodeId| {
            order.places[node.0]
                .iter()
                .any(|&at| order.entries[at].1.iter().any(Vec::is_empty))
        };
        // The functions that can be called before the values are all
        // computed: what a `$limit` call reads, as it runs ahead of them,
        // and what a statement in order cannot take from the array.
        let mut pending = Vec::new();
        for call in self.limits() {
            pending.extend(lowered[call.node].kind.operands());
            pending.extend(call.conditions.iter().map(|&(condition, _)| condition));
        }
        for (place, (node, guard)) in order.entries.iter().enumerate() {
            pending.extend(
                dag::operands(&lowered[*node].kind)
                    .into_iter()
                    .filter(|&read| {
                        !order.has(read, place, guard) || dag::inline(&lowered[read].kind)
                    }),
            );
            for term in guard {
                for (at, arm) in term.iter().enumerate() {
                    if !order.covers(arm.condition, place, &term[..at]) {
                        pending.push(arm.condition);
                    }
                }
            }
        }
        let mut early = BTreeSet::new();
        self.mark_dependencies(&mut early, pending);
        // The functions a reader can call: those, and from every root
        // through what is not in the array for it.
        let mut lazy = early.clone();
        let mut pending = some;
        while let Some(node) = pending.pop() {
            let kind = &lowered[node].kind;
            if (dag::inline(kind) || !eager(node)) && lazy.insert(node) {
                pending.extend(kind.operands());
            }
        }
        let slots = reached
            .into_iter()
            .filter(|&node| match lowered[node].kind {
                NodeKind::Const(_) => false,
                NodeKind::Input(Input::SimParam(id)) => self.source.sim_params[id.0].required,
                NodeKind::Input(_) | NodeKind::Limit { .. } => false,
                _ => true,
            })
            .enumerate()
            .map(|(index, node)| {
                let slot = Slot {
                    index,
                    eager: eager(node),
                    lazy: lazy.contains(&node),
                    early: early.contains(&node),
                };
                (node, slot)
            })
            .collect();
        Layout {
            prefix: prefix.to_owned(),
            slots,
            order,
        }
    }

    /// What `eval` computes in order to give `roots` their values. A node
    /// follows what it reads, its conditions included, except where those
    /// read it in turn. Then the alternatives of its guard whose conditions
    /// are there come first, and each other one follows its conditions. A
    /// value whose guard is not known is left out.
    fn order(&self, roots: &[NodeId]) -> Order {
        let lowered = self.lowered();
        let mut guards = dag::guards(lowered, roots, CHUNK - 1);
        let count = guards.len();
        let is_root: BTreeSet<NodeId> = roots.iter().copied().collect();
        // The conditions an entry can wait for: those that will have one.
        let awaited: Vec<bool> = guards
            .iter()
            .enumerate()
            .map(|(index, guard)| guard.is_some() && !dag::inline(&lowered[NodeId(index)].kind))
            .collect();
        let mut order = Order {
            entries: Vec::new(),
            places: vec![Vec::new(); count],
        };
        // The alternatives still to be entered, and by the value or condition
        // they lack which of them wait for it.
        let mut deferred: Vec<(NodeId, dag::Guard)> = Vec::new();
        let mut waiting: Vec<Vec<usize>> = vec![Vec::new(); count];
        let mut seen = vec![false; count];
        // What an entry of `node` under `term` reads and must be entered
        // after.
        let lacking = |order: &Order, node: NodeId, term: &[Arm]| -> Vec<NodeId> {
            dag::operands(&lowered[node].kind)
                .into_iter()
                .chain(term.iter().map(|arm| arm.condition))
                .filter(|read| awaited[read.0] && order.places[read.0].is_empty())
                .collect()
        };
        // Depth first, without recursion: `true` once what the node reads
        // has been visited.
        let mut stack: Vec<(NodeId, bool)> = roots.iter().rev().map(|&n| (n, false)).collect();
        while let Some((node, visited)) = stack.pop() {
            if visited {
                if dag::inline(&lowered[node].kind) && !is_root.contains(&node) {
                    continue;
                }
                let Some(guard) = guards[node.0].take() else {
                    continue;
                };
                let mut now = Vec::new();
                let mut later = Vec::new();
                for term in guard {
                    let lacking = lacking(&order, node, &term);
                    if lacking.is_empty() {
                        now.push(term);
                        continue;
                    }
                    for read in lacking {
                        waiting[read.0].push(deferred.len());
                    }
                    later.push(term);
                }
                if !later.is_empty() {
                    deferred.push((node, later));
                }
                if now.is_empty() {
                    continue;
                }
                order.push(node, now);
                // Enter what waited for this value, and for what that
                // enters, operands first.
                let mut ready: BTreeSet<usize> = waiting[node.0].drain(..).collect();
                while let Some(index) = ready.pop_first() {
                    let (held, terms) = &mut deferred[index];
                    let held = *held;
                    let (now, later): (dag::Guard, dag::Guard) = std::mem::take(terms)
                        .into_iter()
                        .partition(|term| lacking(&order, held, term).is_empty());
                    *terms = later;
                    if !now.is_empty() {
                        order.push(held, now);
                        ready.extend(waiting[held.0].drain(..));
                    }
                }
                continue;
            }
            if std::mem::replace(&mut seen[node.0], true) {
                continue;
            }
            stack.push((node, true));
            let conditions = guards[node.0].iter().flatten().flatten();
            stack.extend(conditions.map(|arm| (arm.condition, false)));
            let operands = dag::operands(&lowered[node].kind);
            stack.extend(operands.into_iter().rev().map(|n| (n, false)));
        }
        // What still waits reads itself in turn. It is entered in the order
        // it was reached, operands first, and reads on demand what is not
        // there.
        for index in 0..deferred.len() {
            let mut ready = BTreeSet::from([index]);
            let mut forced = true;
            while let Some(index) = ready.pop_first() {
                let (held, terms) = &mut deferred[index];
                let held = *held;
                let (now, later): (dag::Guard, dag::Guard) = std::mem::take(terms)
                    .into_iter()
                    .partition(|term| forced || lacking(&order, held, term).is_empty());
                forced = false;
                *terms = later;
                if !now.is_empty() {
                    order.push(held, now);
                    ready.extend(waiting[held.0].drain(..));
                }
            }
        }
        order
    }

    /// Writes the module: its data, its tables and its routines.
    fn write(&self, lim_base: usize, out: &mut String) -> Result<(), Vec<Diagnostic>> {
        let index = self.index;
        let prefix = format!("m{index}_");
        let layout = self.layout(&prefix);
        self.write_structs(index, &layout, out);
        let data = out.len();
        self.write_tables(&prefix, out);
        self.write_access(&prefix, out);
        self.write_module_name(&prefix, out);
        self.write_log_missing(&prefix, out);
        self.write_setup_model(&prefix, out)
            .and_then(|()| self.write_setup_instance(&prefix, out))
            .and_then(|()| {
                self.write_eval(&layout, &prefix, lim_base, out)
                    .map_err(|diagnostic| vec![diagnostic])
            })?;
        self.write_loads(&prefix, out);
        // The lookup data goes ahead of the routines that read it. A call
        // whose value and checks nothing reads has none.
        let mut tables = String::new();
        for &id in self.read_tables.borrow().iter() {
            table::write(&self.source.tables[id], &prefix, id, &mut tables);
        }
        out.insert_str(data, &tables);
        Ok(())
    }

    /// Writes the module's name once, for every `%m` of its messages to
    /// refer to, and nothing when none does.
    fn write_module_name(&self, p: &str, out: &mut String) {
        let used = self
            .lowered()
            .messages()
            .iter()
            .any(|message| message.parts.contains(&MessagePart::ModuleName));
        if used {
            let _ = writeln!(
                out,
                "static const char {p}module_name[] = {};",
                c_string(self.name())
            );
        }
    }

    /// Writes the data of the module: what the simulator allocates for a
    /// model and for an instance, zero-filled (§2.3, §3).
    fn write_structs(&self, index: usize, layout: &Layout, out: &mut String) {
        let p = &layout.prefix;
        let entries = self.dag.jacobian().entries().len();
        let nodes = self.unknowns().count();
        let noise = self.noise();
        let flicker = noise
            .iter()
            .any(|source| source.function == ad::NoiseFunction::Flicker);
        let instances = self
            .params
            .iter()
            .filter(|param| param.scope == Scope::Instance);
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "/* ==== {} ({}): {} unknowns, {} of them terminals; {} Jacobian entries; {} noise sources; {} parameters, {} of them set on an instance ==== */",
            c_comment(self.name()),
            index,
            nodes,
            self.terminals(),
            entries,
            noise.len(),
            self.params.len(),
            instances.clone().count(),
        );
        let _ = writeln!(out, "typedef struct {p}Model {{");
        for param in &self.params {
            let _ = writeln!(
                out,
                "    {} p_{}; /* {} */",
                c_type(param.ty),
                param.c_name,
                c_comment(&self.source.params[param.id.0].name.name),
            );
        }
        for param in &self.params {
            let _ = writeln!(out, "    bool given_{};", param.c_name);
        }
        for param in self.params.iter().filter(|param| param.simulator) {
            let _ = writeln!(
                out,
                "    int missing_{}; /* what its default misses of the simulator */",
                param.c_name
            );
        }
        // The model's own value of the multiplier, which an instance not
        // given one takes.
        let _ = writeln!(
            out,
            "    double p_m; /* m: the multiplier of the instance (6.3.6) */"
        );
        let _ = writeln!(out, "    bool given_m;");
        let _ = writeln!(out, "}} {p}Model;");
        let _ = writeln!(out);
        let _ = writeln!(out, "typedef struct {p}Instance {{");
        if nodes > 0 {
            let _ = writeln!(out, "    uint32_t node_mapping[{nodes}]; /* §5.1.16 */");
        }
        if entries > 0 {
            let _ = writeln!(
                out,
                "    double *jacobian_ptr_resist[{entries}]; /* §5.1.17 */"
            );
            let _ = writeln!(out, "    double *react_ptr[{entries}]; /* §5.5.2 */");
        }
        let _ = writeln!(
            out,
            "    double temperature; /* $temperature, in kelvin (9.15) */"
        );
        for param in instances.clone() {
            let _ = writeln!(out, "    {} p_{};", c_type(param.ty), param.c_name);
        }
        for param in instances {
            let _ = writeln!(out, "    bool given_{};", param.c_name);
        }
        // The multiplier of the instance, set through `access` from the `m=`
        // of the instance line, one where the line gives none.
        let _ = writeln!(
            out,
            "    double p_m; /* m: the multiplier of the instance (6.3.6) */"
        );
        let _ = writeln!(out, "    bool given_m;");
        // Whether the simulator connected each port `$port_connected` asks
        // about, which `setup_instance` reads from the count of terminals.
        for (_, name) in self.connected_ports() {
            let _ = writeln!(
                out,
                "    bool connected_{name}; /* $port_connected, set at setup (§3.3) */"
            );
        }
        if self.has_bound_step() {
            let _ = writeln!(
                out,
                "    double bound_step; /* §5.1.20: the step $bound_step allows */"
            );
        }
        let pairs = self.lowered().collapsible().len();
        if pairs > 0 {
            let _ = writeln!(
                out,
                "    bool collapsed[{pairs}]; /* §5.1.9: whether each collapsible pair is one node */"
            );
        }
        if self.has_integral_ic() {
            let _ = writeln!(out, "    double idt_first_time;");
        }
        if self.checks_repeat() {
            if nodes > 0 {
                let _ = writeln!(out, "    double last_solve[{nodes}];");
            }
            let _ = writeln!(out, "    double last_abstime;");
            let _ = writeln!(out, "    bool repeated;");
        }
        if self.logs_fatal_once() {
            let _ = writeln!(out, "    bool fatal_reported;");
        }
        for (id, entry) in self.lowered().loops().all.iter().enumerate() {
            for var in &entry.vars {
                let _ = writeln!(
                    out,
                    "    double loop_{id}_{}; /* the value a loop left `{}` with at setup (5.9) */",
                    var.var.0,
                    c_comment(&self.source[var.var].name.name),
                );
            }
        }
        for (_, name) in self.setup() {
            let _ = writeln!(
                out,
                "    double s_{}; /* the value `{}` holds after its declaration and the `analog initial` blocks (3.2, 5.2.1) */",
                name,
                c_comment(&name),
            );
        }
        if nodes > 0 {
            let _ = writeln!(out, "    double resist_residual[{nodes}]; /* §5.4.4 */");
            let _ = writeln!(out, "    double react_residual[{nodes}]; /* §5.4.5 */");
        }
        if entries > 0 {
            let _ = writeln!(out, "    double jacobian_resist[{entries}]; /* dI/dV */");
            let _ = writeln!(out, "    double jacobian_react[{entries}]; /* dQ/dV */");
        }
        // One state slot per `$limit` call, at the indices the simulator
        // writes into the instance data (§5.1.19), and the terms of the
        // limiting right-hand side that `eval` stores for the loads.
        if self.has_limits() {
            let _ = writeln!(
                out,
                "    uint32_t state_idx[{}]; /* §5.1.19: where the simulator keeps the $limit state, one slot per call */",
                self.limits().len()
            );
            if nodes > 0 {
                let _ = writeln!(
                    out,
                    "    double resist_limit_rhs[{nodes}]; /* §5.4.6: the resistive term of the limiting right-hand side */"
                );
                let _ = writeln!(
                    out,
                    "    double react_limit_rhs[{nodes}]; /* §5.4.7: the reactive term of the limiting right-hand side */"
                );
            }
        }
        if !noise.is_empty() {
            let _ = writeln!(
                out,
                "    double noise_argument[{}]; /* the power of each noise source (§3.4, §6.5.5) */",
                noise.len()
            );
        }
        if flicker {
            let _ = writeln!(
                out,
                "    double noise_exponent[{}]; /* the exponent of each flicker noise source (4.6.4.2) */",
                noise.len()
            );
        }
        for (index, opvar) in self.opvars.iter().enumerate() {
            let _ = writeln!(
                out,
                "    {} op_{index}; /* {}: an output variable (3.2.1), stored under CALC_OP */",
                c_type(opvar.ty),
                c_comment(&opvar.name),
            );
        }
        let _ = writeln!(out, "}} {p}Instance;");
    }

    /// Writes the constant tables of the descriptor: the unknowns, the
    /// Jacobian entries and the parameters.
    fn write_tables(&self, p: &str, out: &mut String) {
        let jacobian = self.dag.jacobian();
        let nodes = self.unknowns().count();
        if nodes > 0 {
            let _ = writeln!(out);
            let _ = writeln!(out, "static const OsdiNode {p}nodes[{nodes}] = {{");
            for (index, node) in self.unknowns() {
                let residual = jacobian.residual(node);
                let offset = |part: Option<NodeId>, field: &str| match part {
                    Some(_) => format!(
                        "(uint32_t)(offsetof({p}Instance, {field}) + {index} * sizeof(double))"
                    ),
                    None => "OSDI_NO_OFFSET".to_owned(),
                };
                // A node whose residual reads a `$limit` call keeps the
                // term of the limiting right-hand side of that part (§5.4.6-§5.4.7).
                let limit_offset = |charge: bool, field: &str| {
                    let part = (0..self.limits().len()).find_map(|slot| {
                        let gradient = jacobian.limit_gradient(slot, node)?;
                        if charge {
                            gradient.charge
                        } else {
                            gradient.static_part
                        }
                    });
                    offset(part, field)
                };
                let (units, residual_units, is_flow) = match node {
                    Unknown::Voltage(_) => ("V", "A", false),
                    // The integrand carries no unit the lowering knows.
                    Unknown::Integral(_) => ("", "", false),
                    Unknown::Current(branch) => {
                        let (flow, potential) = &self.branch_units[branch.0];
                        // The row of a flow source balances flows. That of a
                        // probe or a potential source balances potentials,
                        // which also labels a switched source.
                        let residual = if self.lowered().is_flow_source(branch) {
                            flow
                        } else {
                            potential
                        };
                        (flow.as_str(), residual.as_str(), true)
                    }
                };
                let _ = writeln!(
                    out,
                    "    {{ {}, {}, {}, {}, {}, {}, {}, {is_flow} }},",
                    c_string(&self.unknown_name(node)),
                    c_string(units),
                    c_string(residual_units),
                    offset(residual.and_then(|r| r.static_part), "resist_residual"),
                    offset(residual.and_then(|r| r.charge), "react_residual"),
                    limit_offset(false, "resist_limit_rhs"),
                    limit_offset(true, "react_limit_rhs"),
                );
            }
            let _ = writeln!(out, "}};");
        }
        if !jacobian.entries().is_empty() {
            let _ = writeln!(out);
            let _ = writeln!(
                out,
                "static const OsdiJacobianEntry {p}jacobian[{}] = {{",
                jacobian.entries().len()
            );
            let lowered = self.lowered();
            for (index, entry) in jacobian.entries().iter().enumerate() {
                let (row, col) = (
                    self.unknown(entry.row).expect("a row is an unknown"),
                    self.unknown(entry.col).expect("a column is an unknown"),
                );
                let mut flags = Vec::new();
                if let Some(part) = entry.static_part {
                    if lowered[part].time_invariant {
                        flags.push("OSDI_JACOBIAN_RESIST_CONST");
                    }
                    flags.push("OSDI_JACOBIAN_RESIST");
                }
                if let Some(part) = entry.charge {
                    if lowered[part].time_invariant {
                        flags.push("OSDI_JACOBIAN_REACT_CONST");
                    }
                    flags.push("OSDI_JACOBIAN_REACT");
                }
                let react = match entry.charge {
                    Some(_) => format!(
                        "(uint32_t)(offsetof({p}Instance, react_ptr) + {index} * sizeof(double *))"
                    ),
                    None => "OSDI_NO_OFFSET".to_owned(),
                };
                let _ = writeln!(
                    out,
                    "    {{ {{ {row}u, {col}u }}, {react}, {} }}, /* ({}, {}) */",
                    if flags.is_empty() {
                        "0u".to_owned()
                    } else {
                        flags.join(" | ")
                    },
                    c_comment(&self.unknown_name(entry.row)),
                    c_comment(&self.unknown_name(entry.col)),
                );
            }
            let _ = writeln!(out, "}};");
        }
        let pairs = self.lowered().collapsible();
        if !pairs.is_empty() {
            let _ = writeln!(out);
            let _ = writeln!(
                out,
                "/* The pairs of nodes `setup_instance` may collapse (§5.1.8): the first merges into the second, and a ground is UINT32_MAX. */"
            );
            let _ = writeln!(
                out,
                "static const OsdiNodePair {p}collapsible[{}] = {{",
                pairs.len()
            );
            for pair in pairs {
                let first = self.descriptor_node(&Terminal::Node(pair.node));
                let into = pair.into.map_or(Terminal::Ground, Terminal::Node);
                let _ = writeln!(
                    out,
                    "    {{ {first}u, {}u }}, /* ({}, {}) */",
                    self.descriptor_node(&into),
                    c_comment(self.terminal_name(&Terminal::Node(pair.node))),
                    c_comment(self.terminal_name(&into)),
                );
            }
            let _ = writeln!(out, "}};");
        }
        let noise = self.noise();
        if !noise.is_empty() {
            let _ = writeln!(out);
            let _ = writeln!(
                out,
                "/* The noise sources (§5.2), each on the nodes of its branch. */"
            );
            let _ = writeln!(
                out,
                "static const OsdiNoiseSource {p}noise[{}] = {{",
                noise.len()
            );
            for source in noise {
                let branch = &self.source.branches[source.branch.0];
                // The positive terminal of the source is the one the
                // contribution names first (§5.2.2).
                let (from, to) = match source.orientation {
                    Orientation::Forward => (&branch.from, &branch.to),
                    Orientation::Reverse => (&branch.to, &branch.from),
                };
                // When the flow is itself an unknown, the source drives
                // i - I_contributed = 0. Injecting it into terminal KCL
                // instead would bypass an expression sensing that current.
                let pair = match self.unknown(Unknown::Current(source.branch)) {
                    Some(index) => (index as u32, u32::MAX),
                    None => (self.descriptor_node(from), self.descriptor_node(to)),
                };
                let name = source
                    .name
                    .as_deref()
                    .map(c_string)
                    .unwrap_or_else(|| "(const char *)0".to_owned());
                let _ = writeln!(
                    out,
                    "    {{ {}, {{ {}u, {}u }} }}, /* {} ({}, {}) */",
                    name,
                    pair.0,
                    pair.1,
                    source.function.as_str(),
                    c_comment(self.terminal_name(from)),
                    c_comment(self.terminal_name(to)),
                );
            }
            let _ = writeln!(out, "}};");
        }
        // The table of each source whose power a table gives (4.6.4.3): a
        // frequency in hertz and the power there, pair after pair, as the
        // semantic stage sorted them.
        for (index, source) in noise.iter().enumerate() {
            if source.table.is_empty() {
                continue;
            }
            let _ = writeln!(out);
            let _ = writeln!(
                out,
                "/* The table of `{}` (Accellera Verilog-AMS LRM, 4.6.4.3, 4.6.4.4): a frequency in Hz and the power there, per pair. */",
                source.function.as_str()
            );
            let _ = writeln!(
                out,
                "static const double {p}noise_table_{index}[{}] = {{",
                2 * source.table.len()
            );
            for point in &source.table {
                let _ = writeln!(
                    out,
                    "    {}, {},",
                    literal(point.frequency),
                    literal(point.power)
                );
            }
            let _ = writeln!(out, "}};");
        }
        let _ = writeln!(out);
        for (index, entry) in self.table.iter().enumerate() {
            let names: Vec<_> = std::iter::once(self.entry_name(entry))
                .chain(self.entry_aliases(entry).iter().map(String::as_str))
                .map(c_string)
                .collect();
            let _ = writeln!(
                out,
                "static const char *const {p}names_{index}[] = {{ {} }};",
                names.join(", ")
            );
        }
        let _ = writeln!(
            out,
            "static const OsdiParamOpvar {p}param_opvar[{}] = {{",
            self.table.len()
        );
        for (index, entry) in self.table.iter().enumerate() {
            let text = |value: &Option<String>| {
                value
                    .as_deref()
                    .map(c_string)
                    .unwrap_or_else(|| "(const char *)0".to_owned())
            };
            let (description, units, kind, ty) = match entry {
                TableEntry::Param(id) => {
                    let param = self.param(*id);
                    (
                        text(&param.description),
                        text(&param.units),
                        match param.scope {
                            Scope::Model => "MODEL",
                            Scope::Instance => "INSTANCE",
                        },
                        match param.ty {
                            Type::Real => "REAL",
                            Type::Integer => "INT",
                        },
                    )
                }
                TableEntry::Multiplier => (
                    c_string("the multiplier of the instance: m devices in parallel"),
                    "(const char *)0".to_owned(),
                    "INSTANCE",
                    "REAL",
                ),
                TableEntry::Opvar(index) => {
                    let opvar = &self.opvars[*index];
                    (
                        text(&opvar.description),
                        text(&opvar.units),
                        "OPVAR",
                        match opvar.ty {
                            Type::Real => "REAL",
                            Type::Integer => "INT",
                        },
                    )
                }
            };
            let _ = writeln!(
                out,
                "    {{ {p}names_{index}, {}u, {description}, {units}, OSDI_PARAM_KIND_{kind} | OSDI_PARAM_TY_{ty}, 0u }},",
                self.entry_aliases(entry).len()
            );
        }
        let _ = writeln!(out, "}};");
    }

    /// Writes `access` (§3.1): the address of the value of a parameter, in
    /// the model or in the instance, and the flag that says it was set. Each
    /// path asks for the one of the two it reads: ngspice 47 sets the value
    /// an instance parameter takes from the model line through the instance,
    /// with no model given (measured, 2026-12-27).
    fn write_access(&self, p: &str, out: &mut String) {
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "static void *{p}access(void *inst, void *model, uint32_t id, uint32_t flags) {{"
        );
        let _ = writeln!(out, "    {p}Model *m = model;");
        let _ = writeln!(out, "    {p}Instance *in = inst;");
        let _ = writeln!(out, "    switch (id) {{");
        for (index, entry) in self.table.iter().enumerate() {
            if let TableEntry::Opvar(position) = entry {
                // An operating point variable is read, never set, and only
                // an instance holds it, whatever the flags say.
                let opvar = &self.opvars[*position];
                let _ = writeln!(out, "    case {index}u: /* {} */", c_comment(&opvar.name));
                let _ = writeln!(
                    out,
                    "        if (in == 0 || (flags & OSDI_ACCESS_SET) != 0u) {{"
                );
                let _ = writeln!(out, "            return 0;");
                let _ = writeln!(out, "        }}");
                let _ = writeln!(out, "        return &in->op_{position};");
                continue;
            }
            let (c_name, instance) = match entry {
                TableEntry::Param(id) => {
                    let param = self.param(*id);
                    (param.c_name.as_str(), param.scope == Scope::Instance)
                }
                TableEntry::Multiplier => ("m", true),
                TableEntry::Opvar(_) => unreachable!("written above"),
            };
            let _ = writeln!(
                out,
                "    case {index}u: /* {} */",
                c_comment(self.entry_name(entry))
            );
            if instance {
                let _ = writeln!(
                    out,
                    "        if ((flags & OSDI_ACCESS_INSTANCE) != 0u) {{ /* §6.3.3: the value of the instance */"
                );
                let _ = writeln!(out, "            if (in == 0) {{");
                let _ = writeln!(out, "                return 0;");
                let _ = writeln!(out, "            }}");
                let _ = writeln!(out, "            if ((flags & OSDI_ACCESS_SET) != 0u) {{");
                let _ = writeln!(out, "                in->given_{c_name} = true;");
                let _ = writeln!(out, "            }}");
                let _ = writeln!(out, "            return &in->p_{c_name};");
                let _ = writeln!(out, "        }}");
            }
            // The value of the model, which the default of an instance
            // parameter is as well.
            let _ = writeln!(out, "        if (m == 0) {{");
            let _ = writeln!(out, "            return 0;");
            let _ = writeln!(out, "        }}");
            let _ = writeln!(
                out,
                "        if ((flags & OSDI_ACCESS_SET) != 0u) {{ /* §6.3.2 */"
            );
            let _ = writeln!(out, "            m->given_{c_name} = true;");
            let _ = writeln!(out, "        }}");
            let _ = writeln!(out, "        return &m->p_{c_name};");
        }
        let _ = writeln!(out, "    default:");
        let _ = writeln!(out, "        return 0;");
        let _ = writeln!(out, "    }}");
        let _ = writeln!(out, "}}");
    }

    /// The C expression of the value of the parameter `id`, read from the
    /// data the `scope` reads: the model's in `setup_model`, the instance's
    /// for an instance parameter elsewhere.
    fn value_of(&self, id: ParamId, scope: Scope) -> String {
        let param = self.param(id);
        let home = match (scope, param.scope) {
            (Scope::Model, _) | (Scope::Instance, Scope::Model) => "m",
            (Scope::Instance, Scope::Instance) => "in",
        };
        match param.ty {
            Type::Integer => format!("(double)({home}->p_{})", param.c_name),
            Type::Real => format!("{home}->p_{}", param.c_name),
        }
    }

    /// Check the supplied parameter or, for a local, its initializer. Only
    /// a public parameter has an OSDI ID for an out-of-bounds error (§6.8.1).
    fn write_range(
        &self,
        default: &ParameterDefault,
        id: Option<ParamId>,
        scope: Scope,
        out: &mut String,
    ) -> Result<Used, Vec<Diagnostic>> {
        if default.bounds.is_empty() {
            return Ok(Used::default());
        }
        let (prefix, indent) = ("b", "    ");
        let mut roots = default
            .bounds
            .iter()
            .flat_map(|bound| match bound {
                Bound::From { lo, hi, .. } | Bound::Range { lo, hi, .. } => vec![*lo, *hi],
                Bound::Value(value) => vec![*value],
            })
            .collect::<Vec<_>>();
        let value = match id {
            Some(id) => self.value_of(id, scope),
            None => {
                roots.push(default.node);
                format!("{prefix}{}", default.node.0)
            }
        };
        // A local is never given, so setting it up always evaluates its
        // initializer and the checks that go with it.
        let mut checks = default.bound_checks.clone();
        if id.is_none() {
            checks.extend_from_slice(&default.checks);
        }
        let _ = writeln!(out, "{indent}{{");
        let block = Block {
            model: self,
            callback: Callback::Setup(scope),
            layout: None,
            guard: Vec::new(),
            before: 0,
            prefix,
            indent: format!("{indent}    "),
            used: Used::default(),
            notes_missing: true,
        };
        // A range is not checked where a value it reads is missing, which is
        // reported for itself.
        let notes = self.params.iter().any(|param| param.simulator);
        if notes {
            let _ = writeln!(out, "{indent}    int missing = 0;");
            if let Some(param) = id.map(|id| self.param(id)).filter(|p| p.simulator) {
                let name = &param.c_name;
                let value = match (scope, param.scope) {
                    (Scope::Instance, Scope::Instance) => {
                        format!("(in->given_{name} ? 0 : m->missing_{name})")
                    }
                    _ => format!("m->missing_{name}"),
                };
                let _ = writeln!(out, "{indent}    compactc_note_missing({value}, &missing);");
            }
        }
        let (text, mut used) = block
            .write(&roots, &checks, "bound_failed = 1")
            .map_err(|diagnostic| vec![diagnostic])?;
        // A bound an integer operator of the block has no value for, a
        // remainder by zero, tells nothing of the value: the value is then
        // out of range. The flag is declared before the block reads it.
        let failed = if !checks.is_empty() {
            let _ = writeln!(out, "{indent}    int bound_failed = 0;");
            " || bound_failed"
        } else {
            ""
        };
        out.push_str(&text);
        let from = default
            .bounds
            .iter()
            .any(|bound| matches!(bound, Bound::From { .. }));
        // `from` and `exclude` may be written in any order, so what the
        // ranges allow and what is excluded are gathered apart.
        let _ = writeln!(out, "{indent}    int in_range = {};", usize::from(!from));
        let _ = writeln!(out, "{indent}    int excluded = 0;");
        let comparison = |inclusive: bool, below: bool| match (inclusive, below) {
            (true, true) => ">=",
            (false, true) => ">",
            (true, false) => "<=",
            (false, false) => "<",
        };
        for bound in &default.bounds {
            match bound {
                Bound::From {
                    lo,
                    lo_inclusive,
                    hi,
                    hi_inclusive,
                } => {
                    let _ = writeln!(
                        out,
                        "{indent}    in_range = in_range || (({value} {} {prefix}{lo}) && ({value} {} {prefix}{hi}));",
                        comparison(*lo_inclusive, true),
                        comparison(*hi_inclusive, false),
                        lo = lo.0,
                        hi = hi.0,
                    );
                }
                Bound::Value(excluded) => {
                    let _ = writeln!(
                        out,
                        "{indent}    excluded = excluded || ({value} == {prefix}{});",
                        excluded.0
                    );
                }
                Bound::Range {
                    lo,
                    lo_inclusive,
                    hi,
                    hi_inclusive,
                } => {
                    let _ = writeln!(
                        out,
                        "{indent}    excluded = excluded || (({value} {} {prefix}{lo}) && ({value} {} {prefix}{hi}));",
                        comparison(*lo_inclusive, true),
                        comparison(*hi_inclusive, false),
                        lo = lo.0,
                        hi = hi.0,
                    );
                }
            }
        }
        // The value of an instance parameter is read from the model.
        used.model |= notes && scope == Scope::Instance;
        let failure = format!("!in_range || excluded{failed}");
        let failure = if notes {
            format!("missing == 0 && ({failure})")
        } else {
            failure
        };
        let _ = writeln!(out, "{indent}    if ({failure}) {{");
        if let Some(id) = id {
            let id = self.table_id(id);
            let _ = writeln!(
                out,
                "{indent}        errors[count].code = OSDI_INIT_OUT_OF_BOUNDS;"
            );
            let _ = writeln!(
                out,
                "{indent}        errors[count].payload.parameter_id = {id}u;"
            );
            let _ = writeln!(out, "{indent}        count++;");
        } else {
            // A local parameter has no OSDI parameter ID to report.
            let _ = writeln!(out, "{indent}        compactc_report(res, errors, count);");
            let _ = writeln!(out, "{indent}        res->flags |= OSDI_EVAL_FATAL;");
            let _ = writeln!(out, "{indent}        return;");
        }
        let _ = writeln!(out, "{indent}    }}");
        let _ = writeln!(out, "{indent}}}");
        Ok(used)
    }

    /// Whether any `$simparam` of the module reads a parameter without a
    /// default, so that a setup routine has to look at the table it is given.
    fn requires_sim_params(&self) -> bool {
        self.source.sim_params.iter().any(|param| param.required)
    }

    /// Whether the instance remembers a fatal message it logged, so that
    /// the tasks and a missing simulation parameter log it once: the
    /// `fatal_reported` field of the instance data.
    fn logs_fatal_once(&self) -> bool {
        self.lowered()
            .messages()
            .iter()
            .any(|task| task.kind == TaskKind::Fatal)
            || self.requires_sim_params()
    }

    fn checks_repeat(&self) -> bool {
        self.lowered()
            .messages()
            .iter()
            .any(|task| task.kind != TaskKind::Fatal)
    }

    fn write_missing_param_log(&self, index: usize, indent: &str, out: &mut String) {
        let message = format!(
            "$simparam(\"{}\"): the simulator supplies no simulation parameter of that name, and the call gives no default\n",
            self.source.sim_params[index].param
        );
        let fallback = "compactc: a $simparam parameter the simulator does not supply, and the call gives no default\n";
        let _ = writeln!(
            out,
            "{indent}compactc_log(handle, compactc_text({}), OSDI_LOG_LVL_FATAL, {});",
            c_string(&message),
            c_string(fallback)
        );
    }

    /// Validate each required name once per callback. Instance setup checks
    /// the module's required inputs before simulation begins. During eval
    /// each executed block contributes the parameters its selected paths read.
    fn write_sim_param_checks(
        &self,
        callback: Callback,
        required: impl IntoIterator<Item = usize>,
        out: &mut String,
    ) {
        for index in required {
            let guard = match callback {
                Callback::Setup(_) => "sim_params != 0".to_owned(),
                Callback::Eval => format!("need_sim_{index} && !in->fatal_reported"),
            };
            let table = callback.sim_params();
            let name = c_string(&self.source.sim_params[index].param);
            let _ = writeln!(
                out,
                "    if ({guard} && compactc_find_param({table}, {name}) == 0) {{"
            );
            self.write_missing_param_log(index, "        ", out);
            let action = match callback {
                Callback::Setup(_) => "res->flags |= OSDI_EVAL_FATAL;",
                Callback::Eval => "in->fatal_reported = true;",
            };
            let _ = writeln!(out, "        {action}");
            let _ = writeln!(out, "    }}");
        }
    }

    /// Writes the function that logs the simulation parameter a default
    /// misses, by one more than its index.
    fn write_log_missing(&self, p: &str, out: &mut String) {
        if !self.params.iter().any(|param| param.simulator) {
            return;
        }
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "static inline void {p}log_missing(void *handle, int missing) {{"
        );
        let _ = writeln!(out, "    (void)handle;");
        let _ = writeln!(out, "    switch (missing) {{");
        for index in 0..self.source.sim_params.len() {
            let _ = writeln!(out, "    case {}:", index + 1);
            self.write_missing_param_log(index, "        ", out);
            let _ = writeln!(out, "        break;");
        }
        let _ = writeln!(out, "    default:");
        let _ = writeln!(out, "        break;");
        let _ = writeln!(out, "    }}");
        let _ = writeln!(out, "}}");
    }

    /// Writes `setup_model` (§3.2): the defaults of the parameters the model
    /// was not given, then the check of their ranges. Instance setup checks
    /// that the simulator supplies all required simulation parameters.
    fn write_setup_model(&self, p: &str, out: &mut String) -> Result<(), Vec<Diagnostic>> {
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "static void {p}setup_model(void *handle, void *model, OsdiSimParas *sim_params, OsdiInitInfo *res) {{"
        );
        let _ = writeln!(out, "    {p}Model *m = model;");
        let _ = writeln!(out, "    (void)handle;");
        let _ = writeln!(out, "    (void)sim_params;");
        let _ = writeln!(
            out,
            "    /* The multiplier of the model, which an instance not given one takes: one device (6.3.6). */"
        );
        let _ = writeln!(out, "    if (!m->given_m) {{");
        let _ = writeln!(out, "        m->p_m = 1.0;");
        let _ = writeln!(out, "    }}");
        if self.params.is_empty() {
            let _ = writeln!(out, "    compactc_report(res, 0, 0u);");
        } else {
            // A fallible default and a range violation can each report an error.
            let capacity = self.params.len()
                + self
                    .params
                    .iter()
                    .filter(|param| !param.default.checks.is_empty())
                    .count();
            let _ = writeln!(out, "    OsdiInitError errors[{capacity}];");
            let _ = writeln!(out, "    uint32_t count = 0u;");
            let _ = writeln!(
                out,
                "    /* The defaults, in the order the parameters are declared: a default may name the parameters before it (3.4). */"
            );
            for param in &self.params {
                if param.simulator {
                    let _ = writeln!(out, "    m->missing_{} = 0;", param.c_name);
                }
                let _ = writeln!(out, "    if (!m->given_{}) {{", param.c_name);
                if param.simulator {
                    let _ = writeln!(out, "        int missing = 0;");
                }
                if !param.default.checks.is_empty() {
                    let _ = writeln!(out, "        int failed = 0;");
                }
                let block = Block {
                    model: self,
                    callback: Callback::Setup(Scope::Model),
                    layout: None,
                    guard: Vec::new(),
                    before: 0,
                    prefix: "d",
                    indent: "        ".to_owned(),
                    used: Used::default(),
                    notes_missing: true,
                };
                let (text, _) = block
                    .write(&[param.default.node], &param.default.checks, "failed = 1")
                    .map_err(|diagnostic| vec![diagnostic])?;
                out.push_str(&text);
                match param.ty {
                    Type::Integer => {
                        let _ = writeln!(
                            out,
                            "        m->p_{} = compactc_to_int(d{});",
                            param.c_name, param.default.node.0
                        );
                    }
                    Type::Real => {
                        let _ = writeln!(
                            out,
                            "        m->p_{} = d{};",
                            param.c_name, param.default.node.0
                        );
                    }
                }
                if param.simulator {
                    let _ = writeln!(out, "        m->missing_{} = missing;", param.c_name);
                }
                if !param.default.checks.is_empty() {
                    let failed = if param.simulator {
                        "failed && missing == 0"
                    } else {
                        "failed"
                    };
                    let _ = writeln!(out, "        if ({failed}) {{");
                    let _ = writeln!(
                        out,
                        "            errors[count].code = OSDI_INIT_OUT_OF_BOUNDS;"
                    );
                    let _ = writeln!(
                        out,
                        "            errors[count++].payload.parameter_id = {}u;",
                        self.table_id(param.id)
                    );
                    let _ = writeln!(out, "        }}");
                }
                let _ = writeln!(out, "    }}");
            }
            let _ = writeln!(
                out,
                "    /* The ranges of the parameters as the model sets them (3.4.2): an instance parameter through its default. */"
            );
            for param in &self.params {
                self.write_range(&param.default, Some(param.id), Scope::Model, out)?;
            }
            let _ = writeln!(out, "    compactc_report(res, errors, count);");
            // An instance may still give an instance parameter:
            // `setup_instance` reports what one misses.
            for param in &self.params {
                if param.simulator && param.scope == Scope::Model {
                    let missing = format!("m->missing_{} != 0", param.c_name);
                    self.write_missing_default(p, &missing, &param.c_name, out);
                }
            }
        }
        let _ = writeln!(out, "}}");
        Ok(())
    }

    /// Writes the fatal report, where `condition` holds, of what the default
    /// of the parameter `name` misses. It follows `compactc_report`, which
    /// writes the flags anew.
    fn write_missing_default(&self, p: &str, condition: &str, name: &str, out: &mut String) {
        let _ = writeln!(out, "    if ({condition}) {{");
        let _ = writeln!(out, "        {p}log_missing(handle, m->missing_{name});");
        let _ = writeln!(out, "        res->flags |= OSDI_EVAL_FATAL;");
        let _ = writeln!(out, "    }}");
    }

    /// Writes `setup_instance` (§3.3), including instance defaults and ranges,
    /// the multiplier, required simulation parameters and `analog initial` values.
    fn write_setup_instance(&self, p: &str, out: &mut String) -> Result<(), Vec<Diagnostic>> {
        let instances = self
            .params
            .iter()
            .filter(|param| param.scope == Scope::Instance)
            .collect::<Vec<_>>();
        let unknowns = self.unknowns().count();
        let asks = self.requires_sim_params();
        let setup = self.setup();
        let checks = &self.lowered().checks().initial;
        let roots: Vec<_> = setup.iter().map(|(node, _)| *node).collect();
        let (setup_text, setup_used) = Block {
            model: self,
            callback: Callback::Setup(Scope::Instance),
            layout: None,
            guard: Vec::new(),
            before: 0,
            prefix: "s",
            indent: "    ".to_owned(),
            used: Used::default(),
            notes_missing: false,
        }
        .write(&roots, checks, "failed = 1")
        .map_err(|diagnostic| vec![diagnostic])?;
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "static void {p}setup_instance(void *handle, void *inst, void *model, double temperature, uint32_t num_terminals, OsdiSimParas *sim_params, OsdiInitInfo *res) {{"
        );
        let _ = writeln!(out, "    {p}Instance *in = inst;");
        let connected = self.connected_ports();
        if connected.is_empty() {
            let _ = writeln!(out, "    (void)num_terminals;");
        }
        if !asks {
            let _ = writeln!(out, "    (void)handle;");
            let _ = writeln!(out, "    (void)sim_params;");
        }
        let _ = writeln!(out, "    in->temperature = temperature;");
        // The terminals are the first nodes, in the order of the source
        // (§5.1.3-§5.1.4): the simulator connected the first `num_terminals`
        // of them, and left the rest open (§3.3).
        for (position, name) in &connected {
            let _ = writeln!(
                out,
                "    in->connected_{name} = ({position}u < num_terminals); /* $port_connected */"
            );
        }
        if self.has_bound_step() {
            let _ = writeln!(
                out,
                "    in->bound_step = INFINITY; /* no step bound before the first evaluation (§5.1.20) */"
            );
        }
        // The multiplier of an instance the line gave none is one: the
        // instance is a single device (6.3.6, Table 9-29).
        let _ = writeln!(
            out,
            "    /* The multiplier of an instance the line gave none is one: a single device (6.3.6). */"
        );
        let _ = writeln!(out, "    if (!in->given_m) {{");
        let _ = writeln!(out, "        in->p_m = 1.0;");
        let _ = writeln!(out, "    }}");
        if self.has_integral_ic() {
            let _ = writeln!(out, "    in->idt_first_time = -1.0;");
        }
        if self.checks_repeat() {
            let _ = writeln!(
                out,
                "    /* No evaluation yet: the rule of the messages compares the solution with the one before, which none is. */"
            );
            if unknowns > 0 {
                let _ = writeln!(out, "    for (uint32_t i = 0u; i < {unknowns}u; i++) {{");
                let _ = writeln!(out, "        in->last_solve[i] = NAN;");
                let _ = writeln!(out, "    }}");
            }
            let _ = writeln!(out, "    in->last_abstime = NAN;");
            let _ = writeln!(out, "    in->repeated = false;");
        }
        if self.logs_fatal_once() {
            let _ = writeln!(out, "    in->fatal_reported = false;");
        }
        // `load_noise` reads what only `eval` under `CALC_NOISE` writes: a
        // host calling it early reads no noise, not uninitialised memory.
        for (index, source) in self.noise().iter().enumerate() {
            let _ = writeln!(out, "    in->noise_argument[{index}] = 0.0;");
            if source.exponent.is_some() {
                let _ = writeln!(out, "    in->noise_exponent[{index}] = 0.0;");
            }
        }
        let loops = self.lowered().loops();
        let mut loop_used = Used::default();
        let mut initial_loops = String::new();
        self.write_loops(&loops.initial, "    ", &mut loop_used, &mut initial_loops)?;
        let mut analog_loops = String::new();
        self.write_loops(&loops.analog, "    ", &mut loop_used, &mut analog_loops)?;
        let loop_checks = loops
            .all
            .iter()
            .any(|entry| !entry.head.checks.is_empty() || !entry.body.checks.is_empty());
        let fallible = !checks.is_empty() || loop_checks;
        // Which pairs are one node, from conditions fixed from here on.
        let pairs = self.lowered().collapsible();
        let conditions: Vec<NodeId> = pairs.iter().filter_map(|pair| pair.when).collect();
        let (collapse_text, collapse_used) = Block {
            model: self,
            callback: Callback::Setup(Scope::Instance),
            layout: None,
            guard: Vec::new(),
            before: 0,
            prefix: "c",
            indent: "    ".to_owned(),
            used: Used::default(),
            notes_missing: false,
        }
        .write(&conditions, &[], "")
        .map_err(|diagnostic| vec![diagnostic])?;
        // A local parameter's range may be the only use of the model data.
        let mut local_checks = String::new();
        let mut uses_model =
            !instances.is_empty() || setup_used.model || collapse_used.model || loop_used.model;
        for local in &self.local_bounds {
            uses_model |= self
                .write_range(local, None, Scope::Instance, &mut local_checks)?
                .model;
        }
        if !uses_model {
            let _ = writeln!(out, "    (void)model;");
        } else {
            let _ = writeln!(out, "    const {p}Model *m = model;");
        }
        if !instances.is_empty() {
            let _ = writeln!(
                out,
                "    /* An instance parameter the instance was not given takes the value of the model, and was given when the model gave it (§3.1, §6.3). */"
            );
            for param in &instances {
                let _ = writeln!(out, "    if (!in->given_{}) {{", param.c_name);
                let _ = writeln!(
                    out,
                    "        in->p_{} = m->p_{};",
                    param.c_name, param.c_name
                );
                let _ = writeln!(out, "    }}");
                let _ = writeln!(
                    out,
                    "    in->given_{} = in->given_{} || m->given_{};",
                    param.c_name, param.c_name, param.c_name
                );
            }
        }
        if fallible {
            let _ = writeln!(out, "    int failed = 0;");
        }
        if !loops.all.is_empty() {
            let _ = writeln!(
                out,
                "    /* The loops that run at setup, and the iterations they took (5.9). */"
            );
            let _ = writeln!(out, "    uint32_t loop_iterations = 0u;");
            let _ = writeln!(out, "    bool loop_overrun = false;");
            out.push_str(&initial_loops);
        }
        if !setup_text.is_empty() {
            let _ = writeln!(
                out,
                "    /* The values the variables hold after their declarations and the `analog initial` blocks, once per instance, after its parameters and its temperature are set (3.2, 5.2.1); `@(initial_step)` blocks among them (5.10.2). */"
            );
            out.push_str(&setup_text);
            for (node, name) in &setup {
                let _ = writeln!(out, "    in->s_{name} = s{};", node.0);
            }
        }
        out.push_str(&analog_loops);
        if !pairs.is_empty() {
            let _ = writeln!(
                out,
                "    /* A pair is one node where its branch is the zero potential source (§5.1.9). */"
            );
            out.push_str(&collapse_text);
            for (index, pair) in pairs.iter().enumerate() {
                let collapsed = match pair.when {
                    Some(condition) => format!("(c{} != 0.0)", condition.0),
                    None => "true".to_owned(),
                };
                let _ = writeln!(out, "    in->collapsed[{index}] = {collapsed};");
            }
        }
        if instances.is_empty() && self.local_bounds.is_empty() {
            let _ = writeln!(out, "    compactc_report(res, 0, 0u);");
        } else {
            let _ = writeln!(out, "    OsdiInitError errors[{}];", instances.len().max(1));
            let _ = writeln!(out, "    uint32_t count = 0u;");
            let _ = writeln!(
                out,
                "    /* The ranges of the instance parameters as the instance sets them (3.4.2). */"
            );
            for param in &instances {
                self.write_range(&param.default, Some(param.id), Scope::Instance, out)?;
            }
            out.push_str(&local_checks);
            let _ = writeln!(out, "    compactc_report(res, errors, count);");
        }
        if fallible {
            let _ = writeln!(out, "    if (failed) res->flags |= OSDI_EVAL_FATAL;");
        }
        if !loops.all.is_empty() {
            let message = format!(
                "a loop of the model did not end within {} iterations\n",
                ad::MAX_RUNTIME_ITERATIONS
            );
            let _ = writeln!(out, "    if (loop_overrun) {{");
            let _ = writeln!(
                out,
                "        compactc_log(handle, compactc_text({}), OSDI_LOG_LVL_FATAL, \"compactc: a loop of the model did not end\\n\");",
                c_string(&message)
            );
            let _ = writeln!(out, "        res->flags |= OSDI_EVAL_FATAL;");
            let _ = writeln!(out, "    }}");
        }
        for param in instances.iter().filter(|param| param.simulator) {
            // Given now says that the instance or the model gave it.
            let name = &param.c_name;
            let condition = format!("!in->given_{name} && m->missing_{name} != 0");
            self.write_missing_default(p, &condition, name, out);
        }
        let required = self
            .source
            .sim_params
            .iter()
            .enumerate()
            .filter_map(|(index, param)| param.required.then_some(index));
        self.write_sim_param_checks(Callback::Setup(Scope::Instance), required, out);
        let _ = writeln!(out, "}}");
        Ok(())
    }

    /// Writes `loops` as C loops of `setup_instance`. Each iteration reads
    /// the state `lv` of the variables the loop assigns, and replaces it.
    fn write_loops(
        &self,
        loops: &[usize],
        indent: &str,
        used: &mut Used,
        out: &mut String,
    ) -> Result<(), Vec<Diagnostic>> {
        for &id in loops {
            let entry = &self.lowered().loops().all[id];
            let Some(test) = entry.test else { continue };
            let inner = format!("{indent}    ");
            let deeper = format!("{inner}    ");
            // Every region declares its nodes under a prefix of its own: the
            // regions stand in the scope of the setup values, and those of
            // the guards in the scopes of one another.
            let block = |prefix: &str,
                         indent: &str,
                         used: &mut Used,
                         roots: &[NodeId],
                         checks: &[NodeId]| {
                let (text, read) = Block {
                    model: self,
                    callback: Callback::Setup(Scope::Instance),
                    layout: None,
                    guard: Vec::new(),
                    before: 0,
                    prefix,
                    indent: indent.to_owned(),
                    used: Used::default(),
                    notes_missing: false,
                }
                .write(roots, checks, "failed = 1")
                .map_err(|diagnostic| vec![diagnostic])?;
                used.model |= read.model;
                Ok::<_, Vec<Diagnostic>>(text)
            };
            let _ = writeln!(out, "{indent}{{");
            for var in &entry.vars {
                let _ = writeln!(out, "{inner}double lv{id}_{};", var.var.0);
            }
            let _ = writeln!(out, "{inner}bool run{id};");
            let count = matches!(test, LoopTest::Repeat(_)).then(|| test.node());
            if count.is_some() {
                let _ = writeln!(out, "{inner}double count{id};");
                let _ = writeln!(out, "{inner}double turn{id} = 1.0;");
            }
            // Each condition is tested before what follows it is computed,
            // and the values before the loop and the count only where the
            // loop is reached.
            let _ = writeln!(out, "{inner}run{id} = false;");
            for var in &entry.vars {
                let _ = writeln!(out, "{inner}lv{id}_{} = 0.0;", var.var.0);
            }
            if count.is_some() {
                let _ = writeln!(out, "{inner}count{id} = 0.0;");
            }
            let _ = writeln!(out, "{inner}{{");
            let mut depth = deeper.clone();
            for (level, &(node, when_true)) in entry.guards.iter().enumerate() {
                let prefix = format!("loop{id}g{level}_");
                out.push_str(&block(&prefix, &depth, used, &[node], &[])?);
                let relation = if when_true { "!=" } else { "==" };
                let _ = writeln!(out, "{depth}if ({prefix}{} {relation} 0.0) {{", node.0);
                depth.push_str("    ");
            }
            let roots: Vec<NodeId> = entry
                .vars
                .iter()
                .map(|var| var.entry)
                .chain(count)
                .collect();
            let before = format!("loop{id}e_");
            out.push_str(&block(&before, &depth, used, &roots, &[])?);
            for var in &entry.vars {
                let _ = writeln!(
                    out,
                    "{depth}lv{id}_{} = {before}{};",
                    var.var.0, var.entry.0
                );
            }
            if let Some(count) = count {
                let _ = writeln!(out, "{depth}count{id} = {before}{};", count.0);
            }
            let _ = writeln!(out, "{depth}run{id} = true;");
            for _ in &entry.guards {
                depth.truncate(depth.len() - 4);
                let _ = writeln!(out, "{depth}}}");
            }
            let _ = writeln!(out, "{inner}}}");
            let more = if count.is_some() {
                format!(" && turn{id} <= count{id}")
            } else {
                String::new()
            };
            let _ = writeln!(out, "{inner}while (run{id} && !loop_overrun{more}) {{");
            self.write_loops(&entry.head.loops, &deeper, used, out)?;
            let _ = writeln!(out, "{deeper}if (loop_overrun) break;");
            let condition = matches!(test, LoopTest::While(_)).then(|| test.node());
            if let Some(condition) = condition {
                let roots: Vec<NodeId> = std::iter::once(condition)
                    .chain(entry.vars.iter().map(|var| var.tested))
                    .collect();
                let nested = format!("{deeper}    ");
                let _ = writeln!(out, "{deeper}{{");
                let head = format!("loop{id}h_");
                out.push_str(&block(&head, &nested, used, &roots, &entry.head.checks)?);
                let _ = writeln!(out, "{nested}if ({head}{} == 0.0) {{", condition.0);
                for var in &entry.vars {
                    let _ = writeln!(
                        out,
                        "{nested}    lv{id}_{} = {head}{};",
                        var.var.0, var.tested.0
                    );
                }
                let _ = writeln!(out, "{nested}    break;");
                let _ = writeln!(out, "{nested}}}");
                let _ = writeln!(out, "{deeper}}}");
            }
            let _ = writeln!(
                out,
                "{deeper}if (loop_iterations == {}u) {{ loop_overrun = true; break; }}",
                ad::MAX_RUNTIME_ITERATIONS
            );
            let _ = writeln!(out, "{deeper}loop_iterations++;");
            self.write_loops(&entry.body.loops, &deeper, used, out)?;
            let _ = writeln!(out, "{deeper}if (loop_overrun) break;");
            let roots: Vec<NodeId> = entry.vars.iter().map(|var| var.next).collect();
            let nested = format!("{deeper}    ");
            let _ = writeln!(out, "{deeper}{{");
            let body = format!("loop{id}b_");
            out.push_str(&block(&body, &nested, used, &roots, &entry.body.checks)?);
            for var in &entry.vars {
                let _ = writeln!(out, "{nested}lv{id}_{} = {body}{};", var.var.0, var.next.0);
            }
            let _ = writeln!(out, "{deeper}}}");
            if count.is_some() {
                let _ = writeln!(out, "{deeper}turn{id} += 1.0;");
            }
            let _ = writeln!(out, "{inner}}}");
            for var in &entry.vars {
                let _ = writeln!(out, "{inner}in->loop_{id}_{0} = lv{id}_{0};", var.var.0);
            }
            let _ = writeln!(out, "{indent}}}");
        }
        Ok(())
    }

    /// Writes `eval` (§3.4): the `$limit` calls, each once; the residuals
    /// of the unknowns, the entries of the Jacobian, the arguments of the
    /// noise sources and the terms of the limiting right-hand side, those
    /// the flags ask for, each multiplied by the multiplier of the instance
    /// (6.3.6); then the messages of the tasks, where the rule lets them
    /// report; and the fatal flag where a simulation parameter is missing.
    fn write_eval(
        &self,
        layout: &Layout,
        p: &str,
        lim_base: usize,
        out: &mut String,
    ) -> Result<(), Diagnostic> {
        let jacobian = self.dag.jacobian();
        let nodes = self
            .unknowns()
            .map(|(index, node)| (index, jacobian.residual(node).cloned()))
            .collect::<Vec<_>>();
        let messages = self.lowered().messages();
        // For each `$limit` call, by state slot, the derivative of every
        // residual that reads it: what the change the limiting function
        // made is multiplied by in the right-hand side of §2.4.
        let gradients: Vec<Vec<(usize, Residual)>> = (0..self.limits().len())
            .map(|slot| {
                self.unknowns()
                    .filter_map(|(index, row)| {
                        jacobian
                            .limit_gradient(slot, row)
                            .cloned()
                            .map(|gradient| (index, gradient))
                    })
                    .collect()
            })
            .collect();
        let roots = nodes
            .iter()
            .filter_map(|(_, residual)| residual.as_ref())
            .flat_map(|residual| {
                [residual.static_part, residual.charge]
                    .into_iter()
                    .flatten()
            })
            .chain(
                jacobian
                    .entries()
                    .iter()
                    .flat_map(|entry| [entry.static_part, entry.charge].into_iter().flatten()),
            )
            .chain(gradients.iter().flatten().flat_map(|(_, gradient)| {
                [gradient.static_part, gradient.charge]
                    .into_iter()
                    .flatten()
            }))
            .collect::<Vec<_>>();
        let checks = self.lowered().checks();
        // The checks of the table partials that only `reader` needs.
        let slopes = |reader: SlopeReader| -> Vec<NodeId> {
            let read = checks.slopes.iter().filter(|(by, _)| *by == reader);
            read.map(|&(_, check)| check).collect()
        };
        let noise = self.noise();
        let mut block = Block {
            model: self,
            callback: Callback::Eval,
            layout: Some(layout),
            guard: Vec::new(),
            before: 0,
            prefix: "v",
            indent: "    ".to_owned(),
            used: Used::default(),
            notes_missing: false,
        };
        let mut functions = String::new();
        let mut text = block.functions(&mut functions)?;
        // The `$limit` calls run ahead of every value that reads one.
        let mut limit_text = String::new();
        let noise_only = self.noise_only_limits(&roots);
        self.write_limits(
            &mut block,
            lim_base,
            &gradients,
            &noise_only,
            &mut limit_text,
        )?;
        // What follows runs once the values are computed.
        block.before = usize::MAX;
        layout.statements(
            "checks",
            &checks.analog,
            &mut functions,
            &mut text,
            |chunk, out| block.write_checks(chunk, "    ", out),
        )?;
        let mut repeat_check = String::new();
        if self.checks_repeat() {
            let unknowns: Vec<_> = self.unknowns().map(|(index, _)| index).collect();
            self.write_repeat_check(&unknowns, &mut repeat_check);
            block.used.nodes.extend(unknowns);
        }
        let mut task_text = String::new();
        for message in messages {
            self.write_task(&mut block, message, p, &mut task_text)?;
        }
        // The step bound of `$bound_step` (§5.1.20): every evaluation starts
        // with no bound, and each call whose conditions hold lowers it.
        let steps = self.lowered().bound_steps();
        let mut bound_text = String::new();
        layout.statements(
            "bounds",
            steps,
            &mut functions,
            &mut bound_text,
            |chunk, out| {
                for step in chunk {
                    self.write_bound_step(&mut block, step, out)?;
                }
                Ok(())
            },
        )?;
        let scaled = self
            .opvars
            .iter()
            .any(|opvar| opvar.multiplicity != Multiplicity::None)
            || !noise.is_empty()
            || !jacobian.entries().is_empty()
            || nodes.iter().any(|(_, residual)| residual.is_some());
        // What a residual or an entry holds, multiplied by the multiplier: m
        // devices in parallel draw m times the current and the charge.
        let value = |block: &mut Block<'_>, part: Option<NodeId>| match part {
            None => Ok::<_, Diagnostic>("0.0".to_owned()),
            Some(part) if scaled => Ok(format!("mfactor * {}", block.value(part)?)),
            Some(part) => block.value(part),
        };
        let stores = |block: &mut Block<'_>,
                      flag: &str,
                      field: &str,
                      part: &dyn Fn(&Option<Residual>) -> Option<NodeId>| {
            let mut text = String::new();
            if nodes.iter().any(|(_, residual)| part(residual).is_some()) {
                let _ = writeln!(text, "    if ((info->flags & {flag}) != 0u) {{");
                for (index, residual) in &nodes {
                    if part(residual).is_some() {
                        let _ = writeln!(
                            text,
                            "        in->{field}[{index}] = {};",
                            value(block, part(residual))?
                        );
                    }
                }
                let _ = writeln!(text, "    }}");
            }
            Ok::<_, Diagnostic>(text)
        };
        text.push_str(&stores(
            &mut block,
            "OSDI_CALC_RESIST_RESIDUAL",
            "resist_residual",
            &|residual| residual.as_ref().and_then(|r| r.static_part),
        )?);
        text.push_str(&stores(
            &mut block,
            "OSDI_CALC_REACT_RESIDUAL",
            "react_residual",
            &|residual| residual.as_ref().and_then(|r| r.charge),
        )?);
        // The terms of the limiting right-hand side (§2.4, §6.5.7-§6.5.8):
        // for each call, the derivative of the residual of the row with
        // respect to the call times the change the limiting function made,
        // zero where the call did not run.
        if self.has_limits() {
            for (flag, field, charge, reader) in [
                (
                    "OSDI_CALC_RESIST_LIM_RHS",
                    "resist_limit_rhs",
                    false,
                    SlopeReader::ResistiveLimit,
                ),
                (
                    "OSDI_CALC_REACT_LIM_RHS",
                    "react_limit_rhs",
                    true,
                    SlopeReader::ReactiveLimit,
                ),
            ] {
                let mut stores = String::new();
                for (index, _) in &nodes {
                    let terms: Vec<(NodeId, usize)> = gradients
                        .iter()
                        .enumerate()
                        .filter_map(|(slot, rows)| {
                            let (_, gradient) = rows.iter().find(|(row, _)| row == index)?;
                            let part = if charge {
                                gradient.charge
                            } else {
                                gradient.static_part
                            }?;
                            Some((part, self.limits()[slot].node.0))
                        })
                        .collect();
                    if terms.is_empty() {
                        continue;
                    }
                    let mut sum = Vec::with_capacity(terms.len());
                    for (part, call) in terms {
                        sum.push(format!("{} * dlim{call}", block.value(part)?));
                    }
                    let sum = sum.join(" + ");
                    let _ = writeln!(stores, "        in->{field}[{index}] = mfactor * ({sum});");
                }
                if !stores.is_empty() {
                    let _ = writeln!(text, "    if ((info->flags & {flag}) != 0u) {{");
                    block.write_checks(&slopes(reader), "        ", &mut text)?;
                    text.push_str(&stores);
                    let _ = writeln!(text, "    }}");
                }
            }
        }
        // Every entry is stored, zero where it has no resistive part, as
        // `load_jacobian_tran` adds `jacobian_resist` for all of them.
        if !jacobian.entries().is_empty() {
            let _ = writeln!(
                text,
                "    if ((info->flags & OSDI_CALC_RESIST_JACOBIAN) != 0u) {{"
            );
            block.write_checks(
                &slopes(SlopeReader::ResistiveJacobian),
                "        ",
                &mut text,
            )?;
            for (index, entry) in jacobian.entries().iter().enumerate() {
                let _ = writeln!(
                    text,
                    "        in->jacobian_resist[{index}] = {};",
                    value(&mut block, entry.static_part)?
                );
            }
            let _ = writeln!(text, "    }}");
            let _ = writeln!(
                text,
                "    if ((info->flags & OSDI_CALC_REACT_JACOBIAN) != 0u) {{"
            );
            block.write_checks(
                &slopes(SlopeReader::ReactiveJacobian),
                "        ",
                &mut text,
            )?;
            for (index, entry) in jacobian.entries().iter().enumerate() {
                let _ = writeln!(
                    text,
                    "        in->jacobian_react[{index}] = {};",
                    value(&mut block, entry.charge)?
                );
            }
            let _ = writeln!(text, "    }}");
        }
        if !noise.is_empty() {
            let _ = writeln!(text, "    if ((info->flags & OSDI_CALC_NOISE) != 0u) {{");
            layout.statements(
                "noise_checks",
                &checks.noise,
                &mut functions,
                &mut text,
                |chunk, out| block.write_checks(chunk, "        ", out),
            )?;
            for (index, source) in noise.iter().enumerate() {
                // The noise power of m devices in parallel is m times ours.
                let argument = block.value(source.argument)?;
                let _ = writeln!(
                    text,
                    "        in->noise_argument[{index}] = mfactor * {argument};"
                );
                if let Some(exponent) = source.exponent {
                    let exponent = block.value(exponent)?;
                    let _ = writeln!(text, "        in->noise_exponent[{index}] = {exponent};");
                }
            }
            let _ = writeln!(text, "    }}");
        }
        if !self.opvars.is_empty() {
            let _ = writeln!(text, "    if ((info->flags & OSDI_CALC_OP) != 0u) {{");
            for (position, opvar) in self.opvars.iter().enumerate() {
                let node = block.value(opvar.value)?;
                let value = match opvar.multiplicity {
                    Multiplicity::None => node,
                    Multiplicity::Multiply => format!("mfactor * {node}"),
                    Multiplicity::Divide => format!("{node} / mfactor"),
                };
                let value = match opvar.ty {
                    Type::Integer => format!("compactc_to_int({value})"),
                    Type::Real => value,
                };
                let _ = writeln!(text, "        in->op_{position} = {value};");
            }
            let _ = writeln!(text, "    }}");
        }
        let used = block.used;
        // What the functions of the values are given.
        let _ = writeln!(out);
        let _ = writeln!(out, "typedef struct {p}Eval {{");
        let _ = writeln!(out, "    const {p}Model *m;");
        let _ = writeln!(out, "    {p}Instance *in;");
        let _ = writeln!(out, "    const OsdiSimInfo *info;");
        if !nodes.is_empty() {
            let _ = writeln!(
                out,
                "    double n[{}]; /* the local unknowns */",
                nodes.len()
            );
        }
        if !layout.slots.is_empty() {
            let _ = writeln!(out, "    double *value; /* the values of eval */");
            let _ = writeln!(out, "    bool *computed;");
        }
        for call in self.limits() {
            let _ = writeln!(out, "    double lim{}; /* a limited value */", call.node.0);
        }
        if self.has_integral_ic() {
            let _ = writeln!(out, "    double initial_step_size;");
            let _ = writeln!(out, "    bool seeding_history;");
        }
        let _ = writeln!(out, "    int first_repeat;");
        let _ = writeln!(out, "    bool before_fatal;");
        if !checks.table_errors.is_empty() {
            let _ = writeln!(out, "    bool table_error;");
        }
        for id in &used.required_sim_params {
            let _ = writeln!(out, "    bool need_sim_{id};");
        }
        let _ = writeln!(out, "}} {p}Eval;");
        out.push_str(&functions);
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "static uint32_t {p}eval(void *handle, void *inst, void *model, OsdiSimInfo *info) {{"
        );
        let _ = writeln!(out, "    {p}Instance *in = inst;");
        if messages.is_empty() && used.required_sim_params.is_empty() {
            let _ = writeln!(out, "    (void)handle;");
        }
        let _ = writeln!(out, "    uint32_t flags = 0u; /* §6.6 */");
        if !steps.is_empty() {
            let _ = writeln!(
                out,
                "    in->bound_step = INFINITY; /* $bound_step: no bound unless a call of this evaluation sets one (§5.1.20) */"
            );
        }
        if scaled {
            let _ = writeln!(
                out,
                "    const double mfactor = in->p_m; /* the multiplier of the instance: currents, charges and noise scale with it (6.3.6) */"
            );
        }
        if !used.nodes.is_empty() {
            let _ = writeln!(
                out,
                "    const double *solve = info->prev_solve; /* §5.10.3 */"
            );
            for index in &used.nodes {
                let _ = writeln!(
                    out,
                    "    const double n{index} = solve[in->node_mapping[{index}]];"
                );
            }
        }
        out.push_str(&repeat_check);
        let _ = writeln!(out, "    {p}Eval context = {{0}};");
        let _ = writeln!(out, "    {p}Eval *const c = &context;");
        let _ = writeln!(out, "    c->m = model;");
        let _ = writeln!(out, "    c->in = in;");
        let _ = writeln!(out, "    c->info = info;");
        if self.has_integral_ic() {
            // ngspice calls eval once, with INIT_LIM, at time zero under
            // uic. An ordinary transient OP also iterates there without
            // INIT_LIM. Both paths mark the first history load ANALYSIS_IC.
            out.push_str(
                r"    if ((info->flags & OSDI_ANALYSIS_TRAN) != 0u) {
        const double t = info->abstime;
        if (t == 0.0) {
            in->idt_first_time = (info->flags & OSDI_INIT_LIM) ? -1.0 : 0.0;
        } else {
            if ((info->flags & OSDI_ANALYSIS_IC) && (in->idt_first_time < 0.0 || t <= in->idt_first_time)) {
                c->seeding_history = true;
                in->idt_first_time = t;
            }
            if (t <= in->idt_first_time) {
                c->initial_step_size = t;
                in->idt_first_time = t;
            }
        }
    }
",
            );
        }
        for index in &used.nodes {
            let _ = writeln!(out, "    c->n[{index}] = n{index};");
        }
        if self.checks_repeat() {
            let _ = writeln!(out, "    c->first_repeat = first_repeat;");
        }
        if used.before_fatal {
            let _ = writeln!(out, "    const bool before_fatal = !in->fatal_reported;");
            let _ = writeln!(out, "    c->before_fatal = before_fatal;");
        }
        // The values are scratch of this call, so that an instance holds
        // none and concurrent evaluations share none.
        if !layout.slots.is_empty() {
            let slots = layout.slots.len();
            let _ = writeln!(out, "    double value[{slots}];");
            let _ = writeln!(out, "    bool computed[{slots}] = {{false}};");
            let _ = writeln!(out, "    c->value = value;");
            let _ = writeln!(out, "    c->computed = computed;");
        }
        out.push_str(&limit_text);
        out.push_str(&text);
        out.push_str(&task_text);
        if !steps.is_empty() {
            let _ = writeln!(
                out,
                "    if ((info->flags & OSDI_ANALYSIS_TRAN) != 0u) {{ /* $bound_step is ignored outside a time-domain analysis (9.17.2) */"
            );
            out.push_str(&bound_text);
            let _ = writeln!(out, "    }}");
        }
        for id in &used.required_sim_params {
            let _ = writeln!(out, "    const bool need_sim_{id} = c->need_sim_{id};");
        }
        self.write_sim_param_checks(Callback::Eval, used.required_sim_params, out);
        if !checks.table_errors.is_empty() {
            let _ = writeln!(out, "    if (c->table_error) compactc_table_error(handle);");
        }
        if self.logs_fatal_once() {
            let _ = writeln!(out, "    if (in->fatal_reported) flags |= OSDI_EVAL_FATAL;");
        }
        let _ = writeln!(out, "    return flags;");
        let _ = writeln!(out, "}}");
        Ok(())
    }

    /// Writes the `$limit` calls, each once and in the order of its state
    /// slot: where the conditions that lead to the call hold, its access
    /// function and its arguments are computed, and with `ENABLE_LIM`
    /// (§6.5.9) and a callback the simulator wrote, the callback gives the
    /// value every expression reads; it is given the value of the access
    /// function, the value of the state slot and the arguments, with
    /// `INIT_LIM` (§6.5.10) as its `init`. The value goes back into the
    /// slot of `next_state` (§5.10.5), and the flag of §6.6.1 is added when
    /// the callback says it limited. Otherwise the call gives the value of
    /// the access function and touches no state. A call that does not run
    /// under limiting keeps the value of its state slot; its local value is
    /// zero, which nothing reads, with a change of zero, which adds
    /// nothing. The table is the library's: the module's entries start at
    /// `lim_base`, while the state slots are its own. Gives what the calls
    /// read.
    fn write_limits(
        &self,
        block: &mut Block<'_>,
        lim_base: usize,
        gradients: &[Vec<(usize, Residual)>],
        noise_only: &[bool],
        out: &mut String,
    ) -> Result<(), Diagnostic> {
        for (slot, call) in self.limits().iter().enumerate() {
            let NodeKind::Limit {
                function,
                value,
                args,
                ..
            } = &self.lowered()[call.node].kind
            else {
                unreachable!("a `$limit` call is a Limit node")
            };
            let node = call.node.0;
            let entry = lim_base + slot;
            let name = function.as_str();
            let _ = writeln!(out);
            let _ = writeln!(
                out,
                "    c->lim{node} = 0.0; /* $limit({name}): the value every expression reads */"
            );
            // A call read only by operating-point outputs has state but no RHS term.
            let has_rhs = !gradients[slot].is_empty();
            if has_rhs {
                let _ = writeln!(
                    out,
                    "    double dlim{node} = 0.0; /* the change the limiting function made (§2.4) */"
                );
            }
            // A guard leaves the block below ahead of its write: carry the
            // slot over first, so that it is defined when the simulator's
            // two state buffers differ (§5.10.5).
            if !call.conditions.is_empty() || noise_only[slot] {
                let _ = writeln!(
                    out,
                    "    if ((info->flags & OSDI_ENABLE_LIM) != 0u && OSDI_LIM_TABLE[{entry}].func_ptr != 0 && info->prev_state != 0 && info->next_state != 0) {{ info->next_state[in->state_idx[{slot}]] = info->prev_state[in->state_idx[{slot}]]; }}"
                );
            }
            let _ = writeln!(out, "    do {{ /* $limit({name}), state slot {slot} */");
            // A call that noise alone reads is part of the noise arguments,
            // which are computed under their flag (§6.5.5).
            if noise_only[slot] {
                let _ = writeln!(
                    out,
                    "        if ((info->flags & OSDI_CALC_NOISE) == 0u) break;"
                );
            }
            // Short-circuit the path in source order, as the tasks and the
            // step bounds do: the call runs where every condition holds.
            for &(condition, when_true) in &call.conditions {
                let condition = block.value(condition)?;
                let skip_if = if when_true { "==" } else { "!=" };
                let _ = writeln!(out, "        if ({condition} {skip_if} 0.0) break;");
            }
            // Each is held in a local, named for its node, for the callback.
            let mut locals = BTreeSet::new();
            for operand in std::iter::once(*value).chain(args.iter().copied()) {
                if locals.insert(operand) {
                    let text = block.value(operand)?;
                    let _ = writeln!(out, "        const double a{} = {text};", operand.0);
                }
            }
            let _ = writeln!(out, "        c->lim{node} = a{};", value.0);
            let _ = writeln!(
                out,
                "        if ((info->flags & OSDI_ENABLE_LIM) != 0u && OSDI_LIM_TABLE[{entry}].func_ptr != 0 && info->prev_state != 0 && info->next_state != 0) {{ /* §6.5.9; §4.2.2: no callback, no limiting */"
            );
            let _ = writeln!(out, "            bool limited = false;");
            // §4.2 names the stored value before the current one, and its
            // worked example of §8 passes the current value third, which is
            // what ngspice 47 reads (measured, 2026-12-28).
            let _ = write!(
                out,
                "            c->lim{node} = ((OsdiLimFn{})OSDI_LIM_TABLE[{entry}].func_ptr)((info->flags & OSDI_INIT_LIM) != 0u, &limited, a{}, info->prev_state[in->state_idx[{slot}]]",
                args.len(), value.0
            );
            for arg in args {
                let _ = write!(out, ", a{}", arg.0);
            }
            let _ = writeln!(out, ");");
            if has_rhs {
                let _ = writeln!(out, "            dlim{node} = c->lim{node} - a{};", value.0);
            }
            let _ = writeln!(
                out,
                "            if (limited) {{ flags |= OSDI_EVAL_LIM; }} /* §6.6.1 */"
            );
            let _ = writeln!(
                out,
                "            info->next_state[in->state_idx[{slot}]] = c->lim{node};"
            );
            let _ = writeln!(out, "        }}");
            let _ = writeln!(out, "    }} while (0);");
        }
        Ok(())
    }

    /// Which `$limit` calls, by state slot, only the noise arguments read:
    /// those run where noise is computed. A call that `eval` reads anywhere
    /// else, or nowhere at all, runs without that guard. `roots` are what
    /// the residuals, the Jacobian and the limiting right-hand side read.
    fn noise_only_limits(&self, roots: &[NodeId]) -> Vec<bool> {
        let lowered = self.lowered();
        let checks = lowered.checks();
        let mut elsewhere = roots.to_vec();
        elsewhere.extend_from_slice(&checks.analog);
        elsewhere.extend(self.opvars.iter().map(|opvar| opvar.value));
        elsewhere.extend(lowered.task_roots());
        let mut noise = checks.noise.to_vec();
        for source in self.noise() {
            noise.push(source.argument);
            noise.extend(source.exponent);
        }
        let (mut read_elsewhere, mut read_by_noise) = (BTreeSet::new(), BTreeSet::new());
        self.mark_dependencies(&mut read_elsewhere, elsewhere);
        self.mark_dependencies(&mut read_by_noise, noise);
        // A call reads only calls of earlier slots, so one reverse pass
        // settles what each call reads in turn.
        let mut noise_only = vec![false; self.limits().len()];
        for (slot, call) in self.limits().iter().enumerate().rev() {
            noise_only[slot] =
                read_by_noise.contains(&call.node) && !read_elsewhere.contains(&call.node);
            let mut reads = lowered[call.node].kind.operands();
            reads.extend(call.conditions.iter().map(|&(node, _)| node));
            let seen = if noise_only[slot] {
                &mut read_by_noise
            } else {
                &mut read_elsewhere
            };
            self.mark_dependencies(seen, reads);
        }
        noise_only
    }

    /// Only the first repeat of time and all local unknowns enables ordinary
    /// tasks. OSDI v0.3 does not identify accepted simulation points.
    fn write_repeat_check(&self, unknowns: &[usize], out: &mut String) {
        let _ = writeln!(out, "    int same = (info->abstime == in->last_abstime);");
        for index in unknowns {
            let _ = writeln!(
                out,
                "    same = same && (n{index} == in->last_solve[{index}]);"
            );
            let _ = writeln!(out, "    in->last_solve[{index}] = n{index};");
        }
        let _ = writeln!(out, "    in->last_abstime = info->abstime;");
        let _ = writeln!(out, "    const int first_repeat = same && !in->repeated;");
        let _ = writeln!(out, "    in->repeated = same;");
    }

    /// A `$bound_step` (§5.1.20): where the conditions that lead to it hold,
    /// its argument lowers the step bound of the instance. Every evaluation
    /// of a time-domain analysis runs it; no rule of repeat applies.
    fn write_bound_step(
        &self,
        block: &mut Block<'_>,
        step: &ad::BoundStep,
        out: &mut String,
    ) -> Result<(), Diagnostic> {
        let _ = writeln!(out, "    do {{ /* $bound_step */");
        for &(condition, when_true) in &step.conditions {
            let value = block.value(condition)?;
            let skip_if = if when_true { "==" } else { "!=" };
            let _ = writeln!(out, "        if ({value} {skip_if} 0.0) break;");
        }
        let value = block.value(step.bound)?;
        let _ = writeln!(out, "        const double step = {value};");
        block.write_checks(&step.checks, "        ", out)?;
        // A negative step and one that is not a number bind nothing.
        let _ = writeln!(
            out,
            "        if (step >= 0.0 && step < c->in->bound_step) c->in->bound_step = step;"
        );
        let _ = writeln!(out, "    }} while (0);");
        Ok(())
    }

    fn write_task(
        &self,
        block: &mut Block<'_>,
        message: &Message,
        p: &str,
        out: &mut String,
    ) -> Result<(), Diagnostic> {
        let skip = if message.kind == TaskKind::Fatal {
            "in->fatal_reported"
        } else {
            "!first_repeat"
        };
        let _ = writeln!(out, "    do {{ /* {} */", message.kind.as_str());
        let _ = writeln!(out, "        if ({skip}) break;");
        // Short-circuit the path in source order: a condition is computed
        // only where those before it lead to it.
        for &(condition, when_true) in &message.conditions {
            let value = block.value(condition)?;
            let skip_if = if when_true { "==" } else { "!=" };
            let _ = writeln!(out, "        if ({value} {skip_if} 0.0) break;");
        }
        let level = match message.kind {
            TaskKind::Strobe | TaskKind::Display | TaskKind::Write => Some("OSDI_LOG_LVL_DISPLAY"),
            TaskKind::Info => Some("OSDI_LOG_LVL_INFO"),
            TaskKind::Warning => Some("OSDI_LOG_LVL_WARN"),
            TaskKind::Error => Some("OSDI_LOG_LVL_ERR"),
            TaskKind::Fatal => Some("OSDI_LOG_LVL_FATAL"),
            // Lowered to nothing: the interface carries no discontinuity.
            TaskKind::Discontinuity | TaskKind::Finish | TaskKind::Stop => None,
        };
        for node in message.arguments().collect::<BTreeSet<_>>() {
            let value = block.value(node)?;
            let _ = writeln!(out, "        const double a{} = {value};", node.0);
        }
        block.write_checks(&message.checks, "        ", out)?;
        if let Some(level) = level {
            write_task_text(message, level, p, "        ", out);
        }
        match message.kind {
            TaskKind::Finish => {
                let _ = writeln!(out, "        flags |= OSDI_EVAL_FINISH;");
            }
            TaskKind::Stop => {
                let _ = writeln!(out, "        flags |= OSDI_EVAL_STOP;");
            }
            TaskKind::Fatal => {
                let _ = writeln!(out, "        in->fatal_reported = true;");
            }
            _ => {}
        }
        let _ = writeln!(out, "    }} while (0);");
        Ok(())
    }

    /// Writes the loads (§3.5-§3.14): the residuals into the right-hand side
    /// through the node mapping, the SPICE right-hand side with the terms
    /// of the limiting right-hand side, the loads of those terms alone, and
    /// the entries of the Jacobian into the matrices the simulator addresses.
    fn write_loads(&self, p: &str, out: &mut String) {
        let jacobian = self.dag.jacobian();
        let nodes = self
            .unknowns()
            .map(|(index, node)| (index, node, jacobian.residual(node).cloned()))
            .collect::<Vec<_>>();
        let entries = jacobian.entries();
        let row = |index: usize| {
            entries
                .iter()
                .enumerate()
                .filter(|(_, entry)| self.unknown(entry.row) == Some(index))
                .collect::<Vec<_>>()
        };
        // Which residuals read a `$limit` call through each part: their
        // rows carry a term of the limiting right-hand side.
        let slots = self.limits().len();
        let reads_limit = |unknown: Unknown, charge: bool| {
            (0..slots).any(|slot| {
                jacobian
                    .limit_gradient(slot, unknown)
                    .is_some_and(|gradient| {
                        if charge {
                            gradient.charge.is_some()
                        } else {
                            gradient.static_part.is_some()
                        }
                    })
            })
        };
        self.write_load_noise(p, out);
        for (name, field, reactive) in [
            ("load_residual_resist", "resist_residual", false),
            ("load_residual_react", "react_residual", true),
        ] {
            let _ = writeln!(out);
            let _ = writeln!(
                out,
                "static void {p}{name}(void *inst, void *model, double *dst) {{"
            );
            if nodes.iter().any(|(_, _, residual)| {
                residual.as_ref().is_some_and(|r| {
                    (reactive && r.charge.is_some()) || (!reactive && r.static_part.is_some())
                })
            }) {
                let _ = writeln!(out, "    const {p}Instance *in = inst;");
                let _ = writeln!(out, "    (void)model;");
                for (index, _, residual) in &nodes {
                    let part =
                        residual.as_ref().and_then(
                            |r| {
                                if reactive {
                                    r.charge
                                } else {
                                    r.static_part
                                }
                            },
                        );
                    if part.is_some() {
                        let _ = writeln!(
                            out,
                            "    dst[in->node_mapping[{index}]] += in->{field}[{index}];"
                        );
                    }
                }
            } else {
                let _ = writeln!(out, "    (void)inst;");
                let _ = writeln!(out, "    (void)model;");
                let _ = writeln!(out, "    (void)dst;");
            }
            let _ = writeln!(out, "}}");
        }
        // The terms of the limiting right-hand side alone (§3.8-§3.9), from
        // what `eval` stored, for the rows whose residual reads a `$limit`
        // call through that part.
        if self.has_limits() {
            for (name, field, charge) in [
                ("load_limit_rhs_resist", "resist_limit_rhs", false),
                ("load_limit_rhs_react", "react_limit_rhs", true),
            ] {
                let rows: Vec<usize> = self
                    .unknowns()
                    .filter(|&(_, unknown)| reads_limit(unknown, charge))
                    .map(|(index, _)| index)
                    .collect();
                let _ = writeln!(out);
                let _ = writeln!(
                    out,
                    "static void {p}{name}(void *inst, void *model, double *dst) {{"
                );
                if rows.is_empty() {
                    let _ = writeln!(out, "    (void)inst;");
                    let _ = writeln!(out, "    (void)model;");
                    let _ = writeln!(out, "    (void)dst;");
                } else {
                    let _ = writeln!(out, "    const {p}Instance *in = inst;");
                    let _ = writeln!(out, "    (void)model;");
                    for index in rows {
                        let _ = writeln!(
                            out,
                            "    dst[in->node_mapping[{index}]] += in->{field}[{index}];"
                        );
                    }
                }
                let _ = writeln!(out, "}}");
            }
        }
        // The entries with a reactive part, which alone the transient loads
        // scale by alpha.
        let reactive = entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.charge.is_some())
            .collect::<Vec<_>>();
        for (name, transient) in [("load_spice_rhs_dc", false), ("load_spice_rhs_tran", true)] {
            let _ = writeln!(out);
            let _ = writeln!(
                out,
                "static void {p}{name}(void *inst, void *model, double *dst, const double *prev_solve{}) {{",
                if transient { ", double alpha" } else { "" }
            );
            let rows = nodes
                .iter()
                .filter(|(_, _, residual)| {
                    residual
                        .as_ref()
                        .is_some_and(|r| r.static_part.is_some() || transient)
                })
                .collect::<Vec<_>>();
            if rows.is_empty() {
                let _ = writeln!(out, "    (void)inst;");
                let _ = writeln!(out, "    (void)model;");
                let _ = writeln!(out, "    (void)dst;");
                let _ = writeln!(out, "    (void)prev_solve;");
                if transient {
                    let _ = writeln!(out, "    (void)alpha;");
                }
            } else {
                let _ = writeln!(out, "    const {p}Instance *in = inst;");
                let _ = writeln!(out, "    (void)model;");
                if transient && reactive.is_empty() {
                    let _ = writeln!(out, "    (void)alpha;");
                }
                if entries.is_empty() {
                    // No entry reads the solution: the residual alone.
                    let _ = writeln!(out, "    (void)prev_solve;");
                }
                let _ = writeln!(
                    out,
                    "    /* J x minus the stored current (§2.4), through the node mapping. */"
                );
                for (index, unknown, residual) in rows {
                    let static_residual =
                        residual.as_ref().is_some_and(|r| r.static_part.is_some());
                    // The conductances and the charges are summed apart, and
                    // the sum of the charge terms is scaled once: alpha is
                    // 1/h and more, and terms scaled one by one, or mixed
                    // with the conductances, leave rounding errors that keep
                    // Newton above its limits at a small step h (#172).
                    let mut terms = Vec::new();
                    let mut charges = Vec::new();
                    for (position, entry) in row(*index) {
                        let column = self.unknown(entry.col).expect("a column is an unknown");
                        let solve = format!("prev_solve[in->node_mapping[{column}]]");
                        if entry.static_part.is_some() {
                            terms.push(format!("in->jacobian_resist[{position}] * {solve}"));
                        }
                        if entry.charge.is_some() && transient {
                            charges.push(format!("in->jacobian_react[{position}] * {solve}"));
                        }
                    }
                    let product = if terms.is_empty() {
                        "0.0".to_owned()
                    } else {
                        terms.join(" + ")
                    };
                    let current = if static_residual {
                        format!(" - in->resist_residual[{index}]")
                    } else {
                        String::new()
                    };
                    // Evaluated at a limited value, the linearization is
                    // taken from there: the terms of §2.4 that move it.
                    let mut limit = String::new();
                    if reads_limit(*unknown, false) {
                        limit.push_str(&format!(" + in->resist_limit_rhs[{index}]"));
                    }
                    if transient && reads_limit(*unknown, true) {
                        charges.push(format!("in->react_limit_rhs[{index}]"));
                    }
                    if !charges.is_empty() {
                        limit.push_str(&format!(" + alpha * ({})", charges.join(" + ")));
                    }
                    let _ = writeln!(
                        out,
                        "    dst[in->node_mapping[{index}]] += {product}{current}{limit};"
                    );
                }
            }
            let _ = writeln!(out, "}}");
        }
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "/* The entries the simulator addresses (§5.1.17, §5.5.2), which the loads add to. */"
        );
        let _ = writeln!(
            out,
            "static void {p}load_jacobian_resist(void *inst, void *model) {{"
        );
        if entries.is_empty() {
            let _ = writeln!(out, "    (void)inst;");
            let _ = writeln!(out, "    (void)model;");
        } else {
            let _ = writeln!(out, "    const {p}Instance *in = inst;");
            let _ = writeln!(out, "    (void)model;");
            for index in 0..entries.len() {
                let _ = writeln!(
                    out,
                    "    *in->jacobian_ptr_resist[{index}] += in->jacobian_resist[{index}];"
                );
            }
        }
        let _ = writeln!(out, "}}");
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "static void {p}load_jacobian_react(void *inst, void *model, double alpha) {{"
        );
        if reactive.is_empty() {
            let _ = writeln!(out, "    (void)inst;");
            let _ = writeln!(out, "    (void)model;");
            let _ = writeln!(out, "    (void)alpha;");
        } else {
            let _ = writeln!(out, "    const {p}Instance *in = inst;");
            let _ = writeln!(out, "    (void)model;");
            for (index, _) in &reactive {
                let _ = writeln!(
                    out,
                    "    *in->react_ptr[{index}] += alpha * in->jacobian_react[{index}];"
                );
            }
        }
        let _ = writeln!(out, "}}");
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "static void {p}load_jacobian_tran(void *inst, void *model, double alpha) {{"
        );
        if entries.is_empty() {
            let _ = writeln!(out, "    (void)inst;");
            let _ = writeln!(out, "    (void)model;");
            let _ = writeln!(out, "    (void)alpha;");
        } else {
            let _ = writeln!(out, "    const {p}Instance *in = inst;");
            let _ = writeln!(out, "    (void)model;");
            if reactive.is_empty() {
                let _ = writeln!(out, "    (void)alpha;");
            }
            for (index, entry) in entries.iter().enumerate() {
                let _ = writeln!(
                    out,
                    "    *in->jacobian_ptr_resist[{index}] += in->jacobian_resist[{index}]{};",
                    if entry.charge.is_some() {
                        format!(" + alpha * in->jacobian_react[{index}]")
                    } else {
                        String::new()
                    }
                );
            }
        }
        let _ = writeln!(out, "}}");
    }

    /// Writes `load_noise` (§3.5): the density of each noise source at the
    /// frequency given, from the argument `eval` stored. A white source has
    /// its argument for density; a flicker source has its argument over
    /// `freq^exp` (Accellera Verilog-AMS LRM, 4.6.4.2); and a table source
    /// its argument times its table at `freq` (4.6.4.3, 4.6.4.4), which the
    /// helper of the prelude interpolates. The natural logarithm of each
    /// density goes to `ln_noise_dens` only when the compilation asks for
    /// it: ngspice 42 and 47 pass no array there (measured, 2026-12-27). A
    /// module without a noise source gets no function: its descriptor names
    /// the no-op of the library.
    fn write_load_noise(&self, p: &str, out: &mut String) {
        let noise = self.noise();
        if noise.is_empty() {
            return;
        }
        let logarithm = self.log_noise_density;
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "/* The noise sources (§3.5): the density of each from the argument eval stored.{} */",
            if logarithm {
                ", and its natural logarithm"
            } else {
                ""
            }
        );
        let _ = writeln!(
            out,
            "static void {p}load_noise(void *inst, void *model, double freq, double *noise_dens, double *ln_noise_dens) {{"
        );
        let _ = writeln!(out, "    const {p}Instance *in = inst;");
        let _ = writeln!(out, "    (void)model;");
        if !logarithm {
            let _ = writeln!(out, "    (void)ln_noise_dens;");
        }
        for (index, source) in noise.iter().enumerate() {
            let _ = writeln!(out, "    /* {} (4.6.4) */", source.function.as_str());
            if source.function.is_table() {
                let _ = writeln!(
                    out,
                    "    noise_dens[{index}] = in->noise_argument[{index}] * compactc_noise_table({p}noise_table_{index}, {}u, freq, {}u);",
                    source.table.len(),
                    usize::from(source.function == ad::NoiseFunction::TableLog)
                );
            } else if source.exponent.is_some() {
                let _ = writeln!(
                    out,
                    "    noise_dens[{index}] = in->noise_argument[{index}] * pow(freq, -in->noise_exponent[{index}]);"
                );
            } else {
                let _ = writeln!(
                    out,
                    "    noise_dens[{index}] = in->noise_argument[{index}];"
                );
            }
            if logarithm {
                let _ = writeln!(
                    out,
                    "    ln_noise_dens[{index}] = log(noise_dens[{index}]);"
                );
            }
        }
        let _ = writeln!(out, "}}");
    }
}
