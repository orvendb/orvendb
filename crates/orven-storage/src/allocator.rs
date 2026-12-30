use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::num::NonZeroU64;
use std::sync::Mutex;

use orven_core::page::PageId;
use private_fs::{Durability, Publication};

use crate::{
    DirectoryError, MANIFEST_BYTES, Manifest, SegmentError, SegmentId, SegmentLayout,
    WritableStorage,
};

pub const ALLOCATION_STATE_FILE: &str = ".orvendb-allocator";
const STATE_BYTES: usize = 196;
const STATE_PAYLOAD_BYTES: usize = 192;
const MAGIC: &[u8; 8] = b"ORVALC01";

pub struct AppendAllocator<'a> {
    pub(crate) storage: &'a WritableStorage,
    pub(crate) layout: SegmentLayout,
    pub(crate) state: Mutex<AllocatorState>,
    pub(crate) free_slots: Mutex<Vec<PageId>>,
    pub(crate) protected: Mutex<HashMap<PageId, orven_core::identifier::TransactionId>>,
    limits: crate::AllocationLimits,
}

#[derive(Clone, Copy)]
pub(crate) struct AllocatorState {
    pub(crate) next_slot: u64,
    pub(crate) last_generation: NonZeroU64,
    pub(crate) poisoned: bool,
    pub(crate) maintenance: bool,
}

impl<'a> AppendAllocator<'a> {
    pub(crate) fn snapshot_state(&self) -> Result<crate::AllocatorSnapshot, SegmentError> {
        let state = self
            .state
            .lock()
            .map_err(|_| SegmentError::AllocatorPoisoned)?;
        if state.poisoned {
            return Err(SegmentError::AllocatorPoisoned);
        }
        crate::AllocatorSnapshot::from_parts(state.next_slot, state.last_generation)
    }
    pub(crate) fn synchronized_flush(
        &self,
        operation: impl FnOnce() -> Result<(), SegmentError>,
    ) -> Result<(), SegmentError> {
        let state = self
            .state
            .lock()
            .map_err(|_| SegmentError::AllocatorPoisoned)?;
        if state.poisoned {
            return Err(SegmentError::AllocatorPoisoned);
        }
        let result = operation();
        drop(state);
        result
    }
    pub(crate) fn ensure_healthy(&self) -> Result<(), SegmentError> {
        let state = self
            .state
            .lock()
            .map_err(|_| SegmentError::AllocatorPoisoned)?;
        if state.poisoned {
            return Err(SegmentError::AllocatorPoisoned);
        }
        Ok(())
    }

    pub(crate) fn write_private_page(
        &self,
        id: PageId,
        page: &crate::PageWriteBuffer,
    ) -> Result<(), SegmentError> {
        let state = self
            .state
            .lock()
            .map_err(|_| SegmentError::AllocatorPoisoned)?;
        if state.poisoned || state.maintenance {
            return Err(SegmentError::AllocatorPoisoned);
        }
        if id.slot >= state.next_slot || id.generation > state.last_generation {
            return Err(SegmentError::InvalidAllocatorState);
        }
        if !self
            .protected
            .lock()
            .map_err(|_| SegmentError::AllocatorPoisoned)?
            .contains_key(&id)
        {
            return Err(SegmentError::AllocationFailed);
        }
        let (segment, index) = self.layout.page_location(id)?;
        let mut file = self.storage.open_segment_file(self.layout, segment, true)?;
        let range =
            crate::checked_page_range(index, self.layout.page_size(), self.layout.segment_bytes())
                .map_err(|error| crate::PageDecodeError::new(id, error.into()))?;
        crate::file_io::seek_to(&mut file, range.start)?;
        page.write_to(&mut crate::io_counters::MeasuredIo::new(
            &mut file,
            self.storage.counters(),
        ))
        .map_err(SegmentError::Write)?;
        self.storage.verify()?;
        drop(state);
        Ok(())
    }

