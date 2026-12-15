# Verification

## Verification snapshot

On Shovill’s 25× SKESA fixture, the C and Rust executables emitted the same
merged record and the same 13,736 unmerged pairs after decompression. Parallel
runs can write those pairs in a different order. [Shovill fixture results](https://github.com/henriksson-lab/shovill-rs/blob/main/VERIFICATION.md#verification-snapshot)

## Verify against upstream

```sh
git clone --branch v1.2.11 --depth 1 https://github.com/ebiggers/flash.git /tmp/flash-v1.2.11
make -C /tmp/flash-v1.2.11
cargo build --features cli --release --locked
python3 tests/upstream_conformance.py /tmp/flash-v1.2.11/flash target/release/flash
```
