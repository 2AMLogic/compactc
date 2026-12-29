//! Where the file an `include` names is searched for, and how files are read.

use std::fs;
use std::path::{Path, PathBuf};

/// The directory name diagnostics report a header bundled with compactc
/// under, as in `<builtin>/disciplines.vams`.
pub const BUNDLED_DIR: &str = "<builtin>";

/// The file name diagnostics report the definitions of
/// [`Options::defines`] under.
pub const COMMAND_LINE: &str = "<command-line>";

/// Settings of a preprocessing pass.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    /// Directories searched for the file a non-absolute `include` names, in
    /// order, after the directory of the including file and before the
    /// headers bundled with compactc.
    pub search_paths: Vec<PathBuf>,
    /// The greatest number of nested `include` directives a file may sit
    /// under. 0 lets no file include another.
    pub max_include_depth: usize,
    /// The greatest number of diagnostics one pass records.
    pub max_diagnostics: usize,
    /// The maximum bytes of output and, separately, the cumulative bytes
    /// assembled for generated definitions and macro names in one pass.
    pub max_output_bytes: usize,
    /// The greatest number of macro calls and visits to bound arguments in
    /// one pass, including substitutions during lookahead and in skipped text.
    pub max_expansions: usize,
    /// Macros defined before the first line of the root file, as pairs of a
    /// name and its replacement text, which may be empty. Each is read as
    /// `` `define NAME VALUE `` in a file called
    /// [`COMMAND_LINE`](super::COMMAND_LINE) would be, on the line of its
    /// position here, without moving a line of the source. The source may
    /// define a name again or `undef` it, and a later pair replaces an
    /// earlier one of the same name. A name must be a simple identifier that
    /// is not reserved, and a value must be one logical line.
    /// [`preprocess`](super::preprocess) reads them;
    /// [`expand_includes`](super::expand_includes) interprets no macro.
    pub defines: Vec<(String, String)>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            search_paths: Vec::new(),
            max_include_depth: 64,
            max_diagnostics: 100,
            max_output_bytes: 64 * 1024 * 1024,
            max_expansions: 1 << 20,
            defines: Vec::new(),
        }
    }
}

/// A header shipped inside the compactc library.
#[derive(Debug)]
pub(crate) struct Bundled {
    name: &'static str,
    text: &'static str,
}

/// Every header bundled with compactc.
const BUNDLED: &[Bundled] = &[
    Bundled {
        name: "constants.vams",
        text: include_str!("../../include/constants.vams"),
    },
    Bundled {
        name: "disciplines.vams",
        text: include_str!("../../include/disciplines.vams"),
    },
];

/// The text of the header bundled with compactc under the file name `name`,
/// such as `disciplines.vams` or `constants.vams`.
pub fn bundled_header(name: &str) -> Option<&'static str> {
    BUNDLED
        .iter()
        .find(|header| header.name == name)
        .map(|header| header.text)
}

/// Older names of bundled headers, which many published models include.
const OLD_NAMES: &[(&str, &str)] = &[
    ("constants.h", "constants.vams"),
    ("discipline.h", "disciplines.vams"),
];

fn bundled_target(name: &str) -> Option<Target> {
    let name = OLD_NAMES
        .iter()
        .find(|(old, _)| *old == name)
        .map_or(name, |(_, current)| current);
    BUNDLED
        .iter()
        .find(|header| header.name == name)
        .map(Target::Bundled)
}

fn show(path: &Path) -> String {
    path.display().to_string()
}

/// Where the file of a resolved `include` comes from.
#[derive(Debug)]
pub(crate) enum Target {
    /// A file on disk, at the path it was found by.
    Disk(PathBuf),
    /// A header bundled with compactc.
    Bundled(&'static Bundled),
}

impl Target {
    /// The name diagnostics report the file under: the path it was found by,
    /// as the LRM says of the name of the current input file (Accellera
    /// Verilog-AMS LRM, 10.7).
    pub(crate) fn name(&self) -> String {
        match self {
            Self::Disk(path) => show(path),
            Self::Bundled(header) => format!("{BUNDLED_DIR}/{}", header.name),
        }
    }

