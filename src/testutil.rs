//! Testhilfen auf Basis der etablierten tempfile-Crate.

use std::io;
use std::path::Path;

#[derive(Debug)]
pub struct TempDir(tempfile::TempDir);

impl TempDir {
    pub fn new() -> io::Result<Self> {
        tempfile::tempdir().map(Self)
    }

    pub fn path(&self) -> &Path {
        self.0.path()
    }
}
