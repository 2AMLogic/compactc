//! Parser for ngspice `.raw` plot files, in their binary and ASCII forms.

use std::fmt;
use std::mem::size_of;
use std::str::from_utf8;

/// One value of a plot vector.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    /// Real part; the value itself in a `real` plot.
    pub re: f64,
    /// Imaginary part; zero in a `real` plot.
    pub im: f64,
}

impl Sample {
    /// A value of a `real` plot.
    pub const fn real(re: f64) -> Self {
        Self { re, im: 0.0 }
    }

    /// A value of a `complex` plot.
    pub const fn new(re: f64, im: f64) -> Self {
        Self { re, im }
    }
}

/// A named vector of a plot, such as `v(out)` of kind `voltage`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Variable {
    /// Vector name as written in the plot.
    pub name: String,
    /// Vector kind as written in the plot, such as `time`, `voltage` or `current`.
    pub kind: String,
}

/// A plot vector together with the sweep values of its plot.
#[derive(Clone, Debug, PartialEq)]
pub struct Signal {
    /// Vector name.
    pub name: String,
    /// Sweep value of every point; empty when the plot has no sweep variable.
    pub sweep: Vec<f64>,
    /// One value per point.
    pub samples: Vec<Sample>,
}

/// A malformed `.raw` file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    /// One-based line at which the file went wrong.
    pub line: usize,
    /// What is wrong.
    pub message: String,
}

impl ParseError {
    fn new(line: usize, message: impl Into<String>) -> Self {
        Self {
            line,
            message: message.into(),
        }
    }
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "raw file line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for ParseError {}

/// One plot of a `.raw` file: its header, its vectors and their values.
#[derive(Clone, Debug, PartialEq)]
pub struct RawData {
    header: Vec<(String, String)>,
    variables: Vec<Variable>,
    points: usize,
    complex: bool,
    data: Vec<f64>,
}

impl RawData {
    /// Parses the first plot of a `.raw` file.
    ///
    /// Both data sections are understood: `Binary:`, a stream of IEEE-754
    /// little-endian `f64` in point-major order, and `Values:`, the same
    /// numbers as text with `re,im` pairs in a `complex` plot.
    pub fn parse(bytes: &[u8]) -> Result<RawData, ParseError> {
        let mut lines = Lines::new(bytes);
        let mut header = Vec::new();
        let mut variables = Vec::new();
        while let Some(raw) = lines.next() {
            let text = utf8(raw, lines.line)?;
            match text.trim() {
                "Variables:" => {
                    let count = header_count(&header, "No. Variables", lines.line)?;
                    variables = read_variables(&mut lines, count)?;
                }
                "Binary:" | "Values:" => {
                    let points = header_count(&header, "No. Points", lines.line)?;
                    if variables.is_empty() {
                        return Err(ParseError::new(lines.line, "missing Variables section"));
                    }
                    let complex = is_complex(&header);
                    let data =
                        read_data(&mut lines, text.trim(), variables.len(), points, complex)?;
                    return Ok(RawData {
                        header,
                        variables,
                        points,
                        complex,
                        data,
                    });
                }
                _ => {
                    let (key, value) = text.trim().split_once(':').ok_or_else(|| {
                        ParseError::new(lines.line, "header line has no 'key: value' form")
                    })?;
                    header.push((key.trim().to_owned(), value.trim().to_owned()));
                }
            }
        }
        Err(ParseError::new(
            lines.line + 1,
            "file ends before a data marker",
        ))
    }

    /// The `Title` header field; empty when the plot has none.
    pub fn title(&self) -> &str {
        self.header("Title").unwrap_or_default()
    }

    /// The `Plotname` header field; empty when the plot has none.
    pub fn plot_name(&self) -> &str {
        self.header("Plotname").unwrap_or_default()
    }

    /// Whether the `Flags` header field names `complex`.
    pub fn is_complex(&self) -> bool {
        self.complex
    }

    /// The number of points in the plot.
    pub fn points(&self) -> usize {
        self.points
    }

    /// The vectors of the plot, in file order.
    pub fn variables(&self) -> &[Variable] {
        &self.variables
    }

    /// The value of a header field, matched case-insensitively.
    pub fn header(&self, key: &str) -> Option<&str> {
        header_value(&self.header, key)
    }