    /// What the file is known as while a pass expands it.
    pub(crate) fn key(&self) -> FileKey {
        match self {
            Self::Disk(path) => FileKey::disk(path),
            Self::Bundled(header) => FileKey::Bundled(header.name),
        }
    }

    /// Reads the file into text. `Err` carries what stopped the read.
    pub(crate) fn load(&self) -> Result<String, String> {
        match self {
            Self::Disk(path) => read(path),
            Self::Bundled(header) => Ok(header.text.to_owned()),
        }
    }
}

/// What a file is known as while a pass expands it, which is what cycle
/// detection compares: two inclusions are of the same file when their keys
/// are equal.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum FileKey {
    /// A file on disk, by its canonical path.
    Disk(PathBuf),
    /// A header bundled with compactc, by its file name.
    Bundled(&'static str),
}

impl FileKey {
    /// The key of the file at `path`, which need not exist.
    pub(crate) fn disk(path: &Path) -> Self {
        Self::Disk(fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()))
    }
}

/// Resolves the file an `include` names: directly when the name is absolute,
/// otherwise in the directory of the including file, then in each search
/// path, then among the headers bundled with compactc. A bundled including
/// file has the bundled headers for its directory. `Err` lists every path
/// searched.
pub(crate) fn resolve(
    name: &str,
    includer_dir: Option<&Path>,
    options: &Options,
) -> Result<Target, Vec<String>> {
    let path = Path::new(name);
    if path.is_absolute() {
        return if path.is_file() {
            Ok(Target::Disk(path.to_path_buf()))
        } else {
            Err(vec![show(path)])
        };
    }
    let mut searched = Vec::new();
    let bundled = format!("{BUNDLED_DIR}/{name}");
    match includer_dir {
        Some(dir) => {
            if let Some(target) = find_on_disk(dir, name, &mut searched) {
                return Ok(target);
            }
        }
        None => match bundled_target(name) {
            Some(target) => return Ok(target),
            None => searched.push(bundled.clone()),
        },
    }
    for dir in &options.search_paths {
        if let Some(target) = find_on_disk(dir, name, &mut searched) {
            return Ok(target);
        }
    }
    if includer_dir.is_some() {
        searched.push(bundled);
    }
    bundled_target(name).ok_or(searched)
}

fn find_on_disk(dir: &Path, name: &str, searched: &mut Vec<String>) -> Option<Target> {
    let path = dir.join(name);
    searched.push(show(&path));
    path.is_file().then_some(Target::Disk(path))
}

