//! Port of combine_reads.c.

use crate::combine_reads_h::{CombineParams, CombineStatus};
use crate::read::Read;

#[cfg(target_arch = "x86")]
use std::arch::x86::*;
#[cfg(target_arch = "x86_64")]
use std::arch::x86_64::*;

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "sse2")]
unsafe fn hsum32_v8(value: __m128i) -> u32 {
    let sums = _mm_sad_epu8(value, _mm_setzero_si128());
    (_mm_extract_epi16::<0>(sums) + _mm_extract_epi16::<4>(sums)) as u32
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "sse2")]
unsafe fn hsum32_v16(mut value: __m128i) -> u32 {
    let mask = _mm_set1_epi32(0xffff);
    value = _mm_add_epi32(
        _mm_and_si128(value, mask),
        _mm_and_si128(_mm_srli_si128::<2>(value), mask),
    );
    value = _mm_add_epi32(value, _mm_srli_si128::<4>(value));
    value = _mm_add_epi32(value, _mm_srli_si128::<8>(value));
    _mm_cvtsi128_si32(value) as u32
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "sse2")]
unsafe fn mismatch_blocks(
    seq_1: &[u8],
    seq_2: &[u8],
    qual_1: &[u8],
    qual_2: &[u8],
) -> (usize, usize, u64) {
    let len = seq_1
        .len()
        .min(seq_2.len())
        .min(qual_1.len())
        .min(qual_2.len());
    let mut offset = 0;
    let mut num_mismatches = 0;
    let mut mismatch_qual_total = 0;
    let zero = _mm_setzero_si128();
    let ones = _mm_set1_epi8(-1);
    while len - offset >= 16 {
        // Each 16-bit quality lane accumulates two scores per vector.
        // 128 * 2 * 255 = 65280, so even full-range u8 scores fit.
        let end = offset + ((len - offset).min(128 * 16) & !15);
        let mut counts = zero;
        let mut totals = zero;
        while offset < end {
            // SAFETY: offset + 16 <= end <= the shortest slice length.
            let (a, b, p, q) = unsafe {
                (
                    _mm_loadu_si128(seq_1.as_ptr().add(offset).cast()),
                    _mm_loadu_si128(seq_2.as_ptr().add(offset).cast()),
                    _mm_loadu_si128(qual_1.as_ptr().add(offset).cast()),
                    _mm_loadu_si128(qual_2.as_ptr().add(offset).cast()),
                )
            };
            let mismatches = _mm_xor_si128(_mm_cmpeq_epi8(a, b), ones);
            counts = _mm_sub_epi8(counts, mismatches);
            let scores = _mm_and_si128(_mm_min_epu8(p, q), mismatches);
            totals = _mm_add_epi16(totals, _mm_unpacklo_epi8(scores, zero));
            totals = _mm_add_epi16(totals, _mm_unpackhi_epi8(scores, zero));
            offset += 16;
        }
        // SAFETY: both helpers require the same SSE2 feature as this function.
        num_mismatches += unsafe { hsum32_v8(counts) } as usize;
        mismatch_qual_total += u64::from(unsafe { hsum32_v16(totals) });
    }
    (offset, num_mismatches, mismatch_qual_total)
}

#[inline]
fn compute_mismatch_stats(
    seq_1: &[u8],
    seq_2: &[u8],
    qual_1: &[u8],
    qual_2: &[u8],
    have_n: bool,
) -> (usize, usize, u64) {
    let len = seq_1.len();
    let mut num_uncalled = 0;
    let mut num_mismatches = 0;
    let mut mismatch_qual_total = 0_u64;
    if have_n {
        for (((&a, &b), &p), &q) in seq_1.iter().zip(seq_2).zip(qual_1).zip(qual_2) {
            if a == b'N' || b == b'N' {
                num_uncalled += 1;
            } else if a != b {
                num_mismatches += 1;
                mismatch_qual_total += u64::from(p.min(q));
            }
        }
    } else {
        #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
        let processed = 0;
        #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
        let processed = if len >= 16 && is_x86_feature_detected!("sse2") {
            // SAFETY: SSE2 is a baseline feature on x86_64 and checked on x86.
            let (processed, count, total) =
                unsafe { mismatch_blocks(seq_1, seq_2, qual_1, qual_2) };
            num_mismatches = count;
            mismatch_qual_total = total;
            processed
        } else {
            0
        };
        for (((&a, &b), &p), &q) in seq_1[processed..]
            .iter()
            .zip(&seq_2[processed..])
            .zip(&qual_1[processed..])
            .zip(&qual_2[processed..])
        {
            if a != b {
                num_mismatches += 1;
                mismatch_qual_total += u64::from(p.min(q));
            }
        }
    }
    (len - num_uncalled, num_mismatches, mismatch_qual_total)
}

