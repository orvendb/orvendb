use orven_core::ErrorKind;
use orven_core::cancellation::CancellationToken;
use serde::Serialize;
use std::{error::Error, fmt};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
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
    InvalidLimits,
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
    InvalidArgument,
    InvalidSchemaType,
    UnsupportedIsolation,
    InvalidTransactionHandle,
    TransactionScope,
    ExecutionUnsupported,
    CursorMismatch,
    TypeMismatch,
    NumericOverflow,
    DivisionByZero,
    DecimalInexact,
    BindingMissing,
    BindingExtra,
    BindingType,
    ContextMissing,
    ReadOnlySnapshot,
    SnapshotMismatch,
    PreconditionFailed,
    Limit,
    Cancelled,
    QueryTimeout,
    Allocation,
}
impl ErrorCode {
    pub const fn code(self) -> &'static str {
        match self {
            Self::InvalidLimits => "orvenql.limits_invalid",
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
            Self::InvalidArgument => "orvenql.argument",
            Self::InvalidSchemaType => "orvenql.schema_type",
            Self::UnsupportedIsolation => "orvenql.isolation_unsupported",
            Self::InvalidTransactionHandle => "orvenql.transaction_handle",
            Self::TransactionScope => "orvenql.transaction_scope",
            Self::ExecutionUnsupported => "orvenql.execution_unsupported",
            Self::CursorMismatch => "orvenql.cursor_mismatch",
            Self::TypeMismatch => "orvenql.type_mismatch",
            Self::NumericOverflow => "orvenql.numeric_overflow",
            Self::DivisionByZero => "orvenql.division_by_zero",
            Self::DecimalInexact => "orvenql.decimal_inexact",
            Self::BindingMissing => "orvenql.binding_missing",
            Self::BindingExtra => "orvenql.binding_extra",
            Self::BindingType => "orvenql.binding_type",
            Self::ContextMissing => "orvenql.context_missing",
            Self::ReadOnlySnapshot => "orvenql.snapshot_read_only",
            Self::SnapshotMismatch => "orvenql.snapshot_mismatch",
            Self::PreconditionFailed => "orvenql.precondition_failed",
            Self::Limit => "orvenql.resource_limit",
            Self::Cancelled => "orvenql.cancelled",
            Self::QueryTimeout => "orvenql.query_timeout",
            Self::Allocation => "orvenql.allocation",
        }
    }
}
pub struct LanguageError {
    pub(crate) code: ErrorCode,
    pub(crate) span: Span,
    statement: Option<usize>,
}
impl LanguageError {
    pub(crate) const fn new(code: ErrorCode, span: Span) -> Self {
        Self {
            code,
            span,
            statement: None,
        }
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
    pub const fn statement(&self) -> Option<usize> {
        self.statement
    }
    pub(crate) fn in_statement(mut self, statement: usize) -> Self {
        self.statement = Some(statement);
        self
    }
    pub fn diagnostic(&self, source: &str, cancel: &CancellationToken) -> Diagnostic {
        let valid = !matches!(self.code, ErrorCode::Allocation | ErrorCode::InvalidLimits)
            && source.len() <= crate::MAXIMUM_SOURCE_BYTES
            && source.get(self.span.start..self.span.end).is_some();
        let location = if valid {
            position_at(source, self.span.start, cancel)
                .zip(position_at(source, self.span.end, cancel))
                .map(|(start, end)| Location { start, end })
        } else {
            None
        };
        let statement = self.statement.or_else(|| {
            if valid {
                statement_at(source, self.span.start, cancel)
            } else {
                None
            }
        });
        Diagnostic {
            code: self.code(),
            kind: self.kind().code(),
            message: self.code.message(),
            span: self.span,
            statement,
            location,
        }
    }
    pub const fn kind(&self) -> ErrorKind {
        match self.code {
            ErrorCode::Cancelled | ErrorCode::QueryTimeout => ErrorKind::Cancelled,
            ErrorCode::Limit | ErrorCode::Allocation => ErrorKind::ResourceExhausted,
            ErrorCode::UnsupportedFunction | ErrorCode::ExecutionUnsupported => {
                ErrorKind::Unsupported
            }
            ErrorCode::PreconditionFailed => ErrorKind::Conflict,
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

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct Position {
    pub line: usize,
    pub column: usize,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct Location {
    pub start: Position,
    pub end: Position,
}
#[derive(Debug, Serialize)]
pub struct Diagnostic {
    pub code: &'static str,
    pub kind: &'static str,
    pub message: &'static str,
    pub span: Span,
    pub statement: Option<usize>,
    pub location: Option<Location>,
}
impl ErrorCode {
    pub const fn message(self) -> &'static str {
        match self {
            Self::InvalidLimits => "Invalid language limit configuration.",
            Self::UnexpectedToken => "Unexpected token or incomplete syntax.",
            Self::InvalidIdentifier => "Invalid or unsupported identifier.",
            Self::InvalidResource => "Invalid resource path.",
            Self::UnterminatedIdentifier => "Quoted identifier is not terminated.",
            Self::InvalidNumber => "Invalid or out-of-range numeric literal.",
            Self::InvalidDuration => {
                "Duration must be a positive bounded integer with ms, s, or m units."
            }
            Self::InvalidString => "Invalid quoted string or Unicode escape.",
            Self::UnterminatedString => "String is not terminated.",
            Self::UnterminatedComment => "Block comment is not terminated.",
            Self::DuplicateKey => "Object contains duplicate decoded keys.",
            Self::InvalidParameter => {
                "Expected a named parameter beginning with a letter or underscore."
            }
            Self::UnsupportedFunction => "Function is not in the supported pure-function set.",
            Self::UnknownOperation => "Operation is not defined by this grammar version.",
            Self::InvalidTarget => "Resource path does not match the operation's target level.",
            Self::InvalidClause => "Invalid alias or transaction clause.",
            Self::InvalidArgument => "Missing, unknown, or invalid operation argument.",
            Self::InvalidSchemaType => {
                "Invalid schema type; choose an explicit native type such as integer, unsigned, float, or decimal."
            }
            Self::Limit => "Language resource limit exceeded.",
            Self::PreconditionFailed => {
                "The expected revision, version, or matched-count condition failed."
            }
            Self::ReadOnlySnapshot => "Historical selections cannot be mutated.",
            Self::SnapshotMismatch => {
                "Snapshot is missing or belongs to another store, database, or branch."
            }
            Self::ContextMissing => "An explicit namespace or default database is required.",
            Self::BindingExtra => "A supplied named parameter is not used by this script.",
            Self::BindingType => {
                "A parameter or expression is incompatible with its required type or bound."
            }
            Self::BindingMissing => "A required named parameter is missing.",
            Self::NumericOverflow => "Arithmetic result is out of range.",
            Self::DivisionByZero => "Division or remainder by zero.",
            Self::DecimalInexact => "Exact decimal result cannot be represented without rounding.",
            Self::TypeMismatch => "Incompatible value types; implicit coercion is not supported.",
            Self::CursorMismatch => {
                "Invalid cursor or mismatched snapshot, query, parameters, or catalog context."
            }
            Self::ExecutionUnsupported => {
                "The requested operation requires an unavailable execution capability."
            }
            Self::UnsupportedIsolation => "Unsupported isolation mode; use snapshot or validated.",
            Self::InvalidTransactionHandle => {
                "Unknown, duplicate, completed, or unfinished transaction handle."
            }
            Self::TransactionScope => {
                "Transaction targets must use the same namespace, database, and branch."
            }
            Self::Cancelled => "Language processing was cancelled.",
            Self::QueryTimeout => "Query deadline exceeded.",
            Self::Allocation => "Language processing could not reserve memory.",
        }
    }
}
fn position_at(source: &str, byte: usize, cancel: &CancellationToken) -> Option<Position> {
    if cancel.is_cancelled() {
        return None;
    }
    let prefix = source.get(..byte)?;
    let mut position = Position { line: 1, column: 1 };
    let mut previous_cr = false;
    for (offset, c) in prefix.chars().enumerate() {
        if offset % 256 == 0 && cancel.is_cancelled() {
            return None;
        }
        match c {
            '\r' => {
                position.line += 1;
                position.column = 1;
            }
            '\n' => {
                if !previous_cr {
                    position.line += 1;
                }
                position.column = 1;
            }
            _ => position.column += 1,
        }
        previous_cr = c == '\r';
    }
    Some(position)
}
fn statement_at(source: &str, byte: usize, cancel: &CancellationToken) -> Option<usize> {
    let mut scanner = crate::lexer::Scanner::new(source, cancel).ok()?;
    let mut depth = 0usize;
    let mut statement = 0usize;
    loop {
        if cancel.is_cancelled() {
            return None;
        }
        let token = match scanner.next() {
            Ok(token) => token,
            Err(_) => {
                if depth == 0
                    && source
                        .get(scanner.token_start..)
                        .is_some_and(|s| s.starts_with('@'))
                {
                    statement += 1;
                }
                break;
            }
        };
        if token.kind() == crate::TokenKind::Resource && depth == 0 {
            statement += 1;
        }
        if token.span().start() >= byte || token.kind() == crate::TokenKind::End {
            break;
        }
        match token.kind() {
            crate::TokenKind::Symbol(
                crate::Symbol::LeftBrace | crate::Symbol::LeftBracket | crate::Symbol::LeftParen,
            ) => depth += 1,
            crate::TokenKind::Symbol(
                crate::Symbol::RightBrace | crate::Symbol::RightBracket | crate::Symbol::RightParen,
            ) => depth = depth.saturating_sub(1),
            _ => (),
        }
    }
    (statement > 0).then_some(statement)
}
