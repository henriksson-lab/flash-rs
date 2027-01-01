//! Port of read_queue.c. Bounded channels replace the condition-variable
//! queues. Sender ownership replaces explicit end-of-queue notifications.

use std::{io, sync::Mutex, thread};

use crossbeam_channel::{bounded, Receiver, Sender};

use crate::combine_reads_h::CombineParams;
use crate::driver::{combiner_thread_proc, FlashStats};
use crate::iostream::{InputStream, OutputStream};
use crate::read::Read;
use crate::read_io::{load_read, load_record, write_read, write_read_pair, ReadKind};
use crate::read_io_h::ReadFormatParams;
use crate::read_queue_h::{
    OutputSet, ReadSet, BASE_READS_PER_READ_SET, PERTHREAD_READS_PER_READ_SET,
    QUEUE_SIZE_PER_THREAD,
};
use crate::util::{invalid_data, Logger};

fn new_read() -> Read {
    Read::default()
}

fn new_read_set(num_reads: usize) -> ReadSet {
    ReadSet {
        reads: std::iter::repeat_with(new_read).take(num_reads).collect(),
        filled: 0,
    }
}

fn new_read_queue<T>(capacity: usize) -> (Sender<T>, Receiver<T>) {
    bounded(capacity)
}

fn read_queue_get<T>(queue: &Receiver<T>) -> Option<T> {
    queue.recv().ok()
}

fn read_queue_put<T>(queue: &Sender<T>, set: T) -> io::Result<()> {
    queue
        .send(set)
        .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "read queue disconnected"))
}

pub(crate) struct AvailableReadSets {
    num_reads: usize,
    put: Sender<ReadSet>,
    get: Receiver<ReadSet>,
}

impl AvailableReadSets {
    pub(crate) fn get_avail_read_set(&self) -> ReadSet {
        let mut set = self
            .get
            .try_recv()
            .unwrap_or_else(|_| new_read_set(self.num_reads));
        set.reads.resize_with(self.num_reads, new_read);
        set.filled = 0;
        set
    }

    fn put_avail_read_set(&self, set: ReadSet) {
        let _ = self.put.try_send(set);
    }

    pub(crate) fn put_avail_read_pairs(&self, first: ReadSet, second: ReadSet) {
        self.put_avail_read_set(first);
        self.put_avail_read_set(second);
    }
}

enum InputQueues {
    Separate(Receiver<ReadSet>, Receiver<ReadSet>),
    Paired(Receiver<(ReadSet, ReadSet)>),
}

enum UncombinedQueues {
    Discard,
    Together(Sender<OutputSet>),
    Separate(Mutex<(Sender<OutputSet>, Sender<OutputSet>)>),
}

pub(crate) struct ReadIoHandle {
    input: Mutex<InputQueues>,
    combined: Sender<OutputSet>,
    uncombined: UncombinedQueues,
    pub(crate) available: AvailableReadSets,
}

impl ReadIoHandle {
    pub(crate) fn new_empty_read_set(&self) -> ReadSet {
        ReadSet {
            reads: Vec::with_capacity(self.available.num_reads),
            filled: 0,
        }
    }

    pub(crate) fn reads_per_set(&self) -> usize {
        self.available.num_reads
    }

    pub(crate) fn get_unprocessed_read_pairs(&self) -> io::Result<Option<(ReadSet, ReadSet)>> {
        let queue = self
            .input
            .lock()
            .map_err(|_| io::Error::other("FLASH input queue poisoned"))?;
        match &*queue {
            InputQueues::Paired(pairs) => Ok(read_queue_get(pairs)),
            InputQueues::Separate(first, second) => {
                match (read_queue_get(first), read_queue_get(second)) {
                    (Some(a), Some(b)) if a.filled == b.filled => Ok(Some((a, b))),
                    (None, None) => Ok(None),
                    _ => Err(invalid_data(
                        "Input files do not contain the same number of reads",
                    )),
                }
            }
        }
    }

    pub(crate) fn put_combined_reads(&self, set: ReadSet) -> io::Result<()> {
        read_queue_put(&self.combined, OutputSet::Reads(set))
    }

    pub(crate) fn put_uncombined_read_pairs(
        &self,
        first: ReadSet,
        second: ReadSet,
    ) -> io::Result<()> {
        match &self.uncombined {
            UncombinedQueues::Discard => {
                self.available.put_avail_read_pairs(first, second);
                Ok(())
            }
            UncombinedQueues::Together(queue) => {
                read_queue_put(queue, OutputSet::Pairs(first, second))
            }
            UncombinedQueues::Separate(queues) => {
                // Both writers receive sets in the same order, even when
                // multiple combiners publish concurrently.
                let (queue_1, queue_2) = &*queues
                    .lock()
                    .map_err(|_| io::Error::other("FLASH output queue poisoned"))?;
                read_queue_put(queue_1, OutputSet::Reads(first))?;
                read_queue_put(queue_2, OutputSet::Reads(second))
            }
        }
    }
}

