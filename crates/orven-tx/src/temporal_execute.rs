use crate::temporal_authority::{TemporalCommitAuthority, actor};
use crate::temporal_conflicts::visible;
use crate::{
    MergeChoice, MergePlan, MergeResolution, PendingDocumentWrite, TemporalAuthorizer,
    TemporalError, TemporalOperation, TemporalRequirement, ThreeWayKind, Transaction,
    TransactionError,
};
use orven_core::{Revision, cancellation::CancellationToken, page::PageReader};
use orven_document::ValueLimits;
use std::sync::Arc;
pub struct PendingReconciliation {
    pub plan: Revision,
    pub mutations: Vec<PendingDocumentWrite>,
    pub skipped: usize,
}
impl MergePlan {
    pub fn stage<'r, 's, R: PageReader + ?Sized>(
        self,
        mut transaction: Transaction<'r, 's, R>,
        resolutions: &[MergeResolution],
        authority: Arc<dyn TemporalAuthorizer>,
        cancel: &CancellationToken,
    ) -> Result<(Transaction<'r, 's, R>, PendingReconciliation), TransactionError> {
        self.check_fresh(cancel)?;
        self.validate_resolutions(resolutions)?;
        if !transaction.uses_registry(&self.registry)
            || transaction.identity().branch() != self.destination_head.identity()
            || transaction.snapshot_root() != self.destination.root()
            || transaction.expected_head().head() != self.destination_head.head()
            || transaction.expected_head().change_sequence()
                != self.destination_head.change_sequence()
            || !transaction.writes.is_empty()
            || !transaction.root_removals.is_empty()
        {
            return Err(TemporalError::StalePlan.into());
        }
        let actor = actor(authority.as_ref())?;
        let make = |operation, branch, record, conflict| TemporalRequirement {
            operation,
            branch,
            collection: self.collection.clone(),
            record,
            field: None,
            conflict,
        };
        let mut requirements = vec![
            make(
                TemporalOperation::ReadHistory,
                self.base
                    .reference()
                    .branch()
                    .ok_or(TransactionError::ScopeMismatch)?
                    .clone(),
                None,
                None,
            ),
            make(
                TemporalOperation::ReadHistory,
                self.source_head.identity().clone(),
                None,
                None,
            ),
            make(
                TemporalOperation::Reconcile,
                self.destination_head.identity().clone(),
                None,
                None,
            ),
        ];
        for conflict in &self.conflicts {
            requirements.push(make(
                TemporalOperation::ResolveConflict,
                self.destination_head.identity().clone(),
                conflict.record.clone(),
                Some(conflict.kind),
            ));
        }
        for change in &self.changes {
            requirements.push(make(
                TemporalOperation::Reconcile,
                self.destination_head.identity().clone(),
                Some(change.record.clone()),
                None,
            ));
        }
        let check = TemporalCommitAuthority {
            registry: self.registry,
            heads: vec![self.source_head, self.destination_head],
            pins: vec![self.base, self.source, self.destination],
            authority,
            actor,
            requirements,
        };
        check.recheck()?;
        let mut pending = PendingReconciliation {
            plan: self.id,
            mutations: Vec::new(),
            skipped: 0,
        };
        for change in self.changes {
            cancel.check()?;
            let keep = resolutions.iter().any(|r| {
                r.choice == MergeChoice::KeepDestination
                    && self
                        .conflicts
                        .get(r.conflict)
                        .is_some_and(|c| c.record.as_ref() == Some(&change.record))
            });
            if keep
                || !matches!(
                    change.kind,
                    ThreeWayKind::SourceOnly | ThreeWayKind::Diverged
                )
            {
                pending.skipped += 1;
                continue;
            }
            if visible(&change.destination) {
                if !transaction
                    .lifecycle_status(&self.collection, &change.record, cancel)?
                    .is_some_and(orven_lifecycle::EffectiveValidity::is_active)
                {
                    return Err(orven_lifecycle::LifecycleError::ConditionFailed.into());
                }
                if let Some(meta) =
                    transaction.record_lifecycle(&self.collection, &change.record, cancel)?
                {
                    transaction.guard_deadline(meta.effective_interval().end());
                }
                if visible(&change.source) {
                    transaction.guard_effective(&self.collection, &change.record)?;
                }
            }
            let current = transaction.document_metadata(&self.collection, cancel)?;
            let observed = transaction.read_stored_document(
                &current,
                &change.record,
                ValueLimits::default(),
                cancel,
            )?;
            if observed != change.destination {
                return Err(TemporalError::StalePlan.into());
            }
            let operation = match (visible(&change.source), visible(&change.destination)) {
                (true, true) => transaction.replace_document(
                    &self.collection,
                    &change.record,
                    change
                        .source
                        .and_then(|d| d.into_body())
                        .ok_or(TransactionError::Poisoned)?
                        .into_value(),
                    ValueLimits::default(),
                    cancel,
                )?,
                (true, false) => transaction.insert_document(
                    &self.collection,
                    Some(change.record.clone()),
                    change
                        .source
                        .and_then(|d| d.into_body())
                        .ok_or(TransactionError::Poisoned)?
                        .into_value(),
                    ValueLimits::default(),
                    cancel,
                )?,
                (false, true) => transaction.delete_document(
                    &self.collection,
                    &change.record,
                    ValueLimits::default(),
                    cancel,
                )?,
                (false, false) => {
                    pending.skipped += 1;
                    continue;
                }
            };
            transaction = operation.0;
            pending.mutations.push(operation.1);
        }
        transaction.guard_temporal_authority(check)?;
        Ok((transaction, pending))
    }
}
