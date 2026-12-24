//! The external ngspice binary: discovery, invocation and scratch space.

use std::ffi::OsStr;
use std::fmt;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

#[cfg(unix)]
use std::os::unix::process::{CommandExt, ExitStatusExt};

/// Environment variable naming the ngspice binary.
pub const NGSPICE_BIN: &str = "NGSPICE_BIN";

const POLL_INTERVAL: Duration = Duration::from_millis(5);
const OUTPUT_TAIL_BYTES: usize = 2000;
static WORKDIR_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// An ngspice binary to run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ngspice {
    path: PathBuf,
}

/// Why the ngspice binary could not be chosen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiscoveryError {
    /// `NGSPICE_BIN` names a path that is not a file.
    MissingBinary(PathBuf),
}

impl fmt::Display for DiscoveryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingBinary(path) => write!(
                f,
                "NGSPICE_BIN names {}, which is not a file",
                path.display()
            ),
        }
    }
}

impl std::error::Error for DiscoveryError {}

impl Ngspice {
    /// The binary at `path`, whatever it is.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// Finds the binary: `bin` when set, else the first `ngspice` on `path`;
    /// `None` when neither names one.
    pub fn discover(
        bin: Option<&OsStr>,
        path: Option<&OsStr>,
    ) -> Result<Option<Ngspice>, DiscoveryError> {
        if let Some(bin) = bin.filter(|bin| !bin.is_empty()) {
            let path = PathBuf::from(bin);
            return if path.is_file() {
                Ok(Some(Self { path }))
            } else {
                Err(DiscoveryError::MissingBinary(path))
            };
        }
        let found = path
            .and_then(|path| {
                std::env::split_paths(path)
                    .filter(|dir| !dir.as_os_str().is_empty())
                    .map(|dir| dir.join("ngspice"))
                    .find(|candidate| candidate.is_file())
            })
            .map(|path| Self { path });
        Ok(found)
    }

    /// [`Self::discover`] over `NGSPICE_BIN` and `PATH`.
    pub fn from_env() -> Result<Option<Ngspice>, DiscoveryError> {
        Self::discover(
            std::env::var_os(NGSPICE_BIN).as_deref(),
            std::env::var_os("PATH").as_deref(),
        )
    }

    /// The binary path.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[derive(Debug)]
pub(crate) struct ProcessOutput {
    pub(crate) status: ExitStatus,
    pub(crate) stdout: Vec<u8>,
    pub(crate) stderr: Vec<u8>,
}

#[derive(Debug)]
pub(crate) enum ProcessError {
    Spawn(io::Error),
    Wait(io::Error),
    Timeout { stdout: Vec<u8>, stderr: Vec<u8> },
}

pub(crate) fn run_process(
    command: &mut Command,
    timeout: Duration,
) -> Result<ProcessOutput, ProcessError> {
    let started = Instant::now();
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(ProcessError::Spawn)?;
    let stdout = read_async(child.stdout.take().expect("piped stdout"));
    let stderr = read_async(child.stderr.take().expect("piped stderr"));
    loop {
        let status = match child.try_wait() {
            Ok(status) => status,
            Err(source) => {
                kill_invocation(&mut child);
                return Err(ProcessError::Wait(source));
            }
        };
        if let Some(status) = status {
            if stdout.1.is_finished() && stderr.1.is_finished() {
                return Ok(ProcessOutput {
                    status,
                    stdout: finish_output(stdout)?,
                    stderr: finish_output(stderr)?,
                });
            }
        }
        let remaining = timeout.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            kill_invocation(&mut child);
            // The readers may still be waiting for a pipe held open by a
            // descendant. Return captured output without a blocking join.
            return Err(ProcessError::Timeout {
                stdout: take_output(&stdout.0),
                stderr: take_output(&stderr.0),
            });
        }
        thread::sleep(POLL_INTERVAL.min(remaining));
    }
}

fn kill_invocation(child: &mut std::process::Child) {
    #[cfg(unix)]
    {
        // The child was spawned as leader of a dedicated process group. Signal
        // the group so that a shell wrapper's children cannot hold the pipes open.
        // SAFETY: a negative process-group ID addresses only that group.
        unsafe { libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL) };
    }
    let _ = child.kill();
    let _ = child.wait();
}

type OutputReader = (Arc<Mutex<Vec<u8>>>, JoinHandle<io::Result<()>>);

fn read_async<R: Read + Send + 'static>(mut reader: R) -> OutputReader {
    let buffer = Arc::new(Mutex::new(Vec::new()));
    let output = Arc::clone(&buffer);
    let handle = thread::spawn(move || {
        let mut chunk = [0; 8192];
        loop {
            match reader.read(&mut chunk) {
                Ok(0) => return Ok(()),
                Ok(count) => output.lock().unwrap().extend_from_slice(&chunk[..count]),
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) => return Err(err),
            }
        }
    });
    (buffer, handle)
}

fn take_output(buffer: &Mutex<Vec<u8>>) -> Vec<u8> {
    std::mem::take(&mut *buffer.lock().unwrap())
}

