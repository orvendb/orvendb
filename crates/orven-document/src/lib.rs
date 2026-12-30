mod binary;
mod body;
pub use body::DocumentBody;
mod datetime;
mod error;
pub use binary::{BINARY_JSON_REPRESENTATION, binary_hex, decode_binary_hex};
pub use datetime::{
    TIMESTAMP_TEXT_FORMAT, format_utc_timestamp, parse_utc_timestamp, timestamp_order_key,
};
mod compatibility;
mod computed;
pub use compatibility::{CompatibilityIssue, CompatibilityIssueKind, SchemaCompatibility};
mod reference;
pub use reference::ReferenceTarget;
mod identity;
mod json;
pub use json::parse_plain_json_body;
mod json_output;
pub use json_output::write_json_document;
mod jsonl;
pub use jsonl::{
    JsonlBatch, JsonlBatchReport, JsonlErrorPolicy, JsonlLimits, JsonlLineError, JsonlStream,
};
mod limits;
mod raw_json;
pub use json::{
    ImportedDocument, JsonLimits, TYPED_JSON_FORMAT, parse_json_document, parse_json_documents,
};
mod patch;
mod predicate;
pub use computed::{ExpressionOp, PureExpression};
pub use predicate::{DocumentPredicate, PredicateOp};
mod record;
pub use patch::{FieldPath, PatchOperation, PathSegment, patch_body};
mod schema;
pub use record::{RECORD_MAGIC, StoredDocument};
pub use schema::{FieldRule, SchemaDefinition, SchemaIdentity, ValueType, schema_limits};
pub use schema::{SchemaViolation, SchemaViolationKind};
mod value_codec;
pub use limits::{ValueFootprint, ValueLimits};
pub use value_codec::{OBJECT_KEY_ORDER, check_field_name};
pub use value_codec::{decode_value, encode_value, inspect_encoded_value, measure_value};

pub use error::DocumentError;
pub use identity::{RecordIdentity, generate_record_id, supplied_record_id};
