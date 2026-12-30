mod error;
mod identity;

pub use error::DocumentError;
pub use identity::{RecordIdentity, generate_record_id, supplied_record_id};
