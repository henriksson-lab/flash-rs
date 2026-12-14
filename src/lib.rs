pub mod combine_reads;
pub mod combine_reads_h;
#[path = "flash.rs"]
pub mod driver;
pub mod iostream;
pub mod iostream_h;
pub mod read;
pub mod read_io;
pub mod read_io_h;
pub mod read_queue;
pub mod read_queue_h;
pub mod read_util;
pub mod util;
pub mod util_h;

pub use combine_reads::{combine_reads, stitch_pair, stitch_pair_into};
pub use combine_reads_h::{CombineParams, CombineStatus};
#[cfg(feature = "cli")]
pub use driver::run_cli;
pub use driver::{run, FlashStats, Options};
pub use read::Read;
