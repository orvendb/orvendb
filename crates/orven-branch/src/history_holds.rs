use crate::catalog::inline;
use crate::encoding::{Decoder, Encoder};
use crate::{BranchCatalog, BranchError, CatalogEdit, HistoryOperation, HistoryRequirement};
use orven_core::{
    Revision, cancellation::CancellationToken, clock::Timestamp, page::PageReader,
    scope::SnapshotReference,
};
use orven_storage::tree::{LeafValue, Mutation, TraversalLimits};
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RetentionHold {
    pub snapshot: SnapshotReference,
    pub name: String,
    pub actor: String,
    pub reason: String,
    pub created_at: Timestamp,
}
pub(crate) fn hold_count_key(reference: &SnapshotReference) -> Vec<u8> {
    let mut key = vec![b'W'];
    key.extend_from_slice(reference.snapshot.as_str().as_bytes());
    key
}
fn prefix(reference: &SnapshotReference) -> Vec<u8> {
    let mut key = vec![b'K'];
    key.extend_from_slice(reference.snapshot.as_str().as_bytes());
    key.push(0);
    key
}
pub(crate) fn key(reference: &SnapshotReference, name: &str) -> Result<Vec<u8>, BranchError> {
    crate::checkpoint::checkpoint_key(name)?;
    let mut key = prefix(reference);
    key.extend_from_slice(name.as_bytes());
    Ok(key)
}
pub(crate) fn count(bytes: Option<Vec<u8>>) -> Result<u16, BranchError> {
    let count = bytes
        .map(|b| {
            b.as_slice()
                .try_into()
                .map(u16::from_be_bytes)
                .map_err(|_| BranchError::InvalidEncoding)
        })
        .transpose()?
        .unwrap_or(0);
    if count > 64 {
        return Err(BranchError::InvalidEncoding);
    }
    Ok(count)
}
impl RetentionHold {
    pub fn encode(&self) -> Result<Vec<u8>, BranchError> {
        key(&self.snapshot, &self.name)?;
        if self.actor.is_empty()
            || self.actor.len() > 128
            || self.reason.is_empty()
            || self.reason.len() > 512
            || self
                .actor
                .chars()
                .chain(self.reason.chars())
                .any(char::is_control)
        {
            return Err(BranchError::InvalidMetadata);
        }
        let mut e = Encoder::new(b"ORHH")?;
        e.text(self.snapshot.database.namespace.as_str())?;
        e.text(self.snapshot.database.database.as_str())?;
        e.text(self.snapshot.snapshot.as_str())?;
        e.raw(&self.snapshot.revision.to_bytes())?;
        e.text(&self.name)?;
        e.text(&self.actor)?;
        e.text(&self.reason)?;
        e.raw(&self.created_at.unix_micros().to_be_bytes())?;
        Ok(e.finish())
    }
    pub fn decode(bytes: &[u8]) -> Result<Self, BranchError> {
        let mut d = Decoder::new(bytes, b"ORHH")?;
        let database = orven_core::scope::DatabaseScope {
            namespace: d
                .text(128)?
                .parse()
                .map_err(|_| BranchError::InvalidEncoding)?,
            database: d
                .text(128)?
                .parse()
                .map_err(|_| BranchError::InvalidEncoding)?,
        };
        let snapshot = SnapshotReference {
            database,
            snapshot: d
                .text(128)?
                .parse()
                .map_err(|_| BranchError::InvalidEncoding)?,
            revision: Revision::try_from(d.raw(16)?).map_err(|_| BranchError::InvalidEncoding)?,
        };
        let name = d.text(64)?.into();
        let actor = d.text(128)?.into();
        let reason = d.text(512)?.into();
        let created_at = Timestamp::from_unix_micros(i64::from_be_bytes(
            d.raw(8)?
                .try_into()
                .map_err(|_| BranchError::InvalidEncoding)?,
        ));
        d.finish()?;
        let value = Self {
            snapshot,
            name,
            actor,
            reason,
            created_at,
        };
        value.encode()?;
        Ok(value)
    }
}
impl<R: PageReader + ?Sized> CatalogEdit<'_, '_, R> {
    pub fn place_history_hold(
        &mut self,
        reference: &SnapshotReference,
        name: &str,
        actor: &str,
        reason: &str,
        authorize: &mut dyn FnMut(&HistoryRequirement) -> bool,
        cancel: &CancellationToken,
    ) -> Result<RetentionHold, BranchError> {
        let hold = RetentionHold {
            snapshot: reference.clone(),
            name: name.into(),
            actor: actor.into(),
            reason: reason.into(),
            created_at: crate::ttl::wall_now()?,
        };
        let bytes = hold.encode()?;
        if !authorize(&HistoryRequirement {
            operation: HistoryOperation::PlaceHold,
            database: self.tree.base().database().clone(),
            snapshot: Some(reference.clone()),
            name: Some(name.into()),
        }) {
            return Err(BranchError::ScopeMismatch);
        }
        self.read_snapshot(reference, cancel)?
            .ok_or(BranchError::HistoryExpired)?;
        let key = key(reference, name)?;
        if self.tree.lookup(&key, cancel)?.is_some() {
            return Err(BranchError::DuplicateName);
        }
        let count_key = hold_count_key(reference);
        let count = count(inline(self.tree.lookup(&count_key, cancel)?)?)?;
        if count >= 64 {
            return Err(BranchError::RegistryLimit);
        }
        let value = (count + 1).to_be_bytes();
        let update = if self.tree.lookup(&count_key, cancel)?.is_some() {
            Mutation::Replace(&count_key, LeafValue::Inline(&value))
        } else {
            Mutation::Insert(&count_key, LeafValue::Inline(&value))
        };
        self.tree.apply_batch(
            &[Mutation::Insert(&key, LeafValue::Inline(&bytes)), update],
            cancel,
        )?;
        Ok(hold)
    }
    pub fn release_history_hold(
        &mut self,
        reference: &SnapshotReference,
        name: &str,
        authorize: &mut dyn FnMut(&HistoryRequirement) -> bool,
        cancel: &CancellationToken,
    ) -> Result<(), BranchError> {
        if reference.database != *self.tree.base().database() {
            return Err(BranchError::ScopeMismatch);
        }
        if !authorize(&HistoryRequirement {
            operation: HistoryOperation::ReleaseHold,
            database: self.tree.base().database().clone(),
            snapshot: Some(reference.clone()),
            name: Some(name.into()),
        }) {
            return Err(BranchError::ScopeMismatch);
        }
        let key = key(reference, name)?;
        let bytes = inline(self.tree.lookup(&key, cancel)?)?.ok_or(BranchError::MissingSnapshot)?;
        let hold = RetentionHold::decode(&bytes)?;
        if hold.snapshot != *reference || hold.name != name {
            return Err(BranchError::InvalidEncoding);
        }
        let count_key = hold_count_key(reference);
        let count = count(inline(self.tree.lookup(&count_key, cancel)?)?)?;
        if count == 0 {
            return Err(BranchError::InvalidEncoding);
        }
        let value = (count - 1).to_be_bytes();
        let update = if count == 1 {
            Mutation::Remove(&count_key)
        } else {
            Mutation::Replace(&count_key, LeafValue::Inline(&value))
        };
        self.tree
            .apply_batch(&[Mutation::Remove(&key), update], cancel)?;
        Ok(())
    }
}
impl<R: PageReader + ?Sized> BranchCatalog<'_, '_, R> {
    pub fn history_holds(
        &self,
        reference: &SnapshotReference,
        cancel: &CancellationToken,
    ) -> Result<Vec<RetentionHold>, BranchError> {
        if reference.database != *self.root().database() {
            return Err(BranchError::ScopeMismatch);
        }
        let mut holds = Vec::new();
        for entry in self
            .reader
            .range_prefix(
                self.root(),
                &prefix(reference),
                TraversalLimits::new(4096)?,
                cancel.clone(),
            )?
            .take(65)
        {
            let entry = entry?;
            let LeafValue::Inline(bytes) = entry.value.as_value() else {
                return Err(BranchError::InvalidEncoding);
            };
            let hold = RetentionHold::decode(bytes)?;
            if hold.snapshot != *reference
                || key(reference, &hold.name)? != entry.key
                || holds.len() >= 64
            {
                return Err(BranchError::InvalidEncoding);
            }
            holds.push(hold);
        }
        let count = count(inline(self.reader.lookup_root(
            self.root(),
            &hold_count_key(reference),
            cancel,
        )?)?)?;
        if usize::from(count) != holds.len() {
            return Err(BranchError::InvalidEncoding);
        }
        Ok(holds)
    }
}
