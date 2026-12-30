use std::collections::{HashMap, TryReserveError};
use std::error::Error as StdError;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use orven_core::{Error, ErrorKind};

use crate::{ImmutablePage, PageCacheKey, PageHeader};

pub struct PageCache {
    byte_budget: u64,
    retained: Arc<AtomicU64>,
    state: Mutex<CacheState>,
}

struct CacheState {
    pages: HashMap<PageCacheKey, CachedPage>,
}

struct CacheCharge {
    retained: Arc<AtomicU64>,
    bytes: u64,
}

impl Drop for CacheCharge {
    fn drop(&mut self) {
        self.retained.fetch_sub(self.bytes, Ordering::AcqRel);
    }
}

struct CacheEntry {
    page: ImmutablePage,
    _charge: CacheCharge,
}

#[derive(Clone)]
pub struct CachedPage {
    entry: Arc<CacheEntry>,
}

impl CachedPage {
    pub fn bytes(&self) -> &[u8] {
        self.entry.page.bytes()
    }
    pub fn payload(&self) -> &[u8] {
        self.entry.page.payload()
    }
    pub fn header(&self) -> PageHeader {
        self.entry.page.header()
    }
    pub fn byte_length(&self) -> u64 {
        self.entry.page.byte_length()
    }
}

impl fmt::Debug for CachedPage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CachedPage")
            .field("header", &self.header())
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CacheUsage {
    pub page_byte_budget: u64,
    pub retained_page_bytes: u64,
    pub resident_page_bytes: u64,
    pub resident_pages: usize,
}

impl PageCache {
    pub fn new(page_byte_budget: u64) -> Self {
        Self {
            byte_budget: page_byte_budget,
            retained: Arc::new(AtomicU64::new(0)),
            state: Mutex::new(CacheState {
                pages: HashMap::new(),
            }),
        }
    }

    pub fn usage(&self) -> Result<CacheUsage, CacheError> {
        let state = self.state.lock().map_err(|_| CacheError::Poisoned)?;
        Ok(CacheUsage {
            page_byte_budget: self.byte_budget,
            retained_page_bytes: self.retained.load(Ordering::Acquire),
            resident_page_bytes: state.pages.values().map(CachedPage::byte_length).sum(),
            resident_pages: state.pages.len(),
        })
    }

    pub fn get(&self, key: &PageCacheKey) -> Result<Option<CachedPage>, CacheError> {
        let state = self.state.lock().map_err(|_| CacheError::Poisoned)?;
        Ok(state.pages.get(key).cloned())
    }

    pub fn insert(&self, key: PageCacheKey, page: ImmutablePage) -> Result<CachedPage, CacheError> {
        if key.page_id() != page.header().id() {
            return Err(CacheError::KeyMismatch);
        }
        let mut state = self.state.lock().map_err(|_| CacheError::Poisoned)?;
        if let Some(existing) = state.pages.get(&key) {
            if existing.bytes() != page.bytes() {
                return Err(CacheError::ContentConflict);
            }
            return Ok(existing.clone());
        }
        let charge = self.reserve(page.byte_length())?;
        state
            .pages
            .try_reserve(1)
            .map_err(|error| CacheError::Allocation(Arc::new(error)))?;
        let cached = CachedPage {
            entry: Arc::new(CacheEntry {
                page,
                _charge: charge,
            }),
        };
        state.pages.insert(key, cached.clone());
        Ok(cached)
    }

    pub fn remove(&self, key: &PageCacheKey) -> Result<bool, CacheError> {
        let mut state = self.state.lock().map_err(|_| CacheError::Poisoned)?;
        Ok(state.pages.remove(key).is_some())
    }

    fn reserve(&self, bytes: u64) -> Result<CacheCharge, CacheError> {
        self.retained
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |used| {
                used.checked_add(bytes)
                    .filter(|total| *total <= self.byte_budget)
            })
            .map_err(|_| CacheError::Capacity)?;
        Ok(CacheCharge {
            retained: self.retained.clone(),
            bytes,
        })
    }
}

#[derive(Clone)]
pub enum CacheError {
    Capacity,
    Poisoned,
    KeyMismatch,
    ContentConflict,
    Allocation(Arc<TryReserveError>),
}

impl CacheError {
    pub fn kind(&self) -> ErrorKind {
        match self {
            Self::Capacity | Self::Allocation(_) => ErrorKind::ResourceExhausted,
            Self::Poisoned => ErrorKind::Conflict,
            Self::KeyMismatch => ErrorKind::InvalidInput,
            Self::ContentConflict => ErrorKind::Corruption,
        }
    }
}

impl fmt::Debug for CacheError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CacheError")
            .field("kind", &self.kind())
            .finish_non_exhaustive()
    }
}

impl fmt::Display for CacheError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Capacity => "page cache byte budget is exhausted",
            Self::Poisoned => "page cache state is unavailable after a failed operation",
            Self::KeyMismatch => "page cache key differs from the verified page identity",
            Self::ContentConflict => {
                "immutable page contents changed for an existing cache identity"
            }
            Self::Allocation(_) => "page cache metadata allocation failed",
        })
    }
}

impl StdError for CacheError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Allocation(error) => Some(error.as_ref()),
            _ => None,
        }
    }
}

impl From<CacheError> for Error {
    fn from(source: CacheError) -> Self {
        Self::with_source(source.kind(), source)
    }
}
