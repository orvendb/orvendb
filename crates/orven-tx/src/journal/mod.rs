pub(crate) mod encoding;
mod error;
mod history;
mod record;
mod writer;

pub use error::JournalError;
pub use record::{
    JournalBody, JournalHeader, JournalRecord, MAX_ALLOCATION_RECORD_PAGES,
    MAX_JOURNAL_RECORD_BYTES,
};
pub use writer::{IgnoredJournalTail, Journal, JournalIo, JournalLimits, JournalPosition};
