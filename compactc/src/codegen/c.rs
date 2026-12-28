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
//! The residual of a node is the current that leaves it through the branches
//! of the module, plus the charge whose time derivative leaves it, and the
//! Jacobian entry `(k, m)` is the derivative of that residual with respect
//! to the voltage of `m` (OSDI v0.3 §2.4). The SPICE right-hand side loads
//! give `J x` minus the stored current.
//!
//! A noise source a contribution adds (Accellera Verilog-AMS LRM, 4.6.4) is
//! one entry of the descriptor's table, attached to the nodes of the branch
//! (§5.1.10-5.1.11, §5.2). `eval` calculates its argument, the power times
//! the square of its factor, when the flags ask for the noise sources
//! (§6.5.5), and `load_noise` writes the density of each source at the
//! frequency it is given into `noise_dens` (§3.5): the argument of a white
//! source, and the argument of a flicker source over `freq^exp`. The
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
//! The tasks that report a message (Accellera Verilog-AMS LRM, 9.4, 9.7)
//! format their text in C and send it through `osdi_log` (§4.1.1) with the
//! level of its task (§6.7). The interface has no flag that says an
//! iteration was accepted, so the rule [`write_eval`] applies is that a
//! task reports when two evaluations of the instance in a row see the same
//! solution, the same `abstime` and the same voltage at every unknown: the
//! iterations before that change the solution and report nothing, and the
//! evaluations after it report nothing more. `$fatal` is the exception: it
//! reports at once and returns the fatal flag (§6.6.2), once per instance;
//! `$finish` and `$stop` return their flags (§6.6.3, §6.6.4) where the rule
//! lets them report.
//!
//! The callbacks whose bodies read nothing of the module come once per
//! library, not once per module, and every descriptor that needs one names
//! it: the limiting right-hand side, as no device has a `$limit` function,
//! and `load_noise` of a module without a noise source ([`no_ops`]).
//!
//! [`crate::ad`]: crate::ad
//! [`Options::log_noise_density`]: super::Options::log_noise_density
//! [`no_ops`]: no_ops

use std::collections::BTreeSet;
use std::fmt::Write as _;

use crate::ad::{self, Differentiated, Input, Lowered, MessagePart, NodeId, NodeKind, Residual};
use crate::preproc::{Diagnostic, Kind, Span};
use crate::sema::{
    BinaryOp, Exclusion, MathFunction, Module, NodeId as CircuitNode, NodeKind as CircuitNodeKind,
    Orientation, ParamId, Side, Terminal, Type, UnaryOp, ValueRange,
};
use crate::sema::{Format, TaskKind};
use crate::syntax as ast;

use super::dag::{self, Arm, Schedule};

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

/// A parameter of a module, as the library needs it.
#[derive(Debug)]
struct Parameter {
    /// The parameter.
    id: ParamId,
    /// The type it is declared with.
    ty: Type,
    /// The base of its C name: `p_<base>` holds the value, `given_<base>`
    /// whether it was set from outside the module.
    c_name: String,
    /// Whether it is set on a model line or on an instance line.
    scope: Scope,
    /// Its default, as a node of the DAG.
    default: NodeId,
    /// Its ranges and exclusions, in the order they are written.
    bounds: Vec<Bound>,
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
}

/// One module, lowered, differentiated and stamped, ready to be written.
#[derive(Debug)]
pub(super) struct Model<'a> {
    /// The module of the HIR.
    source: &'a Module,
    /// Its DAG with the derivatives, the defaults and the bounds.
    dag: Differentiated,
    /// Its parameters, in the order they are declared.
    params: Vec<Parameter>,
    /// Its parameters in the order of the descriptor's table: the instance
    /// parameters, then the multiplier `m`, then the model parameters (OSDI
    /// v0.3 §5.1.15).
    table: Vec<TableEntry>,
    /// For each terminal of the module, its index among the unknowns of the
    /// descriptor, or `None` for a ground: the ground is no unknown.
    nodes: Vec<Option<usize>>,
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

/// The `desc` and `units` attributes of `param`, the first of each. A value
/// that is not a string is reported where the attribute is written.
fn attributes(
    param: &crate::sema::Param,
    reported: &mut Vec<Diagnostic>,
) -> (Option<String>, Option<String>) {
    let mut text = |name: &str| {
        param
            .attributes
            .iter()
            .find(|attribute| attribute.name.name == name)
            .map(
                |attribute| match attribute.value.as_ref().map(|value| &value.kind) {
                    Some(ast::ExprKind::Str(found)) => found.clone(),
                    _ => {
                        reported.push(Diagnostic::error(
                            Kind::Unsupported,
                            Some(attribute.span),
                            format!(
                                "the attribute `{name}` of the parameter `{}` is not a string",
                                param.name.name
                            ),
                        ));
                        String::new()
                    }
                },
            )
    };
    (text("desc"), text("units"))
}

/// The base of the C name of a parameter: its name when that is a C
/// identifier, and its position in the source otherwise.
fn c_name(param: &crate::sema::Param) -> String {
    let name = &param.name.name;
    let plain = !name.is_empty()
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if plain {
        name.clone()
    } else {
        param.name.span.lo.0.to_string()
    }
}

