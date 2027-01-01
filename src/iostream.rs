//! Port of iostream.c.

use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, BufWriter, Chain, Cursor, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};

use flate2::{bufread::GzDecoder, write::GzEncoder, Compression};

use crate::iostream_h::OutCompressionType;
use crate::util::context;

const IOSTREAM_BUFSIZE: usize = 32768;

fn string_is_hyphen(path: &Path) -> bool {
    path.as_os_str() == "-"
}

fn find_delim(buffer: &[u8], delims: &[u8]) -> Option<usize> {
    match delims {
        [one] => memchr::memchr(*one, buffer),
        [one, two] => memchr::memchr2(*one, *two, buffer),
        _ => buffer.iter().position(|byte| delims.contains(byte)),
    }
}

fn select_input_stream_ops(input: &mut (impl Read + ?Sized)) -> io::Result<([u8; 2], usize, bool)> {
    let mut magic = [0; 2];
    let mut used = 0;
    while used < magic.len() {
        match input.read(&mut magic[used..]) {
            Ok(0) => break,
            Ok(n) => used += n,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
    Ok((magic, used, magic == [0x1f, 0x8b]))
}

type GzipMember<R> = GzDecoder<Chain<Cursor<[u8; 2]>, R>>;

struct GzipInput<R> {
    member: Option<GzipMember<R>>,
}

impl<R: BufRead> Read for GzipInput<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        while let Some(member) = self.member.as_mut() {
            let count = member.read(out)?;
            if count > 0 {
                return Ok(count);
            }
            let (_, mut input) = self.member.take().unwrap().into_inner().into_inner();
            let (magic, _, gzip) = select_input_stream_ops(&mut input)?;
            if gzip {
                self.member = Some(GzDecoder::new(Cursor::new(magic).chain(input)));
            }
            // Upstream gzread ignores non-gzip data after a complete member.
        }
        Ok(0)
    }
}

fn input_gzfile_open(magic: [u8; 2], input: impl Read + Send + 'static) -> Box<dyn BufRead + Send> {
    let input = BufReader::with_capacity(IOSTREAM_BUFSIZE, input);
    let reader = GzipInput {
        member: Some(GzDecoder::new(Cursor::new(magic).chain(input))),
    };
    Box::new(BufReader::with_capacity(IOSTREAM_BUFSIZE, reader))
}

pub struct InputStream {
    name: String,
    reader: Box<dyn BufRead + Send>,
}

impl InputStream {
    pub fn new_input_stream(path: &Path) -> io::Result<Self> {
        Self::open(path, &mut Vec::new())
    }

    pub(crate) fn open(path: &Path, inputs: &mut Vec<same_file::Handle>) -> io::Result<Self> {
        let name = path.to_string_lossy().into_owned();
        let mut input: Box<dyn Read + Send> = if string_is_hyphen(path) {
            Box::new(io::stdin())
        } else {
            let file = File::open(path).map_err(|error| context(error, "Error opening", &name))?;
            if file.metadata()?.is_file() {
                inputs.push(same_file::Handle::from_file(file.try_clone()?)?);
            }
            Box::new(file)
        };
        let (magic, used, gzip) = select_input_stream_ops(&mut *input)
            .map_err(|error| context(error, "Error reading", &name))?;
        let reader = if gzip {
            input_gzfile_open(magic, input)
        } else {
            let input = Cursor::new(magic).take(used as u64).chain(input);
            Box::new(BufReader::with_capacity(IOSTREAM_BUFSIZE, input))
        };
        Ok(Self { name, reader })
    }

    pub fn input_stream_get_name(&self) -> &str {
        &self.name
    }

    pub fn input_stream_getdelims(
        &mut self,
        line: &mut Vec<u8>,
        delims: &[u8],
    ) -> io::Result<usize> {
        line.clear();
        loop {
            let buffer = match self.reader.fill_buf() {
                Ok(buffer) => buffer,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(context(error, "Error reading", &self.name)),
            };
            if buffer.is_empty() {
                return Ok(line.len());
            }
            let end = find_delim(buffer, delims);
            let take = end.map_or(buffer.len(), |index| index + 1);
            let needed = line.len() + take + 1;
            if needed > line.capacity() {
                // FLASH grows each line buffer by 1.5x with a 128-byte floor.
                let reserve = (line.capacity() + line.capacity() / 2).max(needed).max(128);
                line.try_reserve_exact(reserve - line.len())
                    .map_err(io::Error::other)?;
            }
            line.extend_from_slice(&buffer[..take]);
            self.reader.consume(take);
            if end.is_some() {
                return Ok(line.len());
            }
        }
    }

    pub fn input_stream_getline(&mut self, line: &mut Vec<u8>) -> io::Result<usize> {
        self.input_stream_getdelims(line, b"\n")
    }
}

pub(crate) fn output_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o644);
    }
    options.open(path)
}

fn output_fd_open(file: Option<File>) -> Box<dyn Write + Send> {
    match file {
        Some(file) => Box::new(file),
        None => Box::new(io::stdout()),
    }
}

