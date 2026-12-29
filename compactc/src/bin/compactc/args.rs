//! The command line.

use std::ffi::OsString;
use std::path::PathBuf;

use compactc::codegen::Options;

use crate::Failure;

/// The temperature `info` reads defaults at when none is given, in kelvin.
pub const TEMPERATURE: f64 = 300.15;

/// What the command line asks for.
pub enum Command {
    Help,
    Version,
    Compile(Compile),
    Info { library: PathBuf, temperature: f64 },
}

/// A compilation.
pub struct Compile {
    pub input: PathBuf,
    pub output: Option<PathBuf>,
    pub emit_c: bool,
    pub options: Options,
}

type Args = dyn Iterator<Item = OsString>;

/// The value of `flag`: what is attached to it, else the next argument.
fn value(flag: &str, attached: Option<&str>, rest: &mut Args) -> Result<OsString, Failure> {
    attached
        .map(OsString::from)
        .or_else(|| rest.next())
        .ok_or_else(|| Failure::usage(format!("{flag} needs a value")))
}

fn text(flag: &str, value: OsString) -> Result<String, Failure> {
    value
        .into_string()
        .map_err(|_| Failure::usage(format!("the value of {flag} is not UTF-8")))
}

fn once<T>(slot: &mut Option<T>, value: T, what: &str) -> Result<(), Failure> {
    match slot.replace(value) {
        None => Ok(()),
        Some(_) => Err(Failure::usage(format!("more than one {what}"))),
    }
}

/// An option split into its flag and the value attached to it, as `-Idir`,
/// `--cc=gcc`.
fn split(word: &str) -> (&str, Option<&str>) {
    if word.starts_with("--") {
        match word.split_once('=') {
            Some((flag, value)) => (flag, Some(value)),
            None => (word, None),
        }
    } else {
        match word.split_at_checked(2) {
            Some((flag, value)) if !value.is_empty() => (flag, Some(value)),
            _ => (word, None),
        }
    }
}

pub fn parse(args: impl Iterator<Item = OsString> + 'static) -> Result<Command, Failure> {
    let mut args = args.peekable();
    let info = args.next_if(|arg| arg == "info").is_some();
    let rest: &mut Args = &mut args;
    let mut input = None;
    let mut output = None;
    let mut temperature = None;
    let mut emit_c = false;
    let mut options = Options::default();
    let mut ended = false;
    while let Some(arg) = rest.next() {
        let is_option = !ended && arg.len() > 1 && arg.as_encoded_bytes()[0] == b'-';
        if !is_option {
            once(&mut input, PathBuf::from(arg), "input file")?;
            continue;
        }
        let Some(word) = arg.to_str() else {
            return Err(Failure::usage(format!(
                "unknown option {}",
                arg.to_string_lossy()
            )));
        };
        let (flag, attached) = split(word);
        match (flag, info) {
            ("--", _) if attached.is_none() => ended = true,
            ("-h" | "--help", _) if attached.is_none() => return Ok(Command::Help),
            ("-V" | "--version", _) if attached.is_none() => return Ok(Command::Version),
            ("--temperature", true) => {
                let given = text(flag, value(flag, attached, rest)?)?;
                let kelvin = given
                    .parse::<f64>()
                    .ok()
                    .filter(|kelvin| kelvin.is_finite() && *kelvin > 0.0)
                    .ok_or_else(|| {
                        Failure::usage(format!("{given:?} is not a temperature in kelvin"))
                    })?;
                once(&mut temperature, kelvin, "temperature")?;
            }
            ("-o", false) => {
                let path = PathBuf::from(value(flag, attached, rest)?);
                once(&mut output, path, "output file")?;
            }
            ("-I", false) => options
                .search_paths
                .push(value(flag, attached, rest)?.into()),
            ("-D", false) => {
                let definition = text(flag, value(flag, attached, rest)?)?;
                let (name, body) = definition.split_once('=').unwrap_or((&definition, ""));
                options.defines.push((name.to_owned(), body.to_owned()));
            }
            ("--cc", false) => {
                let program = value(flag, attached, rest)?;
                once(&mut options.compiler, program, "C compiler")?;
            }
            ("--c-flag", false) => options.c_flags.push(value(flag, attached, rest)?),
            ("--experimental-batch", false) if attached.is_none() => {
                options.experimental_batch = true
            }
            ("--emit-c", false) if attached.is_none() => emit_c = true,
            ("--max-diagnostics", false) => {
                let given = text(flag, value(flag, attached, rest)?)?;
                options.max_diagnostics = given
                    .parse()
                    .map_err(|_| Failure::usage(format!("{given:?} is not a count")))?;
            }
            _ => return Err(Failure::usage(format!("unknown option {word}"))),
        }
    }
    let input = input.ok_or_else(|| Failure::usage("no input file"))?;
    Ok(if info {
        Command::Info {
            library: input,
            temperature: temperature.unwrap_or(TEMPERATURE),
        }
    } else {
        Command::Compile(Compile {
            input,
            output,
            emit_c,
            options,
        })
    })
}