/// Reads a file into text. `Err` carries what stopped the read.
pub(crate) fn read(path: &Path) -> Result<String, String> {
    let bytes = fs::read(path).map_err(|err| err.to_string())?;
    String::from_utf8(bytes).map_err(|err| {
        format!(
            "the file is not UTF-8 from byte {} on",
            err.utf8_error().valid_up_to()
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scratch::Scratch;

    fn dirs(temp: &Scratch, names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(|name| temp.path().join(name)).collect()
    }

    fn resolve_string(
        name: &str,
        dir: Option<&Path>,
        paths: &[PathBuf],
    ) -> Result<String, Vec<String>> {
        resolve(
            name,
            dir,
            &Options {
                search_paths: paths.to_vec(),
                ..Options::default()
            },
        )
        .map(|target| target.name())
    }

    #[test]
    fn the_bundled_headers_are_there_under_their_names() {
        assert!(bundled_header("disciplines.vams").is_some());
        assert!(bundled_header("constants.vams").is_some());
        assert_eq!(bundled_header("driver_access.vams"), None);
        assert_eq!(bundled_header("Disciplines.vams"), None);
        assert_eq!(
            resolve_string("disciplines.vams", None, &[]).map(|name| name.starts_with(BUNDLED_DIR)),
            Ok(true)
        );
    }

    #[test]
    fn an_absolute_name_resolves_to_itself_alone() {
        let temp = Scratch::new("absolute");
        temp.write("abs/target.va", "");
        let paths = dirs(&temp, &["one"]);
        let target = temp.path().join("abs/target.va");
        assert_eq!(
            resolve_string(target.to_str().unwrap(), Some(temp.path()), &paths),
            Ok(show(&target))
        );
        let missing = temp.path().join("abs/missing.va");
        assert_eq!(
            resolve_string(missing.to_str().unwrap(), Some(temp.path()), &paths),
            Err(vec![show(&missing)])
        );
    }

    #[test]
    fn a_relative_name_is_searched_beside_the_includer_then_in_the_search_paths() {
        let temp = Scratch::new("relative");
        temp.write("here/target.va", "");
        temp.write("here/both.va", "");
        temp.write("one/both.va", "");
        temp.write("one/one_only.va", "");
        temp.write("two/both.va", "");
        let paths = dirs(&temp, &["one", "two"]);
        let here = temp.path().join("here");
        assert_eq!(
            resolve_string("both.va", Some(&here), &paths),
            Ok(show(&here.join("both.va")))
        );
        assert_eq!(
            resolve_string("one_only.va", Some(&here), &paths),
            Ok(show(&temp.path().join("one/one_only.va")))
        );
        let elsewhere = temp.path().join("elsewhere");
        assert_eq!(
            resolve_string("both.va", Some(&elsewhere), &paths),
            Ok(show(&temp.path().join("one/both.va")))
        );
        let reversed = dirs(&temp, &["two", "one"]);
        assert_eq!(
            resolve_string("both.va", Some(&elsewhere), &reversed),
            Ok(show(&temp.path().join("two/both.va")))
        );
    }

    #[test]
    fn a_file_on_no_search_path_falls_back_to_the_bundled_headers_and_else_lists_what_was_searched()
    {
        let temp = Scratch::new("fallback");
        temp.write("one/constants.vams", "");
        let elsewhere = temp.path().join("elsewhere");
        let paths = dirs(&temp, &["one", "two"]);
        assert_eq!(
            resolve_string("constants.vams", Some(&elsewhere), &paths),
            Ok(show(&temp.path().join("one/constants.vams")))
        );
        assert_eq!(
            resolve_string("disciplines.vams", Some(&elsewhere), &paths),
            Ok(format!("{BUNDLED_DIR}/disciplines.vams"))
        );
        assert_eq!(
            resolve_string("nowhere.va", Some(&elsewhere), &paths),
            Err(vec![
                show(&elsewhere.join("nowhere.va")),
                show(&temp.path().join("one/nowhere.va")),
                show(&temp.path().join("two/nowhere.va")),
                format!("{BUNDLED_DIR}/nowhere.va"),
            ])
        );
        assert_eq!(
            resolve_string("nowhere.va", None, &paths),
            Err(vec![
                format!("{BUNDLED_DIR}/nowhere.va"),
                show(&temp.path().join("one/nowhere.va")),
                show(&temp.path().join("two/nowhere.va")),
            ])
        );
    }

    #[test]
    fn a_directory_is_not_a_file_and_a_bundled_includer_finds_the_bundled_headers_first() {
        let temp = Scratch::new("directory");
        std::fs::create_dir_all(temp.path().join("here/thing.va")).expect("directory");
        temp.write("one/thing.va", "");
        let paths = dirs(&temp, &["one"]);
        let here = temp.path().join("here");
        assert_eq!(
            resolve_string("thing.va", Some(&here), &paths),
            Ok(show(&temp.path().join("one/thing.va")))
        );
        assert_eq!(
            resolve_string("constants.vams", None, &paths),
            Ok(format!("{BUNDLED_DIR}/constants.vams"))
        );
    }

    #[test]
    fn reading_reports_what_stopped_it() {
        let temp = Scratch::new("read");
        let good = temp.write("good.va", "ok\n");
        assert_eq!(read(&good), Ok("ok\n".to_owned()));
        let missing = temp.path().join("missing.va");
        let message = read(&missing).expect_err("missing");
        assert!(message.contains("No such file"), "{message}");
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"a = 1; // ");
        bytes.push(0xff);
        let binary = temp.path().join("binary.va");
        std::fs::write(&binary, bytes).expect("binary");
        assert_eq!(
            read(&binary),
            Err("the file is not UTF-8 from byte 10 on".to_owned())
        );
        assert!(read(temp.path()).is_err());
    }
}
