use crate::{
    DocumentSnapshot, Transaction, TransactionError,
    lifecycle_storage::{lifecycle_root, record_key},
};
use orven_core::{CollectionId, RecordId, cancellation::CancellationToken, page::PageReader};
use orven_lifecycle::{
    ClockMode, LifecycleCause, LifecycleError, LifecycleEvent, LifecycleState, LifecycleValue,
    RecordLifecycle,
};
use orven_storage::tree::{KeyRange, TraversalLimits};
pub(crate) fn event_key(collection: &CollectionId, id: &RecordId, sequence: u64) -> Vec<u8> {
    let mut key = record_key(collection.as_str(), id.as_str().as_bytes());
    key.push(0);
    key.extend_from_slice(&sequence.to_be_bytes());
    key
}
fn cause(before: Option<&RecordLifecycle>, after: &RecordLifecycle) -> LifecycleCause {
    let Some(before) = before else {
        return if after.policy.is_some() {
            LifecycleCause::PolicyBound
        } else {
            LifecycleCause::ValidityAssigned
        };
    };
    if after.state == LifecycleState::Deleted {
        return LifecycleCause::Deleted;
    }
    if before.policy != after.policy {
        return LifecycleCause::PolicyUpgraded;
    }
    if before.interval != after.interval {
        return LifecycleCause::Renewed;
    }
    if before.override_interval != after.override_interval {
        return LifecycleCause::OverrideChanged;
    }
    if before.state != after.state {
        return match after.state {
            LifecycleState::Enabled => {
                if before.state == LifecycleState::Suspended {
                    LifecycleCause::Reactivated
                } else {
                    LifecycleCause::Activated
                }
            }
            LifecycleState::Expired => LifecycleCause::Expired,
            LifecycleState::Suspended => LifecycleCause::Suspended,
            LifecycleState::Archived => LifecycleCause::Archived,
            LifecycleState::Deleted => LifecycleCause::Deleted,
            LifecycleState::Pending => LifecycleCause::DocumentChanged,
        };
    }
    LifecycleCause::DocumentChanged
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub(crate) fn append_lifecycle_event(
        &mut self,
        collection: &CollectionId,
        id: &RecordId,
        before: Option<&RecordLifecycle>,
        after: &RecordLifecycle,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        let event = LifecycleEvent {
            history_recorded: true,
            transaction: self.identity().id().as_str().into(),
            branch: self.identity().branch().id().as_str().into(),
            collection: collection.as_str().into(),
            record: id.as_str().into(),
            sequence: after.event_sequence,
            at_micros: self.clock().effective_time().unix_micros(),
            clock_mode: self
                .branch_clock(cancel)?
                .map_or(ClockMode::Authoritative, |c| c.mode()),
            from_state: before.map(|m| m.state),
            to_state: after.state,
            cause: cause(before, after),
            policy: after.policy.clone(),
            previous_policy: before.and_then(|m| m.policy.clone()),
            document_revision: after.document,
            lifecycle_revision: after.revision,
            previous_lifecycle_revision: before.map(|m| m.revision),
            reason: after.reason.clone(),
        };
        let key = event_key(collection, id, after.event_sequence);
        if self
            .read_bytes(&lifecycle_root("events")?, &key, 65536, cancel)?
            .is_some()
        {
            return Err(LifecycleError::Conflict.into());
        }
        let history = orven_lifecycle::LifecycleHistoryRecord {
            event: event.clone(),
            before: before.cloned(),
            after: after.clone(),
            policy: after
                .policy
                .as_ref()
                .map(|p| self.lifecycle_policy_version(collection, p, cancel))
                .transpose()?,
            previous_policy: before
                .and_then(|b| b.policy.as_ref())
                .map(|p| self.lifecycle_policy_version(collection, p, cancel))
                .transpose()?,
        };
        if self
            .read_bytes(&lifecycle_root("history")?, &key, 65536, cancel)?
            .is_some()
        {
            return Err(LifecycleError::Conflict.into());
        }
        self.stage_internal(
            &lifecycle_root("history")?,
            &key,
            Some(&history.encode()?),
            cancel,
        )?;
        self.stage_internal(
            &lifecycle_root("events")?,
            &key,
            Some(&event.encode()?),
            cancel,
        )
    }
}
pub struct LifecycleEventPage {
    pub events: Vec<LifecycleEvent>,
    pub next_after: Option<u64>,
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn lifecycle_events(
        &self,
        collection: &CollectionId,
        id: &RecordId,
        after: u64,
        maximum: usize,
        cancel: &CancellationToken,
    ) -> Result<LifecycleEventPage, TransactionError> {
        if maximum == 0 || maximum > 256 {
            return Err(LifecycleError::Limit.into());
        }
        let mut events = Vec::new();
        let empty = || LifecycleEventPage {
            events: Vec::new(),
            next_after: None,
        };
        if after == u64::MAX {
            return Ok(empty());
        }
        let Some(root) = orven_catalog::CatalogRoots::lookup(
            self.reader,
            self.root(),
            &lifecycle_root("events")?,
            cancel,
        )?
        else {
            return Ok(empty());
        };
        let lower = event_key(collection, id, after);
        let upper = event_key(collection, id, u64::MAX);
        let range = self.reader.range_bounded(
            &root,
            KeyRange::new(
                std::ops::Bound::Excluded(lower.as_slice()),
                std::ops::Bound::Included(upper.as_slice()),
            )?,
            TraversalLimits::new(65536)?,
            cancel.clone(),
        )?;
        let mut bytes = 0usize;
        for entry in range {
            cancel.check()?;
            let entry = entry?;
            if events.len() == maximum {
                return Ok(LifecycleEventPage {
                    next_after: events.last().map(|e: &LifecycleEvent| e.sequence),
                    events,
                });
            }
            let encoded = match entry.value.as_value() {
                orven_storage::tree::LeafValue::Inline(v) => v.to_vec(),
                orven_storage::tree::LeafValue::Overflow(d) => self.reader.read_overflow(
                    d,
                    orven_storage::tree::OverflowReadLimits::new(65536, d.page_count())?,
                    cancel,
                )?,
            };
            bytes = bytes
                .saturating_add(encoded.len().saturating_mul(3))
                .saturating_add(2048);
            if bytes > 4_194_304 {
                return Err(LifecycleError::Limit.into());
            }
            let event = LifecycleEvent::decode(&encoded)?;
            if event.collection != collection.as_str()
                || event.record != id.as_str()
                || entry.key != event_key(collection, id, event.sequence)
            {
                return Err(LifecycleError::Encoding.into());
            }
            events.try_reserve(1)?;
            events.push(event);
        }
        Ok(LifecycleEventPage {
            events,
            next_after: None,
        })
    }
}
