use crate::{ErrorCode, ExecutionError, LanguageError, Location, Span};
use orven_catalog::CatalogError as C;
use orven_core::{ErrorKind, cancellation::CancellationToken};
use orven_document::DocumentError as D;
use orven_tx::TransactionError as T;
use serde::Serialize;
#[derive(Serialize)]
pub struct ErrorEnvelope {
    pub code: &'static str,
    pub kind: &'static str,
    pub message: &'static str,
    pub statement: Option<usize>,
    pub span: Option<Span>,
    pub location: Option<Location>,
    pub retry: &'static str,
    pub automatic_retry: bool,
    pub durability: &'static str,
    pub transaction: Option<String>,
}
fn document_code(error: &D) -> &'static str {
    match error {
        D::Validation(_) => "orvenql.schema_validation",
        D::IncompatibleSchema => "orvenql.schema_incompatible",
        D::TypeMismatch => "orvenql.type",
        D::InvalidId => "orvenql.record_id",
        D::Missing => "orvenql.document_missing",
        D::Conflict => "orvenql.document_conflict",
        D::Encoding => "orvenql.document_corrupt",
        D::Version | D::Unsupported => "orvenql.document_unsupported",
        D::Limit | D::Allocation(_) => "orvenql.document_limit",
        D::InterchangeIo => "orvenql.document_io",
        D::Json { .. } => "orvenql.json",
        D::Source(_) => "orvenql.document_source",
    }
}
impl ExecutionError {
    pub fn commit_indeterminate(&self) -> bool {
        matches!(self,Self::Transaction(e) if matches!(e.as_ref(),T::CommitIndeterminate{..}|T::GroupCommitIndeterminate{..}))
    }
    pub fn envelope(&self, source: &str, cancel: &CancellationToken) -> ErrorEnvelope {
        let mut result = ErrorEnvelope {
            code: "orvenql.native",
            kind: self.kind().code(),
            message: "Native operation failed.",
            statement: None,
            span: None,
            location: None,
            retry: "Resolve the error before retrying.",
            automatic_retry: false,
            durability: if self.commit_indeterminate() {
                "indeterminate"
            } else {
                "no_commit_acknowledged"
            },
            transaction: None,
        };
        match self {
            Self::Language(error) => {
                let diagnostic = error.diagnostic(source, cancel);
                result.code = diagnostic.code;
                result.message = diagnostic.message;
                result.statement = diagnostic.statement;
                result.span = Some(diagnostic.span);
                result.location = diagnostic.location;
            }
            Self::Transaction(error) => {
                result.code = error.code();
                result.retry = error.retry_guidance();
                match error.as_ref() {
                    T::State(error) => result.message = error.message(),
                    T::Dependency(error) => result.message = error.message(),
                    T::Lifecycle(error) => result.message = error.message(),
                    T::Document(error) => result.code = document_code(error),
                    T::CommitIndeterminate { identity, .. } => {
                        result.transaction = Some(identity.id().as_str().into());
                        result.message = "Commit outcome is uncertain; reconcile the durable transaction before retrying.";
                    }
                    _ => {}
                }
            }
            Self::Document(error) => result.code = document_code(error),
            Self::Branch(error) => result.code = error.code(),
            Self::Catalog(error) => {
                result.code = match error.as_ref() {
                    C::Missing => "orvenql.catalog_missing",
                    C::Duplicate => "orvenql.catalog_duplicate",
                    C::StaleCursor => "orvenql.catalog_stale",
                    C::ReservedName => "orvenql.reserved_name",
                    C::Key => "orvenql.catalog_key",
                    C::Scope => "orvenql.catalog_scope",
                    C::Encoding => "orvenql.catalog_corrupt",
                    C::Version => "orvenql.catalog_version",
                    C::Limit | C::Allocation(_) => "orvenql.catalog_limit",
                    _ => "orvenql.catalog",
                };
            }
            Self::Core(_) => result.code = "orvenql.engine",
        }
        if !self.commit_indeterminate()
            && self.kind() == ErrorKind::Conflict
            && !matches!(self,Self::Transaction(e)if matches!(e.as_ref(),T::Lifecycle(_)))
        {
            result.retry = "Begin a new transaction and repeat reads and validation; resolve expected-revision or uniqueness conflicts first.";
        }
        result
    }
}
impl ErrorEnvelope {
    pub fn in_statement(
        mut self,
        number: usize,
        span: Span,
        source: &str,
        cancel: &CancellationToken,
    ) -> Self {
        self.statement = Some(number);
        if self.location.is_none() {
            let d = LanguageError::new(ErrorCode::UnexpectedToken, span).diagnostic(source, cancel);
            self.span = Some(span);
            self.location = d.location;
        }
        self
    }
}

impl crate::BoundScript<'_, '_> {
    pub fn failure_envelope(
        &self,
        failure: &crate::StatementFailure,
        source: &str,
        cancel: &CancellationToken,
    ) -> ErrorEnvelope {
        let error = failure.error.envelope(source, cancel);
        match failure
            .statement
            .checked_sub(1)
            .and_then(|i| self.script.statements().get(i))
        {
            Some(statement) => {
                error.in_statement(failure.statement, statement.span(), source, cancel)
            }
            None => error,
        }
    }
}
