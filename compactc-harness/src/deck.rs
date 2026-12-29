//! ngspice decks that hold exactly one analysis.

use std::fmt;
use std::path::{Path, PathBuf};

/// The frequency sweep of an AC analysis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AcScale {
    /// Points per decade.
    Dec,
    /// Points per octave.
    Oct,
    /// Linear spacing.
    Lin,
}

/// One analysis, rendered as the single analysis card of a [`Deck`].
#[derive(Clone, Debug, PartialEq)]
pub enum Analysis {
    /// `.op`: one operating point.
    Op,
    /// `.dc source start stop step`.
    Dc {
        /// Swept source or node pair, such as `V1`.
        source: String,
        /// First sweep value.
        start: f64,
        /// Last sweep value.
        stop: f64,
        /// Sweep increment.
        step: f64,
    },
    /// `.ac dec|oct|lin points start stop`.
    Ac {
        /// Spacing of the frequency grid.
        scale: AcScale,
        /// Points per decade, per octave, or in total.
        points: u32,
        /// First frequency in hertz.
        start: f64,
        /// Last frequency in hertz.
        stop: f64,
    },
    /// `.noise output source dec|oct|lin points start stop`: the noise
    /// spectrum at `output`, such as `v(out)`, for the input source
    /// `source`, which shall have an AC value. ngspice writes two plots,
    /// the spectral density curves and the integrated noise; the `.raw`
    /// file of a batch run holds the first, with `onoise_spectrum` and
    /// `inoise_spectrum` in units of the output over the square root of a
    /// hertz.
    Noise {
        /// The output, such as `v(out)`.
        output: String,
        /// The input source, such as `V1`.
        source: String,
        /// Spacing of the frequency grid.
        scale: AcScale,
        /// Points per decade, per octave, or in total.
        points: u32,
        /// First frequency in hertz.
        start: f64,
        /// Last frequency in hertz.
        stop: f64,
    },
    /// `.tran step stop`, its output placed on the `step` grid.
    Tran {
        /// Output step in seconds.
        step: f64,
        /// Stop time in seconds.
        stop: f64,
    },
    /// `.tran step stop uic`, reporting the actual time steps from the first
    /// solved point after skipping the operating point.
    TranUic {
        /// Output step in seconds.
        step: f64,
        /// Stop time in seconds.
        stop: f64,
    },
}

impl Analysis {
    /// The analysis card.
    pub fn card(&self) -> String {
        match self {
            Self::Op => ".op".to_owned(),
            Self::Dc {
                source,
                start,
                stop,
                step,
            } => format!(".dc {source} {start} {stop} {step}"),
            Self::Ac {
                scale,
                points,
                start,
                stop,
            } => {
                let scale = match scale {
                    AcScale::Dec => "dec",
                    AcScale::Oct => "oct",
                    AcScale::Lin => "lin",
                };
                format!(".ac {scale} {points} {start} {stop}")
            }
            Self::Noise {
                output,
                source,
                scale,
                points,
                start,
                stop,
            } => {
                let scale = match scale {
                    AcScale::Dec => "dec",
                    AcScale::Oct => "oct",
                    AcScale::Lin => "lin",
                };
                format!(".noise {output} {source} {scale} {points} {start} {stop}")
            }
            Self::Tran { step, stop } => format!(".tran {step} {stop}"),
            Self::TranUic { step, stop } => format!(".tran {step} {stop} uic"),
        }
    }