fn output_filter_open(
    file: Option<File>,
    program: &str,
    args: &str,
) -> io::Result<(Child, ChildStdin)> {
    // Program and arguments have the shell syntax of the FLASH options.
    // The destination is opened directly and never becomes shell text.
    let mut command = Command::new(if cfg!(windows) { "cmd" } else { "sh" });
    command
        .arg(if cfg!(windows) { "/C" } else { "-c" })
        .arg(format!("{program} {args}"));
    command.stdin(Stdio::piped());
    if let Some(file) = file {
        command.stdout(file);
    }
    let mut child = command.spawn()?;
    let pipe = child.stdin.take().expect("compressor has piped stdin");
    Ok((child, pipe))
}

type BufferedWriter = BufWriter<Box<dyn Write + Send>>;
type GzipWriter = GzEncoder<BufferedWriter>;

fn output_gzfile_open(file: Option<File>) -> GzipWriter {
    GzEncoder::new(
        BufWriter::with_capacity(IOSTREAM_BUFSIZE, output_fd_open(file)),
        Compression::default(),
    )
}

struct FilterWriter {
    child: Child,
    writer: Option<BufWriter<ChildStdin>>,
}

impl FilterWriter {
    fn finish(&mut self) -> io::Result<()> {
        let Some(mut writer) = self.writer.take() else {
            return Ok(());
        };
        let flushed = writer.flush();
        drop(writer);
        let status = self.child.wait();
        flushed.and(status).and_then(|status| {
            if status.success() {
                Ok(())
            } else {
                Err(io::Error::other(format!(
                    "compression program returned {status}"
                )))
            }
        })
    }
}

impl Drop for FilterWriter {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

enum OutputWriter {
    Plain(BufferedWriter),
    Gzip(Box<GzipWriter>),
    Filter(FilterWriter),
}

pub struct OutputStream {
    name: String,
    writer: OutputWriter,
}

impl OutputStream {
    pub fn new_output_stream(path: &Path, compression: &OutCompressionType) -> io::Result<Self> {
        let name = path.to_string_lossy().into_owned();
        let file = if string_is_hyphen(path) {
            None
        } else {
            Some(output_file(path).map_err(|e| context(e, "Error opening", &name))?)
        };
        Self::from_file(path, file, compression)
    }

    pub(crate) fn from_file(
        path: &Path,
        file: Option<File>,
        compression: &OutCompressionType,
    ) -> io::Result<Self> {
        if let Some(ref file) = file {
            if file.metadata()?.is_file() {
                file.set_len(0)?;
            }
        }
        let name = path.to_string_lossy().into_owned();
        let select_output_stream_ops = || -> io::Result<OutputWriter> {
            Ok(match compression {
                OutCompressionType::None => OutputWriter::Plain(BufWriter::with_capacity(
                    IOSTREAM_BUFSIZE,
                    output_fd_open(file),
                )),
                OutCompressionType::Gzip => OutputWriter::Gzip(Box::new(output_gzfile_open(file))),
                OutCompressionType::Filter { program, args } => {
                    let (child, input) = output_filter_open(file, program, args)?;
                    OutputWriter::Filter(FilterWriter {
                        child,
                        writer: Some(BufWriter::with_capacity(IOSTREAM_BUFSIZE, input)),
                    })
                }
            })
        };
        let writer =
            select_output_stream_ops().map_err(|error| context(error, "Error opening", &name))?;
        Ok(Self { name, writer })
    }

    pub fn output_stream_get_name(&self) -> &str {
        &self.name
    }

    pub fn output_stream_write(&mut self, bytes: &[u8]) -> io::Result<()> {
        let result = match &mut self.writer {
            OutputWriter::Plain(writer) => writer.write_all(bytes),
            OutputWriter::Gzip(writer) => writer.write_all(bytes),
            OutputWriter::Filter(filter) => filter.writer.as_mut().unwrap().write_all(bytes),
        };
        result.map_err(|error| context(error, "Error writing to", &self.name))
    }

    pub fn output_stream_fputs(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.output_stream_write(bytes)
    }

    pub fn output_stream_fputc(&mut self, byte: u8) -> io::Result<()> {
        self.output_stream_write(&[byte])
    }

    pub fn flush_output_stream(&mut self) -> io::Result<()> {
        match &mut self.writer {
            OutputWriter::Plain(writer) => writer.flush(),
            OutputWriter::Gzip(writer) => writer.flush(),
            OutputWriter::Filter(filter) => filter.writer.as_mut().unwrap().flush(),
        }
        .map_err(|error| context(error, "Error writing to", &self.name))
    }

    pub fn free_output_stream(self) -> io::Result<()> {
        let result = match self.writer {
            OutputWriter::Plain(mut writer) => writer.flush(),
            OutputWriter::Gzip(writer) => writer.finish().and_then(|mut writer| writer.flush()),
            OutputWriter::Filter(mut filter) => filter.finish(),
        };
        result.map_err(|error| context(error, "Error closing", &self.name))
    }
}
