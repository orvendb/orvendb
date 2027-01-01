use crate::{MergeConflictKind, TemporalError, Transaction, TransactionError};
use orven_branch::{BranchIdentity, HeadVersion, RootPin, RootRegistry};
use orven_core::{CollectionId, RecordId, cancellation::CancellationToken, page::PageReader};
use std::sync::Arc;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TemporalOperation {
    ReadHistory,
    Reconcile,
    ResolveConflict,
    InspectField,
    Restore,
}
#[derive(Clone)]
pub struct TemporalRequirement {
    pub operation: TemporalOperation,
    pub branch: BranchIdentity,
    pub collection: CollectionId,
    pub record: Option<RecordId>,
    pub field: Option<orven_document::FieldPath>,
    pub conflict: Option<MergeConflictKind>,
}
pub trait TemporalAuthorizer: Send + Sync {
    fn actor(&self) -> Option<&str>;
    fn authorize(&self, requirement: &TemporalRequirement) -> bool;
}
pub(crate) struct TemporalCommitAuthority {
    pub registry: RootRegistry,
    pub heads: Vec<HeadVersion>,
    pub pins: Vec<RootPin>,
    pub authority: Arc<dyn TemporalAuthorizer>,
    pub actor: String,
    pub requirements: Vec<TemporalRequirement>,
}
impl TemporalCommitAuthority {
    pub(crate) fn recheck(&self) -> Result<(), TransactionError> {
        if self.authority.actor() != Some(self.actor.as_str())
            || self
                .requirements
                .iter()
                .any(|r| !self.authority.authorize(r))
        {
            return Err(TemporalError::Denied.into());
        }
        let cancel = CancellationToken::default();
        for head in &self.heads {
            check_temporal_head(&self.registry, head, &cancel)?;
        }
        if self.pins.iter().any(|p| !self.registry.owns_pin(p)) {
            return Err(TransactionError::ScopeMismatch);
        }
        Ok(())
    }
}
pub(crate) fn actor(authority: &dyn TemporalAuthorizer) -> Result<String, TransactionError> {
    let actor = authority.actor().ok_or(TemporalError::Denied)?;
    if actor.is_empty() || actor.len() > 128 || actor.chars().any(char::is_control) {
        return Err(TemporalError::Denied.into());
    }
    Ok(actor.into())
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub(crate) fn guard_temporal_authority(
        &mut self,
        check: TemporalCommitAuthority,
    ) -> Result<(), TransactionError> {
        check.recheck()?;
        let bytes = check
            .requirements
            .len()
            .saturating_mul(4096)
            .saturating_add(8192);
        if self.lifecycle_commit.temporal_authorities.len() >= 128
            || self.tracked_bytes().saturating_add(bytes) > self.limits.maximum_bytes()
        {
            return Err(TransactionError::Limit);
        }
        self.read_bytes = self.read_bytes.saturating_add(bytes);
        self.lifecycle_commit.temporal_authorities.try_reserve(1)?;
        self.lifecycle_commit.temporal_authorities.push(check);
        Ok(())
    }
}

pub(crate) fn check_temporal_head(
    registry: &RootRegistry,
    head: &HeadVersion,
    cancel: &CancellationToken,
) -> Result<(), TransactionError> {
    registry
        .check_head(head, cancel)
        .map_err(|error| match error {
            orven_branch::BranchError::StaleHead | orven_branch::BranchError::BranchMissing => {
                TemporalError::StalePlan.into()
            }
            other => other.into(),
        })
}
