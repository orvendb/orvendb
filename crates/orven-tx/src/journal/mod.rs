mod encoding;
mod error;
mod record;

pub use error::JournalError;
pub use record::{
    JournalBody, JournalHeader, JournalRecord, MAX_ALLOCATION_RECORD_PAGES,
    MAX_JOURNAL_RECORD_BYTES,
};
