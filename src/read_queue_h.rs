//! Queue parameters and read sets from read_queue.h.

use crate::read::Read;

const SIMD_MISMATCH_TALLY: bool = cfg!(all(
    any(target_arch = "x86", target_arch = "x86_64"),
    target_feature = "sse2"
));
pub const BASE_READS_PER_READ_SET: usize = if SIMD_MISMATCH_TALLY { 30 } else { 24 };
pub const PERTHREAD_READS_PER_READ_SET: usize = if SIMD_MISMATCH_TALLY { 5 } else { 4 };
pub const QUEUE_SIZE_PER_THREAD: usize = 8;

pub(crate) struct ReadSet {
    pub reads: Vec<Read>,
    pub filled: usize,
}

impl ReadSet {
    pub(crate) fn push_owned(&mut self, read: Read) {
        debug_assert_eq!(self.filled, self.reads.len());
        self.reads.push(read);
        self.filled += 1;
    }
}

pub(crate) enum OutputSet {
    Reads(ReadSet),
    Pairs(ReadSet, ReadSet),
}
