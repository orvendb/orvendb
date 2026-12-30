mod error;
mod identity;
mod limits;
mod value_codec;
pub use limits::{ValueFootprint, ValueLimits};
pub use value_codec::{OBJECT_KEY_ORDER, check_field_name};
pub use value_codec::{decode_value, encode_value, inspect_encoded_value, measure_value};

pub use error::DocumentError;
pub use identity::{RecordIdentity, generate_record_id, supplied_record_id};
