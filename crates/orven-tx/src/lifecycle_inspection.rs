use crate::{DocumentSnapshot, LifecycleReadTime, Transaction, TransactionError};
use orven_core::{
    CollectionId, RecordId, cancellation::CancellationToken, page::PageReader,
    value::DocumentValue as V,
};
use orven_lifecycle::{EffectiveValidity, RecordLifecycle};
use std::collections::BTreeMap;
fn details(
    status: EffectiveValidity,
    meta: Option<&RecordLifecycle>,
    cause: Option<orven_lifecycle::LifecycleCause>,
    at: i64,
    state: Option<&orven_state::RecordState>,
) -> V {
    let mut fields = BTreeMap::from([
        (
            "businessState".into(),
            state.map_or(V::Null, |s| V::String(s.state.as_str().into())),
        ),
        (
            "businessStateRevision".into(),
            state.map_or(V::Null, |s| {
                V::String(orven_core::Revision::from_bytes(s.revision).to_string())
            }),
        ),
        (
            "stateVersion".into(),
            state.map_or(V::Null, |s| V::Unsigned(s.binding.policy.version())),
        ),
        ("status".into(), V::String(format!("{status:?}"))),
        ("valid".into(), V::Boolean(status.is_active())),
        ("atMicros".into(), V::Integer(at)),
    ]);
    if let Some(meta) = meta {
        fields.insert("state".into(), V::String(format!("{:?}", meta.state)));
        fields.insert("revision".into(), V::String(meta.revision().to_string()));
        fields.insert(
            "validFrom".into(),
            meta.effective_interval()
                .start()
                .map_or(V::Null, V::Timestamp),
        );
        fields.insert(
            "validUntil".into(),
            meta.effective_interval()
                .end()
                .map_or(V::Null, V::Timestamp),
        );
        fields.insert(
            "reason".into(),
            meta.reason
                .as_ref()
                .map_or(V::Null, |s| V::String(s.clone())),
        );
        fields.insert(
            "cause".into(),
            cause.map_or(V::Null, |c| V::String(format!("{c:?}"))),
        );
        fields.insert(
            "policy".into(),
            meta.policy.as_ref().map_or(V::Null, |p| {
                V::Object(BTreeMap::from([
                    ("id".into(), V::String(p.id().as_str().into())),
                    ("version".into(), V::Unsigned(p.version())),
                    ("revision".into(), V::String(p.revision().to_string())),
                ]))
            }),
        );
    }
    V::Object(fields)
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn lifecycle_inspection(
        &self,
        collection: &CollectionId,
        id: &RecordId,
        time: &LifecycleReadTime,
        cancel: &CancellationToken,
    ) -> Result<Option<V>, TransactionError> {
        let Some(status) = self.lifecycle_status(collection, id, time, cancel)? else {
            return Ok(None);
        };
        let meta = self.record_lifecycle(collection, id, cancel)?;
        let cause = if let Some(meta) = &meta {
            self.lifecycle_events(
                collection,
                id,
                meta.event_sequence.saturating_sub(1),
                1,
                cancel,
            )?
            .events
            .first()
            .map(|e| e.cause)
        } else {
            None
        };
        Ok(Some(details(
            status,
            meta.as_ref(),
            cause,
            time.context().effective_time().unix_micros(),
            self.record_state(collection, id, cancel)?.as_ref(),
        )))
    }
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn lifecycle_inspection(
        &mut self,
        collection: &CollectionId,
        id: &RecordId,
        cancel: &CancellationToken,
    ) -> Result<Option<V>, TransactionError> {
        let Some(status) = self.lifecycle_status(collection, id, cancel)? else {
            return Ok(None);
        };
        let meta = self.record_lifecycle(collection, id, cancel)?;
        let cause = if let Some(meta) = &meta {
            use orven_lifecycle::LifecycleValue;
            self.read_bytes(
                &crate::lifecycle_root("events")?,
                &crate::lifecycle_events::event_key(collection, id, meta.event_sequence),
                65536,
                cancel,
            )?
            .map(|v| orven_lifecycle::LifecycleEvent::decode(&v))
            .transpose()?
            .map(|e| e.cause)
        } else {
            None
        };
        Ok(Some(details(
            status,
            meta.as_ref(),
            cause,
            self.clock().effective_time().unix_micros(),
            self.record_state(collection, id, cancel)?.as_ref(),
        )))
    }
}
