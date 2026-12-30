use std::io::{self, Read, Write};

use orven_core::page::PageId;
use private_fs::{Durability, Publication};

use crate::{
    AppendAllocator, DirectoryError, MANIFEST_BYTES, SegmentError, SegmentLayout, WritableStorage,
    allocator::AllocatorState,
};

pub(crate) const MAX_FREE_PAGES: usize = 65_536;
const MAX_BYTES: u64 = 2_097_152;
const NAME: &str = ".orvendb-free-list";

pub(crate) fn save(
    storage: &WritableStorage,
    layout: SegmentLayout,
    state: AllocatorState,
    pages: &[PageId],
) -> Result<(), SegmentError> {
    if pages.len() > MAX_FREE_PAGES {
        return Err(SegmentError::Capacity);
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(40 + MANIFEST_BYTES + pages.len() * 16)
        .map_err(|error| io::Error::new(io::ErrorKind::OutOfMemory, error))?;
    bytes.extend_from_slice(b"ORVFRE01");
    bytes.extend_from_slice(&storage.manifest().encode());
    bytes.extend_from_slice(&layout.pages_per_segment().to_le_bytes());
    bytes.extend_from_slice(&layout.maximum_segments().to_le_bytes());
    bytes.extend_from_slice(&state.next_slot.to_le_bytes());
    bytes.extend_from_slice(&state.last_generation.get().to_le_bytes());
    bytes.extend_from_slice(&(pages.len() as u32).to_le_bytes());
    let mut previous = None;
    for page in pages {
        if page.slot >= state.next_slot
            || page.generation > state.last_generation
            || previous.is_some_and(|slot| slot >= page.slot)
        {
            return Err(SegmentError::InvalidAllocatorState);
        }
        previous = Some(page.slot);
        bytes.extend_from_slice(
            &crate::encode_page_id(*page)
                .map_err(|error| crate::PageDecodeError::new(*page, error.into()))?,
        );
    }
    bytes.extend_from_slice(&crc32fast::hash(&bytes).to_le_bytes());
    storage.verify()?;
    let mut file = storage
        .root()
        .atomic_with_policy(NAME, Durability::Full, Publication::Replace)
        .map_err(DirectoryError::Filesystem)?;
    file.write_all(&bytes)?;
    file.commit().map_err(DirectoryError::Publication)?;
    storage.verify()?;
    Ok(())
}
pub(crate) fn load(
    storage: &WritableStorage,
    layout: SegmentLayout,
    state: AllocatorState,
) -> Result<Vec<PageId>, SegmentError> {
    let file = match storage.root().open_file(NAME) {
        Ok(file) => file,
        Err(private_fs::Error::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(Vec::new());
        }
        Err(error) => return Err(DirectoryError::Filesystem(error).into()),
    };
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES || bytes.len() < 40 + MANIFEST_BYTES {
        return Err(SegmentError::InvalidAllocatorState);
    }
    let (payload, checksum) = bytes.split_at(bytes.len() - 4);
    if crc32fast::hash(payload)
        != u32::from_le_bytes(
            checksum
                .try_into()
                .map_err(|_| SegmentError::InvalidAllocatorState)?,
        )
    {
        return Err(SegmentError::InvalidAllocatorState);
    }
    let mut input = payload;
    if take(&mut input, 8)? != b"ORVFRE01"
        || take(&mut input, MANIFEST_BYTES)? != storage.manifest().encode()
        || take(&mut input, 4)? != layout.pages_per_segment().to_le_bytes()
        || take(&mut input, 4)? != layout.maximum_segments().to_le_bytes()
    {
        return Err(SegmentError::InvalidAllocatorState);
    }
    let slots = u64::from_le_bytes(
        take(&mut input, 8)?
            .try_into()
            .map_err(|_| SegmentError::InvalidAllocatorState)?,
    );
    let generation = u64::from_le_bytes(
        take(&mut input, 8)?
            .try_into()
            .map_err(|_| SegmentError::InvalidAllocatorState)?,
    );
    let count = u32::from_le_bytes(
        take(&mut input, 4)?
            .try_into()
            .map_err(|_| SegmentError::InvalidAllocatorState)?,
    ) as usize;
    if slots > state.next_slot
        || generation == 0
        || generation > state.last_generation.get()
        || count > MAX_FREE_PAGES
        || input.len() != count * 16
    {
        return Err(SegmentError::InvalidAllocatorState);
    }
    let mut pages = Vec::<PageId>::new();
    pages
        .try_reserve_exact(count)
        .map_err(|error| io::Error::new(io::ErrorKind::OutOfMemory, error))?;
    for _ in 0..count {
        let page = crate::decode_page_id(take(&mut input, 16)?)
            .map_err(|_| SegmentError::InvalidAllocatorState)?;
        if page.slot >= slots
            || page.generation.get() > generation
            || pages
                .last()
                .is_some_and(|previous| previous.slot >= page.slot)
        {
            return Err(SegmentError::InvalidAllocatorState);
        }
        pages.push(page);
    }
    storage.verify()?;
    Ok(pages)
}
fn take<'a>(input: &mut &'a [u8], length: usize) -> Result<&'a [u8], SegmentError> {
    let bytes = input
        .get(..length)
        .ok_or(SegmentError::InvalidAllocatorState)?;
    *input = input
        .get(length..)
        .ok_or(SegmentError::InvalidAllocatorState)?;
    Ok(bytes)
}
impl AppendAllocator<'_> {
    pub fn retirement_write_bytes(&self) -> Result<u64, SegmentError> {
        let state = self
            .state
            .lock()
            .map_err(|_| SegmentError::AllocatorPoisoned)?;
        if state.poisoned {
            return Err(SegmentError::AllocatorPoisoned);
        }
        let free = self
            .free_slots
            .lock()
            .map_err(|_| SegmentError::AllocatorPoisoned)?;
        Ok((40 + MANIFEST_BYTES + (free.len() + 1) * 16) as u64)
    }
    pub fn reusable_pages(&self) -> Result<Vec<PageId>, SegmentError> {
        let state = self
            .state
            .lock()
            .map_err(|_| SegmentError::AllocatorPoisoned)?;
        if state.poisoned {
            return Err(SegmentError::AllocatorPoisoned);
        }
        let free = self
            .free_slots
            .lock()
            .map_err(|_| SegmentError::AllocatorPoisoned)?;
        let mut copied = Vec::new();
        copied
            .try_reserve_exact(free.len())
            .map_err(|error| io::Error::new(io::ErrorKind::OutOfMemory, error))?;
        copied.extend_from_slice(&free);
        Ok(copied)
    }
}
