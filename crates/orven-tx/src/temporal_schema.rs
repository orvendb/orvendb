use crate::{DocumentSnapshot, TransactionError};
use orven_catalog::{CatalogView, CollectionMetadata, CollectionSchema, CollectionSelector};
use orven_core::{CollectionId, cancellation::CancellationToken, page::PageReader};
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DefinitionDifferenceKind {
    Unchanged,
    Added,
    Retired,
    Modified,
}
pub struct SchemaDifference {
    pub kind: DefinitionDifferenceKind,
    pub collection: CollectionId,
    pub before: Option<CollectionMetadata>,
    pub after: Option<CollectionMetadata>,
    pub before_schema: Option<CollectionSchema>,
    pub after_schema: Option<CollectionSchema>,
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn schema_difference(
        &self,
        other: &Self,
        collection: &CollectionId,
        cancel: &CancellationToken,
    ) -> Result<SchemaDifference, TransactionError> {
        self.comparison_scope(other)?;
        let before = CatalogView::new(self.reader, self.root())
            .collection(CollectionSelector::Id(collection), cancel)?;
        let after = CatalogView::new(other.reader, other.root())
            .collection(CollectionSelector::Id(collection), cancel)?;
        let live = |c: &Option<CollectionMetadata>| c.as_ref().is_some_and(|c| !c.is_retired());
        let before_schema = if live(&before) {
            self.active_schema(collection, cancel)?
        } else {
            None
        };
        let after_schema = if live(&after) {
            other.active_schema(collection, cancel)?
        } else {
            None
        };
        let kind = match (live(&before), live(&after)) {
            (false, true) => DefinitionDifferenceKind::Added,
            (true, false) => DefinitionDifferenceKind::Retired,
            (true, true) if before != after || before_schema != after_schema => {
                DefinitionDifferenceKind::Modified
            }
            _ => DefinitionDifferenceKind::Unchanged,
        };
        Ok(SchemaDifference {
            kind,
            collection: collection.clone(),
            before,
            after,
            before_schema,
            after_schema,
        })
    }
}
