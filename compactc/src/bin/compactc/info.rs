//! The listing of a library, as JSON with a fixed order of members.

use std::fmt::Write as _;
use std::path::Path;

use compactc::osdi::{param, Descriptor, Device, EvalError, Library, ParamOpvar};

use crate::Failure;

/// The most messages of a failed setup, and characters of each, that are
/// listed.
const MAX_MESSAGES: usize = 8;
const MAX_MESSAGE_CHARS: usize = 512;

/// `text` as a JSON string.
fn string(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c if u32::from(c) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// `text` as a JSON string, or `null` when there is none or it is empty.
fn optional(text: Option<&str>) -> String {
    text.filter(|text| !text.is_empty())
        .map_or_else(|| "null".to_owned(), string)
}

/// The members of a JSON array, each on its own line at `indent`.
fn array(items: &[String], indent: &str) -> String {
    if items.is_empty() {
        return "[]".to_owned();
    }
    let inner = format!("{indent}  ");
    format!(
        "[\n{inner}{}\n{indent}]",
        items.join(&format!(",\n{inner}"))
    )
}

/// A value of a parameter. JSON has no infinity and no NaN, so those are
/// strings.
fn number(value: f64, ty: u32) -> String {
    if ty == param::TY_INT {
        format!("{value}")
    } else if value.is_finite() {
        format!("{value:?}")
    } else {
        string(&format!("{value}"))
    }
}

/// Why the setup gave no device, naming the parameters out of range.
fn reason(descriptor: Descriptor<'_>, error: &EvalError) -> String {
    let EvalError::Setup { stage, errors, .. } = error else {
        return error.to_string();
    };
    let named: Vec<String> = errors
        .iter()
        .filter_map(|error| error.parameter_id)
        .filter_map(|id| {
            let entry = descriptor.param_opvar().nth(id as usize)?;
            entry.name().map(str::to_owned)
        })
        .take(MAX_MESSAGES)
        .collect();
    if named.is_empty() {
        format!("{stage} failed")
    } else {
        format!("{stage} failed: out of range: {}", named.join(", "))
    }
}

/// The messages a failed setup logged, bounded, and whether any were left out.
fn messages(error: &EvalError) -> (Vec<String>, bool) {
    let EvalError::Setup { messages, .. } = error else {
        return (Vec::new(), false);
    };
    let mut truncated = messages.len() > MAX_MESSAGES;
    let shown = messages
        .iter()
        .take(MAX_MESSAGES)
        .map(|(message, _)| {
            let message = message.trim_end_matches('\n');
            let cut: String = message.chars().take(MAX_MESSAGE_CHARS).collect();
            truncated |= cut.len() < message.len();
            string(&cut)
        })
        .collect();
    (shown, truncated)
}

fn parameter(entry: ParamOpvar<'_>, device: Option<&mut Device<'_>>) -> String {
    let name = entry.name();
    let kind = if entry.kind() == param::KIND_INST {
        "instance"
    } else {
        "model"
    };
    let ty = match entry.ty() {
        param::TY_REAL => "real",
        param::TY_INT => "integer",
        param::TY_STR => "string",
        _ => "unknown",
    };
    let read = match (device, name) {
        (None, _) => Err("the device could not be set up".to_owned()),
        _ if entry.array_len() != 0 => Err("array values are not read".to_owned()),
        _ if entry.ty() == param::TY_STR => Err("string values are not read".to_owned()),
        (Some(_), None) => Err("the parameter has no readable name".to_owned()),
        (Some(device), Some(name)) => if kind == "instance" {
            device.instance_parameter(name)
        } else {
            device.model_parameter(name)
        }
        .map_err(|error| error.to_string()),
    };
    let (default, error) = match read {
        Ok(value) => (number(value, entry.ty()), "null".to_owned()),
        Err(error) => ("null".to_owned(), string(&error)),
    };
    let aliases: Vec<String> = entry.names().skip(1).map(optional).collect();
    format!(
        "{{\"name\": {}, \"aliases\": [{}], \"kind\": \"{kind}\", \"type\": \"{ty}\", \
         \"array_length\": {}, \"units\": {}, \"description\": {}, \
         \"default\": {default}, \"default_error\": {error}}}",
        optional(name),
        aliases.join(", "),
        entry.array_len(),
        optional(entry.units()),
        optional(entry.description()),
    )
}

fn module(descriptor: Descriptor<'_>, temperature: f64) -> String {
    let nodes: Vec<_> = descriptor.nodes().collect();
    let node = |index: u32| optional(nodes.get(index as usize).and_then(|node| node.name()));
    let terminals: Vec<String> = (0..descriptor.raw().num_terminals).map(node).collect();
    let mut device = Device::setup(descriptor, temperature, &[], &[]);
    let setup_error = match &device {
        Ok(_) => "null".to_owned(),
        Err(error) => {
            let (shown, truncated) = messages(error);
            format!(
                "{{\"reason\": {}, \"messages\": [{}], \"truncated\": {truncated}}}",
                string(&reason(descriptor, error)),
                shown.join(", "),
            )
        }
    };
    let parameters: Vec<String> = descriptor
        .param_opvar()
        .filter(|entry| matches!(entry.kind(), param::KIND_MODEL | param::KIND_INST))
        .map(|entry| parameter(entry, device.as_mut().ok()))
        .collect();
    let noise: Vec<String> = descriptor
        .noise_sources()
        .map(|source| {
            let pair = source.nodes();
            // A node index of `u32::MAX` is the ground, listed as `null`.
            format!(
                "{{\"name\": {}, \"nodes\": [{}, {}]}}",
                optional(source.name()),
                node(pair.node_1),
                node(pair.node_2),
            )
        })
        .collect();
    format!(
        "{{\n      \"name\": {},\n      \"terminals\": [{}],\n      \"setup_error\": {setup_error},\n      \
         \"parameters\": {},\n      \"noise_sources\": {}\n    }}",
        optional(descriptor.name()),
        terminals.join(", "),
        array(&parameters, "      "),
        array(&noise, "      "),
    )
}

/// The listing of the library at `path`, its defaults read at `temperature`.
pub fn report(path: &Path, temperature: f64) -> Result<String, Failure> {
    std::fs::File::open(path).map_err(|error| {
        Failure::new(
            Failure::FILE,
            format!("cannot read {}: {error}", path.display()),
        )
    })?;
    // The dynamic loader looks for a bare file name in its own directories,
    // so it is given the path from the root.
    let absolute = std::path::absolute(path).map_err(|error| {
        Failure::new(
            Failure::FILE,
            format!("cannot resolve {}: {error}", path.display()),
        )
    })?;
    let library = Library::open(&absolute)
        .map_err(|error| Failure::new(Failure::LIBRARY, error.to_string()))?;
    let modules: Vec<String> = library
        .descriptors()
        .map(|descriptor| module(descriptor, temperature))
        .collect();
    let version = library.version();
    Ok(format!(
        "{{\n  \"schema\": \"compactc.info/1\",\n  \"osdi_version\": \"{version}\",\n  \
         \"temperature_kelvin\": {temperature:?},\n  \"modules\": {}\n}}\n",
        array(&modules, "  "),
    ))
}
