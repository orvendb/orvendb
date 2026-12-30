use std::collections::{HashMap, TryReserveError};
use std::error::Error as StdError;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use orven_core::{Error, ErrorKind};

use crate::{ImmutablePage, PageCacheKey, PageHeader, PageSizeCandidate, SegmentError};

pub struct PageCache {
    byte_budget: u64,
    retained: Arc<AtomicU64>,
    state: Mutex<CacheState>,
    counters: CacheCounters,
}

struct CacheState {
    pages: HashMap<PageCacheKey, ResidentPage>,
}

struct ResidentPage {
    page: CachedPage,
    last_used: Instant,
}

#[derive(Default)]
struct CacheCounters {
    hits: AtomicU64,
    misses: AtomicU64,
    loads: AtomicU64,
    successes: AtomicU64,
    failures: AtomicU64,
    admissions: AtomicU64,
    capacity_rejections: AtomicU64,
    evictions: AtomicU64,
}

fn increment(counter: &AtomicU64) {
    let _ = counter.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
        Some(value.saturating_add(1))
    });
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CacheStats {
    pub hits: u64,
    pub misses: u64,
    pub load_attempts: u64,
    pub load_successes: u64,
    pub load_failures: u64,
    pub admissions: u64,
    pub capacity_rejections: u64,
    pub evictions: u64,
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
            counters: CacheCounters::default(),
        }
    }

    pub fn usage(&self) -> Result<CacheUsage, CacheError> {
        let state = self.state.lock().map_err(|_| CacheError::Poisoned)?;
        Ok(CacheUsage {
            page_byte_budget: self.byte_budget,
            retained_page_bytes: self.retained.load(Ordering::Acquire),
            resident_page_bytes: state
                .pages
                .values()
                .map(|resident| resident.page.byte_length())
                .sum(),
            resident_pages: state.pages.len(),
        })
    }

    pub fn get(&self, key: &PageCacheKey) -> Result<Option<CachedPage>, CacheError> {
        let mut state = self.state.lock().map_err(|_| CacheError::Poisoned)?;
        let page = state.pages.get_mut(key).map(|resident| {
            resident.last_used = Instant::now();
            resident.page.clone()
        });
        increment(if page.is_some() {
            &self.counters.hits
        } else {
            &self.counters.misses
        });
        Ok(page)
    }

    pub fn stats(&self) -> CacheStats {
        let c = &self.counters;
        CacheStats {
            hits: c.hits.load(Ordering::Relaxed),
            misses: c.misses.load(Ordering::Relaxed),
            load_attempts: c.loads.load(Ordering::Relaxed),
            load_successes: c.successes.load(Ordering::Relaxed),
            load_failures: c.failures.load(Ordering::Relaxed),
            admissions: c.admissions.load(Ordering::Relaxed),
            capacity_rejections: c.capacity_rejections.load(Ordering::Relaxed),
            evictions: c.evictions.load(Ordering::Relaxed),
        }
    }

    pub fn get_or_load(
        &self,
        key: PageCacheKey,
        page_size: PageSizeCandidate,
        loader: impl FnOnce() -> Result<ImmutablePage, SegmentError>,
    ) -> Result<CachedPage, CacheError> {
        if let Some(page) = self.get(&key)? {
            if page.byte_length() != page_size.bytes() {
                return Err(CacheError::PageSizeMismatch);
            }
            return Ok(page);
        }
        let charge = {
            let mut state = self.state.lock().map_err(|_| CacheError::Poisoned)?;
            self.reserve_with_eviction(&mut state, page_size.bytes())?
        };
        increment(&self.counters.loads);
        let result = (|| {
            let page = loader().map_err(|error| CacheError::Load(Arc::new(error)))?;
            if page.byte_length() != page_size.bytes() {
                return Err(CacheError::PageSizeMismatch);
            }
            if page.header().id() != key.page_id() {
                return Err(CacheError::KeyMismatch);
            }
            let mut state = self.state.lock().map_err(|_| CacheError::Poisoned)?;
            self.admit(&mut state, key, page, charge)
        })();
        increment(if result.is_ok() {
            &self.counters.successes
        } else {
            &self.counters.failures
        });
        result
    }

    pub fn insert(&self, key: PageCacheKey, page: ImmutablePage) -> Result<CachedPage, CacheError> {
        if key.page_id() != page.header().id() {
            return Err(CacheError::KeyMismatch);
        }
        let mut state = self.state.lock().map_err(|_| CacheError::Poisoned)?;
        if let Some(existing) = state.pages.get(&key) {
            if existing.page.bytes() != page.bytes() {
                return Err(CacheError::ContentConflict);
            }
            return Ok(existing.page.clone());
        }
        let charge = self.reserve_with_eviction(&mut state, page.byte_length())?;
        self.admit(&mut state, key, page, charge)
    }

    fn admit(
        &self,
        state: &mut CacheState,
        key: PageCacheKey,
        page: ImmutablePage,
        charge: CacheCharge,
    ) -> Result<CachedPage, CacheError> {
        if let Some(existing) = state.pages.get(&key) {
            if existing.page.bytes() != page.bytes() {
                return Err(CacheError::ContentConflict);
            }
            return Ok(existing.page.clone());
        }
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
        state.pages.insert(
            key,
            ResidentPage {
                page: cached.clone(),
                last_used: Instant::now(),
            },
        );
        increment(&self.counters.admissions);
        Ok(cached)
    }

    pub fn remove(&self, key: &PageCacheKey) -> Result<bool, CacheError> {
        let mut state = self.state.lock().map_err(|_| CacheError::Poisoned)?;
        Ok(state.pages.remove(key).is_some())
    }

    fn reserve_with_eviction(
        &self,
        state: &mut CacheState,
        bytes: u64,
    ) -> Result<CacheCharge, CacheError> {
        if bytes > self.byte_budget {
            increment(&self.counters.capacity_rejections);
            return Err(CacheError::Capacity);
        }
        while self
            .retained
            .load(Ordering::Acquire)
            .checked_add(bytes)
            .is_none_or(|total| total > self.byte_budget)
        {
            let victim = state
                .pages
                .iter()
                .filter(|(_, resident)| Arc::strong_count(&resident.page.entry) == 1)
                .min_by_key(|(_, resident)| resident.last_used)
                .map(|(key, _)| key.clone());
            let Some(victim) = victim else {
                increment(&self.counters.capacity_rejections);
                return Err(CacheError::Capacity);
            };
            state.pages.remove(&victim);
            increment(&self.counters.evictions);
        }
        self.retained
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |used| {
                used.checked_add(bytes)
                    .filter(|total| *total <= self.byte_budget)
            })
            .map_err(|_| {
                increment(&self.counters.capacity_rejections);
                CacheError::Capacity
            })?;
        Ok(CacheCharge {
            retained: self.retained.clone(),
            bytes,
        })
    }
}

#[derive(Clone)]
pub enum CacheError {
    PageSizeMismatch,
    Load(Arc<SegmentError>),
    Capacity,
    Poisoned,
    KeyMismatch,
    ContentConflict,
    Allocation(Arc<TryReserveError>),
}

impl CacheError {
    pub fn kind(&self) -> ErrorKind {
        match self {
            Self::PageSizeMismatch => ErrorKind::InvalidInput,
            Self::Load(error) => error.kind(),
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
            Self::PageSizeMismatch => "page size differs from the cache load reservation",
            Self::Load(_) => "page cache backing load failed",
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
            Self::Load(error) => Some(error.as_ref()),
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