    /// The sweep vector, which is the first vector of every plot except an
    /// operating point.
    pub fn sweep_variable(&self) -> Option<&Variable> {
        if self.plot_name().eq_ignore_ascii_case("Operating Point") {
            None
        } else {
            self.variables.first()
        }
    }

    /// The sweep value of every point; `None` for an operating point.
    pub fn sweep(&self) -> Option<Vec<f64>> {
        self.sweep_variable()?;
        (0..self.points)
            .map(|point| self.sample(0, point).map(|s| s.re))
            .collect()
    }

    /// One value of one vector; `None` when either index is out of range.
    pub fn sample(&self, variable: usize, point: usize) -> Option<Sample> {
        if variable >= self.variables.len() || point >= self.points {
            return None;
        }
        Some(self.value(variable, point))
    }

    /// The vector named `name` with the sweep values of the plot.
    pub fn signal(&self, name: &str) -> Option<Signal> {
        let variable = self.variable_index(name)?;
        let sweep = self.sweep().unwrap_or_default();
        let samples = (0..self.points)
            .map(|point| self.value(variable, point))
            .collect();
        Some(Signal {
            name: name.to_owned(),
            sweep,
            samples,
        })
    }

    /// The index of the first vector named `name`; `None` when there is
    /// none. The match is case-sensitive.
    pub(crate) fn variable_index(&self, name: &str) -> Option<usize> {
        self.variables.iter().position(|v| v.name == name)
    }

    /// [`Self::sample`] for indices the caller has checked.
    pub(crate) fn value(&self, variable: usize, point: usize) -> Sample {
        let width = 1 + usize::from(self.complex);
        let base = (point * self.variables.len() + variable) * width;
        Sample {
            re: self.data[base],
            im: if self.complex {
                self.data[base + 1]
            } else {
                0.0
            },
        }
    }
}

struct Lines<'a> {
    bytes: &'a [u8],
    pos: usize,
    line: usize,
}

impl<'a> Lines<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            pos: 0,
            line: 0,
        }
    }
}

impl<'a> Iterator for Lines<'a> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<&'a [u8]> {
        let rest = &self.bytes[self.pos..];
        let end = rest.iter().position(|&b| b == b'\n').unwrap_or(rest.len());
        if end == 0 && rest.is_empty() {
            return None;
        }
        self.line += 1;
        self.pos += end + usize::from(end < rest.len());
        let mut line = &rest[..end];
        if line.last() == Some(&b'\r') {
            line = &line[..line.len() - 1];
        }
        Some(line)
    }
}

fn utf8(raw: &[u8], line: usize) -> Result<&str, ParseError> {
    from_utf8(raw).map_err(|_| ParseError::new(line, "line is not valid UTF-8"))
}

fn header_value<'a>(header: &'a [(String, String)], key: &str) -> Option<&'a str> {
    header
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v.as_str())
}

fn header_count(header: &[(String, String)], key: &str, line: usize) -> Result<usize, ParseError> {
    let value =
        header_value(header, key).ok_or_else(|| ParseError::new(line, format!("missing {key}")))?;
    value
        .parse()
        .map_err(|_| ParseError::new(line, format!("invalid {key}: '{value}'")))
}

fn is_complex(header: &[(String, String)]) -> bool {
    header_value(header, "Flags").is_some_and(|flags| {
        flags
            .split_whitespace()
            .any(|flag| flag.eq_ignore_ascii_case("complex"))
    })
}

fn read_variables(lines: &mut Lines, count: usize) -> Result<Vec<Variable>, ParseError> {
    if count == 0 {
        return Err(ParseError::new(lines.line, "invalid No. Variables: '0'"));
    }
    (0..count)
        .map(|index| {
            let raw = lines.next().ok_or_else(|| {
                ParseError::new(
                    lines.line + 1,
                    format!("Variables section ends early: {count} variable lines expected"),
                )
            })?;
            let text = utf8(raw, lines.line)?.trim();
            let mut fields = text.split_whitespace();
            let parsed = match (fields.next(), fields.next(), fields.next()) {
                (Some(at), Some(name), Some(kind)) if at.parse::<usize>() == Ok(index) => {
                    Ok(Variable {
                        name: name.to_owned(),
                        kind: kind.to_owned(),
                    })
                }
                (Some(at), Some(_), Some(_)) if at.parse::<usize>().is_ok() => Err(
                    ParseError::new(lines.line, format!("variable {index} is indexed {at}")),
                ),
                _ => Err(ParseError::new(
                    lines.line,
                    format!("malformed variable line '{text}'"),
                )),
            };
            parsed
        })
        .collect()
}

