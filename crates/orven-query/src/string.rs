use crate::{ErrorCode, LanguageError, Span};

pub fn decode_string(raw: &str) -> Result<String, LanguageError> {
    let span = Span::at(0, raw.len());
    if raw.len() > crate::MAXIMUM_SOURCE_BYTES {
        return Err(LanguageError::new(ErrorCode::Limit, span));
    }
    serde_json::from_str(raw).map_err(|_| LanguageError::new(ErrorCode::InvalidString, span))
}
