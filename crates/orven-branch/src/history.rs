use crate::catalog::{check_identity, inline};
use crate::encoding::{Decoder, Encoder};
use crate::{BranchCatalog, BranchError, BranchHead, BranchIdentity, CatalogEdit, CatalogSnapshot};
use orven_core::{
    cancellation::CancellationToken, clock::Timestamp, page::PageReader, scope::SnapshotReference,
};
use orven_storage::tree::LeafValue;
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommitHistory {
    pub snapshot: CatalogSnapshot,
    pub generation: u64,
    pub recorded_at: Option<Timestamp>,
    pub parent: Option<SnapshotReference>,
    pub expired: bool,
}
pub(crate) fn history_key(
    branch: &BranchIdentity,
    generation: u64,
) -> Result<Vec<u8>, BranchError> {
    let mut key = vec![b'H'];
    key.extend_from_slice(&branch.bytes()?);
    key.extend_from_slice(&generation.to_be_bytes());
    Ok(key)
}
impl CommitHistory {
    pub fn encode(&self) -> Result<Vec<u8>, BranchError> {
        if self.generation == 0 {
            return Err(BranchError::InvalidEncoding);
        }
        let mut e = Encoder::new(b"ORHI")?;
        e.blob(&self.snapshot.encode()?)?;
        e.raw(&self.generation.to_be_bytes())?;
        match self.recorded_at {
            Some(t) => {
                e.raw(&[1])?;
                e.raw(&t.unix_micros().to_be_bytes())?;
            }
            None => e.raw(&[0])?,
        }
        e.raw(&[u8::from(self.expired)])?;
        if let Some(parent) = &self.parent {
            if parent.database != *self.snapshot.root().database() {
                return Err(BranchError::ScopeMismatch);
            }
            e.raw(&[1])?;
            e.text(parent.snapshot.as_str())?;
            e.raw(&parent.revision.to_bytes())?;
        } else {
            e.raw(&[0])?;
        }
        Ok(e.finish())
    }
    pub fn decode(bytes: &[u8]) -> Result<Self, BranchError> {
        let mut d = Decoder::new(bytes, b"ORHI")?;
        let snapshot = CatalogSnapshot::decode(d.blob(4096)?)?;
        let generation = u64::from_be_bytes(
            d.raw(8)?
                .try_into()
                .map_err(|_| BranchError::InvalidEncoding)?,
        );
        let recorded_at = match d.raw(1)? {
            [0] => None,
            [1] => Some(Timestamp::from_unix_micros(i64::from_be_bytes(
                d.raw(8)?
                    .try_into()
                    .map_err(|_| BranchError::InvalidEncoding)?,
            ))),
            _ => return Err(BranchError::InvalidEncoding),
        };
        let expired = match d.raw(1)? {
            [0] => false,
            [1] => true,
            _ => return Err(BranchError::InvalidEncoding),
        };
        let parent = match d.raw(1)? {
            [0] => None,
            [1] => Some(SnapshotReference {
                database: snapshot.root().database().clone(),
                snapshot: d
                    .text(128)?
                    .parse()
                    .map_err(|_| BranchError::InvalidEncoding)?,
                revision: orven_core::Revision::try_from(d.raw(16)?)
                    .map_err(|_| BranchError::InvalidEncoding)?,
            }),
            _ => return Err(BranchError::InvalidEncoding),
        };
        d.finish()?;
        let entry = Self {
            snapshot,
            generation,
            recorded_at,
            parent,
            expired,
        };
        entry.encode()?;
        Ok(entry)
    }
}
impl<R: PageReader + ?Sized> BranchCatalog<'_, '_, R> {
    pub fn history_generation(
        &self,
        branch: &BranchIdentity,
        generation: u64,
        cancel: &CancellationToken,
    ) -> Result<Option<CommitHistory>, BranchError> {
        check_identity(self.root(), branch)?;
        let value = inline(self.reader.lookup_root(
            self.root(),
            &history_key(branch, generation)?,
            cancel,
        )?)?
        .map(|b| CommitHistory::decode(&b))
        .transpose()?;
        if value
            .as_ref()
            .is_some_and(|v| v.snapshot.source_branch() != branch || v.generation != generation)
        {
            return Err(BranchError::InvalidEncoding);
        }
        Ok(value)
    }
}
impl<R: PageReader + ?Sized> CatalogEdit<'_, '_, R> {
    pub(crate) fn record_history_head(
        &mut self,
        branch: &BranchIdentity,
        head: &BranchHead,
        at: Option<Timestamp>,
        parent: Option<SnapshotReference>,
        cancel: &CancellationToken,
    ) -> Result<CommitHistory, BranchError> {
        let key = history_key(branch, head.generation().get())?;
        if let Some(bytes) = inline(self.tree.lookup(&key, cancel)?)? {
            let entry = CommitHistory::decode(&bytes)?;
            if entry.snapshot.source_branch() != branch
                || entry.snapshot.root() != head.root()
                || entry.snapshot.reference().revision != head.revision()
            {
                return Err(BranchError::InvalidEncoding);
            }
            self.index_history(&entry, cancel)?;
            return Ok(entry);
        }
        let revision_key = crate::history_index::revision_key(branch, head.revision())?;
        if let Some(bytes) = inline(self.tree.lookup(&revision_key, cancel)?)? {
            let generation = u64::from_be_bytes(
                bytes
                    .as_slice()
                    .try_into()
                    .map_err(|_| BranchError::InvalidEncoding)?,
            );
            let key = history_key(branch, generation)?;
            let entry = CommitHistory::decode(
                &inline(self.tree.lookup(&key, cancel)?)?.ok_or(BranchError::InvalidEncoding)?,
            )?;
            if entry.expired
                || entry.generation > head.generation().get()
                || entry.snapshot.source_branch() != branch
                || entry.snapshot.root() != head.root()
                || entry.snapshot.reference().revision != head.revision()
            {
                return Err(BranchError::InvalidEncoding);
            }
            return Ok(entry);
        }
        let mut entropy = [0; 16];
        getrandom::fill(&mut entropy).map_err(BranchError::Entropy)?;
        let reference = SnapshotReference {
            database: branch.database().clone(),
            snapshot: format!("ss_{:032x}", u128::from_be_bytes(entropy))
                .parse()
                .map_err(|_| BranchError::InvalidSnapshot)?,
            revision: head.revision(),
        };
        let snapshot = CatalogSnapshot::new(branch.clone(), reference, head.root().clone())?;
        self.record_snapshot(&snapshot, cancel)?;
        let entry = CommitHistory {
            snapshot,
            generation: head.generation().get(),
            recorded_at: at,
            parent,
            expired: false,
        };
        self.tree
            .insert(&key, LeafValue::Inline(&entry.encode()?), cancel)?;
        self.index_history(&entry, cancel)?;
        Ok(entry)
    }
}
