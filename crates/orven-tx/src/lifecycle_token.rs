use crate::{LifecycleOperation, LifecycleRequirement, Transaction, TransactionError};
use orven_core::{
    CollectionId, RecordId, Revision, cancellation::CancellationToken, page::PageReader,
};
use orven_lifecycle::{
    LifecycleAction, LifecycleError, PolicyDefinition, PolicyReference, RecordLifecycle,
    ValidityInterval,
};
#[derive(Clone, Eq, PartialEq)]
pub struct LifecycleToken {
    pub(crate) branch: orven_branch::BranchIdentity,
    pub(crate) collection: CollectionId,
    pub(crate) record: RecordId,
    document: Revision,
    revision: Revision,
    policy: Option<PolicyReference>,
}
pub struct LifecycleView {
    pub document: orven_document::StoredDocument,
    pub metadata: RecordLifecycle,
    pub token: LifecycleToken,
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn inspect_lifecycle(
        &mut self,
        collection: &CollectionId,
        id: &RecordId,
        cancel: &CancellationToken,
    ) -> Result<LifecycleView, TransactionError> {
        let collection_meta = self.document_metadata(collection, cancel)?;
        let document = self
            .read_stored_document(
                &collection_meta,
                id,
                orven_document::ValueLimits::default(),
                cancel,
            )?
            .ok_or(LifecycleError::Missing)?;
        let metadata = self
            .record_lifecycle(collection, id, cancel)?
            .ok_or(LifecycleError::Missing)?;
        if metadata.document_revision() != document.revision() {
            return Err(LifecycleError::Conflict.into());
        }
        let token = LifecycleToken {
            branch: self.identity().branch().clone(),
            collection: collection.clone(),
            record: id.clone(),
            document: document.revision(),
            revision: metadata.revision(),
            policy: metadata.policy.clone(),
        };
        Ok(LifecycleView {
            document,
            metadata,
            token,
        })
    }
    pub(crate) fn checked_lifecycle(
        &mut self,
        token: &LifecycleToken,
        action: LifecycleAction,
        authorize: &mut dyn FnMut(&LifecycleRequirement) -> bool,
        cancel: &CancellationToken,
    ) -> Result<(LifecycleView, Option<PolicyDefinition>), TransactionError> {
        if &token.branch != self.identity().branch() {
            return Err(LifecycleError::Denied.into());
        }
        self.authorize_lifecycle(
            LifecycleOperation::Transition(action),
            &token.collection,
            Some(&token.record),
            authorize,
        )?;
        let view = self.inspect_lifecycle(&token.collection, &token.record, cancel)?;
        if view.token.document != token.document
            || view.token.revision != token.revision
            || view.token.policy != token.policy
        {
            return Err(LifecycleError::Conflict.into());
        }
        if view.metadata.state == orven_lifecycle::LifecycleState::Deleted {
            return Err(LifecycleError::Deleted.into());
        }
        if view.metadata.state == orven_lifecycle::LifecycleState::Archived
            && action != LifecycleAction::Delete
        {
            return Err(LifecycleError::Archived.into());
        }
        let active = self.lifecycle_policy(&token.collection, cancel)?;
        if active.as_ref().map(|p| &p.reference) != view.metadata.policy.as_ref() {
            return Err(LifecycleError::PolicyChanged.into());
        }
        if let Some(policy) = &active
            && !policy.permits(action)
        {
            return Err(LifecycleError::Disallowed.into());
        }
        Ok((view, active))
    }
    pub fn override_validity(
        mut self,
        token: &LifecycleToken,
        interval: Option<ValidityInterval>,
        authorize: &mut dyn FnMut(&LifecycleRequirement) -> bool,
        cancel: &CancellationToken,
    ) -> Result<(Self, RecordLifecycle), TransactionError> {
        let (view, _) =
            self.checked_lifecycle(token, LifecycleAction::Override, authorize, cancel)?;
        if matches!(
            view.metadata.state,
            orven_lifecycle::LifecycleState::Deleted | orven_lifecycle::LifecycleState::Archived
        ) || interval.is_some_and(|v| !v.is_subset_of(view.metadata.interval))
        {
            return Err(LifecycleError::Disallowed.into());
        }
        if interval == view.metadata.override_interval {
            return Err(LifecycleError::Disallowed.into());
        }
        let mut meta = view.metadata;
        meta.override_interval = interval;
        meta.revision = crate::catalog::catalog_revision()?.to_bytes();
        self.save_lifecycle(&token.collection, &token.record, &mut meta, cancel)?;
        Ok((self, meta))
    }
}
