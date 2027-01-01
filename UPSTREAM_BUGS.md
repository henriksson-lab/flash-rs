# Upstream bugs

- Format: 1
- Upstream: FLASH 1.2.11, commit 304e456baea2696e85b866752dd10984668f603d
- Audited: 2027-01-01, 11 rounds
- Not covered: third-party compression programs, upstream platform-specific builds outside Linux

### FLASH-B001: Output filenames enter the compressor shell command
- Type: injection (CWE-78)
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: possible
- Evidence: read
- Location: iostream.c:572–576
- Upstream: found in 304e456baea2; latest checked: 304e456baea2 (2027-01-01); reported: unknown
- Port: fixed

The C filter builds a shell redirection by surrounding the destination path with single quotes without escaping embedded quotes. Shell parsing can interpret filename data as command text. The Rust port opens the file directly. Compressor programs and their arguments are still trusted shell input. Reviewed by inspection only.

### FLASH-B002: Probing reopens a named pipe
- Type: logic
- Effect: hang
- Trigger: rare-valid-input
- Input: local
- Severity: medium
- Security: no
- Evidence: read
- Location: iostream.c:391–415
- Upstream: found in 304e456baea2; latest checked: 304e456baea2 (2027-01-01); reported: unknown
- Port: fixed

The detector opens a path for the first two bytes and then reopens it for the decoder. A named pipe can lose its prefix or wait forever for a second writer. Rust retains the stream and replays its prefix.

### FLASH-B003: Final tab fields require a trailing newline
- Type: logic
- Effect: rejects-valid
- Trigger: rare-valid-input
- Input: user
- Severity: medium
- Security: no
- Evidence: read
- Location: read_io.c:182–216
- Upstream: found in 304e456baea2; latest checked: 304e456baea2 (2027-01-01); reported: unknown
- Port: fixed

Without a newline a final three-field singleton is treated as an incomplete pair. An empty final quality field for a zero-length sequence also fails at EOF. Rust uses the tab delimiter to identify a second mate and permits EOF after complete fields.

### FLASH-B004: A zero-length second mate loses its pair
- Type: logic
- Effect: false-success
- Trigger: malformed-file
- Input: user
- Severity: medium
- Security: no
- Evidence: read
- Location: read_queue.c:303
- Upstream: found in 304e456baea2; latest checked: 304e456baea2 (2027-01-01); reported: unknown
- Port: fixed

The interleaved reader infers pairing from the second sequence length. An empty mate can turn a pair into an ignored singleton. Rust keeps the record kind from the parser.

### FLASH-B005: Tag scanning can form a pointer before the buffer
- Type: portability
- Effect: none
- Trigger: default
- Input: user
- Severity: low
- Security: no
- Evidence: read
- Location: read_util.c:219–221
- Upstream: found in 304e456baea2; latest checked: 304e456baea2 (2027-01-01); reported: unknown
- Port: fixed

Scanning backwards without finding a slash decrements the pointer past the start. Rust searches the tag slice using memrchr.

### FLASH-B006: Quality totals overflow on long overlaps
- Type: integer
- Effect: wrong-result
- Trigger: rare-valid-input
- Input: user
- Severity: medium
- Security: no
- Evidence: read
- Location: combine_reads.c:101–112, 202–241
- Upstream: found in 304e456baea2; latest checked: 304e456baea2 (2027-01-01); reported: unknown
- Port: fixed

The unsigned 32-bit sum of mismatch qualities can wrap and reverse the tie break. Rust uses a 64-bit total and reduces the SIMD lanes before they overflow.

### FLASH-B007: Scalar comparisons can treat high qualities as negative
- Type: portability
- Effect: wrong-result
- Trigger: api
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: combine_reads.c:112, 234, 367–415
- Upstream: found in 304e456baea2; latest checked: 304e456baea2 (2027-01-01); reported: unknown
- Port: fixed

The scalar path uses plain char while the vector path takes unsigned minima. On signed-char platforms high quality bytes can reverse comparisons. Rust scores numeric qualities as unsigned bytes.

### FLASH-B008: NaN mismatch density leaves the orientation uninitialized
- Type: uninitialized
- Effect: none
- Trigger: invalid-option
- Input: option
- Severity: low
- Security: no
- Evidence: read
- Location: flash.c:893–895, combine_reads.c:260–314
- Upstream: found in 304e456baea2; latest checked: 304e456baea2 (2027-01-01); reported: unknown
- Port: fixed

The range checks accept NaN. Neither an alignment comparison nor the final rejection comparison then succeeds. Rust rejects nonfinite densities.

### FLASH-B009: Output paths can overwrite input or another output
- Type: logic
- Effect: wrong-result
- Trigger: rare-valid-input
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: flash.c:1136–1180, 1366, iostream.c:554
- Upstream: found in 304e456baea2; latest checked: 304e456baea2 (2027-01-01); reported: unknown
- Port: fixed

Reusing a prior output file as input with the same prefix can truncate the source. Rust compares opened file identities, including hard links and histogram destinations, before truncation.

### FLASH-B010: Redirected logs can overwrite data files
- Type: logic
- Effect: wrong-result
- Trigger: environment
- Input: local
- Severity: medium
- Security: no
- Evidence: read
- Location: flash.c:825, 917, 1052, util.c:172
- Upstream: found in 304e456baea2; latest checked: 304e456baea2 (2027-01-01); reported: unknown
- Port: fixed

When logs and records refer to the same file, logging can overwrite data. Rust checks regular standard streams before writing records and defers option warnings until the checks succeed.

### FLASH-B011: FASTQ tabs become extra fields in tabular output
- Type: validation
- Effect: wrong-result
- Trigger: option
- Input: user
- Severity: medium
- Security: no
- Evidence: read
- Location: read_io.c:340–370
- Upstream: found in 304e456baea2; latest checked: 304e456baea2 (2027-01-01); reported: unknown
- Port: fixed

An internal tab in a FASTQ header is emitted as a field separator. Rust returns an error before writing the record.

### FLASH-B012: Writing mutates numeric quality scores
- Type: logic
- Effect: wrong-result
- Trigger: api
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: read_io.c:390, 413–414, read_util.c:180–189
- Upstream: found in 304e456baea2; latest checked: 304e456baea2 (2027-01-01); reported: unknown
- Port: fixed

The C writers add the Phred offset to their input buffer on each call. Reusing the record adds it again. Rust validates representability and encodes into a scratch buffer.