    pub fn open(
        storage: &'a mut WritableStorage,
        layout: SegmentLayout,
        limits: crate::AllocationLimits,
    ) -> Result<Self, SegmentError> {
        let segments = storage.discover_segments(layout)?;
        let segment_bytes = (segments.len() as u64)
            .checked_mul(layout.segment_bytes())
            .ok_or(SegmentError::Capacity)?;
        limits.check(segment_bytes, 0)?;
        let state = match storage.root().open_file(ALLOCATION_STATE_FILE) {
            Ok(mut file) => read_state(&mut file, storage.manifest(), layout)?,
            Err(private_fs::Error::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
                if !segments.is_empty() {
                    return Err(SegmentError::MissingAllocatorState);
                }
                let state = AllocatorState {
                    next_slot: 0,
                    last_generation: NonZeroU64::MIN,
                    poisoned: false,
                    maintenance: false,
                };
                save_state(storage, layout, state, Publication::CreateNew)?;
                state
            }
            Err(error) => return Err(DirectoryError::Filesystem(error).into()),
        };
        let pages = u64::from(layout.pages_per_segment());
        let expected = state.next_slot.div_ceil(pages);
        let actual = segments.len() as u64;
        if actual != expected && !(state.next_slot.is_multiple_of(pages) && actual == expected + 1)
        {
            return Err(SegmentError::InvalidAllocatorState);
        }
        if actual == expected + 1 {
            let id = SegmentId(u32::try_from(expected).map_err(|_| SegmentError::Capacity)?);
            let mut file = storage.open_segment_file(layout, id, false)?;
            let mut remaining = layout.segment_bytes();
            let mut bytes = [0; 8192];
            while remaining != 0 {
                let length = remaining.min(bytes.len() as u64) as usize;
                let chunk = bytes.get_mut(..length).ok_or(SegmentError::InvalidLength)?;
                file.read_exact(chunk)?;
                if chunk.iter().any(|byte| *byte != 0) {
                    return Err(SegmentError::InvalidAllocatorState);
                }
                remaining -= length as u64;
            }
        }
        let free_slots = crate::free_list::load(storage, layout, state)?;
        Ok(Self {
            storage,
            layout,
            state: Mutex::new(state),
            free_slots: Mutex::new(free_slots),
            protected: Mutex::new(HashMap::new()),
            limits,
        })
    }

    pub(crate) fn reserve_id(
        &self,
        owner: &crate::AllocationOwner,
    ) -> Result<PageId, SegmentError> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| SegmentError::AllocatorPoisoned)?;
        if state.poisoned || state.maintenance {
            return Err(SegmentError::AllocatorPoisoned);
        }
        let mut protected = self
            .protected
            .lock()
            .map_err(|_| SegmentError::AllocatorPoisoned)?;
        if protected.len() >= 1_048_576 {
            return Err(SegmentError::Capacity);
        }
        protected
            .try_reserve(1)
            .map_err(|error| io::Error::new(io::ErrorKind::OutOfMemory, error))?;
        let maximum =
            u64::from(self.layout.pages_per_segment()) * u64::from(self.layout.maximum_segments());
        let mut free_slots = self
            .free_slots
            .lock()
            .map_err(|_| SegmentError::AllocatorPoisoned)?;
        if free_slots.is_empty() && state.next_slot >= maximum {
            return Err(SegmentError::Capacity);
        }
        let generation = state
            .last_generation
            .get()
            .checked_add(1)
            .and_then(NonZeroU64::new)
            .ok_or(SegmentError::GenerationExhausted)?;
        let recycled = free_slots.last().copied();
        let id = PageId {
            slot: recycled.map_or(state.next_slot, |page| page.slot),
            generation,
        };
        let segment = SegmentId(
            u32::try_from(id.slot / u64::from(self.layout.pages_per_segment()))
                .map_err(|_| SegmentError::Capacity)?,
        );
        let existing = match self.storage.open_segment_file(self.layout, segment, true) {
            Ok(file) => Some(file),
            Err(SegmentError::Directory(DirectoryError::Filesystem(private_fs::Error::Io(
                error,
            )))) if error.kind() == io::ErrorKind::NotFound => {
                let current = (self.storage.discover_segments(self.layout)?.len() as u64)
                    .checked_mul(self.layout.segment_bytes())
                    .ok_or(SegmentError::Capacity)?;
                self.limits.check(current, self.layout.segment_bytes())?;
                None
            }
            Err(error) => return Err(error),
        };
        state.poisoned = true;
        if recycled.is_some() {
            free_slots.pop();
            crate::free_list::save(self.storage, self.layout, *state, &free_slots)?;
        }
        let file = match existing {
            Some(file) => file,
            None => self.storage.create_segment_file(self.layout, segment)?,
        };
        crate::capacity::reserve_disk_space(&file, self.layout.segment_bytes())?;
        let next = AllocatorState {
            next_slot: if recycled.is_some() {
                state.next_slot
            } else {
                state
                    .next_slot
                    .checked_add(1)
                    .ok_or(SegmentError::Capacity)?
            },
            last_generation: generation,
            poisoned: false,
            maintenance: false,
        };
        save_state(self.storage, self.layout, next, Publication::Replace)?;
        *state = next;
        protected.insert(id, owner.transaction.clone());
        Ok(id)
    }

    pub(crate) fn recycle_allocation(&self, page: PageId) -> Result<(), SegmentError> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| SegmentError::AllocatorPoisoned)?;
        if state.poisoned || state.maintenance {
            return Err(SegmentError::AllocatorPoisoned);
        }
        if page.slot >= state.next_slot || page.generation > state.last_generation {
            return Err(SegmentError::InvalidAllocatorState);
        }
        let mut protected = self
            .protected
            .lock()
            .map_err(|_| SegmentError::AllocatorPoisoned)?;
        if !protected.contains_key(&page) {
            return Err(SegmentError::InvalidAllocatorState);
        }
        let mut free = self
            .free_slots
            .lock()
            .map_err(|_| SegmentError::AllocatorPoisoned)?;
        let position = match free.binary_search_by_key(&page.slot, |id| id.slot) {
            Ok(_) => return Err(SegmentError::InvalidAllocatorState),
            Err(position) => position,
        };
        if free.len() >= crate::free_list::MAX_FREE_PAGES {
            return Err(SegmentError::Capacity);
        }
        free.try_reserve(1)
            .map_err(|error| io::Error::new(io::ErrorKind::OutOfMemory, error))?;
        free.insert(position, page);
        state.poisoned = true;
        crate::free_list::save(self.storage, self.layout, *state, &free)?;
        state.poisoned = false;
        protected.remove(&page);
        Ok(())
    }
}

