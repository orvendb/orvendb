use crate::{BranchCatalog, BranchError, BranchIdentity, CommitHistory, RootPin, RootRegistry};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_storage::tree::{TreeReader, TreeRoot};
pub struct HistoryCursor {
    root: TreeRoot,
    branch: BranchIdentity,
    after: u64,
}
pub struct TemporalHistoryPage {
    pub entries: Vec<CommitHistory>,
    pub next: Option<HistoryCursor>,
}
pub struct HistoryView {
    catalog: RootPin,
    branch: BranchIdentity,
}
impl RootRegistry {
    pub fn history_view(
        &self,
        branch: &BranchIdentity,
        cancel: &CancellationToken,
    ) -> Result<HistoryView, BranchError> {
        let catalog = self.pin_catalog(cancel)?;
        crate::catalog::check_identity(catalog.root(), branch)?;
        Ok(HistoryView {
            catalog,
            branch: branch.clone(),
        })
    }
}
impl HistoryView {
    pub fn branch(&self) -> &BranchIdentity {
        &self.branch
    }
    pub fn catalog_root(&self) -> &TreeRoot {
        self.catalog.root()
    }
    pub fn page<R: PageReader + ?Sized>(
        &self,
        reader: &TreeReader<'_, R>,
        cursor: Option<&HistoryCursor>,
        maximum: usize,
        cancel: &CancellationToken,
    ) -> Result<TemporalHistoryPage, BranchError> {
        if cursor.is_some_and(|c| c.root != *self.catalog.root() || c.branch != self.branch) {
            return Err(BranchError::ScopeMismatch);
        }
        let catalog = BranchCatalog::open(reader, self.catalog.root(), cancel)?;
        let page = catalog.history_page(&self.branch, cursor.map(|c| c.after), maximum, cancel)?;
        Ok(TemporalHistoryPage {
            entries: page.entries,
            next: page.next.map(|after| HistoryCursor {
                root: self.catalog.root().clone(),
                branch: self.branch.clone(),
                after,
            }),
        })
    }
}
