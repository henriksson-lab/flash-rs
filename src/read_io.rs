//! Port of read_io.c.

use std::io;

use crate::iostream::{InputStream, OutputStream};
use crate::read::Read;
use crate::read_io_h::{ReadFormat, ReadFormatParams};
use crate::read_util::{clean_read, copy_tag};
use crate::util::invalid_data;

fn unexpected_eof(input: &InputStream, line: u64) -> io::Error {
    invalid_data(format!(
        "Unexpected EOF reading \"{}\" (line {line})",
        input.input_stream_get_name()
    ))
}

fn advance_line(line: &mut u64) -> io::Result<()> {
    *line = line
        .checked_add(1)
        .ok_or_else(|| invalid_data("Line counter overflow"))?;
    Ok(())
}

fn load_fastq_read(input: &mut InputStream, read: &mut Read, line: &mut u64) -> io::Result<bool> {
    if input.input_stream_getline(&mut read.tag)? == 0 {
        return Ok(false);
    }
    advance_line(line)?;
    if input.input_stream_getline(&mut read.seq)? == 0 {
        return Err(unexpected_eof(input, *line));
    }
    advance_line(line)?;
    if input.input_stream_getline(&mut read.qual)? == 0 {
        return Err(unexpected_eof(input, *line));
    }
    if read.qual.first() != Some(&b'+') {
        return Err(invalid_data(format!(
            "Expected '+' character in FASTQ separator in \"{}\" (line {line})",
            input.input_stream_get_name()
        )));
    }
    advance_line(line)?;
    if input.input_stream_getline(&mut read.qual)? == 0 {
        return Err(unexpected_eof(input, *line));
    }
    advance_line(line)?;
    Ok(true)
}

fn expected_delim(input: &InputStream, line: u64, spelling: &str) -> io::Error {
    invalid_data(format!(
        "Invalid data in \"{}\": expected {spelling} character (line {line})",
        input.input_stream_get_name()
    ))
}

fn tab_field(input: &mut InputStream, field: &mut Vec<u8>, line: u64) -> io::Result<()> {
    if input.input_stream_getdelims(field, b"\t\n")? == 0 {
        return Err(unexpected_eof(input, line));
    }
    if field.last() != Some(&b'\t') {
        return Err(expected_delim(input, line, "tab"));
    }
    Ok(())
}

fn quality_field(input: &mut InputStream, read: &mut Read, line: u64) -> io::Result<()> {
    if input.input_stream_getdelims(&mut read.qual, b"\t\n")? == 0 && read.seq != b"\t" {
        return Err(unexpected_eof(input, line));
    }
    Ok(())
}

fn load_tab_fields(input: &mut InputStream, read: &mut Read, line: u64) -> io::Result<bool> {
    if input.input_stream_getdelims(&mut read.tag, b"\t\n")? == 0 {
        return Ok(false);
    }
    if read.tag.last() != Some(&b'\t') {
        return Err(expected_delim(input, line, "tab"));
    }
    tab_field(input, &mut read.seq, line)?;
    quality_field(input, read, line)?;
    Ok(true)
}

