use flash::iostream::OutputStream;
use flash::iostream_h::OutCompressionType;
use flash::read_io::{write_read, write_read_pair};
use flash::read_io_h::{ReadFormat, ReadFormatParams};
use flash::{run, Options, Read};
use std::fs;
use std::path::PathBuf;

fn temp(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("flash-{}-{name}", std::process::id()))
}

#[test]
fn writing_twice_preserves_numeric_qualities() {
    let dir = temp("repeat");
    fs::create_dir(&dir).unwrap();
    let path = dir.join("repeat.fq");
    let mut stream = OutputStream::new_output_stream(&path, &OutCompressionType::None).unwrap();
    let mut read = Read::new("id", "A", [30]);
    for _ in 0..2 {
        write_read(&mut stream, ReadFormatParams::default(), &mut read).unwrap();
        assert_eq!(read.qual, [30]);
    }
    stream.free_output_stream().unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"@id\nA\n+\n?\n".repeat(2));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn invalid_output_fields_fail_before_writing_either_mate() {
    let dir = temp("invalid");
    fs::create_dir(&dir).unwrap();
    let path = dir.join("invalid.tab");
    let mut stream = OutputStream::new_output_stream(&path, &OutCompressionType::None).unwrap();
    let params = ReadFormatParams {
        fmt: ReadFormat::TabDelimited,
        phred_offset: 33,
    };
    let mut first = Read::new("id", "A", [30]);
    let mut second = Read::new("id", "A", [233]);
    assert!(write_read_pair(&mut stream, params, &mut first, &mut second).is_err());
    assert_eq!(first.qual, [30]);
    first.tag = b"id\tfields".to_vec();
    assert!(write_read(&mut stream, params, &mut first).is_err());
    first.tag = b"id".to_vec();
    first.qual[0] = 32;
    assert!(write_read(
        &mut stream,
        ReadFormatParams {
            phred_offset: 0,
            ..params
        },
        &mut first
    )
    .is_err());
    stream.free_output_stream().unwrap();
    assert_eq!(fs::metadata(&path).unwrap().len(), 0);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn reject_duplicate_stdin_and_unbounded_worker_counts() {
    let mut options = Options {
        input_files: vec!["-".into(), "-".into()],
        ..Options::default()
    };
    assert_eq!(
        run(&options).unwrap_err().kind(),
        std::io::ErrorKind::InvalidInput
    );
    options.input_files[1] = "unused".into();
    options.threads = usize::MAX;
    assert_eq!(
        run(&options).unwrap_err().kind(),
        std::io::ErrorKind::InvalidInput
    );
}

#[test]
fn histogram_alias_is_detected_before_any_truncation() {
    let dir = temp("alias");
    fs::create_dir(&dir).unwrap();
    let input = dir.join("input.fq");
    let output = dir.join("out.extendedFrags.fastq");
    let hist = dir.join("out.histogram");
    fs::write(&input, b"@id\nA\n+\n?\n").unwrap();
    fs::write(&output, b"previous").unwrap();
    fs::hard_link(&input, &hist).unwrap();
    let options = Options {
        input_files: vec![input.clone()],
        interleaved_input: true,
        output_directory: dir.clone(),
        ..Options::default()
    };
    assert_eq!(
        run(&options).unwrap_err().kind(),
        std::io::ErrorKind::InvalidInput
    );
    assert_eq!(fs::read(input).unwrap(), b"@id\nA\n+\n?\n");
    assert_eq!(fs::read(output).unwrap(), b"previous");
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(feature = "cli")]
#[test]
fn redirected_streams_cannot_alias_data_files() {
    use std::process::Command;
    let dir = temp("redirected");
    fs::create_dir(&dir).unwrap();
    let path = dir.join("out.extendedFrags.fastq");
    let contents = b"@id\nA\n+\n?\n@id\nA\n+\n?\n";
    fs::write(&path, contents).unwrap();
    let cli = || {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_flash"));
        cmd.args(["-I", "-t1", "-d"]).arg(&dir);
        cmd
    };
    let conflict = cli()
        .arg("-")
        .stdin(fs::File::open(&path).unwrap())
        .output()
        .unwrap();
    assert!(!conflict.status.success());
    assert_eq!(fs::read(&path).unwrap(), contents);
    let output = fs::OpenOptions::new().append(true).open(&path).unwrap();
    let conflict = cli().arg("-c").arg(&path).stdout(output).output().unwrap();
    assert!(!conflict.status.success());
    assert_eq!(fs::read(&path).unwrap(), contents);
    let diagnostic = fs::OpenOptions::new().append(true).open(&path).unwrap();
    let conflict = cli()
        .args(["-p", "34"])
        .arg(&path)
        .stderr(diagnostic)
        .output()
        .unwrap();
    assert!(!conflict.status.success());
    assert_eq!(fs::read(&path).unwrap(), contents);
    for missing_first in [true, false] {
        let diagnostic = fs::OpenOptions::new().append(true).open(&path).unwrap();
        let missing = dir.join("missing");
        let files = if missing_first {
            [&missing, &path]
        } else {
            [&path, &missing]
        };
        let result = Command::new(env!("CARGO_BIN_EXE_flash"))
            .args(files)
            .stderr(diagnostic)
            .output()
            .unwrap();
        assert!(!result.status.success());
        assert_eq!(fs::read(&path).unwrap(), contents);
    }
    let hist = dir.join("out.hist");
    fs::write(&hist, b"previous").unwrap();
    let diagnostic = fs::OpenOptions::new().append(true).open(&hist).unwrap();
    let result = cli()
        .arg(dir.join("missing"))
        .stderr(diagnostic)
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert_eq!(fs::read(&hist).unwrap(), b"previous");
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(feature = "cli")]
#[test]
fn density_is_checked_before_narrowing() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_flash"))
        .args(["-x", "1.00000001", "unused1", "unused2"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("Max mismatch density"));
}

#[test]
fn reusable_stitching_matches_owned_results() {
    let first = Read::new("pair/1", "ACGTACGTAAAA", [30; 12]);
    let second = Read::new("pair/2", "TTTTACGTACGT", [32; 12]);
    let params = flash::CombineParams::default();
    let expected = Read::new("pair", "ACGTACGTAAAA", [32; 12]);
    assert_eq!(
        flash::stitch_pair(&first, &second, &params).unwrap(),
        expected
    );
    let mut reversed = Read::default();
    let mut merged = Read::default();
    assert_eq!(
        flash::stitch_pair_into(&first, &second, &mut reversed, &mut merged, &params),
        flash::CombineStatus::CombinedAsInnie
    );
    assert_eq!(merged, expected);
    assert_eq!(
        flash::stitch_pair_into(
            &first,
            &Read::default(),
            &mut reversed,
            &mut merged,
            &params
        ),
        flash::CombineStatus::NotCombined
    );
    assert_eq!(merged, expected);
}