    fn validate(&self) -> Result<(), DeckError> {
        let finite = |card: &str, name: &str, value: f64| {
            value
                .is_finite()
                .then_some(())
                .ok_or_else(|| DeckError::InvalidAnalysis(format!("{card} {name} must be finite")))
        };
        let positive = |card: &str, name: &str, value: f64| {
            (value.is_finite() && value > 0.0)
                .then_some(())
                .ok_or_else(|| {
                    DeckError::InvalidAnalysis(format!("{card} {name} must be finite and positive"))
                })
        };
        // A sweep over frequencies: at least one point, from a start to a
        // stop that are both finite and positive.
        let sweep = |card: &str, points: u32, start: f64, stop: f64| {
            if points == 0 {
                return Err(DeckError::InvalidAnalysis(format!(
                    "{card} points must be at least 1"
                )));
            }
            positive(card, "start", start)?;
            positive(card, "stop", stop)
        };
        match self {
            Self::Op => Ok(()),
            Self::Dc {
                source,
                start,
                stop,
                step,
            } => {
                if source.is_empty() || source.split_whitespace().count() != 1 {
                    return Err(DeckError::InvalidAnalysis(
                        ".dc source must be a single name".to_owned(),
                    ));
                }
                finite(".dc", "start", *start)?;
                finite(".dc", "stop", *stop)?;
                finite(".dc", "step", *step)?;
                if *step == 0.0
                    || (*start < *stop && *step < 0.0)
                    || (*start > *stop && *step > 0.0)
                {
                    return Err(DeckError::InvalidAnalysis(
                        ".dc step must be nonzero and point toward stop".to_owned(),
                    ));
                }
                Ok(())
            }
            Self::Ac {
                points,
                start,
                stop,
                ..
            } => sweep(".ac", *points, *start, *stop),
            Self::Noise {
                output,
                source,
                points,
                start,
                stop,
                ..
            } => {
                if output.trim().is_empty() {
                    return Err(DeckError::InvalidAnalysis(
                        ".noise output must name a voltage or a current, as in v(out)".to_owned(),
                    ));
                }
                if source.is_empty() || source.split_whitespace().count() != 1 {
                    return Err(DeckError::InvalidAnalysis(
                        ".noise source must be a single name".to_owned(),
                    ));
                }
                sweep(".noise", *points, *start, *stop)
            }
            Self::Tran { step, stop } | Self::TranUic { step, stop } => {
                positive(".tran", "step", *step)?;
                positive(".tran", "stop", *stop)
            }
        }
    }
}

/// The data section of the `.raw` file a run writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RawFormat {
    /// A `Binary:` section.
    Binary,
    /// A `Values:` section.
    Ascii,
}

/// A netlist to run under one analysis.
///
/// ```
/// use compactc_harness::{Analysis, Deck, RawFormat};
///
/// let deck = Deck::new("rc low-pass")
///     .pre_osdi("/models/rc.osdi")
///     .line("V1 in 0 1")
///     .line("R1 in out 1k")
///     .saves(["v(out)", "i(v1)"]);
/// let text = deck.render(&Analysis::Tran { step: 1e-6, stop: 1e-3 }, RawFormat::Binary).unwrap();
/// assert!(text.starts_with("rc low-pass\n.control\npre_osdi /models/rc.osdi\n.endc\n.option interp\n"));
/// assert!(text.ends_with(".tran 0.000001 0.001\n.save v(out) i(v1)\n.end\n"));
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Deck {
    title: String,
    osdi: Vec<PathBuf>,
    lines: Vec<String>,
    saves: Vec<String>,
}

/// Why a deck cannot be rendered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeckError {
    /// A field contains a line break; names the kind of field.
    Newline(&'static str),
    /// A line is a card the harness owns: the analysis, `.end` or a control block.
    ReservedCard {
        /// One-based position of the line among the deck's lines.
        line: usize,
        /// The card.
        card: String,
    },
    /// An analysis argument is invalid.
    InvalidAnalysis(String),
}

impl fmt::Display for DeckError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Newline(what) => write!(f, "deck {what} contains a line break"),
            Self::ReservedCard { line, card } => {
                write!(f, "deck line {line} is the card '{card}', which the harness owns; pass the analysis to Harness::run")
            }
            Self::InvalidAnalysis(problem) => write!(f, "analysis {problem}"),
        }
    }
}

fn owned_card(line: &str) -> Option<String> {
    const OWNED: &[&str] = &[
        ".op", ".dc", ".ac", ".tran", ".tf", ".noise", ".pz", ".disto", ".sens", ".control",
        ".endc", ".end",
    ];
    let card = line.split_whitespace().next()?.to_ascii_lowercase();
    OWNED.contains(&card.as_str()).then_some(card)
}

