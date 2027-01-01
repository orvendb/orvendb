use crate::{
    DefinitionDifferenceKind, DocumentSnapshot, MergeConflict, MergeConflictKind, TransactionError,
};
use orven_core::{CollectionId, cancellation::CancellationToken, page::PageReader};
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn schema_conflicts(
        &self,
        other: &Self,
        collection: &CollectionId,
        cancel: &CancellationToken,
    ) -> Result<Vec<MergeConflict>, TransactionError> {
        let mut conflicts = Vec::new();
        if self.schema_difference(other, collection, cancel)?.kind
            != DefinitionDifferenceKind::Unchanged
        {
            conflicts.push(MergeConflict {
                kind: MergeConflictKind::Schema,
                record: None,
                detail: collection.as_str().into(),
            });
        }
        for difference in self.index_definition_differences(other, collection, cancel)? {
            conflicts.push(MergeConflict {
                kind: MergeConflictKind::IndexDefinition,
                record: None,
                detail: difference.name,
            });
        }
        Ok(conflicts)
    }
}