fn processed(pair_no: u64, log: Option<&Logger>) {
    if let Some(log) = log {
        log.info(format_args!("Processed {pair_no} read pairs"));
    }
}

fn reader1_proc(
    mut input: InputStream,
    params: ReadFormatParams,
    output: Sender<ReadSet>,
    available: &AvailableReadSets,
    log: Option<&Logger>,
) -> io::Result<()> {
    let mut line = 1;
    let mut pair_no = 0_u64;
    let mut set = available.get_avail_read_set();
    while load_read(&mut input, params, &mut set.reads[set.filled], &mut line)? {
        pair_no += 1;
        if pair_no.is_multiple_of(25000) {
            processed(pair_no, log);
        }
        set.filled += 1;
        if set.filled == set.reads.len() {
            read_queue_put(&output, set)?;
            set = available.get_avail_read_set();
        }
    }
    if !pair_no.is_multiple_of(25000) {
        processed(pair_no, log);
    }
    if set.filled > 0 {
        read_queue_put(&output, set)?;
    }
    Ok(())
}

fn reader2_proc(
    mut input: InputStream,
    params: ReadFormatParams,
    output: Sender<(ReadSet, ReadSet)>,
    unpaired: Option<Sender<OutputSet>>,
    available: &AvailableReadSets,
    log: Option<&Logger>,
) -> io::Result<()> {
    let mut line = 1;
    let mut pair_no = 0_u64;
    let mut first = available.get_avail_read_set();
    let mut second = available.get_avail_read_set();
    let mut singles = unpaired.as_ref().map(|_| available.get_avail_read_set());
    while let Some(kind) = load_record(
        &mut input,
        params,
        &mut first.reads[first.filled],
        &mut second.reads[second.filled],
        &mut line,
    )? {
        if kind == ReadKind::Pair {
            first.filled += 1;
            second.filled += 1;
            if first.filled == first.reads.len() {
                read_queue_put(&output, (first, second))?;
                first = available.get_avail_read_set();
                second = available.get_avail_read_set();
            }
            pair_no += 1;
            if pair_no.is_multiple_of(25000) {
                processed(pair_no, log);
            }
        } else if let (Some(singles), Some(unpaired)) = (&mut singles, &unpaired) {
            std::mem::swap(
                &mut first.reads[first.filled],
                &mut singles.reads[singles.filled],
            );
            singles.filled += 1;
            if singles.filled == singles.reads.len() {
                let set = std::mem::replace(singles, available.get_avail_read_set());
                read_queue_put(unpaired, OutputSet::Reads(set))?;
            }
        }
    }
    if !pair_no.is_multiple_of(25000) {
        processed(pair_no, log);
    }
    if first.filled > 0 {
        read_queue_put(&output, (first, second))?;
    }
    if let (Some(singles), Some(unpaired)) = (singles, unpaired) {
        if singles.filled > 0 {
            read_queue_put(&unpaired, OutputSet::Reads(singles))?;
        }
    }
    Ok(())
}

fn writer_proc(
    mut output: OutputStream,
    params: ReadFormatParams,
    queue: Receiver<OutputSet>,
    available: &AvailableReadSets,
) -> io::Result<()> {
    let result = (|| {
        while let Some(set) = read_queue_get(&queue) {
            match set {
                OutputSet::Reads(mut reads) => {
                    for read in &mut reads.reads[..reads.filled] {
                        write_read(&mut output, params, read)?;
                    }
                    available.put_avail_read_set(reads);
                }
                OutputSet::Pairs(mut first, mut second) => {
                    for (a, b) in first.reads[..first.filled]
                        .iter_mut()
                        .zip(&mut second.reads[..second.filled])
                    {
                        write_read_pair(&mut output, params, a, b)?;
                    }
                    available.put_avail_read_pairs(first, second);
                }
            }
        }
        Ok(())
    })();
    // Drop the receiving end before waiting for a compressor on error.
    drop(queue);
    result.and(output.free_output_stream())
}

pub(crate) struct Streams {
    pub first: InputStream,
    pub second: Option<InputStream>,
    pub combined: OutputStream,
    pub uncombined_1: Option<OutputStream>,
    pub uncombined_2: Option<OutputStream>,
}

