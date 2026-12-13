//! Read buffers from read.h.

/// A read as used by the core FLASH algorithm. Bases use uppercase ACGTN and
/// qualities are numeric Phred scores with the input ASCII offset removed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Read {
    pub tag: Vec<u8>,
    pub seq: Vec<u8>,
    pub qual: Vec<u8>,
}

impl Read {
    pub fn new(tag: impl Into<Vec<u8>>, seq: impl Into<Vec<u8>>, qual: impl Into<Vec<u8>>) -> Self {
        Self {
            tag: tag.into(),
            seq: seq.into(),
            qual: qual.into(),
        }
    }

    pub(crate) fn clear(&mut self) {
        self.tag.clear();
        self.seq.clear();
        self.qual.clear();
    }
}

pub use crate::read_util::{
    clean_read, clean_read_for_write, copy_tag, get_combined_tag, reverse_complement,
};
