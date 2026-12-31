use crate::{ExecutionError, PinnedCatalog, QueryBaseline};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use sha2::{Digest, Sha256};
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SchemaCompatibility {
    pub compatible: bool,
    pub reason: &'static str,
}
pub(crate) fn schema_fingerprint<R: PageReader + ?Sized>(
    catalog: &PinnedCatalog<'_, '_, R>,
) -> Result<Option<[u8; 32]>, ExecutionError> {
    catalog
        .schema()
        .map(|s| {
            s.encode()
                .map(|bytes| Sha256::digest(bytes).into())
                .map_err(ExecutionError::from)
        })
        .transpose()
}
impl QueryBaseline {
    pub fn schema_compatibility<R: PageReader + ?Sized>(
        &self,
        catalog: &PinnedCatalog<'_, '_, R>,
        cancel: &CancellationToken,
    ) -> Result<SchemaCompatibility, ExecutionError> {
        crate::lexer::check_cancel(cancel, 0)?;
        let reason = if catalog.collection().map(|c| c.id()) != Some(&self.collection) {
            Some("collection_identity_changed")
        } else if self.schema != catalog.schema().map(|s| s.identity().revision())
            || self.schema_fingerprint != schema_fingerprint(catalog)?
        {
            Some("schema_identity_or_definition_changed")
        } else {
            None
        };
        Ok(SchemaCompatibility {
            compatible: reason.is_none(),
            reason: reason.unwrap_or("identical_pinned_schema"),
        })
    }
}