pub(crate) fn start_readers_and_writers(
    streams: Streams,
    input_params: ReadFormatParams,
    output_params: ReadFormatParams,
    alg_params: &CombineParams,
    threads: usize,
    verbose: bool,
    log: &Logger,
) -> io::Result<FlashStats> {
    let progress = verbose.then_some(log);
    if verbose {
        log.info("Starting reader and writer threads");
    }
    let num_reads = BASE_READS_PER_READ_SET + threads * PERTHREAD_READS_PER_READ_SET;
    let queue_size = threads * QUEUE_SIZE_PER_THREAD;
    let (put, get) = new_read_queue(queue_size * 3);
    let pool = AvailableReadSets {
        num_reads,
        put,
        get,
    };

    // A partially started pipeline must not consume stdin or wait for a
    // producer that never started. Readers wait until all spawns succeeded.
    let started = Mutex::new(false);
    thread::scope(|scope| {
        let ready = started.lock().expect("new startup mutex");
        let (combined, combined_rx) = new_read_queue(queue_size);
        let spawn_writer = |stream, queue| {
            thread::Builder::new()
                .spawn_scoped(scope, || writer_proc(stream, output_params, queue, &pool))
        };
        let mut writers = vec![spawn_writer(streams.combined, combined_rx)?];
        let uncombined = if let Some(first) = streams.uncombined_1 {
            let (send_1, recv_1) = new_read_queue(queue_size);
            writers.push(spawn_writer(first, recv_1)?);
            if let Some(second) = streams.uncombined_2 {
                let (send_2, recv_2) = new_read_queue(queue_size);
                writers.push(spawn_writer(second, recv_2)?);
                UncombinedQueues::Separate(Mutex::new((send_1, send_2)))
            } else {
                UncombinedQueues::Together(send_1)
            }
        } else if output_params.read_format_supports_mixed_reads() {
            UncombinedQueues::Together(combined.clone())
        } else {
            UncombinedQueues::Discard
        };

        let mut readers = Vec::new();
        let input = if let Some(second) = streams.second {
            let (send_1, recv_1) = new_read_queue(queue_size);
            let (send_2, recv_2) = new_read_queue(queue_size);
            readers.push(thread::Builder::new().spawn_scoped(scope, || {
                if !started.lock().is_ok_and(|ready| *ready) {
                    return Ok(());
                }
                reader1_proc(streams.first, input_params, send_1, &pool, progress)
            })?);
            readers.push(thread::Builder::new().spawn_scoped(scope, || {
                if !started.lock().is_ok_and(|ready| *ready) {
                    return Ok(());
                }
                reader1_proc(second, input_params, send_2, &pool, None)
            })?);
            InputQueues::Separate(recv_1, recv_2)
        } else {
            let (send, receive) = new_read_queue(queue_size);
            let unpaired = if input_params.read_format_supports_mixed_reads() {
                if output_params.read_format_supports_mixed_reads() {
                    Some(combined.clone())
                } else {
                    log.warning("Any unpaired reads in the input file will be ignored!\n\tUse tab-delimited output to preserve them.");
                    None
                }
            } else {
                None
            };
            readers.push(thread::Builder::new().spawn_scoped(scope, || {
                if !started.lock().is_ok_and(|ready| *ready) {
                    return Ok(());
                }
                reader2_proc(streams.first, input_params, send, unpaired, &pool, progress)
            })?);
            InputQueues::Paired(receive)
        };
        let handle = ReadIoHandle {
            input: Mutex::new(input),
            combined,
            uncombined,
            available: AvailableReadSets {
                num_reads,
                put: pool.put.clone(),
                get: pool.get.clone(),
            },
        };
        if verbose {
            log.info(format_args!("Starting {threads} combiner threads"));
        }
        let mut stats = FlashStats::default();
        let combined_result = thread::scope(|scope| {
            // Own the guard inside this scope so a spawn error releases
            // readers before the scope joins already-running combiners.
            let mut ready = ready;
            let combiners = (1..threads)
                .map(|_| {
                    thread::Builder::new()
                        .spawn_scoped(scope, || combiner_thread_proc(&handle, alg_params))
                })
                .collect::<io::Result<Vec<_>>>()?;
            *ready = true;
            drop(ready);
            let local = combiner_thread_proc(&handle, alg_params);
            let mut result = local.map(|s| stats.flash_stats_combine(&s));
            for worker in combiners {
                let value = join_thread(worker);
                result = result.and(value.map(|s| stats.flash_stats_combine(&s)));
            }
            result
        });
        // Closing the queues also wakes blocked producers after any worker fails.
        drop(handle);
        stop_readers_and_writers(readers, writers, combined_result)?;
        Ok(stats)
    })
}

fn join_thread<T>(worker: thread::ScopedJoinHandle<'_, io::Result<T>>) -> io::Result<T> {
    worker
        .join()
        .map_err(|_| io::Error::other("FLASH worker panicked"))?
}

fn stop_readers_and_writers(
    readers: Vec<thread::ScopedJoinHandle<'_, io::Result<()>>>,
    writers: Vec<thread::ScopedJoinHandle<'_, io::Result<()>>>,
    combiners: io::Result<()>,
) -> io::Result<()> {
    let mut errors = Vec::new();
    for worker in readers.into_iter().chain(writers) {
        if let Err(error) = join_thread(worker) {
            errors.push(error);
        }
    }
    if let Err(error) = combiners {
        errors.push(error);
    }
    if let Some(index) = errors
        .iter()
        .position(|error| error.kind() != io::ErrorKind::BrokenPipe)
    {
        Err(errors.swap_remove(index))
    } else if let Some(error) = errors.pop() {
        Err(error)
    } else {
        Ok(())
    }
}
