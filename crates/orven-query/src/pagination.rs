use crate::{ErrorCode, ExprArena, ExprId, LanguageError, Span};

pub const DEFAULT_QUERY_LIMIT: u64 = 100;
pub const MAXIMUM_QUERY_LIMIT: u64 = 1000;
pub const MAXIMUM_QUERY_OFFSET: u64 = 10000;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum QueryCount {
    Literal(u64),
    Binding(ExprId),
}
pub struct Pagination {
    pub limit: QueryCount,
    pub offset: QueryCount,
    pub offset_supplied: bool,
    span: Span,
}
impl Pagination {
    pub fn check_offset_execution(&self, supported: bool) -> Result<(), LanguageError> {
        if !supported && self.offset != QueryCount::Literal(0) {
            return Err(LanguageError::new(
                ErrorCode::ExecutionUnsupported,
                self.span,
            ));
        }
        Ok(())
    }
}
impl ExprArena {
    fn query_count(
        &self,
        id: ExprId,
        positive: bool,
        maximum: u64,
    ) -> Result<QueryCount, LanguageError> {
        match self.natural(id, positive)? {
            None => Ok(QueryCount::Binding(id)),
            Some(value) if value <= maximum => Ok(QueryCount::Literal(value)),
            _ => Err(self.invalid(id)),
        }
    }
    pub(crate) fn pagination(&self, root: ExprId) -> Result<Pagination, LanguageError> {
        let offset = self.argument(root, "offset")?;
        Ok(Pagination {
            limit: self
                .argument(root, "limit")?
                .map(|id| self.query_count(id, true, MAXIMUM_QUERY_LIMIT))
                .transpose()?
                .unwrap_or(QueryCount::Literal(DEFAULT_QUERY_LIMIT)),
            offset: offset
                .map(|id| self.query_count(id, false, MAXIMUM_QUERY_OFFSET))
                .transpose()?
                .unwrap_or(QueryCount::Literal(0)),
            offset_supplied: offset.is_some(),
            span: self.syntax(root)?.span(),
        })
    }
}