fn finish_output((buffer, handle): OutputReader) -> Result<Vec<u8>, ProcessError> {
    handle
        .join()
        .map_err(|_| ProcessError::Wait(io::Error::other("output reader panicked")))?
        .map_err(ProcessError::Wait)?;
    Ok(take_output(&buffer))
}

pub(crate) fn status_text(status: &ExitStatus) -> String {
    if let Some(code) = status.code() {
        return format!("exit code {code}");
    }
    #[cfg(unix)]
    if let Some(signal) = status.signal() {
        return format!("signal {signal}");
    }
    "an unknown status".to_owned()
}

pub(crate) fn output_tail(stdout: &[u8], stderr: &[u8]) -> String {
    let stdout = String::from_utf8_lossy(stdout);
    let stderr = String::from_utf8_lossy(stderr);
    if stderr.is_empty() {
        tail(&stdout, OUTPUT_TAIL_BYTES)
    } else {
        format!(
            "stdout:\n{}\nstderr:\n{}",
            tail(&stdout, OUTPUT_TAIL_BYTES).trim_end_matches('\n'),
            tail(&stderr, OUTPUT_TAIL_BYTES)
        )
    }
}

fn tail(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let mut start = text.len() - max_bytes;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    let kept = &text[start..];
    match kept.find('\n') {
        Some(newline) => format!("…\n{}", &kept[newline + 1..]),
        None => format!("…{kept}"),
    }
}

pub(crate) struct WorkDir {
    path: PathBuf,
}

impl WorkDir {
    pub(crate) fn new(tag: &str) -> io::Result<Self> {
        let temp = std::path::absolute(std::env::temp_dir())?;
        for _ in 0..64 {
            let sequence = WORKDIR_SEQUENCE.fetch_add(1, Ordering::Relaxed);
            let path = temp.join(format!(
                "compactc-harness-{tag}-{}-{sequence}",
                std::process::id()
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self { path }),
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(err),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "no free work directory name",
        ))
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    fn touch(path: &Path) -> PathBuf {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"#!/bin/sh\n").unwrap();
        path.to_path_buf()
    }

    fn path_env(dirs: &[&Path]) -> OsString {
        std::env::join_paths(dirs.iter().map(|dir| dir.to_path_buf())).unwrap()
    }

    #[test]
    fn ngspice_bin_names_the_binary_without_a_path_search() {
        let dir = WorkDir::new("discover").unwrap();
        let explicit = touch(&dir.path().join("explicit").join("spice-renamed"));
        let found = Ngspice::discover(Some(explicit.as_os_str()), None)
            .unwrap()
            .unwrap();
        assert_eq!(found.path(), explicit);
        assert_eq!(found, Ngspice::new(&explicit));
    }

    #[test]
    fn a_missing_ngspice_bin_is_an_error_even_when_the_path_has_ngspice() {
        let dir = WorkDir::new("discover").unwrap();
        touch(&dir.path().join("bin").join("ngspice"));
        let missing = dir.path().join("nowhere").join("ngspice");
        let path = path_env(&[&dir.path().join("bin")]);
        let err = Ngspice::discover(Some(missing.as_os_str()), Some(&path)).unwrap_err();
        assert_eq!(err, DiscoveryError::MissingBinary(missing.clone()));
        assert_eq!(
            err.to_string(),
            format!(
                "NGSPICE_BIN names {}, which is not a file",
                missing.display()
            )
        );
    }

    #[test]
    fn the_path_is_searched_in_order() {
        let dir = WorkDir::new("discover").unwrap();
        let first = dir.path().join("first");
        let second = dir.path().join("second");
        touch(&second.join("ngspice"));
        touch(&first.join("ngspice"));
        let found = Ngspice::discover(None, Some(&path_env(&[&first, &second])))
            .unwrap()
            .unwrap();
        assert_eq!(found.path(), first.join("ngspice"));
        let found = Ngspice::discover(None, Some(&path_env(&[&second, &first])))
            .unwrap()
            .unwrap();
        assert_eq!(found.path(), second.join("ngspice"));
    }

    #[test]
    fn an_empty_ngspice_bin_falls_back_to_the_path() {
        let dir = WorkDir::new("discover").unwrap();
        touch(&dir.path().join("bin").join("ngspice"));
        let path = path_env(&[&dir.path().join("bin")]);
        let found = Ngspice::discover(Some(OsStr::new("")), Some(&path))
            .unwrap()
            .unwrap();
        assert_eq!(found.path(), dir.path().join("bin").join("ngspice"));
    }

    #[test]
    fn an_absent_ngspice_is_none() {
        let dir = WorkDir::new("discover").unwrap();
        touch(&dir.path().join("bin").join("other-simulator"));
        assert_eq!(
            Ngspice::discover(None, Some(&path_env(&[&dir.path().join("bin")]))).unwrap(),
            None
        );
        assert_eq!(Ngspice::discover(None, Some(&path_env(&[]))).unwrap(), None);
        assert_eq!(Ngspice::discover(None, None).unwrap(), None);
    }

