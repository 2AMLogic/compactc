//! Inline column data (Accellera VAMS-2023 §§4.2.14, 9.21). Resolve the
//! shape, controls and sample values once, before any instance can use them.

use super::{ast, Analyzer, Expr, Function, Kind, Span, TableId};
use std::sync::Arc;

/// How to extend one end of an axis (VAMS-2023 Table 9-31).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Extrapolation {
    /// Hold the value at the endpoint.
    Constant,
    /// Continue the end segment.
    Linear,
    /// Signal a fatal evaluation.
    Error,
}

/// One column per input and one output. In two dimensions the outer
/// coordinate is stored once per isoline. Its inner samples and values
/// occupy the same half-open range `offsets[i]..offsets[i+1]`.
#[derive(Clone, Debug, PartialEq)]
pub struct Table {
    /// No outer coordinates for a one-dimensional lookup.
    pub(crate) outer: Vec<f64>,
    /// The start of each isoline and the total point count.
    pub(crate) offsets: Vec<usize>,
    /// Innermost coordinates, increasing within each isoline.
    pub(crate) inner: Vec<f64>,
    /// The dependent variable at each sample.
    pub(crate) values: Vec<f64>,
    /// Lower and upper extrapolation in input order.
    pub(crate) ends: [[Extrapolation; 2]; 2],
}

impl Table {
    pub(crate) fn dimensions(&self) -> usize {
        if self.outer.is_empty() {
            1
        } else {
            2
        }
    }

    pub(crate) fn can_fail(&self) -> bool {
        self.ends
            .iter()
            .flatten()
            .any(|&e| e == Extrapolation::Error)
    }
}

// A null field defaults independently of its neighbours. A single end
// character applies at both ends (VAMS-2023 §9.21.2, Syntax 9-16).
fn controls(text: &str, dimensions: usize) -> Result<[[Extrapolation; 2]; 2], &'static str> {
    use Extrapolation::*;
    let mut ends = [[Linear; 2]; 2];
    let fields = match text.split_once(';') {
        None => text,
        Some((fields, "1")) => fields,
        Some(_) => return Err("only dependent selector ';1' is supported"),
    };
    if fields.is_empty() {
        return Ok(ends);
    }
    if fields.split(',').count() != dimensions {
        return Err("expected one comma-separated control per input");
    }
    for (field, pair) in fields.split(',').zip(&mut ends) {
        let field = match field.as_bytes() {
            [b'1', rest @ ..] => rest,
            [b'0'..=b'9' | b'D' | b'I', ..] => {
                return Err("only interpolation degree 1 (linear) is supported")
            }
            rest => rest,
        };
        let end = |byte| match byte {
            b'C' => Ok(Constant),
            b'L' => Ok(Linear),
            b'E' => Ok(Error),
            _ => Err("extrapolation must be C, L or E"),
        };
        *pair = match field {
            [] => [Linear; 2],
            [both] => [end(*both)?; 2],
            [lo, hi] => [end(*lo)?, end(*hi)?],
            _ => return Err("expected optional degree 1 and at most two extrapolation characters"),
        };
    }
    Ok(ends)
}

impl Analyzer {
    pub(super) fn table_model(&mut self, args: &[ast::Expr], span: Span) -> Expr {
        let Some(dim) = args
            .iter()
            .position(|arg| matches!(arg.kind, ast::ExprKind::List(_) | ast::ExprKind::Str(_)))
        else {
            self.error(
                Kind::Unsupported,
                span,
                "`$table_model` requires inline assignment patterns for the data columns",
            );
            return Expr::invalid(span);
        };
        if matches!(args[dim].kind, ast::ExprKind::Str(_)) {
            self.error(
                Kind::Unsupported,
                args[dim].span,
                "`$table_model` requires inline columns and cannot read a file-based table",
            );
            return Expr::invalid(span);
        }
        if !(1..=2).contains(&dim) {
            self.error(
                Kind::Unsupported,
                span,
                "`$table_model` supports one or two independent inputs",
            );
            return Expr::invalid(span);
        }
        let (inputs, data) = args.split_at(dim);
        let Some(table) = self.inline_table(dim, data) else {
            return Expr::invalid(span);
        };
        let id = TableId(self.module.tables.len());
        self.module.tables.push(Arc::new(table));
        self.intrinsic(Function::TableModel(id), "$table_model", inputs, span)
    }

