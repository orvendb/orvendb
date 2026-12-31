use crate::{
    LifecycleOperation, LifecycleRequirement, LifecycleToken, Transaction, TransactionError,
    lifecycle_policy::policy_key, lifecycle_storage::lifecycle_root,
};
use orven_core::{CollectionId, cancellation::CancellationToken, page::PageReader};
use orven_lifecycle::{
    LifecycleError, LifecyclePolicy, LifecycleState, LifecycleValue, PolicyDefinition,
    PolicyReference, RecordLifecycle,
};
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn update_lifecycle_policy(
        mut self,
        collection: &CollectionId,
        expected: &PolicyReference,
        rules: LifecyclePolicy,
        authorize: &mut dyn FnMut(&LifecycleRequirement) -> bool,
        cancel: &CancellationToken,
    ) -> Result<(Self, PolicyDefinition), TransactionError> {
        self.authorize_lifecycle(
            LifecycleOperation::ConfigurePolicy,
            collection,
            None,
            authorize,
        )?;
        let current = self
            .lifecycle_policy(collection, cancel)?
            .ok_or(LifecycleError::Missing)?;
        if &current.reference != expected {
            return Err(LifecycleError::PolicyChanged.into());
        }
        if !rules.compatible_update_from(&current.rules) {
            return Err(LifecycleError::Disallowed.into());
        }
        let next = PolicyDefinition {
            reference: PolicyReference::new(
                expected.id().clone(),
                expected
                    .version()
                    .checked_add(1)
                    .ok_or(LifecycleError::Limit)?,
                crate::catalog::catalog_revision()?,
            )?,
            rules,
        };
        next.validate_schema(
            self.active_schema(collection, cancel)?
                .ok_or(LifecycleError::Invalid)?
                .definition(),
        )?;
        let key = policy_key(collection, &next.reference);
        if self
            .read_bytes(&lifecycle_root("policies")?, &key, 65536, cancel)?
            .is_some()
        {
            return Err(LifecycleError::Conflict.into());
        }
        self.stage_internal(
            &lifecycle_root("policies")?,
            &key,
            Some(&next.encode()?),
            cancel,
        )?;
        self.stage_internal(
            &lifecycle_root("active_policy")?,
            collection.as_str().as_bytes(),
            Some(&next.reference.encode()?),
            cancel,
        )?;
        self.persist_lifecycle_clock(cancel)?;
        Ok((self, next))
    }
    pub fn upgrade_lifecycle_policy(
        mut self,
        token: &LifecycleToken,
        expected_active: &PolicyReference,
        authorize: &mut dyn FnMut(&LifecycleRequirement) -> bool,
        cancel: &CancellationToken,
    ) -> Result<(Self, RecordLifecycle), TransactionError> {
        if &token.branch != self.identity().branch() {
            return Err(LifecycleError::Denied.into());
        }
        self.authorize_lifecycle(
            LifecycleOperation::MigratePolicy,
            &token.collection,
            Some(&token.record),
            authorize,
        )?;
        let view = self.inspect_lifecycle(&token.collection, &token.record, cancel)?;
        if view.token != *token {
            return Err(LifecycleError::Conflict.into());
        }
        if view.metadata.state == LifecycleState::Deleted {
            return Err(LifecycleError::Deleted.into());
        }
        let active = self
            .lifecycle_policy(&token.collection, cancel)?
            .ok_or(LifecycleError::Missing)?;
        if &active.reference != expected_active {
            return Err(LifecycleError::PolicyChanged.into());
        }
        let previous = self.lifecycle_policy_version(
            &token.collection,
            view.metadata
                .policy
                .as_ref()
                .ok_or(LifecycleError::PolicyChanged)?,
            cancel,
        )?;
        if !active.rules.compatible_update_from(&previous.rules)
            || active.reference.id() != previous.reference.id()
            || active.reference.version() <= previous.reference.version()
        {
            return Err(LifecycleError::Disallowed.into());
        }
        if active.interval(view.document.body().ok_or(LifecycleError::Invalid)?)?
            != view.metadata.interval
        {
            return Err(LifecycleError::Conflict.into());
        }
        let mut meta = view.metadata;
        meta.policy = Some(active.reference);
        meta.revision = crate::catalog::catalog_revision()?.to_bytes();
        self.save_lifecycle(&token.collection, &token.record, &mut meta, cancel)?;
        Ok((self, meta))
    }
}
