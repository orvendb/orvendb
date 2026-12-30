use std::num::NonZeroU64;

use orven_storage::{AllocatorSnapshot, JournalId, tree::TreeRoot};

use crate::journal::{
    JournalError, JournalHeader,
    encoding::{Decoder, Encoder},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CheckpointPosition {
    pub record_count: u64,
    pub offset: u64,
    pub commit_sequence: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Checkpoint {
    generation: NonZeroU64,
    anchor: JournalId,
    journal: JournalId,
    header: JournalHeader,
    position: CheckpointPosition,
    catalog: TreeRoot,
    allocator: AllocatorSnapshot,
}
impl Checkpoint {
    pub fn new(
        generation: NonZeroU64,
        anchor: JournalId,
        journal: JournalId,
        header: JournalHeader,
        position: CheckpointPosition,
        catalog: TreeRoot,
        allocator: AllocatorSnapshot,
    ) -> Result<Self, JournalError> {
        let value = Self {
            generation,
            anchor,
            journal,
            header,
            position,
            catalog,
            allocator,
        };
        value.validate()?;
        Ok(value)
    }
    fn validate(&self) -> Result<(), JournalError> {
        let base = self.header.base_catalog();
        if self.catalog.store_id() != base.store_id()
            || self.catalog.database() != base.database()
            || self.catalog.page_size() != base.page_size()
        {
            return Err(JournalError::Scope);
        }
        let header_bytes = self.header.encode()?.len() as u64;
        if self.position.offset < header_bytes
            || self.position.record_count > 1_048_576
            || ((self.position.record_count == 0) != (self.position.offset == header_bytes))
        {
            return Err(JournalError::Corruption);
        }
        if let Some(page) = self.catalog.local().page_id()
            && (page.slot >= self.allocator.next_slot()
                || page.generation > self.allocator.last_generation())
        {
            return Err(JournalError::Corruption);
        }
        Ok(())
    }
    pub fn generation(&self) -> NonZeroU64 {
        self.generation
    }
    pub fn anchor(&self) -> JournalId {
        self.anchor
    }
    pub fn journal(&self) -> JournalId {
        self.journal
    }
    pub fn journal_header(&self) -> &JournalHeader {
        &self.header
    }
    pub fn position(&self) -> CheckpointPosition {
        self.position
    }
    pub fn catalog_root(&self) -> &TreeRoot {
        &self.catalog
    }
    pub fn allocator(&self) -> AllocatorSnapshot {
        self.allocator
    }
    pub fn encode(&self) -> Result<Vec<u8>, JournalError> {
        self.validate()?;
        let mut out = Encoder(Vec::new());
        out.raw(b"ORVCHK01")?;
        out.raw(&1u16.to_le_bytes())?;
        out.raw(&[0; 2])?;
        out.u64(self.generation.get())?;
        out.raw(&self.anchor.to_bytes())?;
        out.raw(&self.journal.to_bytes())?;
        let header = self.header.encode()?;
        out.raw(&(header.len() as u32).to_le_bytes())?;
        out.raw(&header)?;
        out.u64(self.position.record_count)?;
        out.u64(self.position.offset)?;
        out.u64(self.position.commit_sequence)?;
        out.root(&self.catalog)?;
        out.u64(self.allocator.next_slot())?;
        out.u64(self.allocator.last_generation().get())?;
        out.raw(&crc32fast::hash(&out.0).to_le_bytes())?;
        Ok(out.0)
    }
    pub fn decode(bytes: &[u8]) -> Result<Self, JournalError> {
        if bytes.len() < 16 || bytes.len() > 4096 {
            return Err(JournalError::Corruption);
        }
        let (payload, checksum) = bytes.split_at(bytes.len() - 4);
        if crc32fast::hash(payload)
            != u32::from_le_bytes(checksum.try_into().map_err(|_| JournalError::Corruption)?)
        {
            return Err(JournalError::Corruption);
        }
        let mut input = Decoder(payload);
        if input.take(8)? != b"ORVCHK01" {
            return Err(JournalError::Corruption);
        }
        if input.take(2)? != [1, 0] || input.take(2)? != [0, 0] {
            return Err(JournalError::Version);
        }
        let generation = input.nonzero()?;
        let anchor = JournalId::from_bytes(
            input
                .take(16)?
                .try_into()
                .map_err(|_| JournalError::Corruption)?,
        );
        let journal = JournalId::from_bytes(
            input
                .take(16)?
                .try_into()
                .map_err(|_| JournalError::Corruption)?,
        );
        let count = u32::from_le_bytes(
            input
                .take(4)?
                .try_into()
                .map_err(|_| JournalError::Corruption)?,
        ) as usize;
        if count > 2048 {
            return Err(JournalError::Limit);
        }
        let (header, used) = JournalHeader::decode(input.take(count)?)?;
        if used != count {
            return Err(JournalError::Corruption);
        }
        let position = CheckpointPosition {
            record_count: input.u64()?,
            offset: input.u64()?,
            commit_sequence: input.u64()?,
        };
        let catalog = input.root()?;
        let next_slot = input.u64()?;
        let allocator = AllocatorSnapshot::from_parts(next_slot, input.nonzero()?)
            .map_err(|_| JournalError::Corruption)?;
        input.finish()?;
        Self::new(
            generation, anchor, journal, header, position, catalog, allocator,
        )
    }
}