    fn inline_table(&mut self, dim: usize, data: &[ast::Expr]) -> Option<Table> {
        let (columns, ends) = match data {
            [columns @ .., ast::Expr {
                kind: ast::ExprKind::Str(text),
                span,
                ..
            }] => {
                let ends = match controls(text, dim) {
                    Ok(ends) => ends,
                    Err(reason) => {
                        self.error(
                            Kind::Unsupported,
                            *span,
                            format!("invalid `$table_model` control string: {reason}"),
                        );
                        return None;
                    }
                };
                (columns, ends)
            }
            _ => (data, [[Extrapolation::Linear; 2]; 2]),
        };
        if columns.len() != dim + 1 {
            let expected = dim + 1;
            let at = columns.get(expected).unwrap_or(&data[0]);
            self.error(
                Kind::InvalidCall,
                at.span,
                format!("`$table_model` expects {expected} inline columns and an optional control string"),
            );
            return None;
        }
        let mut entries: Vec<&[ast::Expr]> = Vec::with_capacity(columns.len());
        for column in columns {
            let ast::ExprKind::List(list) = &column.kind else {
                self.error(
                    Kind::Unsupported,
                    column.span,
                    "each `$table_model` column must be an inline assignment pattern",
                );
                return None;
            };
            if entries
                .first()
                .is_some_and(|first| first.len() != list.len())
            {
                self.error(
                    Kind::InvalidCall,
                    column.span,
                    "`$table_model` columns must have equal lengths",
                );
                return None;
            }
            entries.push(list.as_slice());
        }
        let mut table = Table {
            outer: Vec::new(),
            offsets: vec![0],
            inner: Vec::with_capacity(entries[0].len()),
            values: Vec::with_capacity(entries[0].len()),
            ends,
        };
        let mut sample = |expr: &ast::Expr| {
            self.constant_table_entry(expr, "$table_model", "sample", "VAMS-2023 §9.21")
        };
        let mut start = 0;
        for (row, output) in entries[dim].iter().enumerate() {
            if dim == 2 {
                let outer = sample(&entries[0][row])?;
                if table.outer.last().is_some_and(|&last| outer < last) {
                    self.error(
                        Kind::InvalidCall,
                        entries[0][row].span,
                        "`$table_model` outer coordinates must be sorted in increasing order",
                    );
                    return None;
                }
                if table.outer.last() != Some(&outer) {
                    if row > 0 {
                        start = table.inner.len();
                        table.offsets.push(start);
                    }
                    table.outer.push(outer);
                }
            }
            let arg = &entries[dim - 1][row];
            let inner = sample(arg)?;
            let value = sample(output)?;
            if let Some(&last) = table.inner[start..].last() {
                if inner < last {
                    self.error(
                        Kind::InvalidCall,
                        arg.span,
                        "`$table_model` coordinates must be sorted in increasing order within each isoline",
                    );
                    return None;
                }
                if inner == last {
                    if table.values.last() != Some(&value) {
                        self.error(
                            Kind::InvalidCall,
                            output.span,
                            "duplicate `$table_model` coordinates have different values",
                        );
                        return None;
                    }
                    continue;
                }
            }
            table.inner.push(inner);
            table.values.push(value);
        }
        table.offsets.push(table.inner.len());
        if table.outer.len() == 1 || table.offsets.windows(2).any(|w| w[1] - w[0] < 2) {
            self.error(
                Kind::InvalidCall,
                columns[0].span,
                "`$table_model` requires at least two distinct points per dimension and on every isoline",
            );
            return None;
        }
        Some(table)
    }
}
