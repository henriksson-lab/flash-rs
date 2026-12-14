//! Port of flash.c. Includes option processing, combining workers, and
//! statistics. The CLI entry point is in src/bin/flash.rs.

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, BufWriter, Write};
#[cfg(feature = "cli")]
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
#[cfg(feature = "cli")]
use std::process::ExitCode;
use std::time::Instant;

use crate::combine_reads::combine_reads;
use crate::combine_reads_h::{CombineParams, CombineStatus};
use crate::iostream::{InputStream, OutputStream};
use crate::iostream_h::OutCompressionType;
use crate::read_io_h::{ReadFormat, ReadFormatParams};
use crate::read_queue::{start_readers_and_writers, ReadIoHandle, Streams};
use crate::read_queue_h::ReadSet;
use crate::read_util::{get_combined_tag, reverse_complement};
use crate::util::{get_default_num_threads, mkdir_p, Logger};
#[cfg(feature = "cli")]
use crate::util_h::PAGER;

const VERSION_STR: &str = "v1.2.11";

#[derive(Clone, Debug)]
pub struct Options {
    pub input_files: Vec<PathBuf>,
    pub combine: CombineParams,
    pub input_format: ReadFormatParams,
    pub output_format: ReadFormatParams,
    pub output_prefix: OsString,
    pub output_directory: PathBuf,
    pub output_suffix: OsString,
    pub compression: OutCompressionType,
    pub interleaved_input: bool,
    pub interleaved_output: bool,
    pub to_stdout: bool,
    pub threads: usize,
    pub verbose: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            input_files: Vec::new(),
            combine: CombineParams::default(),
            input_format: ReadFormatParams::default(),
            output_format: ReadFormatParams::default(),
            output_prefix: "out".into(),
            output_directory: ".".into(),
            output_suffix: OsString::new(),
            compression: OutCompressionType::None,
            interleaved_input: false,
            interleaved_output: false,
            to_stdout: false,
            threads: get_default_num_threads(),
            verbose: true,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FlashStats {
    pub innie_lens: Vec<u64>,
    pub outie_lens: Vec<u64>,
    pub overlap_lens: Vec<u64>,
    pub num_uncombined: u64,
    pub num_innie: u64,
    pub num_outie: u64,
}

fn hist_add(hist: &mut Vec<u64>, idx: usize, amount: u64) {
    if hist.len() <= idx {
        hist.resize(idx + 1, 0);
    }
    hist[idx] += amount;
}

fn hist_inc(hist: &mut Vec<u64>, idx: usize) {
    hist_add(hist, idx, 1);
}

fn hist_combine(hist: &mut Vec<u64>, other: &[u64]) {
    for (i, &count) in other.iter().enumerate() {
        hist_add(hist, i, count);
    }
}

fn hist_stats(hist: &[u64]) -> (u64, std::ops::Range<usize>) {
    let first = hist
        .iter()
        .enumerate()
        .skip(1)
        .find(|(_, count)| **count != 0);
    let Some((start, _)) = first else {
        return (0, 0..0);
    };
    let end = hist.iter().rposition(|&count| count != 0).unwrap() + 1;
    let max_freq = *hist[start..end].iter().max().unwrap();
    (max_freq, start..end)
}

fn write_hist_file(path: &Path, hist: &[u64], indices: std::ops::Range<usize>) -> io::Result<()> {
    let mut file = BufWriter::new(File::create(path)?);
    for i in indices {
        let count = hist[i];
        if count != 0 {
            writeln!(file, "{i}\t{count}")?;
        }
    }
    file.flush()
}

fn write_histogram_file(
    path: &Path,
    hist: &[u64],
    indices: std::ops::Range<usize>,
    max_freq: u64,
) -> io::Result<()> {
    let mut file = BufWriter::new(File::create(path)?);
    let scale = 72.0 / max_freq as f64;
    let stars = [b'*'; 72];
    for i in indices {
        let count = (scale * hist[i] as f64) as usize;
        write!(file, "{i}\t")?;
        file.write_all(&stars[..count])?;
        file.write_all(b"\n")?;
    }
    file.flush()
}

impl FlashStats {
    pub(crate) fn flash_stats_combine(&mut self, other: &Self) {
        hist_combine(&mut self.innie_lens, &other.innie_lens);
        hist_combine(&mut self.outie_lens, &other.outie_lens);
        hist_combine(&mut self.overlap_lens, &other.overlap_lens);
        self.num_uncombined += other.num_uncombined;
        self.num_innie += other.num_innie;
        self.num_outie += other.num_outie;
    }

