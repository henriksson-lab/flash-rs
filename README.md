# flash-rs

A Rust translation of [FLASH v1.2.11](https://github.com/ebiggers/flash/tree/304e456baea2696e85b866752dd10984668f603d)
(`304e456`) for stitching overlapping paired-end reads. The package provides
the `flash` executable and library.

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

The algorithm retains the upstream overlap traversal, floating-point scoring, tie breaks, and consensus rules. The SSE2 mismatch tally and its batch sizes are used on x86 targets with SSE2 enabled. Other targets use the scalar tally and the corresponding batch sizes. Scalar quality comparisons follow the target C ABI's signedness for `char`.

The combiner keeps separate batches for recycled input reads, uncombined mates, and combined reads. It reuses the storage of up to two emptied input batch pairs, as in C. The I/O layer uses Rust ownership and bounded channels for the readers and writers. The reusable read-set pool is allocated on demand, and the default worker count uses Rust's available parallelism. The gzip reader accepts concatenated members and ignores non-gzip bytes following the last complete member. Compression bytes and system error messages can differ from C.

`src/lib.rs` and `src/bin/flash.rs` are Cargo entry points.

## Verification

[Tests and upstream comparisons](VERIFICATION.md)

## Citing

> Magoč T and Salzberg SL. FLASH: Fast length adjustment of short reads to
> improve genome assemblies. *Bioinformatics* 27(21), 2957–2963 (2011).
> [doi.org/10.1093/bioinformatics/btr507](https://doi.org/10.1093/bioinformatics/btr507)

When using the Rust port, also cite its repository and the release or Git
commit you ran. [flash-rs repository](https://github.com/henriksson-lab/flash-rs)

## License

Copyright (C) 2012 Tanja Magoc. Copyright (C) 2012, 2013, 2014 Eric Biggers. Released under the GNU GPL version 3 or later and distributed with the upstream [COPYING](COPYING) file.
