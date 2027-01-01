# flash-fastq-rs

A Rust translation of [FLASH v1.2.11](https://github.com/ebiggers/flash/tree/304e456baea2696e85b866752dd10984668f603d)
(`304e456`) for stitching overlapping paired-end reads. The `flash-fastq-rs` package provides
the `flash` executable and library.

* 2027-01-01 — Hardened input parsing, quality scoring, worker startup and file handling. The crate version moves from 1.2.11 to 0.2.12 to follow the translation series. The CLI continues to identify the upstream algorithm as FLASH v1.2.11.
* 2026-12-13 — Moved out of the Shovill workspace into a standalone Cargo package.

## This is an LLM-mediated faithful translation, not the original code

* You can [see how we approach translations here](https://github.com/henriksson-lab/rustification)
* In short, we mostly agree with [this manifesto](https://rewrites.bio/)
* **Check the original GitHub pages for information about the package**. This README is kept sparse on purpose. It is not meant to be the primary source of information.
* Translations are not endorsed by the original authors unless otherwise noted. **Do not send bug
  reports to the original developers**. Use the Rust translation GitHub issues page instead.
* If this is scientific code and you use it for your research:
  * Please cite the original authors
  * Behavior is not guaranteed to be the same as the original version. Be sure to specify the git commit hash of the Rust translation
  * If you like our translations, feel free to also cite [our preprint](https://doi.org/10.48550/arXiv.2608.13029)

## About this translation

This experimental, LLM-assisted port aims to reproduce FLASH’s overlap
scoring, consensus, and output conventions. The library exposes the merge
routine for callers that already have read pairs in memory. Please report
discrepancies with the upstream version, options, and a small input pair.
[Henriksson Lab’s Rust translation notes](https://github.com/henriksson-lab/rustification)

## Build and run

```sh
cargo build --features cli --release --locked
target/release/flash -m 20 -M 150 -d corrected -o flash -z -t 4 R1.fq.gz R2.fq.gz
```

The CLI supports paired files, interleaved FASTQ, tab-delimited reads and pairs, and gzip detection for files and standard input. It writes the upstream file names and length histograms. Use `-t 1` for ordered FASTQ output. With several combiners, output order can vary and mate files stay synchronized. Gzip output uses flate2 with zlib-rs. The compressed bytes can differ while the decompressed records match.

## In-memory reads

`combine_reads` operates on prepared `Read` buffers. Use uppercase ACGTN, numeric Phred scores with the ASCII offset removed, and reverse-complement mate 2 before calling the core. The core fills the merged sequence and qualities, and the combiner assigns the tag separately, as in upstream.

```rust
use flash::{combine_reads, CombineParams, CombineStatus, Read};
use flash::read_util::{get_combined_tag, reverse_complement};

fn merge(first: &Read, mut second: Read, config: &CombineParams) -> Option<Read> {
    let mut combined = Read::default();
    reverse_complement(&mut second);
    let status = combine_reads(first, &second, &mut combined, config);
    if status == CombineStatus::NotCombined {
        return None;
    }
    get_combined_tag(first, &second, &mut combined);
    Some(combined)
}
```

## Source mapping

| Upstream | Rust |
| --- | --- |
| `flash.c` | `src/flash.rs` |
| `combine_reads.c` | `src/combine_reads.rs` |
| `combine_reads.h` | `src/combine_reads_h.rs` |
| `iostream.c` | `src/iostream.rs` |
| `iostream.h` | `src/iostream_h.rs` |
| `read.h` | `src/read.rs` |
| `read_io.c` | `src/read_io.rs` |
| `read_io.h` | `src/read_io_h.rs` |
| `read_queue.c` | `src/read_queue.rs` |
| `read_queue.h` | `src/read_queue_h.rs` |
| `read_util.c` | `src/read_util.rs` |
| `util.c` | `src/util.rs` |
| `util.h` | `src/util_h.rs` |

The overlap search follows the C traversal and tie breaks. Quality scores are
unsigned and mismatch totals use 64 bits. On x86 the implementation checks
SSE2 support at runtime and falls back to scalar code when unavailable.
Invalid lengths or overlap settings return `NotCombined` and leave the
previous output intact.

Output files are checked against inputs and one another before truncation.
Use distinct paths for data, histograms and redirected logs. Output is streamed,
so a later error can leave partial files. External compression programs and
arguments use shell syntax and must come from a trusted source.

The combiner keeps separate batches for recycled input reads, uncombined mates, and combined reads. It reuses the storage of up to two emptied input batch pairs, as in C. The I/O layer uses Rust ownership and bounded channels for the readers and writers. The reusable read-set pool is allocated on demand, and the default worker count uses Rust's available parallelism. The gzip reader accepts concatenated members and ignores non-gzip bytes following the last complete member. Compression bytes and system error messages can differ from C.

`src/lib.rs` and `src/bin/flash.rs` are Cargo entry points.

## Benchmark

On 2027-01-01 on a shared Linux x86-64 host, Rust used less CPU time and
more peak memory than C. Six workers gave no wall-time improvement for
Rust on this small fixture.

| Build | Workers | Wall (s) | CPU (s) | Peak RSS (KiB) |
|---|---:|---:|---:|---:|
| C | 1 | 3.76 | 7.94 | 2,240 |
| Rust | 1 | 0.53 | 2.19 | 4,800 |
| C | 6 | 1.06 | 4.61 | 7,040 |
| Rust | 6 | 0.61 | 3.27 | 13,760 |

For 49,184 synthetic pairs, repeat the bytes of each of the first two files
from `fixture()` in `tests/upstream_conformance.py` 32 times. Compare upstream
`make` and `cargo build --release --locked --features cli` with
`-q -t WORKERS -m20 -M165 -z -d OUT FIRST SECOND`. GNU time measured three
runs per configuration. Times are medians (CPU includes user and system time)
and RSS is the maximum. Decompressed results matched, allowing for record
order with six workers.

## Verification

See [tests and upstream comparisons](VERIFICATION.md),
[upstream bugs](UPSTREAM_BUGS.md) and [implementation differences](DEVIATIONS.md).

## Citing

> Magoč T and Salzberg SL. FLASH: Fast length adjustment of short reads to
> improve genome assemblies. *Bioinformatics* 27(21), 2957–2963 (2011).
> [doi.org/10.1093/bioinformatics/btr507](https://doi.org/10.1093/bioinformatics/btr507)

When using the Rust port, also cite its repository and the release or Git
commit you ran. [flash-fastq-rs repository](https://github.com/henriksson-lab/flash-fastq-rs)

## License

Copyright (C) 2012 Tanja Magoc. Copyright (C) 2012, 2013, 2014 Eric Biggers. Released under the GNU GPL version 3 or later and distributed with the upstream [COPYING](COPYING) file.
