use orven_core::ErrorKind;
use std::{error::Error, fmt};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Span {
    start: usize,
    end: usize,
}
impl Span {
    pub fn new(start: usize, end: usize) -> Option<Self> {
        (start <= end).then_some(Self { start, end })
    }
    pub const fn start(self) -> usize {
        self.start
    }
    pub const fn end(self) -> usize {
        self.end
    }
    pub(crate) const fn at(start: usize, end: usize) -> Self {
        Self { start, end }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ErrorCode {
    UnexpectedToken,
    InvalidIdentifier,
    InvalidResource,
    UnterminatedIdentifier,
    InvalidNumber,
    InvalidDuration,
    InvalidString,
    UnterminatedString,
    UnterminatedComment,
    DuplicateKey,
    InvalidParameter,
    UnsupportedFunction,
    UnknownOperation,
    InvalidTarget,
    InvalidClause,
    Limit,
    Cancelled,
    Allocation,
}
impl ErrorCode {
    pub const fn code(self) -> &'static str {
        match self {
            Self::UnexpectedToken => "orvenql.syntax",
            Self::InvalidIdentifier => "orvenql.identifier",
            Self::InvalidResource => "orvenql.resource",
            Self::UnterminatedIdentifier => "orvenql.identifier_unterminated",
            Self::InvalidNumber => "orvenql.number",
            Self::InvalidDuration => "orvenql.duration",
            Self::InvalidString => "orvenql.string",
            Self::UnterminatedString => "orvenql.string_unterminated",
            Self::UnterminatedComment => "orvenql.comment_unterminated",
            Self::DuplicateKey => "orvenql.duplicate_key",
            Self::InvalidParameter => "orvenql.parameter",
            Self::UnsupportedFunction => "orvenql.function_unsupported",
            Self::UnknownOperation => "orvenql.operation_unknown",
            Self::InvalidTarget => "orvenql.target",
            Self::InvalidClause => "orvenql.clause",
            Self::Limit => "orvenql.resource_limit",
            Self::Cancelled => "orvenql.cancelled",
            Self::Allocation => "orvenql.allocation",
        }
    }
}
pub struct LanguageError {
    pub(crate) code: ErrorCode,
    pub(crate) span: Span,
}
impl LanguageError {
    pub(crate) const fn new(code: ErrorCode, span: Span) -> Self {
        Self { code, span }
    }
    pub const fn category(&self) -> ErrorCode {
        self.code
    }
    pub const fn code(&self) -> &'static str {
        self.code.code()
    }
    pub const fn span(&self) -> Span {
        self.span
    }
    pub const fn kind(&self) -> ErrorKind {
        match self.code {
            ErrorCode::Cancelled => ErrorKind::Cancelled,
            ErrorCode::Limit | ErrorCode::Allocation => ErrorKind::ResourceExhausted,
            ErrorCode::UnsupportedFunction => ErrorKind::Unsupported,
            _ => ErrorKind::InvalidInput,
        }
    }
}
impl fmt::Debug for LanguageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LanguageError")
            .field("code", &self.code())
            .field("span", &self.span)
            .finish()
    }
}
impl fmt::Display for LanguageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} at bytes {}..{}",
            self.code(),
            self.span.start,
            self.span.end
        )
    }
}
impl Error for LanguageError {}
impl From<std::collections::TryReserveError> for LanguageError {
    fn from(_: std::collections::TryReserveError) -> Self {
        Self::new(ErrorCode::Allocation, Span::at(0, 0))
    }
}