fn read_data(
    lines: &mut Lines,
    marker: &str,
    variables: usize,
    points: usize,
    complex: bool,
) -> Result<Vec<f64>, ParseError> {
    if marker == "Values:" {
        return read_ascii(lines, variables, points, complex);
    }
    let width = variables * (1 + usize::from(complex));
    let needed = width
        .checked_mul(points)
        .and_then(|n| n.checked_mul(size_of::<f64>()))
        .ok_or_else(|| ParseError::new(lines.line, "plot size overflows"))?;
    let rest = &lines.bytes[lines.pos..];
    if rest.len() < needed {
        return Err(ParseError::new(
            lines.line,
            format!(
                "truncated binary data: expected {needed} bytes, found {}",
                rest.len()
            ),
        ));
    }
    if rest.len() > needed {
        let rows = (rest.len() - needed) / (width * size_of::<f64>());
        return Err(ParseError::new(
            lines.line,
            format!(
                "trailing {} bytes after the binary data: {rows} more row(s) than No. Points announces",
                rest.len() - needed
            ),
        ));
    }
    let (chunks, _) = rest.as_chunks::<{ size_of::<f64>() }>();
    Ok(chunks
        .iter()
        .map(|chunk| f64::from_le_bytes(*chunk))
        .collect())
}

