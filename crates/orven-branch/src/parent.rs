use orven_core::{cancellation::CancellationToken, page::PageReader};

use super::{BranchCatalog, BranchError, BranchHead, BranchIdentity, CatalogSnapshot};

#[derive(Clone, Debug)]
pub struct ParentInspection {
    parent: Option<BranchIdentity>,
    base: Option<CatalogSnapshot>,
    current: BranchHead,
}
impl ParentInspection {
    pub fn parent(&self) -> Option<&BranchIdentity> {
        self.parent.as_ref()
    }
    pub fn base(&self) -> Option<&CatalogSnapshot> {
        self.base.as_ref()
    }
    pub fn current_head(&self) -> &BranchHead {
        &self.current
    }
}
impl<R: PageReader + ?Sized> BranchCatalog<'_, '_, R> {
    pub fn inspect_parent(
        &self,
        identity: &BranchIdentity,
        cancel: &CancellationToken,
    ) -> Result<ParentInspection, BranchError> {
        let entry = self
            .read_entry(identity, cancel)?
            .ok_or(BranchError::BranchMissing)?;
        let metadata = entry.metadata();
        let base = metadata
            .lineage()
            .base()
            .map(|reference| {
                self.read_snapshot(reference, cancel)?
                    .ok_or(BranchError::MissingSnapshot)
            })
            .transpose()?;
        if let Some(base) = &base {
            base.check_base(metadata)?;
        }
        Ok(ParentInspection {
            parent: metadata.lineage().parent().cloned(),
            base,
            current: metadata.head().clone(),
        })
    }
}