    #[test]
    fn empty_path_entries_are_skipped() {
        let found = Ngspice::discover(None, Some(OsStr::new(":"))).unwrap();
        assert_eq!(found, None);
    }

    #[cfg(unix)]
    #[test]
    fn run_process_reports_status_and_both_outputs() {
        let mut command = Command::new("sh");
        command.args(["-c", "echo out; echo err >&2; exit 3"]);
        let output = run_process(&mut command, Duration::from_secs(10)).unwrap();
        assert_eq!(output.status.code(), Some(3));
        assert_eq!(output.stdout, b"out\n");
        assert_eq!(output.stderr, b"err\n");
    }

    #[cfg(unix)]
    #[test]
    fn run_process_kills_a_child_that_outlives_the_timeout() {
        let started = Instant::now();
        let mut command = Command::new("sh");
        command.args(["-c", "echo started; exec sleep 30"]);
        let err = run_process(&mut command, Duration::from_millis(200)).unwrap_err();
        let ProcessError::Timeout { stdout, stderr } = err else {
            panic!("expected a timeout")
        };
        assert!(
            b"started\n".starts_with(&stdout),
            "partial output: {stdout:?}"
        );
        assert!(stderr.is_empty());
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[cfg(unix)]
    #[test]
    fn timeout_includes_descendants_holding_output_pipes() {
        for script in ["sleep 2 & wait", "sleep 2 & exit 0"] {
            let started = Instant::now();
            let mut command = Command::new("sh");
            command.args(["-c", script]);
            let err = run_process(&mut command, Duration::from_millis(50)).unwrap_err();
            assert!(matches!(err, ProcessError::Timeout { .. }));
            assert!(started.elapsed() < Duration::from_secs(1), "{script}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn run_process_reports_a_child_killed_by_a_signal() {
        let mut command = Command::new("sh");
        command.args(["-c", "kill -9 $$"]);
        let output = run_process(&mut command, Duration::from_secs(10)).unwrap();
        assert!(!output.status.success());
        assert_eq!(status_text(&output.status), "signal 9");
    }

    #[cfg(unix)]
    #[test]
    fn run_process_drains_more_output_than_a_pipe_holds() {
        let mut command = Command::new("sh");
        command.args(["-c", "head -c 4000000 /dev/zero | tr '\\0' x"]);
        let output = run_process(&mut command, Duration::from_secs(60)).unwrap();
        assert_eq!(output.stdout.len(), 4_000_000);
    }

    #[test]
    fn run_process_reports_a_spawn_failure() {
        let mut command = Command::new("/nonexistent/ngspice");
        assert!(matches!(
            run_process(&mut command, Duration::from_secs(1)),
            Err(ProcessError::Spawn(_))
        ));
    }

    #[test]
    fn status_text_names_the_exit_code() {
        let mut command = Command::new("sh");
        command.args(["-c", "exit 0"]);
        let output = run_process(&mut command, Duration::from_secs(10)).unwrap();
        assert_eq!(status_text(&output.status), "exit code 0");
    }

    #[test]
    fn a_workdir_is_a_fresh_directory_removed_on_drop() {
        let path = {
            let dir = WorkDir::new("workdir-test").unwrap();
            assert!(dir.path().is_dir());
            assert!(dir
                .path()
                .file_name()
                .unwrap()
                .to_string_lossy()
                .contains("workdir-test"));
            dir.path().to_path_buf()
        };
        assert!(!path.exists());
    }

    #[test]
    fn workdirs_never_share_a_path() {
        let a = WorkDir::new("workdir-test").unwrap();
        let b = WorkDir::new("workdir-test").unwrap();
        assert_ne!(a.path(), b.path());
    }

    #[test]
    fn tail_keeps_the_whole_text_when_it_fits() {
        let text = "first\nsecond\nthird\n";
        assert_eq!(tail(text, text.len()), text.to_owned());
        assert_eq!(tail("", 0), "");
    }

    #[test]
    fn tail_keeps_the_last_whole_lines_and_marks_the_cut() {
        let text = format!("{}\n{}\n", "a".repeat(100), "b".repeat(100));
        assert_eq!(tail(&text, 120), format!("…\n{}\n", "b".repeat(100)));
        assert_eq!(
            tail(&text, text.len() - 1),
            format!("…\n{}\n", "b".repeat(100))
        );
        let unbroken = "x".repeat(300);
        assert_eq!(tail(&unbroken, 100), format!("…{}", "x".repeat(100)));
    }

    #[test]
    fn tail_never_splits_a_character() {
        let text = "é".repeat(100);
        let kept = tail(&text, 101);
        assert_eq!(kept.chars().count(), 51);
        assert!(kept.starts_with('…'));
        assert!(kept.chars().skip(1).all(|c| c == 'é'));
    }

    #[test]
    fn output_tail_reports_both_streams() {
        assert_eq!(output_tail(b"out\n", b""), "out\n");
        assert_eq!(
            output_tail(b"out\n", b"err\n"),
            "stdout:\nout\nstderr:\nerr\n"
        );
    }
}
