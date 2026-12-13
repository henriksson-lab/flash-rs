#!/usr/bin/env python3
"""Compare the FLASH CLI with a locally built upstream v1.2.11 reference."""

import argparse
import gzip
from pathlib import Path
import random
import shutil
import subprocess
import tempfile


def fixture(workdir):
    rng = random.Random(211)
    complement = bytes.maketrans(b"ACGTN", b"TGCAN")
    reads_1, reads_2 = [], []
    for index in range(1537):
        fragment = bytes(rng.choices(b"ACGT", k=420))
        len_1, len_2 = rng.randrange(70, 165), rng.randrange(70, 165)
        placement = index % 6
        if placement == 0:
            start_1, start_2 = 0, len_1 - 52
        elif placement == 1:
            start_1, start_2 = len_2 - 38, 0
        elif placement == 2:
            start_1, start_2 = 0, len_1 + 1
        elif placement == 3:
            start_1, start_2 = 0, 0
        elif placement == 4:
            start_1, start_2 = 0, len_1 - 19
        else:
            start_1, start_2 = 0, len_1 - 80
            start_2 = max(0, start_2)
        first = bytearray(fragment[start_1 : start_1 + len_1])
        second = bytearray(fragment[start_2 : start_2 + len_2].translate(complement)[::-1])
        qual_1 = bytearray(rng.choices(b"#8I", k=len_1))
        qual_2 = bytearray(rng.choices(b"$5J", k=len_2))
        if index % 7 == 0:
            second[1] = ord("N")
        if index % 5 == 0:
            first[len_1 // 2] = rng.choice(b"ACGT")
        if index % 29 == 0:
            first[2] = ord("r")
            second[3] = ord("t")
        name = f"pair{index:05d}".encode()
        barcode = b"#ACGT" if index % 11 == 0 else b""
        reads_1.append((name + b"/1" + barcode, first, qual_1))
        reads_2.append((name + b"/2" + barcode, second, qual_2))

    def fastq(read, shift=0):
        name, seq, qual = read
        quals = bytes(value + shift for value in qual)
        return b"@" + name + b"\n" + seq + b"\n+ignored tag\n" + quals + b"\n"

    first, second = workdir / "R1.data", workdir / "R2.fq"
    first.write_bytes(gzip.compress(b"".join(map(fastq, reads_1))))
    second.write_bytes(b"".join(map(fastq, reads_2)))
    interleaved = workdir / "interleaved.fq"
    interleaved.write_bytes(b"".join(fastq(read) for pair in zip(reads_1, reads_2) for read in pair))
    phred64 = workdir / "phred64.fq"
    phred64.write_bytes(b"".join(fastq(read, 31) for pair in zip(reads_1, reads_2) for read in pair))
    tab = workdir / "reads.tab"
    tab.write_bytes(b"".join(
        b"\t".join((a[0], a[1], a[2], b[1], b[2])) + b"\n"
        for a, b in zip(reads_1, reads_2)
    ) + b"single\tACGT\tIIII\n")
    return first, second, interleaved, phred64, tab


def run(binary, command, cwd=None, stdin=None):
    return subprocess.run(
        [str(binary), *map(str, command)], cwd=cwd, input=stdin,
        capture_output=True, timeout=30
    )


def unpack(path):
    data = path.read_bytes()
    return gzip.decompress(data) if data.startswith(b"\x1f\x8b") else data


def fastq_records(data):
    lines = data.splitlines(keepends=True)
    assert len(lines) % 4 == 0
    return [b"".join(lines[i : i + 4]) for i in range(0, len(lines), 4)]


def compare_directory(expected, actual, *, normalize=False):
    assert set(expected.iterdir()) and sorted(p.name for p in expected.iterdir()) == sorted(
        p.name for p in actual.iterdir()
    )
    for path in expected.iterdir():
        left, right = unpack(path), unpack(actual / path.name)
        if normalize and ".fastq" in path.name:
            left, right = sorted(fastq_records(left)), sorted(fastq_records(right))
        if normalize and ".tab" in path.name:
            left, right = sorted(left.splitlines()), sorted(right.splitlines())
        assert left == right, path.name

    first = next(actual.glob("*.notCombined_1.fastq*"), None)
    if first is not None:
        second = actual / first.name.replace("notCombined_1", "notCombined_2")
        names = lambda path: [record.split(b"/", 1)[0] for record in fastq_records(unpack(path))]
        assert names(first) == names(second), "uncombined mates got out of sync"


def compare(upstream, rust, workdir):
    first, second, interleaved, phred64, tab = fixture(workdir)
    cases = [
        ("shovill", ["-m", 20, "-M", 165, "-z", first, second], 1, False),
        ("shovill-parallel", ["-m20", "-M165", "-z", first, second], 6, True),
        ("interleaved", ["-I", "-O", "--cap-mismatch-quals", interleaved], 1, False),
        ("phred64", ["--interleaved-input", "--phred-offset=64", "-m20", "-M80", phred64], 1, False),
        ("tab-output", ["-To", "-O", first, second], 1, False),
        ("tab-passthrough", ["-Ti", "-To", "-O", tab], 1, True),
        ("derived-overlap", ["-r150", "-f220", "-s20", first, second], 1, False),
        ("empty-merge", ["-m300", "-M350", first, second], 1, False),
    ]
    if shutil.which("gzip"):
        cases.append((
            "external-compression",
            ["--compress-prog=gzip", "--compress-prog-args=-1", "--suffix=custom", first, second], 1, False,
        ))

    for label, args, threads, normalize in cases:
        folders = []
        for implementation, binary in enumerate((upstream, rust)):
            out = workdir / f"{label}-{implementation}" / "nested"
            completed = run(binary, ["-q", "-t", threads, "-d", out, *args])
            assert completed.returncode == 0, completed.stderr
            assert not list(out.glob("*.tmp"))
            folders.append(out)
        compare_directory(*folders, normalize=normalize)
        print(f"{label}: outputs match", flush=True)

    plain = interleaved.read_bytes()
    members = gzip.compress(plain[:32767]) + gzip.compress(plain[32767:])
    for data in (
        plain,
        gzip.compress(plain),
        members + b"trailing data",
        members + b"\x1f",
    ):
        results = [run(binary, ["-I", "-t1", "-qcz", "-"], stdin=data) for binary in (upstream, rust)]
        assert all(result.returncode == 0 for result in results)
        assert gzip.decompress(results[0].stdout) == gzip.decompress(results[1].stdout)
    print("plain, gzip, and concatenated gzip stdin with trailing bytes: outputs match", flush=True)

    for args in (["--help"], ["--version"]):
        results = [run(binary, args) for binary in (upstream, rust)]
        assert results[0].stdout == results[1].stdout
    truncated = workdir / "truncated.fq"
    truncated.write_bytes(b"@one\nACGT\n+\n")
    short = workdir / "short.fq"
    short.write_bytes(b"@one/2\nACGT\n+\nIIII\n")
    for args, message in [
        (["--interleaved-input", truncated], b"Unexpected EOF"),
        (["--interleaved-input", short], b"odd number of reads"),
        ([first, short], b"do not contain the same number"),
    ]:
        for binary in (upstream, rust):
            result = run(binary, ["-t6", "-cq", *args], cwd=workdir)
            assert result.returncode == 1 and message in result.stderr, result.stderr
    print("help, version, and malformed inputs: expectations met", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("upstream", type=Path)
    parser.add_argument("rust", type=Path)
    options = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="flash-conformance-") as workdir:
        compare(options.upstream.resolve(strict=True), options.rust.resolve(strict=True), Path(workdir))


if __name__ == "__main__":
    main()
