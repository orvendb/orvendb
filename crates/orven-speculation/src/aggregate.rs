use orven_catalog::RootKey;
use orven_core::{clock::ClockContext, page::PageReader};
use orven_storage::tree::{TreeReader, TreeRoot};

use crate::{Filter, ReferenceError, ScanLimits, ScanProgress, ScanRow, TypedScan, WorkContext};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CountAccumulator {
    count: u64,
}
impl CountAccumulator {
    pub fn count(self) -> u64 {
        self.count
    }
    pub fn add_count(&mut self, count: u64) -> Result<(), ReferenceError> {
        self.count = self
            .count
            .checked_add(count)
            .ok_or(ReferenceError::NumericOverflow)?;
        Ok(())
    }
    pub fn consider(&mut self, row: &ScanRow, filter: &Filter) -> Result<(), ReferenceError> {
        if filter.matches(row)? {
            self.add_count(1)?;
        }
        Ok(())
    }
}
pub struct DirectResult<T> {
    pub value: T,
    pub progress: ScanProgress,
    pub branch_root: TreeRoot,
    pub collection_root: TreeRoot,
    pub clock: ClockContext,
}
pub fn direct_count<R: PageReader + ?Sized>(
    reader: &TreeReader<'_, R>,
    work: &mut WorkContext,
    collection: &RootKey,
    filter: &Filter,
    limits: ScanLimits,
) -> Result<DirectResult<u64>, ReferenceError> {
    work.check()?;
    if limits.maximum_working_bytes as u64 > work.descriptor().estimate().memory_bytes() {
        return Err(ReferenceError::Limit);
    }
    let mut scan = TypedScan::for_work(reader, work.descriptor(), collection, limits)?;
    let mut count = CountAccumulator::default();
    for row in scan.by_ref() {
        work.charge(1 + filter.cost())?;
        count.consider(&row?, filter)?;
    }
    work.check()?;
    Ok(DirectResult {
        value: count.count(),
        progress: scan.progress(),
        branch_root: work.descriptor().root().clone(),
        collection_root: scan.root().clone(),
        clock: work.descriptor().clock(),
    })
}
