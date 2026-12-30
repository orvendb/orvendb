use orven_core::{cancellation::CancellationToken, page::PageReader, scope::DatabaseScope};
use orven_storage::tree::{PageSharing, TraversalLimits, TreeReader};

use super::{BranchError, BranchIdentity, RootRegistry};

#[derive(Clone, Copy, Debug)]
pub struct BranchIsolation {
    pub identical_head_roots: bool,
    pub head_tree_pages: PageSharing,
}
impl RootRegistry {
    pub fn compare_branches<R: PageReader + ?Sized>(
        &self,
        reader: &TreeReader<'_, R>,
        database: &DatabaseScope,
        left: &BranchIdentity,
        right: &BranchIdentity,
        limits: TraversalLimits,
        cancel: &CancellationToken,
    ) -> Result<BranchIsolation, BranchError> {
        if database != self.root()?.database() {
            return Err(BranchError::ScopeMismatch);
        }
        let left = self.pin_reader(left, cancel)?;
        let right = self.pin_reader(right, cancel)?;
        if !left
            .reference()
            .catalog_root()
            .same_version(right.reference().catalog_root())
        {
            return Err(BranchError::StaleCatalog);
        }
        let identical_head_roots = left.root().same_version(right.root());
        let head_tree_pages = reader.inspect_shared(left.root(), right.root(), limits, cancel)?;
        Ok(BranchIsolation {
            identical_head_roots,
            head_tree_pages,
        })
    }
}
