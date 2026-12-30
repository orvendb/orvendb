use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_storage::tree::{LeafValue, TraversalLimits};

use super::{
    BranchCatalog, BranchError, CatalogSnapshot, RootPinKind, RootReference,
    catalog::check_identity,
};

pub(crate) fn snapshot_references<R: PageReader + ?Sized>(
    catalog: &BranchCatalog<'_, '_, R>,
    cancel: &CancellationToken,
) -> Result<Vec<RootReference>, BranchError> {
    let mut references = Vec::new();
    for item in catalog.reader.range_prefix(
        catalog.root(),
        b"S",
        TraversalLimits::default(),
        cancel.clone(),
    )? {
        let item = item?;
        let LeafValue::Inline(bytes) = item.value.as_value() else {
            return Err(BranchError::InvalidEncoding);
        };
        let snapshot = CatalogSnapshot::decode(bytes)?;
        check_identity(catalog.root(), snapshot.source_branch())?;
        if item.key.get(1..) != Some(snapshot.reference().snapshot.as_str().as_bytes())
            || snapshot.root().page_size() != catalog.root().page_size()
        {
            return Err(BranchError::InvalidEncoding);
        }
        if references.len() >= 65536 {
            return Err(BranchError::RegistryLimit);
        }
        references.try_reserve(1)?;
        references.push(RootReference {
            kind: RootPinKind::NamedSnapshot,
            root: snapshot.root().clone(),
            catalog: catalog.root().clone(),
            branch: Some(snapshot.source_branch().clone()),
            snapshot: Some(snapshot.reference().clone()),
        });
    }
    Ok(references)
}
