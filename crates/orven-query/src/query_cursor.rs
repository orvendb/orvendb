use crate::{ErrorCode, LanguageError, Span};
use orven_core::{
    CollectionId, Revision,
    cancellation::CancellationToken,
    identifier::StoreId,
    scope::{BranchScope, SnapshotReference},
};
use std::sync::Arc;

#[derive(Eq, PartialEq)]
pub struct CursorScope {
    pub store: StoreId,
    pub branch: BranchScope,
    pub collection: CollectionId,
    pub snapshot: SnapshotReference,
    pub schema_revision: Option<Revision>,
}
#[derive(Eq, PartialEq)]
pub struct CursorContext {
    scope: CursorScope,
    query: Vec<u8>,
    parameters: Vec<u8>,
    index_generations: Vec<Revision>,
    grammar: u32,
}
impl CursorContext {
    pub fn new(
        scope: CursorScope,
        canonical_query: &[u8],
        canonical_parameters: &[u8],
        index_generations: &[Revision],
        cancel: &CancellationToken,
    ) -> Result<Self, LanguageError> {
        crate::lexer::check_cancel(cancel, 0)?;
        if scope.snapshot.database != scope.branch.database
            || canonical_query.is_empty()
            || canonical_query.len() > 1_048_576
            || canonical_parameters.len() > 1_048_576
            || index_generations.len() > 32
        {
            return Err(invalid());
        }
        let mut generations = Vec::new();
        generations.try_reserve_exact(index_generations.len())?;
        generations.extend_from_slice(index_generations);
        Ok(Self {
            scope,
            query: copy(canonical_query)?,
            parameters: copy(canonical_parameters)?,
            index_generations: generations,
            grammar: crate::GRAMMAR_VERSION,
        })
    }
    pub fn scope(&self) -> &CursorScope {
        &self.scope
    }
}
pub struct QueryCursor {
    context: Option<Arc<CursorContext>>,
    pub(crate) pinned: Option<Arc<crate::read_cursor::PinnedReadContext>>,
    pub(crate) continuation: Vec<u8>,
}
impl QueryCursor {
    pub(crate) fn memory_bytes(&self) -> usize {
        size_of::<Self>()
            + self.continuation.capacity()
            + self.context.as_ref().map_or(0, |c| {
                size_of::<CursorContext>()
                    + c.query.capacity()
                    + c.parameters.capacity()
                    + c.index_generations.capacity() * size_of::<Revision>()
            })
            + self.pinned.as_ref().map_or(0, |c| c.memory_bytes())
            + 2048
    }

    pub fn new(
        context: Arc<CursorContext>,
        continuation: &[u8],
        cancel: &CancellationToken,
    ) -> Result<Self, LanguageError> {
        crate::lexer::check_cancel(cancel, 0)?;
        if continuation.is_empty() || continuation.len() > 65536 {
            return Err(invalid());
        }
        Ok(Self {
            context: Some(context),
            pinned: None,
            continuation: copy(continuation)?,
        })
    }
    pub(crate) fn new_pinned(
        context: Arc<crate::read_cursor::PinnedReadContext>,
        rank: u64,
    ) -> Self {
        Self {
            context: None,
            pinned: Some(context),
            continuation: rank.to_be_bytes().to_vec(),
        }
    }
    pub fn continuation<'a>(
        &'a self,
        current: &CursorContext,
        cancel: &CancellationToken,
    ) -> Result<&'a [u8], LanguageError> {
        crate::lexer::check_cancel(cancel, 0)?;
        if self.context.as_deref() != Some(current) {
            return Err(invalid());
        }
        Ok(&self.continuation)
    }
}
fn invalid() -> LanguageError {
    LanguageError::new(ErrorCode::CursorMismatch, Span::at(0, 0))
}
fn copy(bytes: &[u8]) -> Result<Vec<u8>, LanguageError> {
    let mut result = Vec::new();
    result.try_reserve_exact(bytes.len())?;
    result.extend_from_slice(bytes);
    Ok(result)
}
