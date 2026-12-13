//! Port of read_io.c.

use std::io;

use crate::iostream::{InputStream, OutputStream};
use crate::read::Read;
use crate::read_io_h::{ReadFormat, ReadFormatParams};
use crate::read_util::{clean_read, clean_read_for_write, copy_tag};
use crate::util::invalid_data;

fn unexpected_eof(input: &InputStream, line: u64) -> io::Error {
    invalid_data(format!(
        "Unexpected EOF reading \"{}\" (line {line})",
        input.input_stream_get_name()
    ))
}

fn load_fastq_read(input: &mut InputStream, read: &mut Read, line: &mut u64) -> io::Result<bool> {
    if input.input_stream_getline(&mut read.tag)? == 0 {
        return Ok(false);
    }
    *line += 1;
    if input.input_stream_getline(&mut read.seq)? == 0 {
        return Err(unexpected_eof(input, *line));
    }
    *line += 1;
    if input.input_stream_getline(&mut read.qual)? == 0 {
        return Err(unexpected_eof(input, *line));
    }
    if read.qual.first() != Some(&b'+') {
        return Err(invalid_data(format!(
            "Expected '+' character in FASTQ separator in \"{}\" (line {line})",
            input.input_stream_get_name()
        )));
    }
    *line += 1;
    if input.input_stream_getline(&mut read.qual)? == 0 {
        return Err(unexpected_eof(input, *line));
    }
    *line += 1;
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

fn quality_field(input: &mut InputStream, qual: &mut Vec<u8>, line: u64) -> io::Result<()> {
    if input.input_stream_getdelims(qual, b"\t\n")? == 0 {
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
    quality_field(input, &mut read.qual, line)?;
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
    *line += 1;
    Ok(true)
}

fn load_tab_delimited_pair(
    input: &mut InputStream,
    first: &mut Read,
    second: &mut Read,
    line: &mut u64,
) -> io::Result<bool> {
    if !load_tab_fields(input, first, *line)? {
        return Ok(false);
    }
    if first.qual.last() == Some(&b'\n') {
        second.clear();
    } else {
        copy_tag(second, first);
        tab_field(input, &mut second.seq, *line)?;
        quality_field(input, &mut second.qual, *line)?;
        if second.qual.last() == Some(&b'\t') {
            return Err(expected_delim(input, *line, "newline"));
        }
    }
    *line += 1;
    Ok(true)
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

pub fn load_read_pair(
    input: &mut InputStream,
    params: ReadFormatParams,
    first: &mut Read,
    second: &mut Read,
    line: &mut u64,
) -> io::Result<bool> {
    let loaded = match params.fmt {
        ReadFormat::Fastq => {
            let loaded = load_fastq_read(input, first, line)?;
            if loaded && !load_fastq_read(input, second, line)? {
                return Err(invalid_data(format!(
                    "Interleaved FASTQ file \"{}\" has an odd number of reads",
                    input.input_stream_get_name()
                )));
            }
            loaded
        }
        ReadFormat::TabDelimited => load_tab_delimited_pair(input, first, second, line)?,
    };
    if loaded {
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

fn write_fastq_read(out: &mut OutputStream, read: &Read) -> io::Result<()> {
    if !read.tag.starts_with(b"@") {
        out.output_stream_fputc(b'@')?;
    }
    out.output_stream_write(&read.tag)?;
    out.output_stream_fputc(b'\n')?;
    out.output_stream_write(&read.seq)?;
    out.output_stream_fputs(b"\n+\n")?;
    out.output_stream_write(&read.qual)?;
    out.output_stream_fputc(b'\n')
}

fn write_tab_delimited_read(out: &mut OutputStream, read: &Read) -> io::Result<()> {
    let tag = read.tag.strip_prefix(b"@").unwrap_or(&read.tag);
    out.output_stream_write(tag)?;
    out.output_stream_fputc(b'\t')?;
    out.output_stream_write(&read.seq)?;
    out.output_stream_fputc(b'\t')?;
    out.output_stream_write(&read.qual)?;
    out.output_stream_fputc(b'\n')
}

fn write_tab_delimited_pair(out: &mut OutputStream, first: &Read, second: &Read) -> io::Result<()> {
    let tag = first.tag.strip_prefix(b"@").unwrap_or(&first.tag);
    let tag = tag
        .strip_suffix(b"/1")
        .or_else(|| tag.strip_suffix(b"/2"))
        .unwrap_or(tag);
    out.output_stream_write(tag)?;
    out.output_stream_fputc(b'\t')?;
    out.output_stream_write(&first.seq)?;
    out.output_stream_fputc(b'\t')?;
    out.output_stream_write(&first.qual)?;
    out.output_stream_fputc(b'\t')?;
    out.output_stream_write(&second.seq)?;
    out.output_stream_fputc(b'\t')?;
    out.output_stream_write(&second.qual)?;
    out.output_stream_fputc(b'\n')
}

pub fn write_read(
    out: &mut OutputStream,
    params: ReadFormatParams,
    read: &mut Read,
) -> io::Result<()> {
    clean_read_for_write(read, params.phred_offset);
    match params.fmt {
        ReadFormat::Fastq => write_fastq_read(out, read),
        ReadFormat::TabDelimited => write_tab_delimited_read(out, read),
    }
}

pub fn write_read_pair(
    out: &mut OutputStream,
    params: ReadFormatParams,
    first: &mut Read,
    second: &mut Read,
) -> io::Result<()> {
    clean_read_for_write(first, params.phred_offset);
    clean_read_for_write(second, params.phred_offset);
    match params.fmt {
        ReadFormat::Fastq => {
            write_fastq_read(out, first)?;
            write_fastq_read(out, second)
        }
        ReadFormat::TabDelimited => write_tab_delimited_pair(out, first, second),
    }
}
