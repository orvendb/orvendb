use crate::{
    DocumentSnapshot, LifecycleOperation, LifecycleRequirement, Transaction, TransactionError,
    lifecycle_events::event_key, lifecycle_storage::lifecycle_root,
};
use orven_core::{
    CollectionId, RecordId, Revision, cancellation::CancellationToken, page::PageReader,
};
use orven_lifecycle::{EffectiveValidity, LifecycleError, LifecycleRetention, LifecycleValue};
pub struct LifecycleRetentionOptions {
    pub minimum_age_micros: u64,
    pub minimum_events: u32,
    pub retain_archived: bool,
}
pub struct LifecyclePruneReport {
    pub removed: usize,
    pub next_after: Option<u64>,
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn lifecycle_retention(
        &self,
        collection: &CollectionId,
        cancel: &CancellationToken,
    ) -> Result<Option<LifecycleRetention>, TransactionError> {
        crate::document_snapshot::snapshot_bytes(
            self.reader,
            self.root(),
            &lifecycle_root("retention")?,
            collection.as_str().as_bytes(),
            65536,
            cancel,
        )?
        .map(|v| LifecycleRetention::decode(&v).map_err(TransactionError::from))
        .transpose()
    }
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn configure_lifecycle_retention(
        mut self,
        collection: &CollectionId,
        expected: Option<Revision>,
        options: LifecycleRetentionOptions,
        authorize: &mut dyn FnMut(&LifecycleRequirement) -> bool,
        cancel: &CancellationToken,
    ) -> Result<(Self, LifecycleRetention), TransactionError> {
        let LifecycleRetentionOptions {
            minimum_age_micros,
            minimum_events,
            retain_archived,
        } = options;
        self.authorize_lifecycle(
            LifecycleOperation::RetainHistory,
            collection,
            None,
            authorize,
        )?;
        self.document_metadata(collection, cancel)?;
        let old = self
            .read_bytes(
                &lifecycle_root("retention")?,
                collection.as_str().as_bytes(),
                65536,
                cancel,
            )?
            .map(|v| LifecycleRetention::decode(&v))
            .transpose()?;
        if old.as_ref().map(|r| Revision::from_bytes(r.revision)) != expected {
            return Err(LifecycleError::Conflict.into());
        }
        if old.as_ref().is_some_and(|r| {
            minimum_age_micros < r.minimum_age_micros
                || minimum_events < r.minimum_events
                || r.retain_archived && !retain_archived
        }) {
            return Err(LifecycleError::Disallowed.into());
        }
        let retention = LifecycleRetention {
            minimum_age_micros,
            minimum_events,
            retain_archived,
            revision: crate::catalog::catalog_revision()?.to_bytes(),
        };
        retention.validate()?;
        self.persist_lifecycle_clock(cancel)?;
        self.stage_internal(
            &lifecycle_root("retention")?,
            collection.as_str().as_bytes(),
            Some(&retention.encode()?),
            cancel,
        )?;
        Ok((self, retention))
    }
    pub fn prune_lifecycle_history(
        mut self,
        collection: &CollectionId,
        id: &RecordId,
        after: u64,
        maximum: usize,
        authorize: &mut dyn FnMut(&LifecycleRequirement) -> bool,
        cancel: &CancellationToken,
    ) -> Result<(Self, LifecyclePruneReport), TransactionError> {
        self.authorize_lifecycle(
            LifecycleOperation::RetainHistory,
            collection,
            Some(id),
            authorize,
        )?;
        let retention = self
            .read_bytes(
                &lifecycle_root("retention")?,
                collection.as_str().as_bytes(),
                65536,
                cancel,
            )?
            .map(|v| LifecycleRetention::decode(&v))
            .transpose()?
            .ok_or(LifecycleError::Disallowed)?;
        let status = self
            .lifecycle_status(collection, id, cancel)?
            .ok_or(LifecycleError::Missing)?;
        if !matches!(
            status,
            EffectiveValidity::Expired | EffectiveValidity::Archived | EffectiveValidity::Deleted
        ) || status == EffectiveValidity::Archived && retention.retain_archived
        {
            return Err(LifecycleError::Disallowed.into());
        }
        let metadata = self
            .record_lifecycle(collection, id, cancel)?
            .ok_or(LifecycleError::Missing)?;
        let cutoff = self
            .clock()
            .effective_time()
            .unix_micros()
            .checked_sub(
                i64::try_from(retention.minimum_age_micros).map_err(|_| LifecycleError::Limit)?,
            )
            .ok_or(LifecycleError::Invalid)?;
        let keep_through = metadata
            .event_sequence
            .saturating_sub(u64::from(retention.minimum_events));
        let page = DocumentSnapshot::new(self.reader(), &self.pin)?
            .lifecycle_events(collection, id, after, maximum, cancel)?;
        let mut removed = 0;
        for event in page.events {
            if event.at_micros <= cutoff && event.sequence <= keep_through {
                let key = event_key(collection, id, event.sequence);
                self.stage_internal(&lifecycle_root("history")?, &key, None, cancel)?;
                self.stage_internal(&lifecycle_root("events")?, &key, None, cancel)?;
                removed += 1;
            }
        }
        self.persist_lifecycle_clock(cancel)?;
        Ok((
            self,
            LifecyclePruneReport {
                removed,
                next_after: page.next_after,
            },
        ))
    }
}
