//! Parameters and return values from combine_reads.h.

#[derive(Clone, Copy, Debug)]
pub struct CombineParams {
    pub min_overlap: usize,
    /// Overlaps longer than this are still scored with this denominator.
    pub max_overlap: usize,
    pub max_mismatch_density: f32,
    pub cap_mismatch_quals: bool,
    pub allow_outies: bool,
}

impl Default for CombineParams {
    fn default() -> Self {
        Self {
            min_overlap: 10,
            max_overlap: 65,
            max_mismatch_density: 0.25,
            cap_mismatch_quals: false,
            allow_outies: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CombineStatus {
    NotCombined,
    CombinedAsInnie,
    CombinedAsOutie,
}

pub use crate::combine_reads::combine_reads;