    pub fn num_combined(&self) -> u64 {
        self.num_innie + self.num_outie
    }
}

/// Upstream keeps up to two now-empty input batches per combiner.
/// A full return or uncombined batch takes one to reuse its storage.
#[derive(Default)]
struct EmptySets {
    batches: [Option<(ReadSet, ReadSet)>; 2],
}

impl EmptySets {
    fn hold_empty_sets(&mut self, first: ReadSet, second: ReadSet) {
        let slot = self
            .batches
            .iter_mut()
            .find(|batch| batch.is_none())
            .expect("at most two empty input batches");
        *slot = Some((first, second));
    }

    fn get_empty_sets(&mut self) -> (ReadSet, ReadSet) {
        let pair = self.batches[0].take().expect("an input batch to reuse");
        self.batches[0] = self.batches[1].take();
        pair
    }
}

pub(crate) fn combiner_thread_proc(
    handle: &ReadIoHandle,
    params: &CombineParams,
) -> io::Result<FlashStats> {
    let mut stats = FlashStats::default();
    let reads_per_set = handle.reads_per_set();
    let mut available_1 = handle.new_empty_read_set();
    let mut available_2 = handle.new_empty_read_set();
    let mut uncombined_1 = handle.new_empty_read_set();
    let mut uncombined_2 = handle.new_empty_read_set();
    let mut combined = handle.available.get_avail_read_set();
    let mut empty = EmptySets::default();
    while let Some((mut first, mut second)) = handle.get_unprocessed_read_pairs()? {
        for (r1, mut r2) in first
            .reads
            .drain(..first.filled)
            .zip(second.reads.drain(..second.filled))
        {
            reverse_complement(&mut r2);
            let merged = &mut combined.reads[combined.filled];
            let status = combine_reads(&r1, &r2, merged, params);
            match status {
                CombineStatus::NotCombined => {
                    stats.num_uncombined += 1;
                    if uncombined_1.filled == reads_per_set {
                        handle.put_uncombined_read_pairs(uncombined_1, uncombined_2)?;
                        (uncombined_1, uncombined_2) = empty.get_empty_sets();
                    }
                    reverse_complement(&mut r2);
                    uncombined_1.push_owned(r1);
                    uncombined_2.push_owned(r2);
                }
                CombineStatus::CombinedAsInnie | CombineStatus::CombinedAsOutie => {
                    if status == CombineStatus::CombinedAsInnie {
                        stats.num_innie += 1;
                        hist_inc(&mut stats.innie_lens, merged.seq.len());
                    } else {
                        stats.num_outie += 1;
                        hist_inc(&mut stats.outie_lens, merged.seq.len());
                    }
                    hist_inc(
                        &mut stats.overlap_lens,
                        r1.seq.len() + r2.seq.len() - merged.seq.len(),
                    );
                    if available_1.filled == reads_per_set {
                        handle
                            .available
                            .put_avail_read_pairs(available_1, available_2);
                        (available_1, available_2) = empty.get_empty_sets();
                    }
                    get_combined_tag(&r1, &r2, merged);
                    available_1.push_owned(r1);
                    available_2.push_owned(r2);
                    combined.filled += 1;
                    if combined.filled == reads_per_set {
                        handle.put_combined_reads(combined)?;
                        combined = handle.available.get_avail_read_set();
                    }
                }
            }
        }
        // The last input batch can contain unused read buffers.
        first.reads.clear();
        second.reads.clear();
        first.filled = 0;
        second.filled = 0;
        empty.hold_empty_sets(first, second);
    }
    drop((available_1, available_2, empty));
    if uncombined_1.filled != 0 {
        handle.put_uncombined_read_pairs(uncombined_1, uncombined_2)?;
    }
    if combined.filled != 0 {
        handle.put_combined_reads(combined)?;
    }
    Ok(stats)
}

fn percent(numerator: u64, denominator: u64) -> f64 {
    if denominator == 0 {
        0.0
    } else {
        numerator as f64 * 100.0 / denominator as f64
    }
}

fn warn_about_long_overlaps(stats: &FlashStats, max_overlap: usize, log: &Logger) {
    let count = stats
        .overlap_lens
        .iter()
        .skip(max_overlap.saturating_add(1))
        .sum();
    let percent = percent(count, stats.num_combined());
    if percent > 10.0 {
        log.warning(format_args!(concat!(
            "An unexpectedly high proportion of combined pairs ({percent:.2}%)\n",
            "overlapped by more than {max_overlap} bp, the --max-overlap (-M) parameter.  Consider\n",
            "increasing this parameter.  (As-is, FLASH is penalizing overlaps longer than\n",
            "{max_overlap} bp when considering them for possible combining!)"
        ), percent = percent, max_overlap = max_overlap));
    }
}

fn input_format_str(params: ReadFormatParams, interleaved: bool) -> String {
    match params.fmt {
        ReadFormat::Fastq => {
            let postfix = if interleaved { ", interleaved" } else { "" };
            format!("FASTQ, phred_offset={}{postfix}", params.phred_offset)
        }
        ReadFormat::TabDelimited => format!("Tab-delimited, phred_offset={}", params.phred_offset),
    }
}

fn output_format_str(
    params: ReadFormatParams,
    interleaved: bool,
    compression: &OutCompressionType,
) -> String {
    let mut value = input_format_str(params, interleaved);
    match compression {
        OutCompressionType::None => {}
        OutCompressionType::Gzip => value.push_str(", gzip"),
        OutCompressionType::Filter { program, args } => {
            value.push_str(&format!(", filtered through '{program} {args}'"))
        }
    }
    value
}

fn input_error(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

fn validate(options: &Options) -> io::Result<()> {
    if options.combine.min_overlap == 0 || options.combine.max_overlap < options.combine.min_overlap
    {
        return Err(input_error(format!(
            "Maximum overlap ({}) cannot be less than the minimum overlap ({}).\nPlease make sure you have provided the read length and fragment length\ncorrectly.  Or, alternatively, specify the minimum and maximum overlap\nmanually with the --min-overlap and --max-overlap options.",
            options.combine.max_overlap, options.combine.min_overlap
        )));
    }
    if !(0.0..=1.0).contains(&options.combine.max_mismatch_density) {
        return Err(input_error(
            "Max mismatch density must be a number in the interval [0, 1]! Please check option -x.",
        ));
    }
    if options.input_format.phred_offset > 127 || options.output_format.phred_offset > 127 {
        return Err(input_error(
            "Phred offset must be an integer in the range [0, 127]!  Please check option -p.",
        ));
    }
    if options.threads == 0 || options.threads > (usize::MAX - 30) / 24 {
        return Err(input_error(
            "Number of threads must be a positive integer!  Please check option -t.",
        ));
    }
    let count = options.input_files.len();
    if !(1..=2).contains(&count) {
        return Err(input_error("Specify one or two input files"));
    }
    if options.interleaved_input && count != 1 {
        return Err(input_error(
            "With --interleaved-input, only 1 input file is allowed!",
        ));
    }
    if options.interleaved_input && options.input_format.fmt != ReadFormat::Fastq {
        return Err(input_error(
            "--interleaved-input is only relevant for FASTQ input!",
        ));
    }
    if count == 1 && !options.interleaved_input && options.input_format.fmt == ReadFormat::Fastq {
        return Err(input_error(concat!(
            "Only 1 input file was specified!  Specify --interleaved-input\n",
            "\tif you're providing an interleaved FASTQ file, or --tab-delimited-input\n",
            "\tif you're providing a tab-delimited input file.  Or specify two input\n",
            "\tfiles (for read 1 and read 2 of each pair)."
        )));
    }
    Ok(())
}

fn append_path(stem: &OsStr, extension: &str, suffix: &OsStr) -> PathBuf {
    let mut path = stem.to_os_string();
    path.push(extension);
    path.push(suffix);
    path.into()
}

/// Run the file-based FLASH workflow. `combine_reads` is the lower-level
/// entry point for callers that already have decoded reads.
pub fn run(options: &Options) -> io::Result<FlashStats> {
    let mut log = Logger::default();
    log.to_stderr = options.to_stdout;
    run_with_logger(options, &log)
}

fn run_with_logger(options: &Options, log: &Logger) -> io::Result<FlashStats> {
    let start_time = Instant::now();
    validate(options)?;
    let first = InputStream::new_input_stream(&options.input_files[0])?;
    let second = options
        .input_files
        .get(1)
        .map(|path| InputStream::new_input_stream(path))
        .transpose()?;
    mkdir_p(&options.output_directory)?;
    let mut stem = options.output_directory.as_os_str().to_os_string();
    stem.push("/");
    stem.push(&options.output_prefix);
    let mixed = options.output_format.read_format_supports_mixed_reads();
    let out = |extension: &str| {
        OutputStream::new_output_stream(
            &append_path(&stem, extension, &options.output_suffix),
            &options.compression,
        )
    };
    let combined = if options.to_stdout {
        OutputStream::new_output_stream(Path::new("-"), &options.compression)?
    } else {
        out(if mixed {
            ".readsAndPairs.tab"
        } else {
            ".extendedFrags.fastq"
        })?
    };
    let (uncombined_1, uncombined_2) = if mixed || options.to_stdout {
        (None, None)
    } else if options.interleaved_output {
        (Some(out(".notCombined.fastq")?), None)
    } else {
        (
            Some(out(".notCombined_1.fastq")?),
            Some(out(".notCombined_2.fastq")?),
        )
    };

    let streams = Streams {
        first,
        second,
        combined,
        uncombined_1,
        uncombined_2,
    };
    if options.verbose {
        print_parameters(options, log, &streams, &stem);
    }
    let stats = start_readers_and_writers(
        streams,
        options.input_format,
        options.output_format,
        &options.combine,
        options.threads,
        options.verbose,
        log,
    )?;
    if options.verbose {
        print_stats(&stats, options.combine.allow_outies, log);
    }
    if !options.to_stdout {
        if options.verbose {
            log.info("Writing histogram files.");
        }
        let mut combined_lens = Vec::new();
        if options.combine.allow_outies {
            hist_combine(&mut combined_lens, &stats.innie_lens);
            hist_combine(&mut combined_lens, &stats.outie_lens);
        }
        let all_lens = if options.combine.allow_outies {
            &combined_lens
        } else {
            &stats.innie_lens
        };
        let histograms = [
            ("", all_lens),
            (".innie", &stats.innie_lens),
            (".outie", &stats.outie_lens),
        ];
        for (suffix, hist) in histograms
            .into_iter()
            .take(if options.combine.allow_outies { 3 } else { 1 })
        {
            let (max_freq, indices) = hist_stats(hist);
            let raw = append_path(&stem, ".hist", OsStr::new(suffix));
            let visual = append_path(&stem, ".histogram", OsStr::new(suffix));
            write_hist_file(&raw, hist, indices.clone())?;
            write_histogram_file(&visual, hist, indices, max_freq)?;
        }
    }
    warn_about_long_overlaps(&stats, options.combine.max_overlap, log);
    if options.verbose {
        log.info(" ");
        log.info(format_args!("FLASH {VERSION_STR} complete!"));
        log.info(format_args!(
            "{:.3} seconds elapsed",
            start_time.elapsed().as_secs_f64()
        ));
    }
    let warnings = log.warning_count();
    if warnings > 0 {
        let plural = if warnings == 1 { "" } else { "s" };
        log.info(format_args!(
            "Finished with {warnings} warning{plural} (see above)"
        ));
    }
    Ok(stats)
}

fn print_parameters(options: &Options, log: &Logger, streams: &Streams, stem: &OsStr) {
    log.info(format_args!("Starting FLASH {VERSION_STR}"));
    log.info("Fast Length Adjustment of SHort reads");
    log.info(" ");
    log.info("Input files:");
    log.info(format_args!(
        "    {}",
        streams.first.input_stream_get_name()
    ));
    if let Some(second) = &streams.second {
        log.info(format_args!("    {}", second.input_stream_get_name()));
    }
    log.info(" ");
    log.info("Output files:");
    log.info(format_args!(
        "    {}",
        streams.combined.output_stream_get_name()
    ));
    for stream in [&streams.uncombined_1, &streams.uncombined_2]
        .into_iter()
        .flatten()
    {
        log.info(format_args!("    {}", stream.output_stream_get_name()));
    }
    if !options.to_stdout {
        log.info(format_args!("    {}.hist", stem.to_string_lossy()));
        log.info(format_args!("    {}.histogram", stem.to_string_lossy()));
    }
    log.info(" ");
    log.info("Parameters:");
    log.info(format_args!(
        "    Min overlap:           {}",
        options.combine.min_overlap
    ));
    log.info(format_args!(
        "    Max overlap:           {}",
        options.combine.max_overlap
    ));
    log.info(format_args!(
        "    Max mismatch density:  {:.6}",
        options.combine.max_mismatch_density
    ));
    log.info(format_args!(
        "    Allow \"outie\" pairs:   {}",
        options.combine.allow_outies
    ));
    log.info(format_args!(
        "    Cap mismatch quals:    {}",
        options.combine.cap_mismatch_quals
    ));
    log.info(format_args!(
        "    Combiner threads:      {}",
        options.threads
    ));
    log.info(format_args!(
        "    Input format:          {}",
        input_format_str(options.input_format, options.interleaved_input)
    ));
    log.info(format_args!(
        "    Output format:         {}",
        output_format_str(
            options.output_format,
            options.interleaved_output,
            &options.compression
        )
    ));
    log.info(" ");
}

fn print_stats(stats: &FlashStats, allow_outies: bool, log: &Logger) {
    let combined = stats.num_combined();
    let total = combined + stats.num_uncombined;
    log.info(" ");
    log.info("Read combination statistics:");
    log.info(format_args!("    Total pairs:      {total}"));
    log.info(format_args!("    Combined pairs:   {combined}"));
    if allow_outies {
        log.info(format_args!(
            "        Innie pairs:   {} ({:.2}% of combined)",
            stats.num_innie,
            percent(stats.num_innie, combined)
        ));
        log.info(format_args!(
            "        Outie pairs:   {} ({:.2}% of combined)",
            stats.num_outie,
            percent(stats.num_outie, combined)
        ));
    }
    log.info(format_args!(
        "    Uncombined pairs: {}",
        stats.num_uncombined
    ));
    log.info(format_args!(
        "    Percent combined: {:.2}%",
        percent(combined, total)
    ));
    log.info(" ");
}

#[cfg(feature = "cli")]
fn usage(argv0: &OsStr) {
    print!("{}", include_str!("help.txt"));
    if io::stdout().is_terminal() {
        println!(
            "\nRun `{} --help | {PAGER}' to prevent this text from scrolling by.",
            argv0.to_string_lossy()
        );
    }
}

#[cfg(feature = "cli")]
fn usage_short(argv0: &OsStr) {
    eprintln!("Usage: flash [OPTIONS] MATES_1.FASTQ MATES_2.FASTQ\nRun `{} --help | {PAGER}' for more information.", argv0.to_string_lossy());
}

#[cfg(feature = "cli")]
fn version() {
    print!("{}", include_str!("version.txt"));
}

#[derive(Debug)]
#[cfg(feature = "cli")]
enum ArgError {
    Usage(String),
    Invalid(io::Error),
}

#[cfg(feature = "cli")]
impl From<io::Error> for ArgError {
    fn from(error: io::Error) -> Self {
        Self::Invalid(error)
    }
}

#[cfg(feature = "cli")]
enum Action {
    Help,
    Version,
    Run(Box<Options>),
}

#[cfg(feature = "cli")]
const LONG_OPTIONS: &[(&str, char, bool)] = &[
    ("min-overlap", 'm', true),
    ("max-overlap", 'M', true),
    ("max-mismatch-density", 'x', true),
    ("phred-offset", 'p', true),
    ("allow-outies", 'O', false),
    ("read-len", 'r', true),
    ("fragment-len", 'f', true),
    ("fragment-len-stddev", 's', true),
    ("interleaved", 'I', false),
    ("interleaved-input", 'i', false),
    ("interleaved-output", 'j', false),
    ("cap-mismatch-quals", 'k', false),
    ("tab-delimited-input", 'u', false),
    ("tab-delimited-output", 'b', false),
    ("output-prefix", 'o', true),
    ("output-directory", 'd', true),
    ("to-stdout", 'c', false),
    ("compress", 'z', false),
    ("compress-prog", 'P', true),
    ("compress-prog-args", 'A', true),
    ("suffix", 'S', true),
    ("output-suffix", 'S', true),
    ("threads", 't', true),
    ("quiet", 'q', false),
    ("help", 'h', false),
    ("version", 'v', false),
];

#[cfg(feature = "cli")]
fn argument_bytes(bytes: &[u8]) -> &OsStr {
    // All callers pass an original encoded argument or split it adjacent to an
    // ASCII delimiter or flag. Such substrings preserve the OsStr encoding.
    unsafe { OsStr::from_encoded_bytes_unchecked(bytes) }
}

#[cfg(feature = "cli")]
struct Opts<'a> {
    args: std::slice::Iter<'a, OsString>,
    short: &'a [u8],
    input_files: Vec<PathBuf>,
    stop: bool,
}

#[cfg(feature = "cli")]
impl<'a> Opts<'a> {
    fn get_opt(&mut self) -> Result<Option<(char, Option<&'a OsStr>)>, ArgError> {
        loop {
            if let Some((&flag, rest)) = self.short.split_first() {
                let flag = char::from(flag);
                let needs_value = "mMxprfsTodt".contains(flag);
                self.short = rest;
                if needs_value {
                    self.short = &[];
                    let value = if rest.is_empty() {
                        self.args.next().map(OsString::as_os_str).ok_or_else(|| {
                            ArgError::Usage(format!("option requires an argument -- '{flag}'"))
                        })?
                    } else {
                        argument_bytes(rest)
                    };
                    return Ok(Some((flag, Some(value))));
                }
                if !"OIczqhv".contains(flag) {
                    return Err(ArgError::Usage(format!("invalid option -- '{flag}'")));
                }
                return Ok(Some((flag, None)));
            }

            let Some(argument) = self.args.next() else {
                return Ok(None);
            };
            let bytes = argument.as_encoded_bytes();
            if self.stop || bytes == b"-" || !bytes.starts_with(b"-") {
                self.input_files.push(PathBuf::from(argument));
            } else if bytes == b"--" {
                self.stop = true;
            } else if let Some(long) = bytes.strip_prefix(b"--") {
                let split = memchr::memchr(b'=', long);
                let name = &long[..split.unwrap_or(long.len())];
                let key = std::str::from_utf8(name).unwrap_or_default();
                let mut matches = LONG_OPTIONS
                    .iter()
                    .filter(|(candidate, _, _)| candidate.starts_with(key));
                let spec = if key.is_empty() {
                    None
                } else {
                    LONG_OPTIONS
                        .iter()
                        .find(|(candidate, _, _)| *candidate == key)
                        .or_else(|| {
                            let found = matches.next()?;
                            matches.all(|option| option.1 == found.1).then_some(found)
                        })
                };
                let Some(&(canonical, flag, needs_value)) = spec else {
                    return Err(ArgError::Usage(format!(
                        "unrecognized or ambiguous option '{}'",
                        argument.to_string_lossy()
                    )));
                };
                let value = match (needs_value, split) {
                    (true, Some(index)) => Some(argument_bytes(&long[index + 1..])),
                    (true, None) => {
                        Some(self.args.next().map(OsString::as_os_str).ok_or_else(|| {
                            ArgError::Usage(format!("option '--{canonical}' requires an argument"))
                        })?)
                    }
                    (false, Some(_)) => {
                        return Err(ArgError::Usage(format!(
                            "option '--{canonical}' doesn't allow an argument"
                        )))
                    }
                    _ => None,
                };
                return Ok(Some((flag, value)));
            } else {
                self.short = &bytes[1..];
            }
        }
    }
}

#[cfg(feature = "cli")]
fn parse_number<T: std::str::FromStr>(input: &OsStr, message: &str) -> io::Result<T> {
    input
        .to_str()
        .and_then(|value| value.trim_start().parse().ok())
        .ok_or_else(|| input_error(message))
}

#[cfg(feature = "cli")]
fn positive(value: &OsStr, message: &str) -> io::Result<usize> {
    let n: i32 = parse_number(value, message)?;
    if n > 0 {
        Ok(n as usize)
    } else {
        Err(input_error(message))
    }
}

#[cfg(feature = "cli")]
fn output_suffix(value: &OsStr) -> OsString {
    let mut suffix = OsString::new();
    if !value.is_empty() {
        suffix.push(".");
        suffix.push(value);
    }
    suffix
}

#[cfg(feature = "cli")]
fn parse_args(args: &[OsString], log: &mut Logger) -> Result<Action, ArgError> {
    let mut opts = Opts {
        args: args.iter(),
        short: &[],
        input_files: Vec::new(),
        stop: false,
    };
    let mut options = Options::default();
    let mut max_specified = false;
    let mut sizes = [100, 180, 18];
    let mut size_specified = [false; 3];
    let mut compressor_args = String::from("-c -");
    while let Some((flag, value)) = opts.get_opt()? {
        let value = value.unwrap_or_else(|| OsStr::new(""));
        match flag {
            'm' => {
                options.combine.min_overlap = positive(
                    value,
                    "Minimum overlap must be a positive integer!  Please check option -m.",
                )?
            }
            'M' => {
                options.combine.max_overlap = positive(
                    value,
                    "Maximum overlap must be a positive integer!  Please check option -M.",
                )?;
                max_specified = true;
            }
            'x' => {
                const MESSAGE: &str = "Max mismatch density must be a number in the interval [0, 1]! Please check option -x.";
                let density = parse_number::<f64>(value, MESSAGE)? as f32;
                if !(0.0..=1.0).contains(&density) {
                    return Err(input_error(MESSAGE).into());
                }
                options.combine.max_mismatch_density = density;
            }
            'O' => options.combine.allow_outies = true,
            'k' => options.combine.cap_mismatch_quals = true,
            'p' => {
                const MESSAGE: &str = "Phred offset must be an integer in the range [0, 127]!  Please check option -p.";
                let offset = parse_number::<u8>(value, MESSAGE)?;
                if offset > 127 {
                    return Err(input_error(MESSAGE).into());
                }
                if offset != 33 && offset != 64 {
                    log.warning("Phred offset is usually either 64 (for earlier Illumina data) or 33 (for Sanger and later Illumina data).");
                }
                options.input_format.phred_offset = offset;
                options.output_format.phred_offset = offset;
            }
            'r' | 'f' | 's' => {
                let (index, label) = match flag {
                    'r' => (0, "Read length"),
                    'f' => (1, "Fragment length"),
                    _ => (2, "Fragment length standard deviation"),
                };
                sizes[index] = positive(
                    value,
                    &format!("{label} must be a positive integer!  Please check option -{flag}."),
                )?;
                size_specified[index] = true;
            }
            'I' => {
                options.interleaved_input = true;
                options.interleaved_output = true;
            }
            'i' => options.interleaved_input = true,
            'j' => options.interleaved_output = true,
            'u' => options.input_format.fmt = ReadFormat::TabDelimited,
            'b' => options.output_format.fmt = ReadFormat::TabDelimited,
            'T' => {
                if value == "i" {
                    options.input_format.fmt = ReadFormat::TabDelimited;
                } else if value == "o" {
                    options.output_format.fmt = ReadFormat::TabDelimited;
                } else {
                    return Err(input_error(format!("Invalid option -T{}!  Use -Ti (short for --tab-delimited-input)\n\tor -To (short for --tab-delimited-output)", value.to_string_lossy())).into());
                }
            }
            'o' => options.output_prefix = value.to_owned(),
            'd' => options.output_directory = value.into(),
            'c' => {
                options.to_stdout = true;
                log.to_stderr = true;
            }
            'z' => {
                options.compression = OutCompressionType::Gzip;
                options.output_suffix = ".gz".into();
            }
            'P' => {
                options.output_suffix = output_suffix(value);
                options.compression = OutCompressionType::Filter {
                    program: value.to_string_lossy().into_owned(),
                    args: String::new(),
                };
            }
            'A' => compressor_args = format!("{} -c -", value.to_string_lossy()),
            'S' => options.output_suffix = output_suffix(value),
            't' => {
                const MESSAGE: &str =
                    "Number of threads must be a positive integer!  Please check option -t.";
                options.threads = parse_number::<u32>(value, MESSAGE)? as usize;
                if options.threads == 0 {
                    return Err(input_error(MESSAGE).into());
                }
            }
            'q' => options.verbose = false,
            'v' => return Ok(Action::Version),
            'h' => return Ok(Action::Help),
            _ => unreachable!(),
        }
    }
    if let OutCompressionType::Filter { args, .. } = &mut options.compression {
        *args = compressor_args;
    }
    if max_specified {
        for (specified, name, short) in [
            (size_specified[0], "read-len", 'r'),
            (size_specified[1], "fragment-len", 'f'),
            (size_specified[2], "fragment-len-stddev", 's'),
        ] {
            if specified {
                let message = match short {
                    'r' => "--read-len (-r) has no effect when --max-overlap (-M) is also\nspecified!".into(),
                    'f' => "--fragment-len (-f) has no effect when --max-overlap (-M) is\nalso specified!".into(),
                    _ => format!("--{name} (-{short}) has no effect when --max-overlap\n(-M) is also specified!"),
                };
                log.warning(message);
            }
        }
    } else {
        let [read, fragment, deviation] = sizes;
        let maximum = (2.0 * read as f64 - fragment as f64 + 2.5 * deviation as f64) as i32;
        let count = size_specified.into_iter().filter(|&flag| flag).count();
        if count == 1 || count == 2 {
            log.warning(format!(
                "You specified at least one, but not all, of --read-len (-r),\n--fragment-len (-f), and --fragment-len-stddev (-s).  FLASH is using\nread_len={read}, fragment_len={fragment}, and fragment_len_stddev={deviation} to compute\nmax_overlap={maximum}.  If this is not correct for your data you must either specify\nall these options or specify --max-overlap (-M)."
            ));
        }
        if maximum < 0 {
            return Err(input_error(format!(
                "Maximum overlap ({maximum}) cannot be less than the minimum overlap ({}).\nPlease make sure you have provided the read length and fragment length\ncorrectly.  Or, alternatively, specify the minimum and maximum overlap\nmanually with the --min-overlap and --max-overlap options.",
                options.combine.min_overlap
            )).into());
        }
        options.combine.max_overlap = maximum as usize;
    }
    options.input_files = opts.input_files;
    if !(1..=2).contains(&options.input_files.len())
        && options.combine.max_overlap >= options.combine.min_overlap
    {
        return Err(ArgError::Usage(String::new()));
    }
    validate(&options)?;
    Ok(Action::Run(Box::new(options)))
}

#[cfg(feature = "cli")]
pub fn run_cli(args: impl IntoIterator<Item = OsString>) -> ExitCode {
    let mut args = args.into_iter();
    let argv0 = args.next().unwrap_or_else(|| "flash".into());
    let args: Vec<_> = args.collect();
    let mut log = Logger::default();
    match parse_args(&args, &mut log) {
        Ok(Action::Help) => usage(&argv0),
        Ok(Action::Version) => version(),
        Ok(Action::Run(options)) => {
            if let Err(error) = run_with_logger(&options, &log) {
                log.fatal_error(error);
                return ExitCode::FAILURE;
            }
        }
        Err(ArgError::Usage(message)) => {
            if !message.is_empty() {
                eprintln!("{}: {message}", argv0.to_string_lossy());
            }
            usage_short(&argv0);
            return ExitCode::from(2);
        }
        Err(ArgError::Invalid(error)) => {
            log.fatal_error(error);
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}
