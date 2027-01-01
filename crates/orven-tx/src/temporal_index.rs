use crate::{DefinitionDifferenceKind, DocumentSnapshot, TransactionError};
use orven_core::{CollectionId, cancellation::CancellationToken, page::PageReader};
use orven_index::IndexDefinition;
use std::collections::{BTreeMap, BTreeSet};
pub struct IndexDefinitionDifference {
    pub name: String,
    pub kind: DefinitionDifferenceKind,
    pub before: Option<IndexDefinition>,
    pub after: Option<IndexDefinition>,
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn index_definition_differences(
        &self,
        other: &Self,
        collection: &CollectionId,
        cancel: &CancellationToken,
    ) -> Result<Vec<IndexDefinitionDifference>, TransactionError> {
        self.comparison_scope(other)?;
        let before: BTreeMap<_, _> = definitions(self, collection, cancel)?
            .into_iter()
            .map(|d| (d.name().to_owned(), d))
            .collect();
        let after: BTreeMap<_, _> = definitions(other, collection, cancel)?
            .into_iter()
            .map(|d| (d.name().to_owned(), d))
            .collect();
        if before.len() + after.len() > 128 {
            return Err(TransactionError::Limit);
        }
        let keys: BTreeSet<_> = before.keys().chain(after.keys()).cloned().collect();
        let mut differences = Vec::new();
        for name in keys {
            cancel.check()?;
            let left = before.get(&name);
            let right = after.get(&name);
            let kind = match (left, right) {
                (None, Some(_)) => DefinitionDifferenceKind::Added,
                (Some(_), None) => DefinitionDifferenceKind::Retired,
                (Some(a), Some(b)) if a != b => DefinitionDifferenceKind::Modified,
                _ => continue,
            };
            differences.push(IndexDefinitionDifference {
                name,
                kind,
                before: left.cloned(),
                after: right.cloned(),
            });
        }
        Ok(differences)
    }
}

fn definitions<R: PageReader + ?Sized>(
    snapshot: &DocumentSnapshot<'_, '_, R>,
    collection: &CollectionId,
    cancel: &CancellationToken,
) -> Result<Vec<IndexDefinition>, TransactionError> {
    if orven_catalog::CatalogView::new(snapshot.reader, snapshot.root())
        .collection(orven_catalog::CollectionSelector::Id(collection), cancel)?
        .is_none_or(|m| m.is_retired())
    {
        return Ok(Vec::new());
    }
    Ok(snapshot.indexes().definitions(collection, cancel)?)
}
