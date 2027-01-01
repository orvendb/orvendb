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
    catalog.historic_reachability(cancel)?;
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
    let mut cursor = None;
    loop {
        let page = catalog.list(catalog.root().database(), 1024, cursor.as_ref(), cancel)?;
        for entry in page.entries() {
            if !entry.metadata().state().is_readable() {
                continue;
            }
            if let Some(base) = entry.metadata().lineage().base() {
                let snapshot = catalog
                    .read_snapshot(base, cancel)?
                    .ok_or(BranchError::MissingSnapshot)?;
                snapshot.check_base(entry.metadata())?;
                references.try_reserve(1)?;
                references.push(RootReference {
                    kind: RootPinKind::DescendantBase,
                    root: snapshot.root().clone(),
                    catalog: catalog.root().clone(),
                    branch: Some(entry.metadata().identity().clone()),
                    snapshot: Some(base.clone()),
                });
            }
        }
        cursor = page.next_cursor().cloned();
        if cursor.is_none() {
            break;
        }
    }
    references.extend(super::decision_pins::decision_references(catalog, cancel)?);
    Ok(references)
}
