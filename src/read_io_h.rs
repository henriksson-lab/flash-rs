//! Record formats from read_io.h.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ReadFormat {
    #[default]
    Fastq,
    TabDelimited,
}

#[derive(Clone, Copy, Debug)]
pub struct ReadFormatParams {
    pub fmt: ReadFormat,
    pub phred_offset: u8,
}

impl Default for ReadFormatParams {
    fn default() -> Self {
        Self {
            fmt: ReadFormat::Fastq,
            phred_offset: 33,
        }
    }
}

impl ReadFormatParams {
    pub fn read_format_supports_mixed_reads(self) -> bool {
        self.fmt == ReadFormat::TabDelimited
    }
}

pub use crate::read_io::{load_read, load_read_pair, write_read, write_read_pair};
