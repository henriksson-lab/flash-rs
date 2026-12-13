//! Shared helpers declared in util.h.
pub const PROGRAM_TAG: &str = "[FLASH] ";
pub const PAGER: &str = if cfg!(windows) { "more" } else { "less" };
pub use crate::util::{get_default_num_threads, mkdir_p, Logger};