#[inline]
fn pair_align(read_1: &Read, read_2: &Read, params: &CombineParams) -> Option<(usize, bool)> {
    let have_n =
        memchr::memchr(b'N', &read_1.seq).is_some() || memchr::memchr(b'N', &read_2.seq).is_some();
    let mut best_density = params.max_mismatch_density + 1.0;
    let mut best_quality = 0.0;
    let mut best = None;
    for outie in [false, true]
        .into_iter()
        .take(1 + usize::from(params.allow_outies))
    {
        let (first, second) = if outie {
            (read_2, read_1)
        } else {
            (read_1, read_2)
        };
        let Some(end) = first.seq.len().checked_sub(params.min_overlap) else {
            continue;
        };
        let start = first.seq.len().saturating_sub(second.seq.len());
        for i in start..=end {
            let overlap = first.seq.len() - i;
            let (len, mismatches, quals) = compute_mismatch_stats(
                &first.seq[i..],
                &second.seq[..overlap],
                &first.qual[i..],
                &second.qual[..overlap],
                have_n,
            );
            if len >= params.min_overlap {
                let score_len = len.min(params.max_overlap) as f32;
                let density = mismatches as f32 / score_len;
                let quality = quals as f32 / score_len;
                if density <= best_density && (density < best_density || quality < best_quality) {
                    best = Some((i, outie));
                    best_density = density;
                    best_quality = quality;
                }
            }
        }
    }
    if best_density > params.max_mismatch_density {
        None
    } else {
        best
    }
}

fn generate_combined_read(
    read_1: &Read,
    read_2: &Read,
    combined: &mut Read,
    overlap_begin: usize,
    cap_mismatch_quals: bool,
) {
    let overlap_len = read_1.seq.len() - overlap_begin;
    let combined_len = overlap_begin + read_2.seq.len();
    combined.seq.clear();
    combined.qual.clear();
    combined.seq.reserve(combined_len);
    combined.qual.reserve(combined_len);
    combined.seq.extend_from_slice(&read_1.seq[..overlap_begin]);
    combined
        .qual
        .extend_from_slice(&read_1.qual[..overlap_begin]);
    for i in 0..overlap_len {
        let first = overlap_begin + i;
        let (a, b) = (read_1.seq[first], read_2.seq[i]);
        let (p, q) = (read_1.qual[first], read_2.qual[i]);
        let (base, quality) = if a == b {
            (a, p.max(q))
        } else {
            let base = if p > q || (p == q && b == b'N') { a } else { b };
            let quality = if cap_mismatch_quals {
                p.min(q).min(2)
            } else {
                p.abs_diff(q).max(2)
            };
            (base, quality)
        };
        combined.seq.push(base);
        combined.qual.push(quality);
    }
    combined.seq.extend_from_slice(&read_2.seq[overlap_len..]);
    combined.qual.extend_from_slice(&read_2.qual[overlap_len..]);
}

/// Align and merge prepared reads. Reverse-complement the second mate first.
/// A successful call updates sequence and quality. Use `get_combined_tag`
/// to assign the merged tag, as the upstream combiner does.
/// Inconsistent sequence and quality lengths, invalid overlap bounds or a
/// mismatch density outside [0, 1] return `NotCombined` and preserve the output.
pub fn combine_reads(
    read_1: &Read,
    read_2: &Read,
    combined: &mut Read,
    params: &CombineParams,
) -> CombineStatus {
    if read_1.seq.len() != read_1.qual.len()
        || read_2.seq.len() != read_2.qual.len()
        || params.min_overlap == 0
        || params.max_overlap < params.min_overlap
        || !(0.0..=1.0).contains(&params.max_mismatch_density)
    {
        return CombineStatus::NotCombined;
    }
    let Some((overlap_begin, outie)) = pair_align(read_1, read_2, params) else {
        return CombineStatus::NotCombined;
    };
    let (first, second, status) = if outie {
        (read_2, read_1, CombineStatus::CombinedAsOutie)
    } else {
        (read_1, read_2, CombineStatus::CombinedAsInnie)
    };
    generate_combined_read(
        first,
        second,
        combined,
        overlap_begin,
        params.cap_mismatch_quals,
    );
    status
}

/// Merge an input pair in its original orientation, including the output tag.
/// Both input records use numeric Phred scores as described by [`Read`].
pub fn stitch_pair(first: &Read, second: &Read, params: &CombineParams) -> Option<Read> {
    let mut reversed = Read::default();
    let mut merged = Read::default();
    (stitch_pair_into(first, second, &mut reversed, &mut merged, params)
        != CombineStatus::NotCombined)
        .then_some(merged)
}

