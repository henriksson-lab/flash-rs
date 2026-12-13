//! Stream operations declared in iostream.h.

#[derive(Clone, Debug, Default)]
pub enum OutCompressionType {
    #[default]
    None,
    Gzip,
    Filter {
        program: String,
        args: String,
    },
}

pub use crate::iostream::{InputStream, OutputStream};
