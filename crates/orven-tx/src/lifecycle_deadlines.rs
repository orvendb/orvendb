use crate::{DocumentSnapshot, Transaction, TransactionError, lifecycle_storage::lifecycle_root};
use orven_core::{
    CollectionId, RecordId, cancellation::CancellationToken, clock::Timestamp, page::PageReader,
};
use orven_lifecycle::{LifecycleError, LifecycleState, LifecycleValue, RecordLifecycle};
use orven_storage::tree::{KeyRange, TraversalLimits};
use std::ops::Bound;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeadlineKind {
    Activation,
    Expiration,
}
impl DeadlineKind {
    pub(crate) fn root(self) -> &'static str {
        match self {
            Self::Activation => "activation",
            Self::Expiration => "expiration",
        }
    }
}
#[derive(Clone)]
pub struct DeadlineCursor {
    root: orven_storage::tree::TreeRoot,
    branch: orven_branch::BranchIdentity,
    kind: DeadlineKind,
    through: Timestamp,
    after: Vec<u8>,
}
pub struct DeadlineEntry {
    pub collection: CollectionId,
    pub record: RecordId,
    pub metadata: RecordLifecycle,
    pub due: Timestamp,
}
pub struct DeadlinePage {
    pub entries: Vec<DeadlineEntry>,
    pub next: Option<DeadlineCursor>,
}
pub(crate) fn deadline_key(at: Timestamp, collection: &CollectionId, id: &RecordId) -> Vec<u8> {
    let mut key = ((at.unix_micros() as u64) ^ (1u64 << 63))
        .to_be_bytes()
        .to_vec();
    key.extend_from_slice(collection.as_str().as_bytes());
    key.push(0);
    key.extend_from_slice(id.as_str().as_bytes());
    key
}
pub(crate) fn deadline(meta: &RecordLifecycle, kind: DeadlineKind) -> Option<Timestamp> {
    if !matches!(
        meta.state,
        LifecycleState::Enabled | LifecycleState::Pending
    ) {
        return None;
    }
    match kind {
        DeadlineKind::Activation if meta.state == LifecycleState::Pending => {
            meta.effective_interval().start()
        }
        DeadlineKind::Expiration => meta.effective_interval().end(),
        _ => None,
    }
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub(crate) fn index_lifecycle_deadline(
        &mut self,
        kind: DeadlineKind,
        collection: &CollectionId,
        id: &RecordId,
        before: Option<&RecordLifecycle>,
        after: &RecordLifecycle,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        let root = lifecycle_root(kind.root())?;
        if let Some(at) = before.and_then(|m| deadline(m, kind)) {
            self.stage_internal(&root, &deadline_key(at, collection, id), None, cancel)?;
        }
        if let Some(at) = deadline(after, kind) {
            self.stage_internal(
                &root,
                &deadline_key(at, collection, id),
                Some(&after.encode()?),
                cancel,
            )?;
        }
        Ok(())
    }
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn lifecycle_deadlines(
        &self,
        kind: DeadlineKind,
        through: Timestamp,
        cursor: Option<&DeadlineCursor>,
        maximum: usize,
        cancel: &CancellationToken,
    ) -> Result<DeadlinePage, TransactionError> {
        if maximum == 0 || maximum > 256 {
            return Err(LifecycleError::Limit.into());
        }
        if cursor.is_some_and(|c| {
            !c.root.same_version(self.root())
                || &c.branch != self.branch()
                || c.kind != kind
                || c.through != through
        }) {
            return Err(LifecycleError::Denied.into());
        }
        let mut entries = Vec::new();
        let Some(root) = orven_catalog::CatalogRoots::lookup(
            self.reader,
            self.root(),
            &lifecycle_root(kind.root())?,
            cancel,
        )?
        else {
            return Ok(DeadlinePage {
                entries,
                next: None,
            });
        };
        let lower = cursor.map_or(Bound::Unbounded, |c| Bound::Excluded(c.after.as_slice()));
        let mut upper = ((through.unix_micros() as u64) ^ (1u64 << 63))
            .to_be_bytes()
            .to_vec();
        upper.extend_from_slice(&[255]);
        let range = self.reader.range_bounded(
            &root,
            KeyRange::new(lower, Bound::Included(upper.as_slice()))?,
            TraversalLimits::new(65536)?,
            cancel.clone(),
        )?;
        let mut last = None;
        let mut bytes = 0usize;
        for entry in range {
            cancel.check()?;
            let entry = entry?;
            if entries.len() == maximum {
                return Ok(DeadlinePage {
                    entries,
                    next: Some(DeadlineCursor {
                        root: self.root().clone(),
                        branch: self.branch().clone(),
                        kind,
                        through,
                        after: last.ok_or(LifecycleError::Encoding)?,
                    }),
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
            let metadata = RecordLifecycle::decode(&encoded)?;
            let suffix = entry.key.get(8..).ok_or(LifecycleError::Encoding)?;
            let split = suffix
                .iter()
                .position(|b| *b == 0)
                .ok_or(LifecycleError::Encoding)?;
            let collection: CollectionId =
                std::str::from_utf8(suffix.get(..split).ok_or(LifecycleError::Encoding)?)
                    .map_err(|_| LifecycleError::Encoding)?
                    .parse()
                    .map_err(|_| LifecycleError::Encoding)?;
            let record: RecordId =
                std::str::from_utf8(suffix.get(split + 1..).ok_or(LifecycleError::Encoding)?)
                    .map_err(|_| LifecycleError::Encoding)?
                    .parse()
                    .map_err(|_| LifecycleError::Encoding)?;
            let due = deadline(&metadata, kind).ok_or(LifecycleError::Encoding)?;
            if self
                .record_lifecycle(&collection, &record, cancel)?
                .as_ref()
                != Some(&metadata)
                || entry.key != deadline_key(due, &collection, &record)
            {
                return Err(LifecycleError::Encoding.into());
            }
            last = Some(entry.key.clone());
            entries.try_reserve(1)?;
            entries.push(DeadlineEntry {
                collection,
                record,
                metadata,
                due,
            });
        }
        Ok(DeadlinePage {
            entries,
            next: None,
        })
    }
}