/// Merge a pair using reusable scratch and output buffers. On a failed overlap
/// the previous output is retained.
pub fn stitch_pair_into(
    first: &Read,
    second: &Read,
    reversed: &mut Read,
    merged: &mut Read,
    params: &CombineParams,
) -> CombineStatus {
    reversed.seq.clear();
    reversed.qual.clear();
    reversed.seq.extend_from_slice(&second.seq);
    reversed.qual.extend_from_slice(&second.qual);
    crate::read_util::reverse_complement(reversed);
    let status = combine_reads(first, reversed, merged, params);
    if status != CombineStatus::NotCombined {
        crate::read_util::get_combined_tag(first, second, merged);
    }
    status
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::read_util::{get_combined_tag, reverse_complement};

    #[test]
    fn equal_overlap_scores_keep_the_first_innie_alignment() {
        let first = Read::new(b"@sample/1", b"TATAT", [30; 5]);
        let second = Read::new(b"@sample/2", b"ATATA", [30; 5]);
        let params = CombineParams {
            min_overlap: 2,
            max_overlap: 5,
            max_mismatch_density: 0.0,
            allow_outies: true,
            ..CombineParams::default()
        };
        let mut result = Read::default();
        assert_eq!(
            combine_reads(&first, &second, &mut result, &params),
            CombineStatus::CombinedAsInnie
        );
        assert_eq!(result.seq, b"TATATA");
    }

    #[test]
    fn mismatch_simd_and_scalar_counts_agree_across_blocks() {
        let first = vec![b'A'; 8303];
        let second: Vec<_> = (0..first.len())
            .map(|i| if i % 11 == 0 { b'A' } else { b'C' })
            .collect();
        let qual_1: Vec<_> = (0..first.len()).map(|i| (i % 121) as u8).collect();
        let qual_2: Vec<_> = (0..first.len()).map(|i| (i * 3 % 127) as u8).collect();
        for len in [
            0, 15, 16, 17, 2047, 2048, 2049, 4079, 4080, 4096, 8160, 8303,
        ] {
            let scored = |have_n| {
                compute_mismatch_stats(
                    &first[..len],
                    &second[..len],
                    &qual_1[..len],
                    &qual_2[..len],
                    have_n,
                )
            };
            assert_eq!(scored(false), scored(true));
        }
    }

    #[test]
    fn full_range_quality_totals_are_exact() {
        let bases = [b'A'; 4081];
        let other = [b'C'; 4081];
        let qualities = [255; 4081];
        for have_n in [false, true] {
            assert_eq!(
                compute_mismatch_stats(&bases, &other, &qualities, &qualities, have_n),
                (4081, 4081, 4081 * 255)
            );
        }
    }

    #[test]
    fn mismatch_total_can_exceed_u32() {
        let len = (u32::MAX / 255) as usize + 1;
        let bases = vec![b'A'; len];
        let other = vec![b'C'; len];
        let qualities = vec![255; len];
        assert_eq!(
            compute_mismatch_stats(&bases, &other, &qualities, &qualities, false),
            (len, len, len as u64 * 255)
        );
    }

    #[test]
    fn consensus_uses_unsigned_phred_scores() {
        let first = Read::new(b"@a", b"AA", [200, 200]);
        let second = Read::new(b"@b", b"AC", [30, 30]);
        let params = CombineParams {
            min_overlap: 2,
            max_mismatch_density: 0.5,
            ..CombineParams::default()
        };
        let mut merged = Read::default();
        assert_eq!(
            combine_reads(&first, &second, &mut merged, &params),
            CombineStatus::CombinedAsInnie
        );
        assert_eq!(merged.seq, b"AA");
        assert_eq!(merged.qual, [200, 170]);
    }

    #[test]
    fn invalid_inputs_leave_the_merged_read_unchanged() {
        let params = CombineParams::default();
        let first = Read::new(b"@a", [b'A'; 10], [10; 10]);
        let short = Read::new(b"@b", [b'A'; 10], [20; 9]);
        let mut merged = first.clone();
        let mut reversed = Read::default();
        for (one, two, config) in [
            (&short, &first, params),
            (&first, &short, params),
            (
                &first,
                &first,
                CombineParams {
                    min_overlap: 0,
                    ..params
                },
            ),
            (
                &first,
                &first,
                CombineParams {
                    max_overlap: 9,
                    ..params
                },
            ),
            (
                &first,
                &first,
                CombineParams {
                    max_mismatch_density: f32::NAN,
                    ..params
                },
            ),
            (
                &first,
                &first,
                CombineParams {
                    max_mismatch_density: 1.1,
                    ..params
                },
            ),
        ] {
            assert_eq!(
                combine_reads(one, two, &mut merged, &config),
                CombineStatus::NotCombined
            );
            assert_eq!(
                stitch_pair_into(one, two, &mut reversed, &mut merged, &config),
                CombineStatus::NotCombined
            );
            assert_eq!(merged, first);
        }
    }

    #[test]
    fn core_api_merges_and_assigns_the_barcode_tag() {
        let params = CombineParams {
            min_overlap: 4,
            max_overlap: 6,
            max_mismatch_density: 0.0,
            ..CombineParams::default()
        };
        let first = Read::new(b"@sample/1#AC", b"GATCTAAC", [30; 8]);
        let mut second = Read::new(b"@sample/2#AC", b"AAGGTTA", [34; 7]);
        let mut result = Read::default();
        reverse_complement(&mut second);
        assert_eq!(
            combine_reads(&first, &second, &mut result, &params),
            CombineStatus::CombinedAsInnie
        );
        get_combined_tag(&first, &second, &mut result);
        assert_eq!(result.tag, b"@sample#AC");
        assert_eq!(result.seq, b"GATCTAACCTT");
        assert_eq!(result.qual, [30, 30, 30, 30, 34, 34, 34, 34, 34, 34, 34]);
    }
}
