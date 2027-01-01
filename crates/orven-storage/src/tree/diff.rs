use super::{TreeError, TreeReader, TreeRoot};
use orven_core::{cancellation::CancellationToken, page::PageReader};
impl<R: PageReader + ?Sized> TreeReader<'_, R> {
    pub fn diff_roots_equal(
        &self,
        left: &TreeRoot,
        right: &TreeRoot,
        cancel: &CancellationToken,
    ) -> Result<bool, TreeError> {
        cancel.check()?;
        self.check_root(left)?;
        self.check_root(right)?;
        Ok(left.same_version(right))
    }
}
