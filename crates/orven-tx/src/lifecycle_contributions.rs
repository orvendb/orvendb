use crate::{DeadlineCursor, DeadlineKind, DocumentSnapshot, LifecycleReadTime, TransactionError};
use orven_core::{
    CollectionId, RecordId, Revision, cancellation::CancellationToken, clock::ClockContext,
    page::PageReader,
};
use orven_lifecycle::{LifecycleError, PolicyReference};
#[derive(Clone)]
pub struct LifecycleContributionCursor {
    root: orven_storage::tree::TreeRoot,
    branch: orven_branch::BranchIdentity,
    from: ClockContext,
    to: ClockContext,
    kind: DeadlineKind,
    deadline: Option<DeadlineCursor>,
}
pub struct LifecycleContribution {
    pub collection: CollectionId,
    pub record: RecordId,
    pub document_revision: Revision,
    pub lifecycle_revision: Revision,
    pub policy: Option<PolicyReference>,
    pub before: bool,
    pub after: bool,
}
pub struct LifecycleContributionPage {
    pub changes: Vec<LifecycleContribution>,
    pub examined: usize,
    pub next: Option<LifecycleContributionCursor>,
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn lifecycle_contributions(
        &self,
        from: &LifecycleReadTime,
        to: &LifecycleReadTime,
        cursor: Option<&LifecycleContributionCursor>,
        maximum: usize,
        cancel: &CancellationToken,
    ) -> Result<LifecycleContributionPage, TransactionError> {
        self.check_lifecycle_time(from)?;
        self.check_lifecycle_time(to)?;
        if maximum == 0
            || maximum > 256
            || from.context().effective_time() > to.context().effective_time()
        {
            return Err(LifecycleError::Invalid.into());
        }
        if cursor.is_some_and(|c| {
            !c.root.same_version(self.root())
                || &c.branch != self.branch()
                || c.from != from.context()
                || c.to != to.context()
        }) {
            return Err(LifecycleError::Denied.into());
        }
        let mut kind = cursor.map_or(DeadlineKind::Activation, |c| c.kind);
        let mut position = cursor.and_then(|c| c.deadline.clone());
        let mut changes = Vec::new();
        let mut examined = 0;
        loop {
            let page = self.lifecycle_deadlines(
                kind,
                to.context().effective_time(),
                position.as_ref(),
                maximum - examined,
                cancel,
            )?;
            examined += page.entries.len();
            for entry in page.entries {
                if entry.due <= from.context().effective_time() {
                    continue;
                }
                let before = self
                    .lifecycle_status(&entry.collection, &entry.record, from, cancel)?
                    .is_some_and(orven_lifecycle::EffectiveValidity::is_active);
                let after = self
                    .lifecycle_status(&entry.collection, &entry.record, to, cancel)?
                    .is_some_and(orven_lifecycle::EffectiveValidity::is_active);
                if before != after
                    && !changes.iter().any(|c: &LifecycleContribution| {
                        c.collection == entry.collection && c.record == entry.record
                    })
                {
                    changes.try_reserve(1)?;
                    changes.push(LifecycleContribution {
                        collection: entry.collection,
                        record: entry.record,
                        document_revision: entry.metadata.document_revision(),
                        lifecycle_revision: entry.metadata.revision(),
                        policy: entry.metadata.policy,
                        before,
                        after,
                    });
                }
            }
            position = page.next;
            if position.is_none() {
                if kind == DeadlineKind::Expiration {
                    return Ok(LifecycleContributionPage {
                        changes,
                        examined,
                        next: None,
                    });
                }
                kind = DeadlineKind::Expiration;
            }
            if examined == maximum || position.is_some() {
                return Ok(LifecycleContributionPage {
                    changes,
                    examined,
                    next: Some(LifecycleContributionCursor {
                        root: self.root().clone(),
                        branch: self.branch().clone(),
                        from: from.context(),
                        to: to.context(),
                        kind,
                        deadline: position,
                    }),
                });
            }
        }
    }
}
