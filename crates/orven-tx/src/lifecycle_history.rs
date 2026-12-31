use crate::{
    DocumentSnapshot, TransactionError, lifecycle_events::event_key,
    lifecycle_storage::lifecycle_root,
};
use orven_core::{CollectionId, RecordId, cancellation::CancellationToken, page::PageReader};
use orven_lifecycle::{
    LifecycleError, LifecycleEvent, LifecycleHistoryRecord, LifecycleValue, PolicyDefinition,
};
pub struct LifecycleHistoryEntry {
    pub event: LifecycleEvent,
    pub metadata: Option<LifecycleHistoryRecord>,
    pub original_policy: Option<PolicyDefinition>,
}
pub struct LifecycleHistoryPage {
    pub entries: Vec<LifecycleHistoryEntry>,
    pub next_after: Option<u64>,
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn lifecycle_history(
        &self,
        collection: &CollectionId,
        id: &RecordId,
        after: u64,
        maximum: usize,
        cancel: &CancellationToken,
    ) -> Result<LifecycleHistoryPage, TransactionError> {
        let page = self.lifecycle_events(collection, id, after, maximum, cancel)?;
        let mut entries = Vec::new();
        let mut bytes = 0usize;
        for event in page.events {
            let encoded = crate::document_snapshot::snapshot_bytes(
                self.reader,
                self.root(),
                &lifecycle_root("history")?,
                &event_key(collection, id, event.sequence),
                65536,
                cancel,
            )?;
            bytes = bytes
                .saturating_add(encoded.as_ref().map_or(0, |v| v.len().saturating_mul(4)))
                .saturating_add(4096);
            if bytes > 4_194_304 {
                return Err(LifecycleError::Limit.into());
            }
            let metadata = encoded
                .map(|v| LifecycleHistoryRecord::decode(&v))
                .transpose()?;
            if metadata.as_ref().is_some_and(|h| h.event != event)
                || event.history_recorded && metadata.is_none()
            {
                return Err(LifecycleError::Encoding.into());
            }
            let original_policy = event
                .policy
                .as_ref()
                .map(|p| self.lifecycle_policy_version(collection, p, cancel))
                .transpose()?;
            entries.try_reserve(1)?;
            entries.push(LifecycleHistoryEntry {
                event,
                metadata,
                original_policy,
            });
        }
        Ok(LifecycleHistoryPage {
            entries,
            next_after: page.next_after,
        })
    }
}
