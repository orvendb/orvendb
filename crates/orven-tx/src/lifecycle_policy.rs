use crate::{
    DocumentSnapshot, LifecycleOperation, LifecycleRequirement, Transaction, TransactionError,
    lifecycle_storage::{lifecycle_root, record_key},
};
use orven_core::{CollectionId, cancellation::CancellationToken, page::PageReader};
use orven_lifecycle::{
    LifecyclePolicy, LifecycleValue, PolicyDefinition, PolicyId, PolicyReference, RecordLifecycle,
};
pub(crate) fn policy_key(collection: &CollectionId, reference: &PolicyReference) -> Vec<u8> {
    let mut key = record_key(collection.as_str(), reference.id().as_str().as_bytes());
    key.push(0);
    key.extend_from_slice(&reference.version().to_be_bytes());
    key
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn lifecycle_policy_version(
        &mut self,
        collection: &CollectionId,
        reference: &PolicyReference,
        cancel: &CancellationToken,
    ) -> Result<PolicyDefinition, TransactionError> {
        let policy = self
            .read_bytes(
                &lifecycle_root("policies")?,
                &policy_key(collection, reference),
                65536,
                cancel,
            )?
            .ok_or(orven_lifecycle::LifecycleError::Missing)?;
        let policy = PolicyDefinition::decode(&policy)?;
        if &policy.reference != reference {
            return Err(orven_lifecycle::LifecycleError::Conflict.into());
        }
        Ok(policy)
    }
    pub fn lifecycle_policy(
        &mut self,
        collection: &CollectionId,
        cancel: &CancellationToken,
    ) -> Result<Option<PolicyDefinition>, TransactionError> {
        let reference = self
            .read_bytes(
                &lifecycle_root("active_policy")?,
                collection.as_str().as_bytes(),
                65536,
                cancel,
            )?
            .map(|v| PolicyReference::decode(&v))
            .transpose()?;
        reference
            .map(|r| self.lifecycle_policy_version(collection, &r, cancel))
            .transpose()
    }
    pub fn define_lifecycle(
        mut self,
        collection: &CollectionId,
        id: PolicyId,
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
        self.document_metadata(collection, cancel)?;
        if self.lifecycle_policy(collection, cancel)?.is_some() {
            return Err(orven_lifecycle::LifecycleError::Conflict.into());
        }
        let policy = PolicyDefinition {
            reference: PolicyReference::new(id, 1, crate::catalog::catalog_revision()?)?,
            rules,
        };
        let schema = self
            .active_schema(collection, cancel)?
            .ok_or(orven_lifecycle::LifecycleError::Invalid)?;
        policy.validate_schema(schema.definition())?;
        self.stage_internal(
            &lifecycle_root("policies")?,
            &policy_key(collection, &policy.reference),
            Some(&policy.encode()?),
            cancel,
        )?;
        self.stage_internal(
            &lifecycle_root("active_policy")?,
            collection.as_str().as_bytes(),
            Some(&policy.reference.encode()?),
            cancel,
        )?;
        let mut cursor = None;
        let mut seen = 0usize;
        loop {
            let batch = self.scan_documents(
                collection,
                cursor.as_ref(),
                crate::DocumentScanLimits {
                    maximum_records: 64,
                    maximum_bytes: 4_194_304,
                    maximum_scan_pages: 65536,
                },
                orven_document::ValueLimits::default(),
                cancel,
            )?;
            seen = seen.saturating_add(batch.examined);
            if seen > 256 {
                return Err(orven_lifecycle::LifecycleError::Limit.into());
            }
            for record in batch.records {
                if self
                    .record_lifecycle(collection, record.identity().record(), cancel)?
                    .is_some()
                {
                    return Err(orven_lifecycle::LifecycleError::Conflict.into());
                }
                let mut meta = RecordLifecycle::new(
                    record.revision(),
                    crate::catalog::catalog_revision()?,
                    policy.interval(
                        record
                            .body()
                            .ok_or(orven_lifecycle::LifecycleError::Invalid)?,
                    )?,
                );
                meta.policy = Some(policy.reference.clone());
                if !meta.interval.contains(self.clock().effective_time())
                    || !policy.conditions_allow(
                        record
                            .body()
                            .ok_or(orven_lifecycle::LifecycleError::Invalid)?,
                    )?
                {
                    meta.state = orven_lifecycle::LifecycleState::Pending;
                }
                self.save_lifecycle(collection, record.identity().record(), &mut meta, cancel)?;
            }
            cursor = batch.next;
            if cursor.is_none() {
                break;
            }
        }
        self.persist_lifecycle_clock(cancel)?;
        Ok((self, policy))
    }
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn lifecycle_policy_version(
        &self,
        collection: &CollectionId,
        reference: &PolicyReference,
        cancel: &CancellationToken,
    ) -> Result<PolicyDefinition, TransactionError> {
        let data = crate::document_snapshot::snapshot_bytes(
            self.reader,
            self.root(),
            &lifecycle_root("policies")?,
            &policy_key(collection, reference),
            65536,
            cancel,
        )?
        .ok_or(orven_lifecycle::LifecycleError::Missing)?;
        let policy = PolicyDefinition::decode(&data)?;
        if &policy.reference != reference {
            return Err(orven_lifecycle::LifecycleError::Conflict.into());
        }
        Ok(policy)
    }
    pub fn lifecycle_policy(
        &self,
        collection: &CollectionId,
        cancel: &CancellationToken,
    ) -> Result<Option<PolicyDefinition>, TransactionError> {
        let reference = crate::document_snapshot::snapshot_bytes(
            self.reader,
            self.root(),
            &lifecycle_root("active_policy")?,
            collection.as_str().as_bytes(),
            65536,
            cancel,
        )?
        .map(|v| PolicyReference::decode(&v))
        .transpose()?;
        reference
            .map(|r| self.lifecycle_policy_version(collection, &r, cancel))
            .transpose()
    }
}