fn save_state(
    storage: &WritableStorage,
    layout: SegmentLayout,
    state: AllocatorState,
    publication: Publication,
) -> Result<(), SegmentError> {
    storage.verify()?;
    let encoded_manifest = storage.manifest().encode();
    let slot = state.next_slot.to_le_bytes();
    let generation = state.last_generation.get().to_le_bytes();
    let pages = layout.pages_per_segment().to_le_bytes();
    let fields: [&[u8]; 5] = [MAGIC, &encoded_manifest, &slot, &generation, &pages];
    let mut bytes = [0; STATE_BYTES];
    for (destination, source) in bytes.iter_mut().zip(fields.into_iter().flatten()) {
        *destination = *source;
    }
    let (payload, checksum) = bytes.split_at_mut(STATE_PAYLOAD_BYTES);
    checksum.copy_from_slice(&crc32fast::hash(payload).to_le_bytes());
    let mut file = storage
        .root()
        .atomic_with_policy(ALLOCATION_STATE_FILE, Durability::Full, publication)
        .map_err(DirectoryError::Filesystem)?;
    file.write_all(&bytes)?;
    file.commit().map_err(DirectoryError::Publication)?;
    storage.verify()?;
    Ok(())
}

fn read_state(
    file: &mut impl Read,
    manifest: &Manifest,
    layout: SegmentLayout,
) -> Result<AllocatorState, SegmentError> {
    let mut bytes = [0; STATE_BYTES];
    file.read_exact(&mut bytes).map_err(|error| {
        if error.kind() == io::ErrorKind::UnexpectedEof {
            SegmentError::InvalidAllocatorState
        } else {
            error.into()
        }
    })?;
    let mut extra = [0; 1];
    loop {
        match file.read(&mut extra) {
            Ok(0) => break,
            Ok(_) => return Err(SegmentError::InvalidAllocatorState),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.into()),
        }
    }
    let (payload, checksum) = bytes.split_at(STATE_PAYLOAD_BYTES);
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
    if &read_field::<8>(&mut input)? != MAGIC {
        return Err(SegmentError::InvalidAllocatorState);
    }
    let encoded_manifest = read_field::<MANIFEST_BYTES>(&mut input)?;
    if Manifest::decode(&encoded_manifest).map_err(DirectoryError::Manifest)? != *manifest {
        return Err(SegmentError::InvalidAllocatorState);
    }
    let next_slot = u64::from_le_bytes(read_field(&mut input)?);
    let last_generation = NonZeroU64::new(u64::from_le_bytes(read_field(&mut input)?))
        .ok_or(SegmentError::InvalidAllocatorState)?;
    let pages = u32::from_le_bytes(read_field(&mut input)?);
    if pages != layout.pages_per_segment()
        || next_slot > u64::from(pages) * u64::from(layout.maximum_segments())
    {
        return Err(SegmentError::InvalidAllocatorState);
    }
    Ok(AllocatorState {
        next_slot,
        last_generation,
        poisoned: false,
        maintenance: false,
    })
}

fn read_field<const N: usize>(input: &mut &[u8]) -> Result<[u8; N], SegmentError> {
    let mut bytes = [0; N];
    input
        .read_exact(&mut bytes)
        .map_err(|_| SegmentError::InvalidAllocatorState)?;
    Ok(bytes)
}

pub(crate) fn inspect_watermark(
    storage: &crate::ReadOnlyStorage,
    layout: SegmentLayout,
) -> Result<Option<(u64, u64)>, SegmentError> {
    match storage.root().open_file(ALLOCATION_STATE_FILE) {
        Ok(mut file) => {
            let state = read_state(&mut file, storage.manifest(), layout)?;
            Ok(Some((state.next_slot, state.last_generation.get())))
        }
        Err(private_fs::Error::Io(error)) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(DirectoryError::Filesystem(error).into()),
    }
}
