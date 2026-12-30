use orven_core::{cancellation::CancellationToken, clock::Timestamp, page::PageReader};
use orven_storage::tree::{KeyRange, LeafValue, Mutation, TraversalLimits};

use super::{
    BranchCatalog, BranchCatalogEntry, BranchError, BranchExpiration, BranchHead, BranchIdentity,
    BranchState, CatalogEdit, ExpirationPolicy,
    catalog::{branch_key, check_identity, inline},
    expiration::expiry_key,
};

pub(crate) fn wall_now() -> Result<Timestamp, BranchError> {
    let micros = match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
        Ok(duration) => {
            i64::try_from(duration.as_micros()).map_err(|_| BranchError::InvalidMetadata)?
        }
        Err(error) => i64::try_from(error.duration().as_micros())
            .ok()
            .and_then(i64::checked_neg)
            .ok_or(BranchError::InvalidMetadata)?,
    };
    Ok(Timestamp::from_unix_micros(micros))
}
impl BranchExpiration {
    pub fn permits_read(self, now: Timestamp) -> bool {
        self.at() > now || self.policy() == ExpirationPolicy::Seal
    }
    pub fn permits_write(self, now: Timestamp) -> bool {
        self.at() > now
    }
}
pub(crate) fn queue_key(identity: &BranchIdentity, at: Timestamp) -> Result<Vec<u8>, BranchError> {
    let mut key = Vec::new();
    key.try_reserve_exact(25)?;
    key.push(b'T');
    key.extend_from_slice(&((at.unix_micros() as u64) ^ (1u64 << 63)).to_be_bytes());
    key.extend_from_slice(&identity.bytes()?);
    Ok(key)
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExpirationAction {
    Sealed,
    Deleted,
    Stale,
}
pub struct ExpirationOutcome {
    pub identity: BranchIdentity,
    pub result: Result<ExpirationAction, BranchError>,
}
pub struct ExpirationRun {
    pub outcomes: Vec<ExpirationOutcome>,
    pub scan_error: Option<BranchError>,
}

impl<R: PageReader + ?Sized> CatalogEdit<'_, '_, R> {
    pub fn expiration(
        &mut self,
        identity: &BranchIdentity,
        cancel: &CancellationToken,
    ) -> Result<Option<BranchExpiration>, BranchError> {
        check_identity(self.tree.base(), identity)?;
        inline(self.tree.lookup(&expiry_key(identity)?, cancel)?)?
            .map(|bytes| BranchExpiration::decode(&bytes, identity))
            .transpose()
    }
    pub(crate) fn update_expiration(
        &mut self,
        identity: &BranchIdentity,
        expiration: Option<BranchExpiration>,
        cancel: &CancellationToken,
    ) -> Result<(), BranchError> {
        let old = self.expiration(identity, cancel)?;
        let key = expiry_key(identity)?;
        let old_queue = old.map(|old| queue_key(identity, old.at())).transpose()?;
        let new_queue = expiration
            .map(|new| queue_key(identity, new.at()))
            .transpose()?;
        let old_exists = if let Some(queue) = &old_queue {
            if let Some(bytes) = inline(self.tree.lookup(queue, cancel)?)? {
                if Some(BranchExpiration::decode(&bytes, identity)?) != old {
                    return Err(BranchError::InvalidEncoding);
                }
                true
            } else {
                false
            }
        } else {
            false
        };
        let bytes = expiration.map(|new| new.encode(identity)).transpose()?;
        let mut operations = Vec::new();
        operations.try_reserve_exact(4)?;
        if old_exists {
            operations.push(Mutation::Remove(
                old_queue.as_deref().ok_or(BranchError::InvalidEncoding)?,
            ));
        }
        if let Some(bytes) = &bytes {
            operations.push(if old.is_some() {
                Mutation::Replace(&key, LeafValue::Inline(bytes))
            } else {
                Mutation::Insert(&key, LeafValue::Inline(bytes))
            });
            let queue = new_queue.as_deref().ok_or(BranchError::InvalidEncoding)?;
            if !(old_exists && old_queue == new_queue) && self.tree.lookup(queue, cancel)?.is_some()
            {
                return Err(BranchError::InvalidEncoding);
            }
            operations.push(Mutation::Insert(queue, LeafValue::Inline(bytes)));
        } else if old.is_some() {
            operations.push(Mutation::Remove(&key));
        }
        let sequence = if old != expiration {
            Some(self.sequence_update(identity, cancel)?)
        } else {
            None
        };
        if let Some(sequence) = &sequence {
            operations.push(sequence.mutation());
        }
        self.tree.apply_batch(&operations, cancel)?;
        Ok(())
    }
    fn expire_one(
        &mut self,
        identity: &BranchIdentity,
        expiration: BranchExpiration,
        queue: &[u8],
        cancel: &CancellationToken,
    ) -> Result<ExpirationAction, BranchError> {
        let Some(queued) = inline(self.tree.lookup(queue, cancel)?)? else {
            return Ok(ExpirationAction::Stale);
        };
        if BranchExpiration::decode(&queued, identity)? != expiration {
            return Ok(ExpirationAction::Stale);
        }
        if self.expiration(identity, cancel)? != Some(expiration) {
            if self.tree.lookup(queue, cancel)?.is_some() {
                self.tree.remove(queue, cancel)?;
            }
            return Ok(ExpirationAction::Stale);
        }
        let entry = self
            .read_entry(identity, cancel)?
            .ok_or(BranchError::BranchMissing)?;
        let state = entry.metadata().state();
        let (target, increment) = match (expiration.policy(), state) {
            (ExpirationPolicy::Seal, BranchState::Active) => (BranchState::Sealed, 1),
            (
                ExpirationPolicy::Seal,
                BranchState::Sealed | BranchState::Promoting | BranchState::Promoted,
            ) => (state, 0),
            (
                ExpirationPolicy::Delete,
                BranchState::Active | BranchState::Sealed | BranchState::Promoted,
            ) => (BranchState::Deleted, 2),
            (ExpirationPolicy::Delete, BranchState::DeletionPending) => (BranchState::Deleted, 1),
            (_, BranchState::Deleted) => (state, 0),
            _ => return Err(BranchError::InvalidState),
        };
        let generation = entry
            .metadata()
            .head()
            .generation()
            .get()
            .checked_add(increment)
            .and_then(std::num::NonZeroU64::new)
            .ok_or(BranchError::SequenceExhausted)?;
        let replacement = BranchCatalogEntry::new(
            entry.metadata().updated(
                BranchHead::new(
                    entry.metadata().head().root().clone(),
                    entry.metadata().head().revision(),
                    generation,
                ),
                target,
            )?,
            entry.name(),
        )?;
        let descriptor = replacement.encode()?;
        let descriptor_key = branch_key(identity)?;
        let expiry = expiry_key(identity)?;
        let mut operations = Vec::new();
        operations.try_reserve_exact(4)?;
        if increment > 0 {
            operations.push(Mutation::Replace(
                &descriptor_key,
                LeafValue::Inline(&descriptor),
            ));
        }
        operations.push(Mutation::Remove(queue));
        if expiration.policy() == ExpirationPolicy::Delete || !target.is_readable() {
            operations.push(Mutation::Remove(&expiry));
        }
        let sequence = if increment > 0
            || expiration.policy() == ExpirationPolicy::Delete
            || !target.is_readable()
        {
            Some(self.sequence_update(identity, cancel)?)
        } else {
            None
        };
        if let Some(sequence) = &sequence {
            operations.push(sequence.mutation());
        }
        self.tree.apply_batch(&operations, cancel)?;
        Ok(if target == BranchState::Deleted {
            ExpirationAction::Deleted
        } else {
            ExpirationAction::Sealed
        })
    }
    pub fn process_expirations(
        &mut self,
        now: Timestamp,
        maximum: usize,
        cancel: &CancellationToken,
    ) -> Result<ExpirationRun, BranchError> {
        if maximum == 0 || maximum > 1024 {
            return Err(BranchError::InvalidLimit);
        }
        let mut upper = Vec::new();
        upper.try_reserve_exact(25)?;
        upper.push(b'T');
        upper.extend_from_slice(&((now.unix_micros() as u64) ^ (1u64 << 63)).to_be_bytes());
        upper.extend_from_slice(&[255; 16]);
        let reader = self.reader;
        let root = self.tree.base().clone();
        let bounds = KeyRange::inclusive(Some(b"T"), Some(&upper))?;
        let mut run = ExpirationRun {
            outcomes: Vec::new(),
            scan_error: None,
        };
        run.outcomes.try_reserve_exact(maximum)?;
        let range =
            match reader.range_bounded(&root, bounds, TraversalLimits::default(), cancel.clone()) {
                Ok(range) => range,
                Err(error) => {
                    run.scan_error = Some(error.into());
                    return Ok(run);
                }
            };
        for item in range.take(maximum) {
            let item = match item {
                Ok(item) => item,
                Err(error) => {
                    run.scan_error = Some(error.into());
                    break;
                }
            };
            let parsed = (|| {
                if item.key.len() != 25 {
                    return Err(BranchError::InvalidEncoding);
                }
                let identity = BranchIdentity::from_bytes(
                    root.store_id().clone(),
                    root.database().clone(),
                    item.key
                        .get(9..)
                        .ok_or(BranchError::InvalidEncoding)?
                        .try_into()
                        .map_err(|_| BranchError::InvalidEncoding)?,
                )?;
                let LeafValue::Inline(bytes) = item.value.as_value() else {
                    return Err(BranchError::InvalidEncoding);
                };
                let expiration = BranchExpiration::decode(bytes, &identity)?;
                if queue_key(&identity, expiration.at())? != item.key {
                    return Err(BranchError::InvalidEncoding);
                }
                Ok((identity, expiration))
            })();
            match parsed {
                Ok((identity, expiration)) => {
                    let result = self.expire_one(&identity, expiration, &item.key, cancel);
                    run.outcomes.push(ExpirationOutcome { identity, result });
                }
                Err(error) => {
                    run.scan_error = Some(error);
                    break;
                }
            }
        }
        Ok(run)
    }
    pub fn rebuild_expiration_queue(
        &mut self,
        cancel: &CancellationToken,
    ) -> Result<(), BranchError> {
        let reader = self.reader;
        let root = self.tree.base().clone();
        for item in reader.range_prefix(&root, b"E", TraversalLimits::default(), cancel.clone())? {
            let item = item?;
            if item.key.len() != 17 {
                return Err(BranchError::InvalidEncoding);
            }
            let identity = BranchIdentity::from_bytes(
                root.store_id().clone(),
                root.database().clone(),
                item.key
                    .get(1..)
                    .ok_or(BranchError::InvalidEncoding)?
                    .try_into()
                    .map_err(|_| BranchError::InvalidEncoding)?,
            )?;
            if let Some(expiration) = self.expiration(&identity, cancel)? {
                self.update_expiration(&identity, Some(expiration), cancel)?;
            }
        }
        Ok(())
    }
}

pub(crate) fn expirations<R: PageReader + ?Sized>(
    catalog: &BranchCatalog<'_, '_, R>,
    cancel: &CancellationToken,
) -> Result<std::collections::HashMap<[u8; 16], BranchExpiration>, BranchError> {
    let mut expirations = std::collections::HashMap::new();
    for item in catalog.reader.range_prefix(
        catalog.root(),
        b"E",
        TraversalLimits::default(),
        cancel.clone(),
    )? {
        let item = item?;
        if item.key.len() != 17 {
            return Err(BranchError::InvalidEncoding);
        }
        let id: [u8; 16] = item
            .key
            .get(1..)
            .ok_or(BranchError::InvalidEncoding)?
            .try_into()
            .map_err(|_| BranchError::InvalidEncoding)?;
        let identity = BranchIdentity::from_bytes(
            catalog.root().store_id().clone(),
            catalog.root().database().clone(),
            id,
        )?;
        let LeafValue::Inline(bytes) = item.value.as_value() else {
            return Err(BranchError::InvalidEncoding);
        };
        let expiration = BranchExpiration::decode(bytes, &identity)?;
        if catalog
            .read_entry(&identity, cancel)?
            .is_none_or(|entry| entry.metadata().kind() == super::BranchKind::Main)
        {
            return Err(BranchError::InvalidEncoding);
        }
        expirations.try_reserve(1)?;
        expirations.insert(id, expiration);
    }
    Ok(expirations)
}
