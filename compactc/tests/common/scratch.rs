//! The scratch directory of a test: a new, empty directory under the system
//! temporary directory, removed when dropped.
//!
//! Two crates compile this file. Each integration test binary loads it as
//! `common::scratch`, and the `compactc` library loads it from `src/lib.rs`
//! for its unit tests as `crate::scratch`. It is written against the standard
//! library alone and must not depend on the rest of `common`, so that both
//! suites take the directory ownership rule from this one place.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// A directory under the system temporary directory, removed when dropped.
pub struct Scratch {
    path: PathBuf,
}

impl Scratch {
    /// A new, empty directory.
    pub fn new(tag: &str) -> Self {
        let temp =
            std::path::absolute(std::env::temp_dir()).expect("resolve the temporary directory");
        for _ in 0..64 {
            let path = temp.join(format!(
                "compactc-{tag}-{}-{}",
                std::process::id(),
                SEQUENCE.fetch_add(1, Ordering::Relaxed)
            ));
            match std::fs::create_dir(&path) {
                Ok(()) => return Self { path },
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => panic!("cannot create a scratch directory: {err}"),
            }
        }
        panic!("no free scratch directory name")
    }

    /// The absolute path of the directory.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Writes `text` to the file `name` under the directory, creating the
    /// directories it needs, and returns the file's path.
    pub fn write(&self, name: &str, text: &str) -> PathBuf {
        let path = self.path.join(name);
        std::fs::create_dir_all(path.parent().expect("a parent directory"))
            .expect("create a directory");
        std::fs::write(&path, text).expect("write a file");
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}