fn read_ascii(
    lines: &mut Lines,
    variables: usize,
    points: usize,
    complex: bool,
) -> Result<Vec<f64>, ParseError> {
    let mut data = Vec::new();
    for point in 0..points {
        for variable in 0..variables {
            // The interactive `write` command puts a blank line between points.
            let raw = if point > 0 && variable == 0 {
                lines.find(|raw| !raw.iter().all(u8::is_ascii_whitespace))
            } else {
                lines.next()
            }
            .ok_or_else(|| {
                ParseError::new(
                    lines.line + 1,
                    format!("Values section ends early at point {point}"),
                )
            })?;
            let text = utf8(raw, lines.line)?;
            let mut fields = text.split_whitespace();
            let first = fields
                .next()
                .ok_or_else(|| ParseError::new(lines.line, "blank line in the Values section"))?;
            let token = if variable == 0 {
                if first.parse::<usize>() != Ok(point) {
                    return Err(ParseError::new(
                        lines.line,
                        format!("expected point index {point}, found '{first}'"),
                    ));
                }
                fields.next().ok_or_else(|| {
                    ParseError::new(
                        lines.line,
                        format!("missing value after point index {point}"),
                    )
                })?
            } else {
                first
            };
            if fields.next().is_some() {
                return Err(ParseError::new(lines.line, "extra field after ASCII value"));
            }
            let kind = if complex { "complex value" } else { "value" };
            let invalid = || ParseError::new(lines.line, format!("invalid {kind} '{token}'"));
            if complex {
                let (re, im) = token.split_once(',').ok_or_else(invalid)?;
                data.push(re.parse().map_err(|_| invalid())?);
                data.push(im.parse().map_err(|_| invalid())?);
            } else {
                data.push(token.parse().map_err(|_| invalid())?);
            }
        }
    }
    for raw in lines.by_ref() {
        if !raw.iter().all(u8::is_ascii_whitespace) {
            return Err(ParseError::new(
                lines.line,
                "trailing content after the Values section",
            ));
        }
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    const REAL_HEADER: &[&str] = &[
        "Title: rc low-pass probe",
        "Date: Sat Dec 19 21:56:45  2026",
        "Command: ngspice-47, Build Fri Nov 13 23:19:32 UTC 2026",
        "Plotname: Transient Analysis",
        "Flags: real",
        "No. Variables: 3",
        "No. Points: 2      ",
        "Variables:",
        "\t0\ttime\ttime",
        "\t1\tv(out)\tvoltage",
        "\t2\ti(v1)\tcurrent",
    ];
    const REAL_VALUES: [f64; 6] = [
        0.0,
        1.0,
        0.0,
        0.001,
        0.632_120_558_828_557_7,
        -0.000_367_879_441_171_442_3,
    ];
    const COMPLEX_HEADER: &[&str] = &[
        "Title: rc low-pass probe",
        "Plotname: AC Analysis",
        "Flags: complex",
        "No. Variables: 2",
        "No. Points: 2",
        "Variables:",
        "\t0\tfrequency\tfrequency\tgrid=3",
        "\t1\tv(out)\tvoltage",
    ];
    const OP_HEADER: &[&str] = &[
        "Title: divider probe",
        "Plotname: Operating Point",
        "Flags: real",
        "No. Variables: 2",
        "No. Points: 1",
        "Variables:",
        "\t0\tv(out)\tvoltage",
        "\t1\ti(v1)\tcurrent",
    ];

    fn text(lines: &[&str]) -> Vec<u8> {
        let mut out = Vec::new();
        for line in lines {
            out.extend_from_slice(line.as_bytes());
            out.push(b'\n');
        }
        out
    }

    fn binary(lines: &[&str], values: &[f64]) -> Vec<u8> {
        let mut out = text(lines);
        out.extend_from_slice(b"Binary:\n");
        for value in values {
            out.extend_from_slice(&value.to_le_bytes());
        }
        out
    }

    fn ascii(lines: &[&str], points: &[&[&str]]) -> Vec<u8> {
        let mut out = text(lines);
        out.extend_from_slice(b"Values:\n");
        for (index, point) in points.iter().enumerate() {
            for (variable, value) in point.iter().enumerate() {
                let lead = if variable == 0 {
                    format!("{index}\t\t")
                } else {
                    "\t".to_owned()
                };
                out.extend_from_slice(lead.as_bytes());
                out.extend_from_slice(value.as_bytes());
                out.push(b'\n');
            }
        }
        out
    }

    fn real_ascii() -> Vec<u8> {
        ascii(
            REAL_HEADER,
            &[
                &[
                    "0.000000000000000e+00",
                    "1.000000000000000e+00",
                    "0.000000000000000e+00",
                ],
                &[
                    "1.000000000000000e-03",
                    "6.321205588285577e-01",
                    "-3.687944117144230e-04",
                ],
            ],
        )
    }

    fn real_plot() -> RawData {
        RawData::parse(&binary(REAL_HEADER, &REAL_VALUES)).unwrap()
    }

    #[test]
    fn binary_real_plot_parses_header_variables_and_points() {
        let plot = real_plot();
        assert_eq!(plot.title(), "rc low-pass probe");
        assert_eq!(plot.plot_name(), "Transient Analysis");
        assert!(!plot.is_complex());
        assert_eq!(plot.points(), 2);
        assert_eq!(plot.header("Date"), Some("Sat Dec 19 21:56:45  2026"));
        assert_eq!(plot.header("date"), Some("Sat Dec 19 21:56:45  2026"));
        assert_eq!(plot.header("No. Points"), Some("2"));
        assert_eq!(plot.header("No-Such-Field"), None);
        let names: Vec<&str> = plot.variables().iter().map(|v| v.name.as_str()).collect();
        assert_eq!(names, ["time", "v(out)", "i(v1)"]);
        assert_eq!(plot.variables()[1].kind, "voltage");
        assert_eq!(plot.variables()[2].kind, "current");
    }

    #[test]
    fn binary_data_is_little_endian_and_point_major() {
        let plot = real_plot();
        assert_eq!(plot.sample(0, 0), Some(Sample::real(0.0)));
        assert_eq!(plot.sample(1, 1), Some(Sample::real(REAL_VALUES[4])));
        assert_eq!(plot.sample(2, 1), Some(Sample::real(REAL_VALUES[5])));
        assert_eq!(plot.sample(3, 0), None);
        assert_eq!(plot.sample(0, 2), None);
    }

    #[test]
    fn ascii_real_plot_parses_to_the_binary_samples() {
        let plot = RawData::parse(&real_ascii()).unwrap();
        assert_eq!(plot.title(), "rc low-pass probe");
        assert_eq!(plot.sample(0, 1), Some(Sample::real(0.001)));
        assert_eq!(
            plot.sample(1, 1),
            Some(Sample::real(0.632_120_558_828_557_7))
        );
        assert_eq!(
            plot.sample(2, 1),
            Some(Sample::real(-3.687_944_117_144_23e-4))
        );
    }

    #[test]
    fn complex_binary_plot_pairs_real_and_imaginary() {
        let plot = RawData::parse(&binary(
            COMPLEX_HEADER,
            &[1e3, 0.0, 0.1, -0.2, 1e4, 0.0, 0.01, -0.02],
        ))
        .unwrap();
        assert!(plot.is_complex());
        assert_eq!(plot.plot_name(), "AC Analysis");
        assert_eq!(plot.sample(0, 1), Some(Sample::new(1e4, 0.0)));
        assert_eq!(plot.sample(1, 0), Some(Sample::new(0.1, -0.2)));
        assert_eq!(plot.sample(1, 1), Some(Sample::new(0.01, -0.02)));
    }

    #[test]
    fn complex_ascii_plot_accepts_comma_pairs_and_denormals() {
        let bytes = ascii(
            COMPLEX_HEADER,
            &[
                &[
                    "1.000000000000000e+03,4.670908901919734e-310",
                    "2.470452303185765e-02,-1.552230961346477e-01",
                ],
                &["-3.162277660168379e+03,-1.5e+01", "2.5e-06,0"],
            ],
        );
        let plot = RawData::parse(&bytes).unwrap();
        assert!(plot.is_complex());
        assert_eq!(
            plot.sample(0, 0),
            Some(Sample::new(1e3, 4.670_908_901_919_73e-310))
        );
        assert_eq!(
            plot.sample(1, 0),
            Some(Sample::new(
                2.470_452_303_185_765e-2,
                -1.552_230_961_346_477e-1
            ))
        );
        assert_eq!(
            plot.sample(0, 1),
            Some(Sample::new(-3.162_277_660_168_379e3, -15.0))
        );
        assert_eq!(plot.sample(1, 1), Some(Sample::new(2.5e-6, 0.0)));
    }

    #[test]
    fn variable_lines_may_carry_extra_fields() {
        let plot = RawData::parse(&binary(COMPLEX_HEADER, &[0.0; 8])).unwrap();
        assert_eq!(
            plot.sweep_variable().map(|v| v.name.as_str()),
            Some("frequency")
        );
        assert_eq!(
            plot.sweep_variable().map(|v| v.kind.as_str()),
            Some("frequency")
        );
    }

    #[test]
    fn sweep_plot_exposes_the_sweep_and_its_signals() {
        let plot = real_plot();
        assert_eq!(plot.sweep_variable().map(|v| v.name.as_str()), Some("time"));
        assert_eq!(plot.sweep(), Some(vec![0.0, 0.001]));
        let signal = plot.signal("v(out)").unwrap();
        assert_eq!(signal.name, "v(out)");
        assert_eq!(signal.sweep, [0.0, 0.001]);
        assert_eq!(
            signal.samples,
            [Sample::real(1.0), Sample::real(REAL_VALUES[4])]
        );
        let current = plot.signal("i(v1)").unwrap();
        assert_eq!(
            current.samples,
            [Sample::real(0.0), Sample::real(REAL_VALUES[5])]
        );
        assert_eq!(plot.signal("v(missing)"), None);
    }

    #[test]
    fn operating_point_plot_has_no_sweep() {
        let plot = RawData::parse(&binary(OP_HEADER, &[0.5, -0.0005])).unwrap();
        assert_eq!(plot.plot_name(), "Operating Point");
        assert_eq!(plot.sweep_variable(), None);
        assert_eq!(plot.sweep(), None);
        assert_eq!(plot.points(), 1);
        let signal = plot.signal("v(out)").unwrap();
        assert_eq!(signal.sweep, Vec::<f64>::new());
        assert_eq!(signal.samples, [Sample::real(0.5)]);
        assert_eq!(
            plot.signal("i(v1)").map(|s| s.samples),
            Some(vec![Sample::real(-0.0005)])
        );
    }

    #[test]
    fn a_signal_reads_the_first_vector_of_a_duplicated_name() {
        let mut header = REAL_HEADER.to_vec();
        header[5] = "No. Variables: 4";
        header.push("\t3\tv(out)\tcurrent");
        let plot = RawData::parse(&binary(
            &header,
            &[
                0.0,
                1.0,
                0.0,
                7.0,
                0.001,
                0.632_120_558_828_557_7,
                -0.000_367_879_441_171_442_3,
                8.0,
            ],
        ))
        .unwrap();
        let signal = plot.signal("v(out)").unwrap();
        assert_eq!(
            signal.samples,
            [Sample::real(1.0), Sample::real(0.632_120_558_828_557_7)]
        );
        assert_eq!(signal.sweep, [0.0, 0.001]);
        assert_eq!(plot.signal("V(out)"), None);
    }

    #[test]
    fn crlf_line_endings_are_accepted_in_both_forms() {
        fn crlf(bytes: &[u8]) -> Vec<u8> {
            let mut out = Vec::new();
            for &b in bytes {
                if b == b'\n' {
                    out.push(b'\r');
                }
                out.push(b);
            }
            out
        }
        let plot = RawData::parse(&crlf(&real_ascii())).unwrap();
        assert_eq!(
            plot.sample(1, 1),
            Some(Sample::real(0.632_120_558_828_557_7))
        );
        let plot = RawData::parse(&crlf(&binary(REAL_HEADER, &REAL_VALUES))).unwrap();
        assert_eq!(plot.sample(1, 1), Some(Sample::real(REAL_VALUES[4])));
    }

    #[test]
    fn a_plot_without_points_parses_to_empty_signals() {
        let mut header = REAL_HEADER.to_vec();
        header[6] = "No. Points: 0";
        let plot = RawData::parse(&binary(&header, &[])).unwrap();
        assert_eq!(plot.points(), 0);
        assert_eq!(plot.sweep(), Some(vec![]));
        assert_eq!(plot.signal("v(out)").map(|s| s.samples), Some(vec![]));
    }

    #[test]
    fn a_missing_flags_field_means_a_real_plot() {
        let header: Vec<&str> = REAL_HEADER
            .iter()
            .copied()
            .filter(|l| !l.starts_with("Flags"))
            .collect();
        let plot = RawData::parse(&binary(&header, &REAL_VALUES)).unwrap();
        assert!(!plot.is_complex());
        assert_eq!(plot.sample(1, 1), Some(Sample::real(REAL_VALUES[4])));
    }

    #[test]
    fn title_and_plot_name_take_the_first_header_field_ignoring_case() {
        let header = [
            "tItLe: divider probe",
            "TITLE: a later duplicate",
            "pLoTnAmE: OPERATING POINT",
            "PLOTNAME: Transient Analysis",
            "Flags: real",
            "No. Variables: 2",
            "No. Points: 1",
            "Variables:",
            "\t0\tv(out)\tvoltage",
            "\t1\ti(v1)\tcurrent",
        ];
        for bytes in [
            binary(&header, &[0.5, -0.0005]),
            ascii(&header, &[&["0.5", "-0.0005"]]),
        ] {
            let plot = RawData::parse(&bytes).unwrap();
            assert_eq!(plot.title(), "divider probe");
            assert_eq!(plot.plot_name(), "OPERATING POINT");
            assert_eq!(plot.header("title"), Some(plot.title()));
            assert_eq!(plot.header("PlotName"), Some(plot.plot_name()));
            assert_eq!(plot.sweep_variable(), None);
            assert_eq!(plot.sweep(), None);
        }
    }

    #[test]
    fn missing_title_and_plot_name_are_empty_and_leave_the_first_vector_as_the_sweep() {
        let header = [
            "Date: Sat Dec 19 21:56:45  2026",
            "Flags: real",
            "No. Variables: 2",
            "No. Points: 1",
            "Variables:",
            "\t0\tv(out)\tvoltage",
            "\t1\ti(v1)\tcurrent",
        ];
        let plot = RawData::parse(&binary(&header, &[0.5, -0.0005])).unwrap();
        assert_eq!(plot.title(), "");
        assert_eq!(plot.plot_name(), "");
        assert_eq!(plot.header("Title"), None);
        assert_eq!(plot.header("Plotname"), None);
        assert_eq!(
            plot.sweep_variable().map(|v| v.name.as_str()),
            Some("v(out)")
        );
        assert_eq!(plot.sweep(), Some(vec![0.5]));
        assert_eq!(plot.signal("i(v1)").map(|s| s.sweep), Some(vec![0.5]));
    }

    fn parse_error(bytes: &[u8]) -> ParseError {
        RawData::parse(bytes).unwrap_err()
    }

    #[test]
    fn truncated_binary_data_is_an_error_at_the_binary_line() {
        let mut bytes = binary(REAL_HEADER, &REAL_VALUES);
        bytes.truncate(bytes.len() - 3);
        let err = parse_error(&bytes);
        assert_eq!(err.line, REAL_HEADER.len() + 1);
        assert!(err.message.contains("truncated"), "{err}");
        assert!(err.message.contains("48"), "{err}");
        assert_eq!(
            err.to_string(),
            format!("raw file line {}: {}", err.line, err.message)
        );
    }

    #[test]
    fn trailing_binary_bytes_are_an_error() {
        let mut bytes = binary(REAL_HEADER, &REAL_VALUES);
        for value in [0.0f64; 3] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        let err = parse_error(&bytes);
        assert!(err.message.contains("trailing 24 bytes"), "{err}");
        assert!(err.message.contains("1 more row(s)"), "{err}");
    }

    #[test]
    fn missing_or_invalid_counts_are_errors() {
        let no_points: Vec<&str> = REAL_HEADER
            .iter()
            .copied()
            .filter(|l| !l.starts_with("No. Points"))
            .collect();
        assert_eq!(
            parse_error(&binary(&no_points, &REAL_VALUES)).message,
            "missing No. Points"
        );

        let no_variables: Vec<&str> = REAL_HEADER
            .iter()
            .copied()
            .filter(|l| !l.starts_with("No. Variables"))
            .collect();
        assert_eq!(
            parse_error(&binary(&no_variables, &REAL_VALUES)).message,
            "missing No. Variables"
        );

        let mut bad_count = REAL_HEADER.to_vec();
        bad_count[6] = "No. Points: two";
        assert_eq!(
            parse_error(&binary(&bad_count, &REAL_VALUES)).message,
            "invalid No. Points: 'two'"
        );

        let mut no_variables = REAL_HEADER.to_vec();
        no_variables[5] = "No. Variables: 0";
        assert_eq!(
            parse_error(&binary(&no_variables, &REAL_VALUES)).message,
            "invalid No. Variables: '0'"
        );
    }

    #[test]
    fn data_without_a_variable_table_is_rejected() {
        for marker in ["Values:", "Binary:"] {
            for payload in ["", "unexpected data"] {
                let bytes = format!("No. Points: 1\nNo. Variables: 1\n{marker}\n{payload}");
                assert_eq!(
                    parse_error(bytes.as_bytes()).message,
                    "missing Variables section"
                );
            }
        }
    }

    #[test]
    fn a_malformed_header_line_is_an_error() {
        let mut header = REAL_HEADER.to_vec();
        header[0] = "Title rc low-pass probe";
        let err = parse_error(&binary(&header, &REAL_VALUES));
        assert_eq!(err.line, 1);
        assert_eq!(err.message, "header line has no 'key: value' form");
    }

    #[test]
    fn a_non_utf8_header_is_an_error() {
        let mut bytes = binary(REAL_HEADER, &REAL_VALUES);
        bytes[7] = 0xff;
        let err = parse_error(&bytes);
        assert_eq!(err.line, 1);
        assert!(err.message.contains("UTF-8"), "{err}");
    }

    #[test]
    fn a_file_without_a_data_marker_is_an_error() {
        let err = parse_error(&text(REAL_HEADER));
        assert_eq!(err.line, REAL_HEADER.len() + 1);
        assert!(err.message.contains("data marker"), "{err}");
    }

    #[test]
    fn variable_lines_are_checked() {
        let mut gapped = REAL_HEADER.to_vec();
        gapped[9] = "\t2\tv(out)\tvoltage";
        let err = parse_error(&binary(&gapped, &REAL_VALUES));
        assert_eq!(err.line, 10);
        assert_eq!(err.message, "variable 1 is indexed 2");

        let mut short = REAL_HEADER.to_vec();
        short[9] = "\t1\tv(out)";
        let err = parse_error(&binary(&short, &REAL_VALUES));
        assert_eq!(err.line, 10);
        assert!(err.message.contains("variable line"), "{err}");

        let mut few = REAL_HEADER.to_vec();
        few.pop();
        let err = parse_error(&binary(&few, &REAL_VALUES));
        assert_eq!(err.line, REAL_HEADER.len());
        assert!(err.message.contains("malformed variable line"), "{err}");
    }

    #[test]
    fn ascii_write_separates_complete_points_with_blank_lines() {
        let mut bytes = text(REAL_HEADER);
        bytes.extend_from_slice(
            b"Values:\n 0\t0.0\n\t1.0\n\t0.0\n\n 1\t0.001\n\t0.63\n\t-0.00037\n\n",
        );
        let plot = RawData::parse(&bytes).unwrap();
        assert_eq!(plot.sample(2, 1), Some(Sample::real(-0.00037)));

        let mut missing = text(REAL_HEADER);
        missing.extend_from_slice(b"Values:\n 0\t0.0\n\t1.0\n\n 1\t0.001\n\t0.63\n\t-0.00037\n");
        assert_eq!(
            parse_error(&missing).message,
            "blank line in the Values section"
        );
    }

    #[test]
    fn an_index_without_a_value_does_not_supply_the_initial_time() {
        let bytes = ascii(
            REAL_HEADER,
            &[&["", "1.0", "0.0"], &["0.001", "0.63", "-0.00037"]],
        );
        let err = parse_error(&bytes);
        assert_eq!(err.line, REAL_HEADER.len() + 2);
        assert_eq!(err.message, "missing value after point index 0");
    }

    #[test]
    fn ascii_points_have_one_index_and_one_value_per_variable() {
        for (row, line, expected) in [
            (
                "0 0.001\n 1.0\n 2.0",
                0,
                "expected point index 1, found '0'",
            ),
            (
                "1 0.001 2.0\n 1.0\n 2.0",
                0,
                "extra field after ASCII value",
            ),
            (
                "1 0.001\n 1.0 2.0\n 2.0",
                1,
                "extra field after ASCII value",
            ),
        ] {
            let mut bytes = ascii(REAL_HEADER, &[&["0.0", "1.0", "2.0"]]);
            bytes.push(b'\n');
            bytes.extend_from_slice(row.as_bytes());
            let err = parse_error(&bytes);
            assert_eq!(err.line, REAL_HEADER.len() + 6 + line);
            assert_eq!(err.message, expected);
        }
    }

    #[test]
    fn broken_ascii_values_are_errors_on_their_line() {
        let first_line = REAL_HEADER.len() + 2;
        let bytes = ascii(REAL_HEADER, &[&["0.0", "oops", "0.0"]]);
        let err = parse_error(&bytes);
        assert_eq!(err.line, first_line + 1);
        assert_eq!(err.message, "invalid value 'oops'");

        let bytes = ascii(REAL_HEADER, &[&["0.0", "1.0,2.0", "0.0"]]);
        assert_eq!(parse_error(&bytes).message, "invalid value '1.0,2.0'");

        let bytes = ascii(
            COMPLEX_HEADER,
            &[&["1.0,0.0", "1.0,2.0,3.0"], &["2.0,0.0", "1.0,0.0"]],
        );
        let err = parse_error(&bytes);
        assert_eq!(err.line, COMPLEX_HEADER.len() + 3);
        assert_eq!(err.message, "invalid complex value '1.0,2.0,3.0'");

        let bytes = ascii(COMPLEX_HEADER, &[&["1.0,0.0", "2.0,0.0"], &["3.0,0.0"]]);
        let err = parse_error(&bytes);
        assert_eq!(err.line, COMPLEX_HEADER.len() + 5);
        assert!(err.message.contains("Values section ends early"), "{err}");

        let mut trailing = real_ascii();
        trailing.extend_from_slice(b"Values:\n");
        let err = parse_error(&trailing);
        assert_eq!(err.line, REAL_HEADER.len() + 8);
        assert!(err.message.contains("trailing"), "{err}");

        let mut padded = real_ascii();
        padded.extend_from_slice(b"\n\n");
        assert!(RawData::parse(&padded).is_ok());
    }
}
