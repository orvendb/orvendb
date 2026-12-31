use crate::{BoundScript, ErrorCode, LanguageError, ParsedOperation, Projection, Span};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExplainAvailability {
    RequiresPhase09,
    RequiresPinnedCatalog,
}
pub struct ExplainDescription {
    pub selected_fields: Option<usize>,
    pub sort_keys: usize,
    pub limit: u64,
    pub offset: u64,
    pub has_filter: bool,
    pub historical_requested: bool,
    pub physical_plan: ExplainAvailability,
}
impl ExplainDescription {
    pub fn require_physical_plan(&self) -> Result<(), LanguageError> {
        Err(LanguageError::new(
            ErrorCode::ExecutionUnsupported,
            Span::at(0, 0),
        ))
    }
}
impl BoundScript<'_, '_> {
    pub fn explain(&self, statement: usize) -> Result<ExplainDescription, LanguageError> {
        let read = match statement
            .checked_sub(1)
            .and_then(|i| self.script.statements().get(i))
            .map(|s| s.parsed())
        {
            Some(ParsedOperation::DocumentExplain(read)) => read,
            _ => {
                return Err(LanguageError::new(
                    ErrorCode::InvalidArgument,
                    Span::at(0, 0),
                ));
            }
        };
        let pagination = self.pagination(statement)?;
        Ok(ExplainDescription {
            selected_fields: match &read.projection {
                Projection::All => None,
                Projection::Fields(fields) => Some(fields.len()),
            },
            sort_keys: read.ordering.len(),
            limit: pagination.limit,
            offset: pagination.offset,
            has_filter: read.filter.is_some(),
            historical_requested: read.snapshot.is_some(),
            physical_plan: ExplainAvailability::RequiresPinnedCatalog,
        })
    }
}
