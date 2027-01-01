use orven_core::{cancellation::CancellationToken, page::PageReader, scope::SnapshotReference};
use orven_storage::{
    AllocationOwner, AppendAllocator,
    tree::{
        EditLimits, FrozenTree, LeafValue, LookupValue, Mutation, TreeEdit, TreeReader, TreeRoot,
    },
};

use super::{
    BranchCatalogEntry, BranchError, BranchIdentity, BranchKind, CatalogSnapshot,
    encoding::{Decoder, Encoder},
};

pub(crate) const STATE_KEY: &[u8] = b"Q";
pub(crate) fn branch_key(identity: &BranchIdentity) -> Result<Vec<u8>, BranchError> {
    let mut key = Vec::new();
    key.try_reserve_exact(17)?;
    key.push(b'B');
    key.extend_from_slice(&identity.bytes()?);
    Ok(key)
}
pub(crate) fn name_key(name: &str) -> Result<Vec<u8>, BranchError> {
    let mut key = Vec::new();
    key.try_reserve_exact(name.len() + 1)?;
    key.push(b'N');
    key.extend_from_slice(name.as_bytes());
    Ok(key)
}
pub(crate) fn snapshot_key(reference: &SnapshotReference) -> Result<Vec<u8>, BranchError> {
    let mut key = Vec::new();
    key.try_reserve_exact(reference.snapshot.as_str().len() + 1)?;
    key.push(b'S');
    key.extend_from_slice(reference.snapshot.as_str().as_bytes());
    Ok(key)
}
pub(crate) fn order_key(order: u64) -> [u8; 9] {
    let mut key = [0; 9];
    if let Some(first) = key.first_mut() {
        *first = b'O';
    }
    if let Some(bytes) = key.get_mut(1..) {
        bytes.copy_from_slice(&order.to_be_bytes());
    }
    key
}

#[derive(Clone)]
pub(crate) struct CatalogState {
    pub(crate) maximum_order: u64,
    pub(crate) main: Option<[u8; 16]>,
    pub(crate) exists: bool,
}
impl CatalogState {
    fn check_entry(&self, entry: BranchCatalogEntry) -> Result<BranchCatalogEntry, BranchError> {
        let metadata = entry.metadata();
        if metadata.creation_order().get() > self.maximum_order
            || ((metadata.kind() == BranchKind::Main)
                != (self.main == Some(metadata.identity().bytes()?)))
        {
            return Err(BranchError::InvalidEncoding);
        }
        Ok(entry)
    }
    fn initial() -> Self {
        Self {
            maximum_order: 0,
            main: None,
            exists: false,
        }
    }
    fn encode(&self, root: &TreeRoot) -> Result<Vec<u8>, BranchError> {
        let mut encoder = Encoder::new(b"ORBC")?;
        encoder.text(root.store_id().as_str())?;
        encoder.text(root.database().namespace.as_str())?;
        encoder.text(root.database().database.as_str())?;
        encoder.raw(&self.maximum_order.to_le_bytes())?;
        if let Some(main) = self.main {
            encoder.raw(&[1])?;
            encoder.raw(&main)?;
        } else {
            encoder.raw(&[0])?;
        }
        Ok(encoder.finish())
    }
    fn decode(bytes: &[u8], root: &TreeRoot) -> Result<Self, BranchError> {
        let mut decoder = Decoder::new(bytes, b"ORBC")?;
        if decoder.text(128)? != root.store_id().as_str()
            || decoder.text(128)? != root.database().namespace.as_str()
            || decoder.text(128)? != root.database().database.as_str()
        {
            return Err(BranchError::ScopeMismatch);
        }
        let maximum_order = u64::from_le_bytes(
            decoder
                .raw(8)?
                .try_into()
                .map_err(|_| BranchError::InvalidEncoding)?,
        );
        let main = match decoder.raw(1)? {
            [0] => None,
            [1] => Some(
                decoder
                    .raw(16)?
                    .try_into()
                    .map_err(|_| BranchError::InvalidEncoding)?,
            ),
            _ => return Err(BranchError::InvalidEncoding),
        };
        decoder.finish()?;
        if maximum_order == 0 || main.is_none() {
            return Err(BranchError::InvalidEncoding);
        }
        Ok(Self {
            maximum_order,
            main,
            exists: true,
        })
    }
}

pub(crate) fn inline(value: Option<LookupValue>) -> Result<Option<Vec<u8>>, BranchError> {
    match value {
        None => Ok(None),
        Some(LookupValue::Inline(bytes)) => Ok(Some(bytes.into_vec())),
        Some(LookupValue::Overflow(_)) => Err(BranchError::InvalidEncoding),
    }
}
pub(crate) fn check_identity(
    root: &TreeRoot,
    identity: &BranchIdentity,
) -> Result<(), BranchError> {
    if root.store_id() != identity.store_id() || root.database() != identity.database() {
        Err(BranchError::ScopeMismatch)
    } else {
        Ok(())
    }
}
pub(crate) fn decode_entry(
    root: &TreeRoot,
    identity: &BranchIdentity,
    bytes: &[u8],
) -> Result<BranchCatalogEntry, BranchError> {
    let entry = BranchCatalogEntry::decode(bytes)?;
    check_identity(root, entry.metadata().identity())?;
    if entry.metadata().head().root().page_size() != root.page_size() {
        return Err(BranchError::InvalidEncoding);
    }
    if entry.metadata().identity() != identity {
        return Err(BranchError::InvalidEncoding);
    }
    Ok(entry)
}

