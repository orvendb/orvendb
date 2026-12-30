use orven_core::{
    cancellation::CancellationToken, clock::Timestamp, page::PageReader, scope::SnapshotReference,
};

use super::{BranchError, BranchIdentity, CatalogEdit};

pub struct ForkRequest<'a> {
    pub snapshot: &'a SnapshotReference,
    pub name: &'a str,
    pub created_at: Timestamp,
}
pub struct ForkOutcome {
    pub index: usize,
    pub result: Result<BranchIdentity, BranchError>,
}
impl<R: PageReader + ?Sized> CatalogEdit<'_, '_, R> {
    pub fn create_many(
        &mut self,
        requests: &[ForkRequest<'_>],
        cancel: &CancellationToken,
    ) -> Result<Vec<ForkOutcome>, BranchError> {
        if requests.is_empty() || requests.len() > 1024 {
            return Err(BranchError::InvalidLimit);
        }
        let mut outcomes = Vec::new();
        outcomes.try_reserve_exact(requests.len())?;
        for (index, request) in requests.iter().enumerate() {
            outcomes.push(ForkOutcome {
                index,
                result: self.fork_snapshot(
                    request.snapshot,
                    request.name,
                    request.created_at,
                    cancel,
                ),
            });
        }
        Ok(outcomes)
    }
}
