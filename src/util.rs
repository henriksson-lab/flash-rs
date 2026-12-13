//! Port of util.c. Rust ownership handles allocation and thread cleanup.

use std::fmt;
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::util_h::PROGRAM_TAG;

#[derive(Default)]
pub struct Logger {
    pub to_stderr: bool,
    warnings: AtomicUsize,
}

impl Logger {
    pub fn warning(&self, message: impl fmt::Display) {
        self.warnings.fetch_add(1, Ordering::Relaxed);
        let mut out = io::stderr().lock();
        let _ = writeln!(out, "{PROGRAM_TAG}WARNING: {message}");
    }

    pub fn info(&self, message: impl fmt::Display) {
        if self.to_stderr {
            let _ = writeln!(io::stderr().lock(), "{PROGRAM_TAG}{message}");
        } else {
            let mut out = io::stdout().lock();
            let _ = writeln!(out, "{PROGRAM_TAG}{message}");
            let _ = out.flush();
        }
    }

    pub fn fatal_error(&self, message: impl fmt::Display) {
        let _ = io::stdout().flush();
        let _ = writeln!(io::stderr().lock(), "{PROGRAM_TAG}ERROR: {message}");
        self.info("FLASH did not complete successfully; exiting with failure status (1)");
    }

    pub fn warning_count(&self) -> usize {
        self.warnings.load(Ordering::Relaxed)
    }
}

pub fn invalid_data(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

pub fn get_default_num_threads() -> usize {
    std::thread::available_parallelism().map_or(1, |count| count.get())
}

pub fn mkdir_p(dir: &Path) -> io::Result<()> {
    if dir.as_os_str().is_empty() {
        return Ok(());
    }
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o755);
    }
    builder.recursive(true).create(dir)
}

pub(crate) fn context(error: io::Error, action: &str, name: &str) -> io::Error {
    io::Error::new(error.kind(), format!("{action} \"{name}\": {error}"))
}
