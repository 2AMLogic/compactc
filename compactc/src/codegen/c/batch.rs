//! Experimental per-descriptor C entry points for batched DC evaluation.
//! Keep parameter resolution in OSDI setup and guarded arithmetic in OSDI
//! eval. Only the transport of their inputs and outputs is model-specific.

use std::fmt::Write as _;

use super::{Diagnostic, Input, Kind, Model, Scope};

impl Model<'_> {
    /// Each column is the value of one scalar field after successful setup.
    /// i32 and bool both round-trip exactly through a double. Keep the column
    /// layout private to this module's matching pack and eval functions.
    fn batch_fields(&self) -> Vec<String> {
        let mut fields = vec!["in->p_m".to_owned(), "in->temperature".to_owned()];
        for param in &self.params {
            let home = match param.scope {
                Scope::Model => "m",
                Scope::Instance => "in",
            };
            fields.push(format!("{home}->p_{}", param.c_name));
            if self.lowered().inputs().contains(&Input::Given(param.id)) {
                fields.push(format!("{home}->given_{}", param.c_name));
            }
        }
        for (_, name) in self.connected_ports() {
            fields.push(format!("in->connected_{name}"));
        }
        for (_, name) in self.setup() {
            fields.push(format!("in->s_{name}"));
        }
        for (id, entry) in self.lowered().loops().all.iter().enumerate() {
            for var in &entry.vars {
                fields.push(format!("in->loop_{id}_{}", var.var.0));
            }
        }
        fields
    }

    pub(super) fn write_batch(&self, index: usize, out: &mut String) -> Result<(), Diagnostic> {
        let unsupported = |span, feature| {
            Diagnostic::error(
                Kind::Unsupported,
                Some(span),
                format!("experimental batch evaluation does not support {feature}"),
            )
        };
        if let Some(call) = self.limits().first() {
            return Err(unsupported(call.span, "$limit".to_owned()));
        }
        if let Some(source) = self.noise().first() {
            return Err(unsupported(
                source.span,
                format!("noise source {}", source.function.as_str()),
            ));
        }
        if let Some(task) = self.lowered().messages().first() {
            return Err(unsupported(
                task.span,
                format!("simulator message task {}", task.kind.as_str()),
            ));
        }

        let p = format!("m{index}_");
        let batch = format!("compactc_batch_{index}_");
        let fields = self.batch_fields();
        let nodes = self.nodes.len();
        let entries = self.dag.jacobian().entries().len();
        let count = fields.len();
        let _ = writeln!(
            out,
            "
size_t {batch}fields(void) {{ return {count}; }}

void {batch}pack(size_t n, size_t lane, double *setup, const void *inst, const void *model) {{
    const {p}Instance *in = inst;
    const {p}Model *m = model;
    (void)m;"
        );
        for (col, field) in fields.iter().enumerate() {
            let _ = writeln!(out, "    setup[{col} * n + lane] = {field};");
        }
        let analysis = crate::osdi::calc::ANALYSIS_DC | crate::osdi::calc::ANALYSIS_STATIC;
        let _ = writeln!(out, "}}

uint32_t {batch}eval(size_t n, const double *setup, const double *bias,
                     const OsdiSimParas *paras, double *dst) {{
    uint32_t flags = 0u;
    OsdiSimInfo info = {{0}};
    if (paras) info.paras = *paras;
    info.flags = OSDI_CALC_RESIST_RESIDUAL | OSDI_CALC_REACT_RESIDUAL |
                 OSDI_CALC_RESIST_JACOBIAN | OSDI_CALC_REACT_JACOBIAN | {analysis}u; /* DC, static */
    for (size_t lane = 0; lane < n; ++lane) {{
        {p}Model model = {{0}}, *m = &model;
        {p}Instance instance = {{0}}, *in = &instance;");
        for (col, field) in fields.iter().enumerate() {
            let _ = writeln!(out, "        {field} = setup[{col} * n + lane];");
        }
        if nodes > 0 {
            let _ = writeln!(
                out,
                "        double solve[{nodes}];
        info.prev_solve = solve;
        for (size_t j = 0; j < {nodes}; ++j) {{
            in->node_mapping[j] = (uint32_t)j;
            solve[j] = bias[j * n + lane];
        }}"
            );
        } else {
            let _ = writeln!(out, "        (void)bias; (void)dst;");
        }
        let _ = writeln!(out, "        flags |= {p}eval(NULL, in, m, &info);");
        // Match the scalar loads into a zeroed destination, including -0.0.
        for (base, count, field) in [
            (0, nodes, "resist_residual"),
            (nodes, nodes, "react_residual"),
            (2 * nodes, entries, "jacobian_resist"),
            (2 * nodes + entries, entries, "jacobian_react"),
        ] {
            if count != 0 {
                let _ = writeln!(
                    out,
                    "        for (size_t j = 0; j < {count}; ++j) {{
            dst[({base} + j) * n + lane] = 0.0 + in->{field}[j];
        }}"
                );
            }
        }
        let _ = writeln!(out, "    }}\n    return flags;\n}}");
        Ok(())
    }
}