impl std::error::Error for DeckError {}

impl Deck {
    /// An empty deck whose first line is `title`.
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            osdi: Vec::new(),
            lines: Vec::new(),
            saves: Vec::new(),
        }
    }

    /// Loads an OSDI shared object with `pre_osdi` in the control block.
    /// Relative paths are resolved against the caller's directory by Harness::run.
    pub fn pre_osdi(mut self, path: impl Into<PathBuf>) -> Self {
        self.osdi.push(path.into());
        self
    }

    /// Appends a netlist line: a device, model, parameter or include card.
    pub fn line(mut self, line: impl Into<String>) -> Self {
        self.lines.push(line.into());
        self
    }

    /// Restricts the `.raw` output to these vectors with `.save`.
    pub fn saves<I, S>(mut self, names: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.saves.extend(names.into_iter().map(Into::into));
        self
    }

    pub(crate) fn requested_vectors(&self) -> impl Iterator<Item = &str> {
        let save_cards = self.lines.iter().filter_map(|line| {
            let mut fields = line.trim_start().splitn(2, char::is_whitespace);
            if fields.next()?.eq_ignore_ascii_case(".save") {
                fields.next()
            } else {
                None
            }
        });
        self.saves
            .iter()
            .map(String::as_str)
            .chain(save_cards)
            .flat_map(str::split_whitespace)
            .filter(|name| {
                let name = name.to_ascii_lowercase();
                // The two vectors of a noise spectrum are named without the
                // `v(` or `i(` of a node voltage or a branch current.
                ((name.starts_with("v(") || name.starts_with("i(")) && name.ends_with(')'))
                    || name == "onoise_spectrum"
                    || name == "inoise_spectrum"
            })
    }

    /// The netlist text for `analysis`.
    pub fn render(&self, analysis: &Analysis, format: RawFormat) -> Result<String, DeckError> {
        self.render_with_base(analysis, format, None)
    }

    pub(crate) fn render_with_base(
        &self,
        analysis: &Analysis,
        format: RawFormat,
        base: Option<&Path>,
    ) -> Result<String, DeckError> {
        analysis.validate()?;
        let line_break = |what: &'static str, text: &str| {
            (text.contains('\n') || text.contains('\r')).then_some(DeckError::Newline(what))
        };
        if let Some(err) = line_break("title", &self.title) {
            return Err(err);
        }
        for path in &self.osdi {
            if let Some(err) = line_break("pre_osdi path", &path.to_string_lossy()) {
                return Err(err);
            }
        }
        for (index, line) in self.lines.iter().enumerate() {
            if let Some(err) = line_break("line", line) {
                return Err(err);
            }
            if let Some(card) = owned_card(line) {
                return Err(DeckError::ReservedCard {
                    line: index + 1,
                    card,
                });
            }
        }
        for save in &self.saves {
            if let Some(err) = line_break("save", save) {
                return Err(err);
            }
        }
        let mut out = String::from(&self.title);
        out.push('\n');
        if format == RawFormat::Ascii || !self.osdi.is_empty() {
            out.push_str(".control\n");
            if format == RawFormat::Ascii {
                out.push_str("set filetype=ascii\n");
            }
            for path in &self.osdi {
                let resolved = base.map(|base| base.join(path));
                let path = resolved.as_deref().unwrap_or(path);
                if let Some(err) = line_break("pre_osdi path", &path.to_string_lossy()) {
                    return Err(err);
                }
                out.push_str("pre_osdi ");
                out.push_str(&path.to_string_lossy());
                out.push('\n');
            }
            out.push_str(".endc\n");
        }
        if matches!(analysis, Analysis::Tran { .. }) {
            out.push_str(".option interp\n");
        }
        for line in &self.lines {
            out.push_str(line);
            out.push('\n');
        }
        let card = analysis.card();
        if let Some(err) = line_break("analysis", &card) {
            return Err(err);
        }
        out.push_str(&card);
        out.push('\n');
        if !self.saves.is_empty() {
            out.push_str(".save ");
            out.push_str(&self.saves.join(" "));
            out.push('\n');
        }
        out.push_str(".end\n");
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rc_deck() -> Deck {
        Deck::new("rc low-pass")
            .pre_osdi("/models/rc.osdi")
            .line("V1 in 0 1")
            .line("R1 in out 1k")
            .line("C1 out 0 1u")
            .saves(["v(out)", "i(v1)"])
    }

    #[test]
    fn render_orders_title_osdi_lines_analysis_saves_and_end() {
        let text = rc_deck().render(&Analysis::Op, RawFormat::Binary).unwrap();
        assert_eq!(
            text,
            "rc low-pass\n.control\npre_osdi /models/rc.osdi\n.endc\nV1 in 0 1\nR1 in out 1k\nC1 out 0 1u\n.op\n.save v(out) i(v1)\n.end\n"
        );
    }

    #[test]
    fn an_empty_deck_is_a_title_and_the_analysis() {
        let text = Deck::new("bare")
            .render(&Analysis::Op, RawFormat::Binary)
            .unwrap();
        assert_eq!(text, "bare\n.op\n.end\n");
    }

    #[test]
    fn every_pre_osdi_library_is_loaded_in_order() {
        let deck = Deck::new("t")
            .pre_osdi("/a/first.osdi")
            .pre_osdi("/b/second.osdi");
        let text = deck.render(&Analysis::Op, RawFormat::Binary).unwrap();
        assert!(text.starts_with(
            "t\n.control\npre_osdi /a/first.osdi\npre_osdi /b/second.osdi\n.endc\n.op\n.end\n"
        ));
    }

    #[test]
    fn analysis_cards() {
        assert_eq!(Analysis::Op.card(), ".op");
        let dc = Analysis::Dc {
            source: "V1".to_owned(),
            start: 0.0,
            stop: 5.0,
            step: 1.0,
        };
        assert_eq!(dc.card(), ".dc V1 0 5 1");
        let ac = |scale, points, start, stop| Analysis::Ac {
            scale,
            points,
            start,
            stop,
        };
        assert_eq!(
            ac(AcScale::Dec, 10, 1.0, 1e6).card(),
            ".ac dec 10 1 1000000"
        );
        assert_eq!(ac(AcScale::Oct, 4, 1e3, 1e4).card(), ".ac oct 4 1000 10000");
        assert_eq!(ac(AcScale::Lin, 5, 1.0, 5.0).card(), ".ac lin 5 1 5");
        let noise = |scale, points, start, stop| Analysis::Noise {
            output: "v(out)".to_owned(),
            source: "V1".to_owned(),
            scale,
            points,
            start,
            stop,
        };
        assert_eq!(
            noise(AcScale::Dec, 10, 1.0, 1e6).card(),
            ".noise v(out) V1 dec 10 1 1000000"
        );
        assert_eq!(
            noise(AcScale::Lin, 5, 1.0, 5.0).card(),
            ".noise v(out) V1 lin 5 1 5"
        );
        assert_eq!(
            Analysis::Tran {
                step: 1e-6,
                stop: 1e-3
            }
            .card(),
            ".tran 0.000001 0.001"
        );
    }

    #[test]
    fn a_transient_analysis_adds_the_interp_option() {
        let tran = Analysis::Tran {
            step: 1e-3,
            stop: 1e-2,
        };
        let text = rc_deck().render(&tran, RawFormat::Binary).unwrap();
        assert_eq!(text.matches(".option interp\n").count(), 1);
        assert!(text.starts_with(
            "rc low-pass\n.control\npre_osdi /models/rc.osdi\n.endc\n.option interp\nV1 in 0 1\n"
        ));
        let others = [
            Analysis::Op,
            Analysis::Dc {
                source: "V1".to_owned(),
                start: 0.0,
                stop: 5.0,
                step: 1.0,
            },
            Analysis::Ac {
                scale: AcScale::Dec,
                points: 10,
                start: 1.0,
                stop: 1e6,
            },
        ];
        for other in others {
            assert!(!rc_deck()
                .render(&other, RawFormat::Binary)
                .unwrap()
                .contains("interp"));
        }
    }

    #[test]
    fn the_ascii_format_selects_ascii_raw_output() {
        let text = rc_deck().render(&Analysis::Op, RawFormat::Ascii).unwrap();
        assert!(text.starts_with("rc low-pass\n.control\nset filetype=ascii\npre_osdi /models/rc.osdi\n.endc\nV1 in 0 1\n"));
        assert!(text.ends_with(".op\n.save v(out) i(v1)\n.end\n"));
    }

    #[test]
    fn line_breaks_are_rejected_in_every_field() {
        let render = |deck: Deck| deck.render(&Analysis::Op, RawFormat::Binary);
        assert_eq!(
            render(Deck::new("two\nlines")),
            Err(DeckError::Newline("title"))
        );
        assert_eq!(
            render(Deck::new("t").pre_osdi("/tmp/x\n.osdi")),
            Err(DeckError::Newline("pre_osdi path"))
        );
        assert_eq!(
            render(Deck::new("t").line("V1 a 0\n.tran 1 2")),
            Err(DeckError::Newline("line"))
        );
        assert_eq!(
            render(Deck::new("t").line("V1 a 0\r")),
            Err(DeckError::Newline("line"))
        );
        assert_eq!(
            render(Deck::new("t").saves(["v(out)\n.end"])),
            Err(DeckError::Newline("save"))
        );
        let noise = |output: &str, source: &str| {
            let analysis = Analysis::Noise {
                output: output.to_owned(),
                source: source.to_owned(),
                scale: AcScale::Dec,
                points: 1,
                start: 1.0,
                stop: 10.0,
            };
            Deck::new("t").render(&analysis, RawFormat::Binary)
        };
        assert!(noise("v(out, 0)", "v1").is_ok());
        for (output, source) in [
            ("v(out)\n.end", "v1"),
            ("v(out)\r", "v1"),
            ("v(out)", "v1\n"),
            ("v(out)", "\rv1"),
        ] {
            assert_eq!(
                noise(output, source),
                Err(DeckError::Newline("analysis")),
                "{output:?} {source:?}"
            );
        }
    }

    #[test]
    fn errors_say_what_is_wrong() {
        assert_eq!(
            DeckError::Newline("title").to_string(),
            "deck title contains a line break"
        );
        assert_eq!(
            DeckError::Newline("pre_osdi path").to_string(),
            "deck pre_osdi path contains a line break"
        );
        assert_eq!(
            DeckError::Newline("line").to_string(),
            "deck line contains a line break"
        );
        assert_eq!(
            DeckError::Newline("save").to_string(),
            "deck save contains a line break"
        );
        let reserved = DeckError::ReservedCard {
            line: 2,
            card: ".tran".to_owned(),
        };
        assert_eq!(reserved.to_string(), "deck line 2 is the card '.tran', which the harness owns; pass the analysis to Harness::run");
        assert_eq!(
            DeckError::InvalidAnalysis("step must be positive".to_owned()).to_string(),
            "analysis step must be positive"
        );
    }

    #[test]
    fn cards_owned_by_the_harness_are_rejected() {
        let owned = [
            ".op",
            ".OP",
            ".dc V1 0 5 1",
            ".ac dec 10 1 1meg",
            ".tran 1u 1m",
            ".tf v(out) V1",
            ".noise v(out) V1 dec 10 1 1meg",
            ".pz v(out) V1 cur pol",
            ".disto dec 10 1k 1meg",
            ".sens v(out)",
            ".control",
            ".endc",
            ".end",
            "  .TRAN 1u 1m",
        ];
        for card in owned {
            let deck = Deck::new("t")
                .line("V1 in 0 1")
                .line(card)
                .line("R1 in 0 1k");
            let err = deck.render(&Analysis::Op, RawFormat::Binary).unwrap_err();
            let expected = DeckError::ReservedCard {
                line: 2,
                card: card.split_whitespace().next().unwrap().to_ascii_lowercase(),
            };
            assert_eq!(err, expected, "{card}");
        }
    }

    #[test]
    fn other_dot_cards_are_netlist_lines() {
        let deck = Deck::new("t")
            .line(".model D1 D")
            .line(".param r=1k")
            .line(".include foo.cir")
            .line(".option temp=0")
            .line("* a comment")
            .line("+ a continuation");
        assert_eq!(deck.render(&Analysis::Op, RawFormat::Binary).unwrap(), "t\n.model D1 D\n.param r=1k\n.include foo.cir\n.option temp=0\n* a comment\n+ a continuation\n.op\n.end\n");
    }

    #[test]
    fn analysis_numbers_must_be_finite_and_positive() {
        let render = |analysis: &Analysis| Deck::new("t").render(analysis, RawFormat::Binary);
        let dc = |source: &str, start, stop, step| Analysis::Dc {
            source: source.to_owned(),
            start,
            stop,
            step,
        };
        let ac = |points, start, stop| Analysis::Ac {
            scale: AcScale::Dec,
            points,
            start,
            stop,
        };
        let tran = |step, stop| Analysis::Tran { step, stop };
        let noise = |output: &str, source: &str, points, start, stop| Analysis::Noise {
            output: output.to_owned(),
            source: source.to_owned(),
            scale: AcScale::Dec,
            points,
            start,
            stop,
        };

        for valid in [
            dc("V1", 0.0, 5.0, 1.0),
            dc("V1", 5.0, 0.0, -1.0),
            dc("v(in,out)", -5.0, 5.0, 0.5),
            ac(10, 1.0, 1e6),
            tran(1e-6, 1e-3),
            noise("v(out)", "V1", 10, 1.0, 1e6),
            noise("v(out, 0)", "v1", 2, 1.0, 100.0),
        ] {
            assert!(render(&valid).is_ok(), "{valid:?}");
        }
        for invalid in [
            dc("", 0.0, 5.0, 1.0),
            dc("V 1", 0.0, 5.0, 1.0),
            dc("V1", f64::NAN, 5.0, 1.0),
            dc("V1", 0.0, 5.0, 0.0),
            dc("V1", 0.0, 5.0, -1.0),
            dc("V1", 5.0, 0.0, 1.0),
            dc("V1", 0.0, 5.0, f64::INFINITY),
            ac(0, 1.0, 1e6),
            ac(10, 0.0, 1e6),
            ac(10, 1.0, f64::NAN),
            ac(10, 1.0, f64::INFINITY),
            tran(0.0, 1e-3),
            tran(f64::NAN, 1e-3),
            tran(1e-6, 0.0),
            tran(1e-6, f64::INFINITY),
            noise("", "V1", 10, 1.0, 1e6),
            noise("  ", "V1", 10, 1.0, 1e6),
            noise("v(out)", "", 10, 1.0, 1e6),
            noise("v(out)", "V 1", 10, 1.0, 1e6),
            noise("v(out)", "V1", 0, 1.0, 1e6),
            noise("v(out)", "V1", 10, 0.0, 1e6),
            noise("v(out)", "V1", 10, 1.0, f64::NAN),
        ] {
            assert!(
                matches!(render(&invalid), Err(DeckError::InvalidAnalysis(_))),
                "{invalid:?}"
            );
        }
        let err = render(&tran(0.0, 1e-3)).unwrap_err();
        assert_eq!(
            err.to_string(),
            "analysis .tran step must be finite and positive"
        );
        let err = render(&noise("v(out)", "V1", 10, 1.0, 1e6)).unwrap();
        assert_eq!(err, "t\n.noise v(out) V1 dec 10 1 1000000\n.end\n");
        let err = render(&noise("v(out)", "V 1", 10, 1.0, 1e6)).unwrap_err();
        assert_eq!(
            err.to_string(),
            "analysis .noise source must be a single name"
        );
    }

    #[test]
    fn a_cloned_deck_renders_the_same_text() {
        let deck = rc_deck();
        assert_eq!(
            deck.clone().render(&Analysis::Op, RawFormat::Binary),
            deck.render(&Analysis::Op, RawFormat::Binary)
        );
    }
}