/// Whether the terminal is a ground (Accellera Verilog-AMS LRM, 3.6.4),
/// which no unknown stands for.
fn is_ground(node: &crate::sema::Node) -> bool {
    node.ground.is_some() || matches!(node.kind, CircuitNodeKind::Ground)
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

        // The default of every parameter, then the bound of every one of its
        // ranges: a default or a bound may name the parameters declared
        // before it, which the setup evaluates first.
        let mut expressions = Vec::new();
        let mut scopes = Vec::new();
        for param in &source.params {
            scopes.push(match scope(param) {
                Ok(scope) => scope,
                Err(diagnostic) => {
                    reported.push(diagnostic);
                    Scope::Model
                }
            });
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
        let (dag, nodes) = dag.with_expressions(source, &expressions);
        collect(dag.lowered().diagnostics(), &mut reported);
        if !reported.is_empty() {
            return Err(reported);
        }

        // Take the node of each expression back, in the order they were given.
        let mut nodes = nodes.into_iter();
        let params: Vec<Parameter> = source
            .params
            .iter()
            .zip(scopes)
            .enumerate()
            .map(|(index, (param, scope))| {
                let (description, units) = attributes(param, &mut reported);
                let mut next = || nodes.next().expect("the node of the expression");
                // The default came first, then the bounds: take them back in
                // that order.
                let default = next();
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
                Parameter {
                    id: ParamId(index),
                    ty: param.ty,
                    c_name: c_name(param),
                    scope,
                    default,
                    bounds,
                    description,
                    units,
                }
            })
            .collect();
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
            .collect();
        // The unknowns of the descriptor: the terminals first, in the order
        // of the source, then the internal nodes (§5.1.4); a ground is none.
        let mut next = 0;
        let nodes = source
            .nodes
            .iter()
            .map(|node| (!is_ground(node)).then_some(next).inspect(|_| next += 1))
            .collect();
        Ok(Self {
            source,
            dag,
            params,
            table,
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
        &self.params[id.0]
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
            })
            .count()
    }

    /// The name of the parameter an entry of the table declares.
    fn entry_name(&self, entry: &TableEntry) -> String {
        match entry {
            TableEntry::Param(id) => self.source.params[id.0].name.name.clone(),
            TableEntry::Multiplier => "m".to_owned(),
        }
    }

    /// The unknowns of the descriptor with the terminals of the HIR they
    /// stand for, in their order: the ports first, then the internal nodes
    /// (§5.1.4).
    fn unknowns(&self) -> impl Iterator<Item = (usize, CircuitNode)> + '_ {
        self.nodes
            .iter()
            .enumerate()
            .filter_map(|(node, unknown)| unknown.map(|unknown| (unknown, CircuitNode(node))))
    }

    /// How many of the unknowns are terminals (§5.1.3).
    fn terminals(&self) -> usize {
        self.unknowns()
            .filter(|(_, node)| matches!(self.source[*node].kind, CircuitNodeKind::Port { .. }))
            .count()
    }

    /// The unknown a terminal of the HIR stands for, or `None` for a ground.
    fn unknown(&self, node: CircuitNode) -> Option<usize> {
        self.nodes[node.0]
    }

    /// The noise sources of the module, in the order they are written.
    fn noise(&self) -> &[ad::NoiseSource] {
        self.lowered().noise_sources()
    }

    /// The node of a noise source a terminal of its branch stands for
    /// (§5.2.2): the index of the unknown, and `UINT32_MAX` for the
    /// reference node, which is no unknown.
    fn noise_node(&self, terminal: &Terminal) -> u32 {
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
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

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

/* limexp: the exponential up to the logarithm of the largest finite real,
   and beyond it a line of the slope the exponential has there, so that it
   stays finite where exp overflows (Accellera Verilog-AMS LRM, 4.5.13). */
static inline double compactc_limexp(double x) {{
    const double limit = {limit};
    return (x < limit) ? exp(x) : (x - limit + 1.0) * {slope};
}}

/* A real of the language converted to an integer of 32 bits, which saturates
   where the value has no such integer (Accellera Verilog-AMS LRM, 3.2). */
static inline int32_t compactc_to_int(double value) {{
    if (!(value > -2147483649.0)) {{
        return INT32_MIN;
    }}
    if (!(value < 2147483648.0)) {{
        return INT32_MAX;
    }}
    return (int32_t)round(value);
}}

/* §4.1.1: the simulator installs its message handler here. */
void (*osdi_log)(void *handle, char *msg, unsigned int lvl) = 0;

/* A message for the slot of §4.1.1. `msg` is allocated for the simulator
    to free; where it could not be formatted, the constant `fallback` goes
    instead with FMT_ERR set (§6.7.8), and the simulator frees nothing. A
    simulator that installed no handler leaves the freeing here. */
static void compactc_log(void *handle, char *msg, unsigned int lvl, const char *fallback) {{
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
static char *compactc_text(const char *text) {{
    const size_t len = strlen(text);
    char *msg = malloc(len + 1u);
    if (msg != 0) {{
        memcpy(msg, text, len + 1u);
    }}
    return msg;
}}

/* `text` appended to `msg`, which gives way to the result: null when either
    cannot be had. */
static char *compactc_more(char *msg, const char *text) {{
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
static char *compactc_format(char *msg, const char *spec, double value) {{
    const int len = snprintf(0, 0u, spec, value);
    char *text;
    if (len < 0) {{
        return msg;
    }}
    text = malloc((size_t)len + 1u);
    if (text == 0) {{
        free(msg);
        return 0;
    }}
    snprintf(text, (size_t)len + 1u, spec, value);
    msg = compactc_more(msg, text);
    free(text);
    return msg;
}}

/* An integer of the language as the format of C `spec` prints it, `%lld`,
    `%llx` or `%llo`, appended to `msg`. */
static char *compactc_integer(char *msg, const char *spec, int32_t value) {{
    const int len = snprintf(0, 0u, spec, (long long)value);
    char *text;
    if (len < 0) {{
        return msg;
    }}
    text = malloc((size_t)len + 1u);
    if (text == 0) {{
        free(msg);
        return 0;
    }}
    snprintf(text, (size_t)len + 1u, spec, (long long)value);
    msg = compactc_more(msg, text);
    free(text);
    return msg;
}}

/* The value of the real simulation parameter `name` (§5.11), or NAN where
    the simulator supplies none. */
static double compactc_sim_param(const OsdiSimParas *params, const char *name) {{
    size_t i;
    if (params == 0 || params->names == 0 || params->vals == 0) {{
        return NAN;
    }}
    for (i = 0u; params->names[i] != 0; i++) {{
        if (strcmp(params->names[i], name) == 0) {{
            return params->vals[i];
        }}
    }}
    return NAN;
}}

/* Whether the simulator supplies no simulation parameter `name` (§5.11). */
static int compactc_missing(const OsdiSimParas *params, const char *name) {{
    const double value = compactc_sim_param(params, name);
    return value != value;
}}
"#,
        limit = literal(f64::MAX.ln()),
        slope = literal(f64::MAX.ln().exp()),
    )
}

/// What a block of the DAG read while it was written.
#[derive(Debug, Default)]
struct Used {
    /// The unknowns whose voltage the block reads.
    nodes: BTreeSet<usize>,
    /// The simulation parameters the block reads through `$simparam`, by id.
    sim_params: BTreeSet<usize>,
    /// Whether the block reads the data of the model.
    model: bool,
}

impl Used {
    /// What `other` read, added to what this one read.
    fn extend(&mut self, other: Used) {
        self.nodes.extend(other.nodes);
        self.sim_params.extend(other.sim_params);
        self.model |= other.model;
    }
}

/// A run of consecutive nodes of a schedule computed under the same arms.
struct Run {
    /// The arms, empty for a run computed unconditionally.
    arms: Vec<Arm>,
    /// The nodes, in the order of the schedule.
    nodes: Vec<NodeId>,
}

/// The nodes of `roots` that need code, grouped into runs of consecutive
/// nodes under the same arms.
fn runs(lowered: &Lowered, schedule: &Schedule, roots: &[NodeId]) -> Vec<Run> {
    let mut runs: Vec<Run> = Vec::new();
    for &node in &schedule.nodes {
        // A constant or an input is written where it is read, unless a root.
        let inline = matches!(lowered[node].kind, NodeKind::Const(_) | NodeKind::Input(_))
            && !roots.contains(&node);
        if inline {
            continue;
        }
        let arms = schedule.arms(node).to_vec();
        match runs.last_mut() {
            Some(run) if run.arms == arms => run.nodes.push(node),
            _ => runs.push(Run {
                arms,
                nodes: vec![node],
            }),
        }
    }
    runs
}

/// Writes one block of the DAG: the nodes a set of roots reaches, as C.
struct Block<'a> {
    /// The module.
    model: &'a Model<'a>,
    /// Whether the block reads the parameters of the model or of the instance.
    scope: Scope,
    /// The C expression of the table of simulation parameters the block
    /// reads: the argument of a setup routine, or the field of `eval`.
    params: &'static str,
    /// The prefix of the C names of the nodes.
    prefix: &'static str,
    /// The indentation of every line.
    indent: String,
    /// What the block read.
    used: Used,
}

impl<'a> Block<'a> {
    /// The text of the block and what it read.
    fn write(mut self, roots: &[NodeId]) -> Result<(String, Used), Diagnostic> {
        let lowered = self.model.lowered();
        let schedule = dag::schedule(lowered, roots);
        let mut out = String::new();
        for run in runs(lowered, &schedule, roots) {
            if run.arms.is_empty() {
                for node in run.nodes {
                    let expression = self.expression(node)?;
                    let _ = writeln!(
                        out,
                        "{}double {}{} = {};",
                        self.indent, self.prefix, node.0, expression
                    );
                }
                continue;
            }
            // The arm may not be chosen, so the variable starts at zero: it
            // is read only under the arm that computes it.
            for node in &run.nodes {
                let _ = writeln!(
                    out,
                    "{}double {}{} = 0.0;",
                    self.indent, self.prefix, node.0
                );
            }
            let condition = self.condition(&run.arms)?;
            let _ = writeln!(out, "{}if ({condition}) {{", self.indent);
            for node in run.nodes {
                let expression = self.expression(node)?;
                let _ = writeln!(
                    out,
                    "    {}{}{} = {};",
                    self.indent, self.prefix, node.0, expression
                );
            }
            let _ = writeln!(out, "{}}}", self.indent);
        }
        Ok((out, self.used))
    }

    /// The C name of the value of `node`.
    fn name(&self, node: NodeId) -> String {
        format!("{}{}", self.prefix, node.0)
    }

    /// Whether `node` is written where it is read rather than in a variable.
    fn inline(&self, node: NodeId) -> bool {
        matches!(
            self.model.lowered()[node].kind,
            NodeKind::Const(_) | NodeKind::Input(_)
        )
    }

    /// The value of `node` as written where it is read: the node itself for
    /// a constant or an input, and its variable otherwise.
    fn value(&mut self, node: NodeId) -> Result<String, Diagnostic> {
        if self.inline(node) {
            self.expression(node)
        } else {
            Ok(self.name(node))
        }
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

    /// The home of parameter `id` in this block: the data that holds it, and
    /// whether that is the model's.
    fn home(&mut self, id: ParamId) -> &'static str {
        match (self.scope, self.model.param(id).scope) {
            (Scope::Model, _) | (Scope::Instance, Scope::Model) => {
                self.used.model = true;
                "m"
            }
            (Scope::Instance, Scope::Instance) => "in",
        }
    }

    /// The value of an input of the DAG, as C.
    fn input(&mut self, input: &Input, span: Span) -> Result<String, Diagnostic> {
        match input {
            Input::Probe { branch, side } => {
                if *side != Side::Potential {
                    return Err(Diagnostic::error(
                        Kind::Unsupported,
                        Some(span),
                        "the flow of a branch is read, and a branch current is an unknown of its own rather than a node voltage, which the generated library does not stamp",
                    ));
                }
                if self.scope == Scope::Model {
                    return Err(Diagnostic::error(
                        Kind::Unsupported,
                        Some(span),
                        "a branch signal is read where the parameters are set up, which no constant expression does",
                    ));
                }
                let branch = &self.model.source.branches[branch.0];
                let voltage = |this: &mut Self, terminal: &Terminal| match terminal {
                    Terminal::Ground => Ok("0.0".to_owned()),
                    Terminal::Node(node) => match this.model.unknown(*node) {
                        Some(index) => {
                            this.used.nodes.insert(index);
                            Ok(format!("n{index}"))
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
                Ok(match self.model.param(*id).ty {
                    Type::Integer => format!("(double)({home}->p_{name})"),
                    Type::Real => format!("{home}->p_{name}"),
                })
            }
            Input::Given(id) => {
                let home = self.home(*id);
                let name = &self.model.param(*id).c_name;
                Ok(format!("(double)({home}->given_{name})"))
            }
            Input::Temperature => match self.scope {
                Scope::Instance => Ok("in->temperature".to_owned()),
                Scope::Model => Err(Diagnostic::error(
                    Kind::Unsupported,
                    Some(span),
                    "the temperature is read where the parameters are set up, which no constant expression does",
                )),
            },
            Input::Mfactor => match self.scope {
                Scope::Instance => Ok("in->p_m".to_owned()),
                Scope::Model => Err(Diagnostic::error(
                    Kind::Unsupported,
                    Some(span),
                    "$mfactor is read where the parameters of a model are set up: it is the multiplier of an instance, which no constant expression of a model names",
                )),
            },
            Input::SimParam(id) => {
                self.used.sim_params.insert(id.0);
                Ok(format!(
                    "compactc_sim_param({}, {})",
                    self.params,
                    c_string(&self.model.source.sim_params[id.0].param)
                ))
            }
        }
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
            NodeKind::Unary { op, operand } => match op {
                UnaryOp::Minus => Ok(format!("(-{})", self.value(*operand)?)),
                UnaryOp::LogicalNot => Ok(format!("((double)({} == 0.0))", self.value(*operand)?)),
                _ => unsupported(format!(
                    "the unary `{}` operator is not written to C",
                    unary_word(*op)
                )),
            },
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
                        binary_word(*op)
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
            NodeKind::Trunc(operand) => Ok(format!("trunc({})", self.value(*operand)?)),
        }
    }
}

/// The operator symbols of the unary and binary operators the lowering
/// writes, for a message.
fn unary_word(op: UnaryOp) -> &'static str {
    match op {
        UnaryOp::Plus => "+",
        UnaryOp::Minus => "-",
        UnaryOp::LogicalNot => "!",
        UnaryOp::BitNot => "~",
        UnaryOp::ReduceAnd => "&",
        UnaryOp::Nand => "~&",
        UnaryOp::ReduceOr => "|",
        UnaryOp::Nor => "~|",
        UnaryOp::ReduceXor => "^",
        UnaryOp::Xnor => "~^",
    }
}

fn binary_word(op: BinaryOp) -> &'static str {
    match op {
        BinaryOp::Add => "+",
        BinaryOp::Sub => "-",
        BinaryOp::Mul => "*",
        BinaryOp::Div => "/",
        BinaryOp::Rem => "%",
        BinaryOp::Pow => "**",
        BinaryOp::Shl => "<<",
        BinaryOp::Shr => ">>",
        BinaryOp::Ashl => "<<<",
        BinaryOp::Ashr => ">>>",
        BinaryOp::Lt => "<",
        BinaryOp::Le => "<=",
        BinaryOp::Gt => ">",
        BinaryOp::Ge => ">=",
        BinaryOp::Eq => "==",
        BinaryOp::Ne => "!=",
        BinaryOp::CaseEq => "===",
        BinaryOp::CaseNe => "!==",
        BinaryOp::BitAnd => "&",
        BinaryOp::BitXor => "^",
        BinaryOp::BitXnor => "~^",
        BinaryOp::BitOr => "|",
        BinaryOp::LogAnd => "&&",
        BinaryOp::LogOr => "||",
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

/// The C type of the value of a parameter of the HIR.
fn c_type(ty: Type) -> &'static str {
    match ty {
        Type::Integer => "int32_t",
        Type::Real => "double",
    }
}

/// The C text of the library: the modules of `models`, compiled from `source`.
pub(super) fn library(models: &[Model<'_>], source: &str) -> Result<String, Vec<Diagnostic>> {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "/* Generated by compactc from {}. Do not edit: change the model and compile it again. */",
        source.replace("*/", "* /")
    );
    let _ = writeln!(out);
    out.push_str(&prelude());
    no_ops(&mut out, models);
    for (index, model) in models.iter().enumerate() {
        model.write(index, &mut out)?;
    }
    exports(&mut out, models);
    Ok(out)
}

/// Writes the callbacks whose bodies read neither the model nor the
/// instance, once for the library rather than once per module. No device
/// has a `$limit` function (§3.8, §3.9), so both limiting slots of every
/// descriptor name one no-op. The `load_noise` of a module without a noise
/// source (§3.5) writes nothing, so the descriptors of those modules name
/// one no-op, written only when there is such a module. A module with
/// sources has a `load_noise` of its own, which writes its densities.
fn no_ops(out: &mut String, models: &[Model<'_>]) {
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "/* The limiting right-hand side (§3.8, §3.9): no device has a $limit function. */"
    );
    let _ = writeln!(
        out,
        "static void compactc_no_limit(void *inst, void *model, double *dst) {{"
    );
    let _ = writeln!(out, "    (void)inst;");
    let _ = writeln!(out, "    (void)model;");
    let _ = writeln!(out, "    (void)dst;");
    let _ = writeln!(out, "}}");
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
        let _ = writeln!(
            out,
            "        0u, (const OsdiNodePair *)0, OSDI_NO_OFFSET, /* §5.1.7-5.1.9: no pair collapses */"
        );
        let _ = writeln!(
            out,
            "        {}, {noise}u, /* §5.1.10, §5.1.11 */",
            list("noise", noise, "OsdiNoiseSource")
        );
        let _ = writeln!(
            out,
            "        {}u, {}u, 0u, /* §5.1.12-5.1.14: the table counts the multiplier `m` among the instance parameters */",
            model.table.len(),
            model.instance_params()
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
            "        0u, OSDI_NO_OFFSET, /* §5.1.18, §5.1.19: no state */"
        );
        let _ = writeln!(out, "        OSDI_NO_OFFSET, /* §5.1.20: no $bound_step */");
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
        let _ = writeln!(
            out,
            "        compactc_no_limit, compactc_no_limit, /* §5.1.31, §5.1.32 */"
        );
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
    /// Writes the module: its data, its tables and its routines.
    fn write(&self, index: usize, out: &mut String) -> Result<(), Vec<Diagnostic>> {
        let prefix = format!("m{index}_");
        self.write_structs(index, &prefix, out);
        self.write_tables(&prefix, out);
        self.write_access(&prefix, out);
        self.write_setup_model(&prefix, out)
            .and_then(|()| self.write_setup_instance(&prefix, out))
            .and_then(|()| self.write_eval(&prefix, out))?;
        self.write_loads(&prefix, out);
        Ok(())
    }

    /// Writes the data of the module: what the simulator allocates for a
    /// model and for an instance, zero-filled (§2.3, §3).
    fn write_structs(&self, index: usize, p: &str, out: &mut String) {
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
        if !self.lowered().messages().is_empty() {
            let _ = writeln!(
                out,
                "    double last_solve[{nodes}]; /* the solution of the evaluation before, for the rule of the messages */"
            );
            let _ = writeln!(out, "    double last_abstime;");
            let _ = writeln!(out, "    bool repeated;");
        }
        if self.logs_fatal_once() {
            let _ = writeln!(out, "    bool fatal_reported;");
        }
        if nodes > 0 {
            let _ = writeln!(out, "    double resist_residual[{nodes}]; /* §5.4.4 */");
            let _ = writeln!(out, "    double react_residual[{nodes}]; /* §5.4.5 */");
        }
        if entries > 0 {
            let _ = writeln!(out, "    double jacobian_resist[{entries}]; /* dI/dV */");
            let _ = writeln!(out, "    double jacobian_react[{entries}]; /* dQ/dV */");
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
                let _ = writeln!(
                    out,
                    "    {{ {}, \"V\", \"A\", {}, {}, OSDI_NO_OFFSET, OSDI_NO_OFFSET, false }},",
                    c_string(&self.source[node].name.name),
                    offset(residual.and_then(|r| r.static_part), "resist_residual"),
                    offset(residual.and_then(|r| r.charge), "react_residual"),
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
                    c_comment(&self.source[CircuitNode(self.position(row))].name.name),
                    c_comment(&self.source[CircuitNode(self.position(col))].name.name),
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
                let name = source
                    .name
                    .as_deref()
                    .map(c_string)
                    .unwrap_or_else(|| "(const char *)0".to_owned());
                let _ = writeln!(
                    out,
                    "    {{ {}, {{ {}u, {}u }} }}, /* {} ({}, {}) */",
                    name,
                    self.noise_node(from),
                    self.noise_node(to),
                    source.function.as_str(),
                    c_comment(self.terminal_name(from)),
                    c_comment(self.terminal_name(to)),
                );
            }
            let _ = writeln!(out, "}};");
        }
        let _ = writeln!(out);
        for (index, entry) in self.table.iter().enumerate() {
            let _ = writeln!(
                out,
                "static const char *const {p}names_{index}[] = {{ {} }};",
                c_string(&self.entry_name(entry))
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
            };
            let _ = writeln!(
                out,
                "    {{ {p}names_{index}, 0u, {description}, {units}, OSDI_PARAM_KIND_{kind} | OSDI_PARAM_TY_{ty}, 0u }},"
            );
        }
        let _ = writeln!(out, "}};");
    }

    /// The position of the unknown `index` among the terminals of the HIR.
    fn position(&self, index: usize) -> usize {
        self.nodes
            .iter()
            .position(|&unknown| unknown == Some(index))
            .expect("the index is an unknown")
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
            let (name, c_name, instance) = match entry {
                TableEntry::Param(id) => {
                    let param = self.param(*id);
                    (
                        self.source.params[id.0].name.name.clone(),
                        param.c_name.clone(),
                        param.scope == Scope::Instance,
                    )
                }
                TableEntry::Multiplier => ("m".to_owned(), "m".to_owned(), true),
            };
            let _ = writeln!(out, "    case {index}u: /* {} */", c_comment(&name));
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

    /// Writes the check of the ranges of `param` against `value`, adding an
    /// out-of-bounds error for the parameter when it is outside (§5.8, §6.8.1),
    /// and gives what the bounds read.
    fn write_range(
        &self,
        param: &Parameter,
        scope: Scope,
        prefix: &'static str,
        indent: &str,
        out: &mut String,
    ) -> Result<Used, Vec<Diagnostic>> {
        if param.bounds.is_empty() {
            return Ok(Used::default());
        }
        let roots = param
            .bounds
            .iter()
            .flat_map(|bound| match bound {
                Bound::From { lo, hi, .. } | Bound::Range { lo, hi, .. } => vec![*lo, *hi],
                Bound::Value(value) => vec![*value],
            })
            .collect::<Vec<_>>();
        let _ = writeln!(out, "{indent}{{");
        let block = Block {
            model: self,
            scope,
            params: "sim_params",
            prefix,
            indent: format!("{indent}    "),
            used: Used::default(),
        };
        let (text, used) = block.write(&roots).map_err(|diagnostic| vec![diagnostic])?;
        out.push_str(&text);
        let value = self.value_of(param.id, scope);
        let from = param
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
        for bound in &param.bounds {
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
        let _ = writeln!(out, "{indent}    if (!in_range || excluded) {{");
        let _ = writeln!(
            out,
            "{indent}        errors[count].code = OSDI_INIT_OUT_OF_BOUNDS;"
        );
        let _ = writeln!(
            out,
            "{indent}        errors[count].payload.parameter_id = {}u;",
            self.table_id(param.id)
        );
        let _ = writeln!(out, "{indent}        count++;");
        let _ = writeln!(out, "{indent}    }}");
        let _ = writeln!(out, "{indent}}}");
        Ok(used)
    }

    /// The simulation parameters of the module that a `$simparam` without a
    /// default reads, among those `used` lists when the block that reads
    /// them is known, and every one otherwise.
    fn required_sim_params<'b>(
        &'b self,
        used: Option<&'b BTreeSet<usize>>,
    ) -> impl Iterator<Item = usize> + 'b {
        (0..self.source.sim_params.len()).filter(move |index| {
            self.source.sim_params[*index].required && used.is_none_or(|used| used.contains(index))
        })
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
        !self.lowered().messages().is_empty() || self.requires_sim_params()
    }

    /// Writes the check that the simulator supplies every simulation
    /// parameter `required` of the module, which a `$simparam` without a
    /// default reads: one the simulator supplies none fails the setup by the
    /// fatal flag (§6.6.2) together with a message that names it, as no init
    /// error of §6.8 carries a name (§5.9). A table the simulator passes
    /// nowhere is not asked; `eval` asks again.
    fn write_sim_params(
        &self,
        indent: &str,
        required: impl IntoIterator<Item = usize>,
        out: &mut String,
    ) {
        let fallback = "compactc: a $simparam parameter the simulator does not supply, and the call gives no default\n";
        for index in required {
            let param = &self.source.sim_params[index];
            let name = c_string(&param.param);
            let message = format!(
                "$simparam(\"{}\"): the simulator supplies no simulation parameter of that name, and the call gives no default\n",
                param.param
            );
            let _ = writeln!(
                out,
                "{indent}if (sim_params != 0 && compactc_missing(sim_params, {name})) {{"
            );
            let _ = writeln!(
                out,
                "{indent}    compactc_log(handle, compactc_text({}), OSDI_LOG_LVL_FATAL, {});",
                c_string(&message),
                c_string(fallback)
            );
            let _ = writeln!(out, "{indent}    res->flags |= OSDI_EVAL_FATAL;");
            let _ = writeln!(out, "{indent}}}");
        }
    }

    /// Writes `setup_model` (§3.2): the defaults of the parameters the model
    /// was not given, then the check of their ranges, then the check that
    /// the simulator supplies every simulation parameter a default or a
    /// bound reads without a default.
    fn write_setup_model(&self, p: &str, out: &mut String) -> Result<(), Vec<Diagnostic>> {
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "static void {p}setup_model(void *handle, void *model, OsdiSimParas *sim_params, OsdiInitInfo *res) {{"
        );
        let _ = writeln!(out, "    {p}Model *m = model;");
        let asks = self.requires_sim_params();
        if !asks {
            let _ = writeln!(out, "    (void)handle;");
            let _ = writeln!(out, "    (void)sim_params;");
        }
        let _ = writeln!(
            out,
            "    /* The multiplier of the model, which an instance not given one takes: one device (6.3.6). */"
        );
        let _ = writeln!(out, "    if (!m->given_m) {{");
        let _ = writeln!(out, "        m->p_m = 1.0;");
        let _ = writeln!(out, "    }}");
        let mut used = Used::default();
        if self.params.is_empty() {
            let _ = writeln!(out, "    compactc_report(res, 0, 0u);");
        } else {
            let _ = writeln!(out, "    OsdiInitError errors[{}];", self.params.len());
            let _ = writeln!(out, "    uint32_t count = 0u;");
            let _ = writeln!(
                out,
                "    /* The defaults, in the order the parameters are declared: a default may name the parameters before it (3.4). */"
            );
            for param in &self.params {
                let _ = writeln!(out, "    if (!m->given_{}) {{", param.c_name);
                let block = Block {
                    model: self,
                    scope: Scope::Model,
                    params: "sim_params",
                    prefix: "d",
                    indent: "        ".to_owned(),
                    used: Used::default(),
                };
                let (text, read) = block
                    .write(&[param.default])
                    .map_err(|diagnostic| vec![diagnostic])?;
                used.extend(read);
                out.push_str(&text);
                match param.ty {
                    Type::Integer => {
                        let _ = writeln!(
                            out,
                            "        m->p_{} = compactc_to_int(d{});",
                            param.c_name, param.default.0
                        );
                    }
                    Type::Real => {
                        let _ =
                            writeln!(out, "        m->p_{} = d{};", param.c_name, param.default.0);
                    }
                }
                let _ = writeln!(out, "    }}");
            }
            let _ = writeln!(
                out,
                "    /* The ranges of the parameters as the model sets them (3.4.2): an instance parameter through its default. */"
            );
            for param in &self.params {
                let read = self.write_range(param, Scope::Model, "b", "    ", out)?;
                used.extend(read);
            }
            let _ = writeln!(out, "    compactc_report(res, errors, count);");
        }
        self.write_sim_params(
            "    ",
            self.required_sim_params(Some(&used.sim_params)),
            out,
        );
        let _ = writeln!(out, "}}");
        Ok(())
    }

    /// Writes `setup_instance` (§3.3): the temperature, the multiplier, the
    /// instance parameters the instance was not given, the check of their
    /// ranges, and the check that the simulator supplies every simulation
    /// parameter a `$simparam` without a default reads, as the instance is
    /// what evaluates them.
    fn write_setup_instance(&self, p: &str, out: &mut String) -> Result<(), Vec<Diagnostic>> {
        let instances = self
            .params
            .iter()
            .filter(|param| param.scope == Scope::Instance)
            .collect::<Vec<_>>();
        let unknowns = self.unknowns().count();
        let asks = self.requires_sim_params();
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "static void {p}setup_instance(void *handle, void *inst, void *model, double temperature, uint32_t num_terminals, OsdiSimParas *sim_params, OsdiInitInfo *res) {{"
        );
        let _ = writeln!(out, "    {p}Instance *in = inst;");
        let _ = writeln!(out, "    (void)num_terminals;");
        if !asks {
            let _ = writeln!(out, "    (void)handle;");
            let _ = writeln!(out, "    (void)sim_params;");
        }
        let _ = writeln!(out, "    in->temperature = temperature;");
        // The multiplier of an instance the line gave none is one: the
        // instance is a single device (6.3.6, Table 9-29).
        let _ = writeln!(
            out,
            "    /* The multiplier of an instance the line gave none is one: a single device (6.3.6). */"
        );
        let _ = writeln!(out, "    if (!in->given_m) {{");
        let _ = writeln!(out, "        in->p_m = 1.0;");
        let _ = writeln!(out, "    }}");
        if !self.lowered().messages().is_empty() {
            let _ = writeln!(
                out,
                "    /* No evaluation yet: the rule of the messages compares the solution with the one before, which none is. */"
            );
            let _ = writeln!(out, "    {{");
            let _ = writeln!(out, "        uint32_t i;");
            let _ = writeln!(out, "        for (i = 0u; i < {unknowns}u; i++) {{");
            let _ = writeln!(out, "            in->last_solve[i] = NAN;");
            let _ = writeln!(out, "        }}");
            let _ = writeln!(out, "    }}");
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
        if instances.is_empty() {
            let _ = writeln!(out, "    (void)model;");
            let _ = writeln!(out, "    compactc_report(res, 0, 0u);");
        } else {
            let _ = writeln!(out, "    const {p}Model *m = model;");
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
            let _ = writeln!(out, "    OsdiInitError errors[{}];", instances.len());
            let _ = writeln!(out, "    uint32_t count = 0u;");
            let _ = writeln!(
                out,
                "    /* The ranges of the instance parameters as the instance sets them (3.4.2). */"
            );
            for param in &instances {
                self.write_range(param, Scope::Instance, "b", "    ", out)?;
            }
            let _ = writeln!(out, "    compactc_report(res, errors, count);");
        }
        self.write_sim_params("    ", self.required_sim_params(None), out);
        let _ = writeln!(out, "}}");
        Ok(())
    }

    /// Writes `eval` (§3.4): the residuals of the unknowns, the entries of
    /// the Jacobian and the arguments of the noise sources, those the flags
    /// ask for, each multiplied by the multiplier of the instance (6.3.6);
    /// then the messages of the tasks, where the rule lets them report; and
    /// the fatal flag where a simulation parameter is missing.
    fn write_eval(&self, p: &str, out: &mut String) -> Result<(), Vec<Diagnostic>> {
        let jacobian = self.dag.jacobian();
        let nodes = self
            .unknowns()
            .map(|(index, node)| (index, jacobian.residual(node).cloned()))
            .collect::<Vec<_>>();
        let messages = self.lowered().messages();
        let mut roots = nodes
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
            .collect::<Vec<_>>();
        roots.extend(messages.iter().flat_map(|message| {
            message
                .parts
                .iter()
                .filter_map(|part| match part {
                    MessagePart::Argument { node, .. } => Some(*node),
                    MessagePart::Text(_) => None,
                })
                .chain(message.conditions.iter().map(|(condition, _)| *condition))
        }));
        let block = Block {
            model: self,
            scope: Scope::Instance,
            params: "&info->paras",
            prefix: "v",
            indent: "    ".to_owned(),
            used: Used::default(),
        };
        let (text, mut used) = block.write(&roots).map_err(|diagnostic| vec![diagnostic])?;
        // The arguments of the noise sources are computed under their flag
        // alone, in a block of their own: a noise analysis alone reads them.
        let noise = self.noise();
        let noise_roots: Vec<NodeId> = noise
            .iter()
            .flat_map(|source| {
                [Some(source.argument), source.exponent]
                    .into_iter()
                    .flatten()
            })
            .collect();
        let noise_text = if noise.is_empty() {
            String::new()
        } else {
            let block = Block {
                model: self,
                scope: Scope::Instance,
                params: "&info->paras",
                prefix: "z",
                indent: "        ".to_owned(),
                used: Used::default(),
            };
            let (text, noise_used) = block
                .write(&noise_roots)
                .map_err(|diagnostic| vec![diagnostic])?;
            used.extend(noise_used);
            text
        };
        // The rule of the messages compares the solution at every unknown.
        let unknowns: Vec<usize> = self.unknowns().map(|(index, _)| index).collect();
        if !messages.is_empty() {
            used.nodes.extend(unknowns.iter().copied());
        }
        // A simulation parameter the block reads without a default is NaN
        // where the simulator supplies none: the table is asked again.
        let missing: Vec<usize> = self.required_sim_params(Some(&used.sim_params)).collect();
        let scaled = !noise.is_empty()
            || !jacobian.entries().is_empty()
            || nodes.iter().any(|(_, residual)| residual.is_some());
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "static uint32_t {p}eval(void *handle, void *inst, void *model, OsdiSimInfo *info) {{"
        );
        let _ = writeln!(out, "    {p}Instance *in = inst;");
        if used.model {
            let _ = writeln!(out, "    const {p}Model *m = model;");
        } else {
            let _ = writeln!(out, "    (void)model;");
        }
        if messages.is_empty() && missing.is_empty() {
            let _ = writeln!(out, "    (void)handle;");
        } else {
            let _ = writeln!(out, "    uint32_t flags = 0u; /* §6.6 */");
        }
        if scaled {
            let _ = writeln!(
                out,
                "    const double mfactor = in->p_m; /* the multiplier of the instance: currents, charges and noise scale with it (6.3.6) */"
            );
        }
        if used.nodes.is_empty() {
            let _ = writeln!(out, "    (void)info;");
        } else {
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
        out.push_str(&text);
        // What a residual or an entry holds, multiplied by the multiplier: m
        // devices in parallel draw m times the current and the charge.
        let value = |part: Option<NodeId>| match part {
            None => "0.0".to_owned(),
            Some(part) if scaled => format!("mfactor * v{}", part.0),
            Some(part) => format!("v{}", part.0),
        };
        let stores =
            |flag: &str, field: &str, part: &dyn Fn(&Option<Residual>) -> Option<NodeId>| {
                let mut text = String::new();
                if nodes.iter().any(|(_, residual)| part(residual).is_some()) {
                    let _ = writeln!(text, "    if ((info->flags & {flag}) != 0u) {{");
                    for (index, residual) in &nodes {
                        if part(residual).is_some() {
                            let _ = writeln!(
                                text,
                                "        in->{field}[{index}] = {};",
                                value(part(residual))
                            );
                        }
                    }
                    let _ = writeln!(text, "    }}");
                }
                text
            };
        out.push_str(&stores(
            "OSDI_CALC_RESIST_RESIDUAL",
            "resist_residual",
            &|residual| residual.as_ref().and_then(|r| r.static_part),
        ));
        out.push_str(&stores(
            "OSDI_CALC_REACT_RESIDUAL",
            "react_residual",
            &|residual| residual.as_ref().and_then(|r| r.charge),
        ));
        // Every entry is stored, zero where it has no resistive part, as
        // `load_jacobian_tran` adds `jacobian_resist` for all of them.
        if !jacobian.entries().is_empty() {
            let _ = writeln!(
                out,
                "    if ((info->flags & OSDI_CALC_RESIST_JACOBIAN) != 0u) {{"
            );
            for (index, entry) in jacobian.entries().iter().enumerate() {
                let _ = writeln!(
                    out,
                    "        in->jacobian_resist[{index}] = {};",
                    value(entry.static_part)
                );
            }
            let _ = writeln!(out, "    }}");
            let _ = writeln!(
                out,
                "    if ((info->flags & OSDI_CALC_REACT_JACOBIAN) != 0u) {{"
            );
            for (index, entry) in jacobian.entries().iter().enumerate() {
                let _ = writeln!(
                    out,
                    "        in->jacobian_react[{index}] = {};",
                    value(entry.charge)
                );
            }
            let _ = writeln!(out, "    }}");
        }
        if !noise.is_empty() {
            let _ = writeln!(out, "    if ((info->flags & OSDI_CALC_NOISE) != 0u) {{");
            out.push_str(&noise_text);
            for (index, source) in noise.iter().enumerate() {
                // The noise power of m devices in parallel is m times ours.
                let _ = writeln!(
                    out,
                    "        in->noise_argument[{index}] = mfactor * z{};",
                    source.argument.0
                );
                if let Some(exponent) = source.exponent {
                    let _ = writeln!(
                        out,
                        "        in->noise_exponent[{index}] = z{};",
                        exponent.0
                    );
                }
            }
            let _ = writeln!(out, "    }}");
        }
        if !messages.is_empty() {
            self.write_messages(&unknowns, out);
        }
        for index in &missing {
            let param = &self.source.sim_params[*index];
            let message = format!(
                "$simparam(\"{}\"): the simulator supplies no simulation parameter of that name, and the call gives no default\n",
                param.param
            );
            let _ = writeln!(
                out,
                "    if (compactc_missing(&info->paras, {})) {{ /* `{}` supplies none */",
                c_string(&param.param),
                param.param
            );
            let _ = writeln!(out, "        if (!in->fatal_reported) {{");
            let _ = writeln!(
                out,
                "            compactc_log(handle, compactc_text({}), OSDI_LOG_LVL_FATAL, {});",
                c_string(&message),
                c_string("compactc: a $simparam parameter the simulator does not supply, and the call gives no default\n")
            );
            let _ = writeln!(out, "            in->fatal_reported = true;");
            let _ = writeln!(out, "        }}");
            let _ = writeln!(out, "        flags = OSDI_EVAL_FATAL;");
            let _ = writeln!(out, "    }}");
        }
        if messages.is_empty() && missing.is_empty() {
            let _ = writeln!(out, "    return 0u;");
        } else {
            let _ = writeln!(out, "    return flags;");
        }
        let _ = writeln!(out, "}}");
        Ok(())
    }

    /// Writes the messages of the tasks (§4.1.1, §6.7): the rule that lets
    /// them report, then each task in the order it is written, where the
    /// conditions that lead to it hold. The interface has no flag that says
    /// an iteration was accepted, so the rule is that a task reports when two
    /// evaluations of the instance in a row see the same solution: the same
    /// `abstime` and the same voltage at every unknown. A simulator iterates
    /// until its solution holds still and then evaluates the device once more
    /// at it (measured with ngspice 47, 2026-12-28), so the message carries
    /// the values the simulator accepted, once per point, and the iterations
    /// before it report nothing. `$fatal` reports at once and returns the
    /// fatal flag, whatever the iteration (9.7.3); `$finish` and `$stop`
    /// return their flags where the rule lets them report (9.7.1, 9.7.2).
    fn write_messages(&self, unknowns: &[usize], out: &mut String) {
        let _ = writeln!(
            out,
            "    /* A task reports when two evaluations in a row see the same solution: the same abstime and the same voltage at every unknown. The iterations before that change the solution and report nothing; the evaluations after it report nothing more. */"
        );
        let _ = writeln!(out, "    int same = (info->abstime == in->last_abstime);");
        for index in unknowns {
            let _ = writeln!(
                out,
                "    same = same && (solve[in->node_mapping[{index}]] == in->last_solve[{index}]);"
            );
        }
        for index in unknowns {
            let _ = writeln!(
                out,
                "    in->last_solve[{index}] = solve[in->node_mapping[{index}]];"
            );
        }
        let _ = writeln!(out, "    in->last_abstime = info->abstime;");
        let _ = writeln!(out, "    const int accepted = same && !in->repeated;");
        let _ = writeln!(out, "    in->repeated = same;");
        for message in self.lowered().messages() {
            let name = message.kind.as_str();
            let mut conditions = Vec::new();
            if !matches!(message.kind, TaskKind::Fatal) {
                conditions.push("accepted".to_owned());
            }
            conditions.extend(message.conditions.iter().map(|(condition, when)| {
                format!("(v{} {} 0.0)", condition.0, if *when { "!=" } else { "==" })
            }));
            let guard = conditions.join(" && ");
            // `$finish` and `$stop` say nothing: the simulator prints what
            // its diagnostics ask (9.7.1, 9.7.2).
            let level = match message.kind {
                TaskKind::Strobe | TaskKind::Display | TaskKind::Write => {
                    Some("OSDI_LOG_LVL_DISPLAY")
                }
                TaskKind::Info => Some("OSDI_LOG_LVL_INFO"),
                TaskKind::Warning => Some("OSDI_LOG_LVL_WARN"),
                TaskKind::Error => Some("OSDI_LOG_LVL_ERR"),
                TaskKind::Fatal => Some("OSDI_LOG_LVL_FATAL"),
                TaskKind::Finish | TaskKind::Stop => None,
            };
            let flag = match message.kind {
                TaskKind::Fatal => Some("OSDI_EVAL_FATAL"),
                TaskKind::Finish => Some("OSDI_EVAL_FINISH"),
                TaskKind::Stop => Some("OSDI_EVAL_STOP"),
                _ => None,
            };
            let reports = level.is_some();
            let level = level.unwrap_or("");
            let _ = writeln!(out, "    /* {} */", name);
            let _ = writeln!(out, "    if ({guard}) {{");
            if message.kind == TaskKind::Fatal {
                let _ = writeln!(out, "        if (!in->fatal_reported) {{");
            }
            let body = |out: &mut String, indent: &str| {
                if message.parts.is_empty() {
                    let _ = writeln!(out, "{indent}char *msg = compactc_text(\"\");");
                }
                for part in &message.parts {
                    match part {
                        MessagePart::Text(text) => {
                            if std::ptr::eq(part, &message.parts[0]) {
                                let _ = writeln!(
                                    out,
                                    "{indent}char *msg = compactc_text({});",
                                    c_string(text)
                                );
                            } else {
                                let _ = writeln!(
                                    out,
                                    "{indent}msg = compactc_more(msg, {});",
                                    c_string(text)
                                );
                            }
                        }
                        MessagePart::Argument {
                            node,
                            format,
                            integer,
                        } => {
                            let call = match format {
                                Format::Integer(spec) => {
                                    format!(
                                        "compactc_integer(msg, {}, compactc_to_int(v{}))",
                                        c_string(spec),
                                        node.0
                                    )
                                }
                                Format::Real(spec) => {
                                    format!("compactc_format(msg, {}, v{})", c_string(spec), node.0)
                                }
                                Format::Default if *integer => {
                                    format!(
                                        "compactc_integer(msg, \"%lld\", compactc_to_int(v{}))",
                                        node.0
                                    )
                                }
                                Format::Default => {
                                    format!("compactc_format(msg, \"%g\", v{})", node.0)
                                }
                            };
                            if std::ptr::eq(part, &message.parts[0]) {
                                let _ = writeln!(out, "{indent}char *msg = compactc_text(\"\");");
                            }
                            let _ = writeln!(out, "{indent}msg = {call};");
                        }
                    }
                }
                if message.newline {
                    let _ = writeln!(out, "{indent}msg = compactc_more(msg, \"\\n\");");
                }
                let fallback = format!("compactc: the message of {name} could not be formatted\n");
                let _ = writeln!(
                    out,
                    "{indent}compactc_log(handle, msg, {level}, {});",
                    c_string(&fallback)
                );
            };
            if message.kind == TaskKind::Fatal {
                body(out, "            ");
                let _ = writeln!(out, "            in->fatal_reported = true;");
                let _ = writeln!(out, "        }}");
            } else if reports {
                body(out, "        ");
            }
            if let Some(flag) = flag {
                let _ = writeln!(out, "        flags = {flag};");
            }
            let _ = writeln!(out, "    }}");
        }
    }

    /// Writes the loads (§3.5-§3.14): the residuals into the right-hand side
    /// through the node mapping, the SPICE right-hand side, and the entries
    /// of the Jacobian into the matrices the simulator addresses.
    fn write_loads(&self, p: &str, out: &mut String) {
        let jacobian = self.dag.jacobian();
        let nodes = self
            .unknowns()
            .map(|(index, node)| (index, jacobian.residual(node).cloned()))
            .collect::<Vec<_>>();
        let entries = jacobian.entries();
        let row = |index: usize| {
            entries
                .iter()
                .enumerate()
                .filter(|(_, entry)| self.unknown(entry.row) == Some(index))
                .collect::<Vec<_>>()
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
            if nodes.iter().any(|(_, residual)| {
                residual.as_ref().is_some_and(|r| {
                    (reactive && r.charge.is_some()) || (!reactive && r.static_part.is_some())
                })
            }) {
                let _ = writeln!(out, "    const {p}Instance *in = inst;");
                let _ = writeln!(out, "    (void)model;");
                for (index, residual) in &nodes {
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
                .filter(|(_, residual)| {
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
                let _ = writeln!(
                    out,
                    "    /* J x minus the stored current (§2.4), through the node mapping. */"
                );
                for (index, residual) in rows {
                    let static_residual =
                        residual.as_ref().is_some_and(|r| r.static_part.is_some());
                    let mut terms = Vec::new();
                    for (position, entry) in row(*index) {
                        let column = self.unknown(entry.col).expect("a column is an unknown");
                        let solve = format!("prev_solve[in->node_mapping[{column}]]");
                        let term = match (entry.static_part, entry.charge, transient) {
                            (Some(_), Some(_), true) => {
                                format!("(in->jacobian_resist[{position}] + alpha * in->jacobian_react[{position}]) * {solve}")
                            }
                            (Some(_), _, _) => {
                                format!("in->jacobian_resist[{position}] * {solve}")
                            }
                            (None, Some(_), true) => {
                                format!("alpha * in->jacobian_react[{position}] * {solve}")
                            }
                            (None, _, _) => continue,
                        };
                        terms.push(term);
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
                    let _ = writeln!(
                        out,
                        "    dst[in->node_mapping[{index}]] += {product}{current};"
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
    /// `freq^exp` (Accellera Verilog-AMS LRM, 4.6.4.2). The natural
    /// logarithm of each density goes to `ln_noise_dens` only when the
    /// compilation asks for it: ngspice 42 and 47 pass no array there
    /// (measured, 2026-12-27). A module without a noise source gets no
    /// function: its descriptor names the no-op of the library.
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
            if source.exponent.is_some() {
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
