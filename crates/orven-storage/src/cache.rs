use std::collections::{HashMap, TryReserveError};
use std::error::Error as StdError;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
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
    flights: HashMap<PageCacheKey, Arc<LoadFlight>>,
}

struct LoadFlight {
    owner: std::thread::ThreadId,
    page_size: u64,
    result: Mutex<Option<Result<CachedPage, CacheError>>>,
    ready: Condvar,
}

struct LoadGuard<'a> {
    cache: &'a PageCache,
    key: PageCacheKey,
    flight: Arc<LoadFlight>,
    completed: bool,
}

impl LoadGuard<'_> {
    fn finish(
        mut self,
        mut result: Result<CachedPage, CacheError>,
    ) -> Result<CachedPage, CacheError> {
        match self.cache.state.lock() {
            Ok(mut state) => {
                state.flights.remove(&self.key);
            }
            Err(_) => result = Err(CacheError::Poisoned),
        }
        match self.flight.result.lock() {
            Ok(mut outcome) => *outcome = Some(result.clone()),
            Err(_) => result = Err(CacheError::Poisoned),
        }
        self.flight.ready.notify_all();
        self.completed = true;
        increment(if result.is_ok() {
            &self.cache.counters.successes
        } else {
            &self.cache.counters.failures
        });
        result
    }
}

impl Drop for LoadGuard<'_> {
    fn drop(&mut self) {
        if self.completed {
            return;
        }
        if let Ok(mut state) = self.cache.state.lock() {
            state.flights.remove(&self.key);
        }
        if let Ok(mut result) = self.flight.result.lock() {
            *result = Some(Err(CacheError::LoaderAborted));
        }
        self.flight.ready.notify_all();
        increment(&self.cache.counters.failures);
    }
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
    coalesced: AtomicU64,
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
    pub coalesced_waits: u64,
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
                flights: HashMap::new(),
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
            coalesced_waits: c.coalesced.load(Ordering::Relaxed),
        }
    }

    pub fn get_or_load(
        &self,
        key: PageCacheKey,
        page_size: PageSizeCandidate,
        loader: impl FnOnce() -> Result<ImmutablePage, SegmentError>,
    ) -> Result<CachedPage, CacheError> {
        let (flight, charge) = {
            let mut state = self.state.lock().map_err(|_| CacheError::Poisoned)?;
            if let Some(resident) = state.pages.get_mut(&key) {
                resident.last_used = Instant::now();
                increment(&self.counters.hits);
                if resident.page.byte_length() != page_size.bytes() {
                    return Err(CacheError::PageSizeMismatch);
                }
                return Ok(resident.page.clone());
            }
            increment(&self.counters.misses);
            if state
                .flights
                .values()
                .any(|flight| flight.owner == std::thread::current().id())
            {
                return Err(CacheError::ReentrantLoad);
            }
            if let Some(flight) = state.flights.get(&key) {
                if flight.page_size != page_size.bytes() {
                    return Err(CacheError::PageSizeMismatch);
                }
                increment(&self.counters.coalesced);
                (flight.clone(), None)
            } else {
                let charge = self.reserve_with_eviction(&mut state, page_size.bytes())?;
                state
                    .flights
                    .try_reserve(1)
                    .map_err(|error| CacheError::Allocation(Arc::new(error)))?;
                let flight = Arc::new(LoadFlight {
                    owner: std::thread::current().id(),
                    page_size: page_size.bytes(),
                    result: Mutex::new(None),
                    ready: Condvar::new(),
                });
                state.flights.insert(key.clone(), flight.clone());
                (flight, Some(charge))
            }
        };
        let Some(charge) = charge else {
            let mut result = flight.result.lock().map_err(|_| CacheError::Poisoned)?;
            while result.is_none() {
                result = flight
                    .ready
                    .wait(result)
                    .map_err(|_| CacheError::Poisoned)?;
            }
            return result.as_ref().cloned().ok_or(CacheError::Poisoned)?;
        };
        let guard = LoadGuard {
            cache: self,
            key: key.clone(),
            flight,
            completed: false,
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
        guard.finish(result)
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
    ReentrantLoad,
    LoaderAborted,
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
            Self::ReentrantLoad | Self::LoaderAborted => ErrorKind::Conflict,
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
            Self::ReentrantLoad => "recursive backing loads on the same cache are refused",
            Self::LoaderAborted => "page cache backing loader terminated before completion",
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