fn load_tab_delimited_read(
    input: &mut InputStream,
    read: &mut Read,
    line: &mut u64,
) -> io::Result<bool> {
    if !load_tab_fields(input, read, *line)? {
        return Ok(false);
    }
    if read.qual.last() == Some(&b'\t') {
        return Err(expected_delim(input, *line, "newline"));
    }
    advance_line(line)?;
    Ok(true)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReadKind {
    Single,
    Pair,
}

fn load_tab_delimited_pair(
    input: &mut InputStream,
    first: &mut Read,
    second: &mut Read,
    line: &mut u64,
) -> io::Result<Option<ReadKind>> {
    if !load_tab_fields(input, first, *line)? {
        return Ok(None);
    }
    // A tab introduces the second mate. Newline and EOF both end a singleton.
    let kind = if first.qual.last() == Some(&b'\t') {
        copy_tag(second, first);
        tab_field(input, &mut second.seq, *line)?;
        quality_field(input, second, *line)?;
        if second.qual.last() == Some(&b'\t') {
            return Err(expected_delim(input, *line, "newline"));
        }
        ReadKind::Pair
    } else {
        second.clear();
        ReadKind::Single
    };
    advance_line(line)?;
    Ok(Some(kind))
}

pub fn load_read(
    input: &mut InputStream,
    params: ReadFormatParams,
    read: &mut Read,
    line: &mut u64,
) -> io::Result<bool> {
    let loaded = match params.fmt {
        ReadFormat::Fastq => load_fastq_read(input, read, line)?,
        ReadFormat::TabDelimited => load_tab_delimited_read(input, read, line)?,
    };
    if loaded {
        clean_read(
            read,
            params.phred_offset,
            input.input_stream_get_name(),
            *line,
        )?;
    }
    Ok(loaded)
}

/// Load one record, clearing the second read for a three-field tab singleton.
/// Returns false at end of input.
pub fn load_read_pair(
    input: &mut InputStream,
    params: ReadFormatParams,
    first: &mut Read,
    second: &mut Read,
    line: &mut u64,
) -> io::Result<bool> {
    Ok(load_record(input, params, first, second, line)?.is_some())
}

pub(crate) fn load_record(
    input: &mut InputStream,
    params: ReadFormatParams,
    first: &mut Read,
    second: &mut Read,
    line: &mut u64,
) -> io::Result<Option<ReadKind>> {
    let loaded = match params.fmt {
        ReadFormat::Fastq => {
            let loaded = load_fastq_read(input, first, line)?;
            if loaded && !load_fastq_read(input, second, line)? {
                return Err(invalid_data(format!(
                    "Interleaved FASTQ file \"{}\" has an odd number of reads",
                    input.input_stream_get_name()
                )));
            }
            loaded.then_some(ReadKind::Pair)
        }
        ReadFormat::TabDelimited => load_tab_delimited_pair(input, first, second, line)?,
    };
    if loaded.is_some() {
        clean_read(
            first,
            params.phred_offset,
            input.input_stream_get_name(),
            *line,
        )?;
        clean_read(
            second,
            params.phred_offset,
            input.input_stream_get_name(),
            *line,
        )?;
    }
    Ok(loaded)
}

// Keep the caller's numeric qualities intact even if the stream fails.
fn write_quality(out: &mut OutputStream, read: &Read, offset: u8) -> io::Result<()> {
    let mut buffer = [0; 512];
    for chunk in read.qual.chunks(buffer.len()) {
        for (encoded, &value) in buffer.iter_mut().zip(chunk) {
            *encoded = value + offset; // checked by validate_output before writing
        }
        out.output_stream_write(&buffer[..chunk.len()])?;
    }
    Ok(())
}

fn write_fastq_read(out: &mut OutputStream, read: &Read, offset: u8) -> io::Result<()> {
    if !read.tag.starts_with(b"@") {
        out.output_stream_fputc(b'@')?;
    }
    out.output_stream_write(&read.tag)?;
    out.output_stream_fputc(b'\n')?;
    out.output_stream_write(&read.seq)?;
    out.output_stream_fputs(b"\n+\n")?;
    write_quality(out, read, offset)?;
    out.output_stream_fputc(b'\n')
}

fn write_tab_delimited_read(out: &mut OutputStream, read: &Read, offset: u8) -> io::Result<()> {
    let tag = read.tag.strip_prefix(b"@").unwrap_or(&read.tag);
    out.output_stream_write(tag)?;
    out.output_stream_fputc(b'\t')?;
    out.output_stream_write(&read.seq)?;
    out.output_stream_fputc(b'\t')?;
    write_quality(out, read, offset)?;
    out.output_stream_fputc(b'\n')
}

fn write_tab_delimited_pair(
    out: &mut OutputStream,
    first: &Read,
    second: &Read,
    offset: u8,
) -> io::Result<()> {
    let tag = first.tag.strip_prefix(b"@").unwrap_or(&first.tag);
    let tag = tag
        .strip_suffix(b"/1")
        .or_else(|| tag.strip_suffix(b"/2"))
        .unwrap_or(tag);
    out.output_stream_write(tag)?;
    out.output_stream_fputc(b'\t')?;
    out.output_stream_write(&first.seq)?;
    out.output_stream_fputc(b'\t')?;
    write_quality(out, first, offset)?;
    out.output_stream_fputc(b'\t')?;
    out.output_stream_write(&second.seq)?;
    out.output_stream_fputc(b'\t')?;
    write_quality(out, second, offset)?;
    out.output_stream_fputc(b'\n')
}

// Validate the whole record before writing any of it. Tabs in FASTQ
// headers are valid there but would create additional tabular fields.
fn validate_output(read: &Read, params: ReadFormatParams, write_tag: bool) -> io::Result<()> {
    let tabular = params.fmt == ReadFormat::TabDelimited;
    let delimiter = |c| matches!(c, b'\n' | b'\r') || (tabular && c == b'\t');
    if read.seq.len() != read.qual.len() {
        return Err(invalid_data("Sequence and quality lengths differ"));
    }
    if (write_tag && read.tag.iter().copied().any(delimiter))
        || read.seq.iter().copied().any(delimiter)
    {
        return Err(invalid_data("Record contains an output delimiter"));
    }
    if read.qual.iter().any(|v| {
        v.checked_add(params.phred_offset).is_none_or(|encoded| {
            delimiter(encoded)
                || (params.phred_offset != 0 && encoded > std::ffi::c_char::MAX as u8)
        })
    }) || read
        .qual
        .last()
        .is_some_and(|v| matches!(*v + params.phred_offset, b' ' | b'\t' | 0x0b | 0x0c))
    {
        return Err(invalid_data(
            "Quality cannot be represented with the requested offset",
        ));
    }
    Ok(())
}

pub fn write_read(
    out: &mut OutputStream,
    params: ReadFormatParams,
    read: &mut Read,
) -> io::Result<()> {
    validate_output(read, params, true)?;
    match params.fmt {
        ReadFormat::Fastq => write_fastq_read(out, read, params.phred_offset),
        ReadFormat::TabDelimited => write_tab_delimited_read(out, read, params.phred_offset),
    }
}

pub fn write_read_pair(
    out: &mut OutputStream,
    params: ReadFormatParams,
    first: &mut Read,
    second: &mut Read,
) -> io::Result<()> {
    validate_output(first, params, true)?;
    validate_output(second, params, params.fmt == ReadFormat::Fastq)?;
    match params.fmt {
        ReadFormat::Fastq => {
            write_fastq_read(out, first, params.phred_offset)?;
            write_fastq_read(out, second, params.phred_offset)
        }
        ReadFormat::TabDelimited => {
            write_tab_delimited_pair(out, first, second, params.phred_offset)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, io::Write};

    fn input(name: &str, data: &[u8]) -> InputStream {
        let path = std::env::temp_dir().join(format!("flash-{}-{name}", std::process::id()));
        let mut file = fs::File::create_new(&path).unwrap();
        file.write_all(data).unwrap();
        drop(file);
        let stream = InputStream::new_input_stream(&path).unwrap();
        fs::remove_file(path).unwrap();
        stream
    }

    #[test]
    fn final_empty_field_does_not_require_a_newline() {
        let mut stream = input("empty-end.tab", b"pair\tA\t!\t\t");
        let params = ReadFormatParams {
            fmt: ReadFormat::TabDelimited,
            ..Default::default()
        };
        let mut second = Read::default();
        assert_eq!(
            load_record(
                &mut stream,
                params,
                &mut Read::default(),
                &mut second,
                &mut 1
            )
            .unwrap(),
            Some(ReadKind::Pair)
        );
        assert!(second.qual.is_empty());
    }

    #[test]
    fn tab_field_count_distinguishes_empty_mates_from_singletons() {
        let mut stream = input("mixed.tab", b"pair\tA\t!\t\t\nsingle\tC\t#");
        let params = ReadFormatParams {
            fmt: ReadFormat::TabDelimited,
            ..Default::default()
        };
        let mut first = Read::default();
        let mut second = Read::default();
        let mut line = 1;
        assert_eq!(
            load_record(&mut stream, params, &mut first, &mut second, &mut line).unwrap(),
            Some(ReadKind::Pair)
        );
        assert_eq!(second.tag, b"pair");
        assert!(second.seq.is_empty());
        assert!(load_read_pair(&mut stream, params, &mut first, &mut second, &mut line).unwrap());
        assert_eq!(first, Read::new(b"single", b"C", [2]));
        assert_eq!(second, Read::default());
        assert_eq!(line, 3);
        assert!(!load_read_pair(&mut stream, params, &mut first, &mut second, &mut line).unwrap());
    }

    #[test]
    fn interleaved_empty_mate_is_still_paired() {
        let mut stream = input("empty-mate.fastq", b"@a/1\nG\n+\n!\n@a/2\n\n+\n\n");
        let mut first = Read::default();
        let mut second = Read::default();
        let mut line = 1;
        assert_eq!(
            load_record(
                &mut stream,
                Default::default(),
                &mut first,
                &mut second,
                &mut line
            )
            .unwrap(),
            Some(ReadKind::Pair)
        );
        assert_eq!(second.tag, b"@a/2");
        assert!(second.seq.is_empty());
        assert_eq!(line, 9);
    }

    #[test]
    fn line_counter_overflow_is_an_error() {
        let mut line = u64::MAX;
        assert_eq!(
            advance_line(&mut line).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(line, u64::MAX);
    }
}
