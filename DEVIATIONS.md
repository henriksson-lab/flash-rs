# Implementation differences

- Format: 1
- Upstream: FLASH 1.2.11, commit 304e456baea2696e85b866752dd10984668f603d
- Audited: 2027-01-01, 11 rounds
- Not covered: third-party compression programs, upstream platform-specific builds outside Linux

### FLASH-D001: Rust library and error handling
- Reason: api
- Output: none
- Upstream: the executable uses process-level errors
- Here: file operations return I/O errors and invalid in-memory pairs return NotCombined

### FLASH-D002: Parallel scheduling and batch sizes
- Reason: portability
- Output: order
- Upstream: POSIX thread queues and build-time SIMD selection
- Here: bounded Rust channels with fallible thread startup and runtime SSE2 checks

Use a single worker for repeatable paired FASTQ order. Mixed tab input can interleave singleton batches with pairs even with one worker. The worker count is limited to 1024.

### FLASH-D003: Compressed output
- Reason: portability
- Output: formatting
- Upstream: zlib gzip stream
- Here: flate2 with zlib-rs

Compare decompressed records. The compressor program and arguments must be UTF-8.