pub struct BranchCatalog<'reader, 'source, R: PageReader + ?Sized> {
    pub(crate) reader: &'reader TreeReader<'source, R>,
    pub(crate) root: TreeRoot,
    pub(crate) state: CatalogState,
}
impl<'reader, 'source, R: PageReader + ?Sized> BranchCatalog<'reader, 'source, R> {
    pub fn open(
        reader: &'reader TreeReader<'source, R>,
        root: &TreeRoot,
        cancel: &CancellationToken,
    ) -> Result<Self, BranchError> {
        let state = match inline(reader.lookup_root(root, STATE_KEY, cancel)?)? {
            Some(bytes) => CatalogState::decode(&bytes, root)?,
            None if root.local().is_empty() => CatalogState::initial(),
            None => return Err(BranchError::InvalidEncoding),
        };
        Ok(Self {
            reader,
            root: root.clone(),
            state,
        })
    }
    pub fn root(&self) -> &TreeRoot {
        &self.root
    }
    pub fn read_entry(
        &self,
        identity: &BranchIdentity,
        cancel: &CancellationToken,
    ) -> Result<Option<BranchCatalogEntry>, BranchError> {
        check_identity(&self.root, identity)?;
        inline(
            self.reader
                .lookup_root(&self.root, &branch_key(identity)?, cancel)?,
        )?
        .map(|bytes| {
            self.state
                .check_entry(decode_entry(&self.root, identity, &bytes)?)
        })
        .transpose()
    }
    pub fn read_snapshot(
        &self,
        reference: &SnapshotReference,
        cancel: &CancellationToken,
    ) -> Result<Option<CatalogSnapshot>, BranchError> {
        if &reference.database != self.root.database() {
            return Err(BranchError::ScopeMismatch);
        }
        let bytes = inline(self.reader.lookup_root(
            &self.root,
            &snapshot_key(reference)?,
            cancel,
        )?)?;
        bytes
            .map(|bytes| {
                let snapshot = CatalogSnapshot::decode(&bytes)?;
                check_identity(&self.root, snapshot.source_branch())?;
                if snapshot.root().page_size() != self.root.page_size() {
                    return Err(BranchError::InvalidEncoding);
                }
                if snapshot.reference() != reference {
                    return Err(BranchError::InvalidSnapshot);
                }
                Ok(snapshot)
            })
            .transpose()
    }
    pub fn edit(
        &self,
        owner: AllocationOwner,
        limits: EditLimits,
        cancel: &CancellationToken,
    ) -> Result<CatalogEdit<'reader, 'source, R>, BranchError> {
        let reader: &'reader TreeReader<'source, R> = self.reader;
        Ok(CatalogEdit {
            history_retention_lock: None,
            snapshot_releases: 0,
            guards: Vec::new(),
            reader,
            tree: reader.edit(&self.root, owner, limits, cancel)?,
            state: self.state.clone(),
        })
    }
}

pub struct CatalogEdit<'reader, 'source, R: PageReader + ?Sized> {
    pub(crate) history_retention_lock: Option<crate::HistoryRetention>,
    pub(crate) snapshot_releases: usize,
    pub(crate) guards: Vec<super::RootPin>,
    pub(crate) reader: &'reader TreeReader<'source, R>,
    pub(crate) tree: TreeEdit<'reader, 'source, R>,
    pub(crate) state: CatalogState,
}
impl<R: PageReader + ?Sized> CatalogEdit<'_, '_, R> {
    pub(crate) fn entry_by_name(
        &mut self,
        name: &str,
        cancel: &CancellationToken,
    ) -> Result<Option<BranchCatalogEntry>, BranchError> {
        super::validate_branch_name(name)?;
        let Some(bytes) = inline(self.tree.lookup(&name_key(name)?, cancel)?)? else {
            return Ok(None);
        };
        let identity = BranchIdentity::from_bytes(
            self.tree.base().store_id().clone(),
            self.tree.base().database().clone(),
            bytes
                .as_slice()
                .try_into()
                .map_err(|_| BranchError::InvalidEncoding)?,
        )?;
        let entry = self
            .read_entry(&identity, cancel)?
            .ok_or(BranchError::InvalidEncoding)?;
        if entry.name() != name {
            return Err(BranchError::InvalidEncoding);
        }
        Ok(Some(entry))
    }
    pub fn base(&self) -> &TreeRoot {
        self.tree.base()
    }
    pub fn next_creation_order(&self) -> Result<std::num::NonZeroU64, BranchError> {
        self.state
            .maximum_order
            .checked_add(1)
            .and_then(std::num::NonZeroU64::new)
            .ok_or(BranchError::SequenceExhausted)
    }
    pub fn read_entry(
        &mut self,
        identity: &BranchIdentity,
        cancel: &CancellationToken,
    ) -> Result<Option<BranchCatalogEntry>, BranchError> {
        check_identity(self.tree.base(), identity)?;
        inline(self.tree.lookup(&branch_key(identity)?, cancel)?)?
            .map(|bytes| {
                self.state
                    .check_entry(decode_entry(self.tree.base(), identity, &bytes)?)
            })
            .transpose()
    }
    pub fn record_snapshot(
        &mut self,
        snapshot: &CatalogSnapshot,
        cancel: &CancellationToken,
    ) -> Result<(), BranchError> {
        check_identity(self.tree.base(), snapshot.source_branch())?;
        let source = self
            .read_entry(snapshot.source_branch(), cancel)?
            .ok_or(BranchError::MissingParent)?;
        if !source
            .metadata()
            .head()
            .root()
            .same_version(snapshot.root())
            || source.metadata().head().revision() != snapshot.reference().revision
        {
            return Err(BranchError::InvalidSnapshot);
        }
        let key = snapshot_key(snapshot.reference())?;
        if let Some(bytes) = inline(self.tree.lookup(&key, cancel)?)? {
            return if CatalogSnapshot::decode(&bytes)? == *snapshot {
                Ok(())
            } else {
                Err(BranchError::DuplicateSnapshot)
            };
        }
        let bytes = snapshot.encode()?;
        self.tree.insert(&key, LeafValue::Inline(&bytes), cancel)?;
        Ok(())
    }
    pub fn insert_entry(
        &mut self,
        entry: &BranchCatalogEntry,
        maximum_ancestor_reads: usize,
        cancel: &CancellationToken,
    ) -> Result<(), BranchError> {
        cancel.check()?;
        let metadata = entry.metadata();
        self.check_capacity(1, cancel)?;
        check_identity(self.tree.base(), metadata.identity())?;
        if metadata.head().root().page_size() != self.tree.base().page_size() {
            return Err(BranchError::InvalidMetadata);
        }
        if self.read_entry(metadata.identity(), cancel)?.is_some() {
            return Err(BranchError::DuplicateBranch);
        }
        if self.entry_by_name(entry.name(), cancel)?.is_some() {
            return Err(BranchError::DuplicateName);
        }
        if metadata.creation_order() != self.next_creation_order()? {
            return Err(BranchError::InvalidMetadata);
        }
        match metadata.kind() {
            BranchKind::Main if self.state.main.is_some() => {
                return Err(BranchError::ProtectedMain);
            }
            BranchKind::Working if self.state.main.is_none() => {
                return Err(BranchError::MissingMain);
            }
            _ => (),
        }
        let depth = self.insertion_depth(metadata, maximum_ancestor_reads, cancel)?;
        if let Some(reference) = metadata.lineage().base() {
            let bytes = inline(self.tree.lookup(&snapshot_key(reference)?, cancel)?)?
                .ok_or(BranchError::MissingSnapshot)?;
            CatalogSnapshot::decode(&bytes)?.check_base(metadata)?;
        }
        let mut state = self.state.clone();
        state.maximum_order = metadata.creation_order().get();
        if metadata.kind() == BranchKind::Main {
            state.main = Some(metadata.identity().bytes()?);
        }
        let marker = state.encode(self.tree.base())?;
        let descriptor = entry.encode()?;
        let id = metadata.identity().bytes()?;
        let branch_key = branch_key(metadata.identity())?;
        let name_key = name_key(entry.name())?;
        let order_key = order_key(metadata.creation_order().get());
        let depth_key = super::depth::depth_key(metadata.identity())?;
        let depth = depth.to_le_bytes();
        let sequence_key = super::sequence::sequence_key(metadata.identity())?;
        let sequence = 1u64.to_le_bytes();
        self.tree.apply_batch(
            &[
                Mutation::Insert(&depth_key, LeafValue::Inline(&depth)),
                Mutation::Insert(&sequence_key, LeafValue::Inline(&sequence)),
                Mutation::Insert(&branch_key, LeafValue::Inline(&descriptor)),
                Mutation::Insert(&name_key, LeafValue::Inline(&id)),
                Mutation::Insert(&order_key, LeafValue::Inline(&id)),
                if state.exists {
                    Mutation::Replace(STATE_KEY, LeafValue::Inline(&marker))
                } else {
                    Mutation::Insert(STATE_KEY, LeafValue::Inline(&marker))
                },
            ],
            cancel,
        )?;
        state.exists = true;
        self.state = state;
        Ok(())
    }
    pub fn freeze(
        self,
        allocator: &AppendAllocator<'_>,
        cancel: &CancellationToken,
    ) -> Result<FrozenTree, BranchError> {
        if !self.guards.is_empty() {
            return Err(BranchError::InvalidState);
        }
        Ok(self.tree.freeze(allocator, cancel)?)
    }
}
