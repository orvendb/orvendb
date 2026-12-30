use std::error::Error as StdError;
use std::fmt;

use orven_core::page::PageId;
use orven_core::{Error, ErrorKind};

use crate::inspection::ReadLease;
use crate::{
    CacheError, CacheStats, CacheUsage, CachedPage, DirectoryError, ImmutablePage,
    IntegrityOptions, IntegrityReport, Manifest, PageCache, PageCacheKey, ReadOnlyStorage,
    SegmentError, SegmentLayout, StorageConfig, StorageIoMonitor, StorageIoStats,
};

pub struct VerifiedReadOnlyStorage {
    cache: PageCache,
    storage: ReadOnlyStorage,
    lease: ReadLease,
    layout: SegmentLayout,
    report: IntegrityReport,
}

impl VerifiedReadOnlyStorage {
    pub fn open(
        config: &StorageConfig,
        layout: SegmentLayout,
        options: IntegrityOptions,
    ) -> Result<Self, ReopenError> {
        let storage = ReadOnlyStorage::open(config)?;
        let lease = ReadLease::acquire(&storage)?;
        let report = storage.inspect_with_lease(layout, options)?;
        lease.verify(&storage)?;
        if !report.complete {
            return Err(ReopenError::Incomplete(Box::new(report)));
        }
        if !report.is_clean() {
            return Err(ReopenError::Integrity(Box::new(report)));
        }
        Ok(Self {
            cache: PageCache::new(config.cache_budget_bytes()),
            storage,
            lease,
            layout,
            report,
        })
    }

    pub fn manifest(&self) -> &Manifest {
        self.storage.manifest()
    }
    pub fn integrity_report(&self) -> &IntegrityReport {
        &self.report
    }
    pub fn io_stats(&self) -> StorageIoStats {
        self.storage.io_stats()
    }
    pub fn io_monitor(&self) -> StorageIoMonitor {
        self.storage.io_monitor()
    }
    pub fn cache_stats(&self) -> CacheStats {
        self.cache.stats()
    }
    pub fn cache_usage(&self) -> Result<CacheUsage, CacheError> {
        self.cache.usage()
    }

    pub fn read_page(&self, id: PageId) -> Result<ImmutablePage, SegmentError> {
        self.lease.verify(&self.storage)?;
        let page = self.storage.read_page(self.layout, id)?;
        self.lease.verify(&self.storage)?;
        Ok(ImmutablePage::from_verified(page))
    }

    pub fn read_cached(&self, id: PageId) -> Result<CachedPage, CacheError> {
        self.lease
            .verify(&self.storage)
            .map_err(|error| CacheError::Load(std::sync::Arc::new(error.into())))?;
        let key = PageCacheKey::new(self.manifest().store_id().clone(), id)
            .map_err(|_| CacheError::KeyMismatch)?;
        let page = self
            .cache
            .get_or_load(key, self.layout.page_size(), || self.read_page(id))?;
        self.lease
            .verify(&self.storage)
            .map_err(|error| CacheError::Load(std::sync::Arc::new(error.into())))?;
        Ok(page)
    }

    pub fn close(self) -> Result<(), DirectoryError> {
        self.lease.verify(&self.storage)?;
        let Self {
            cache,
            storage,
            lease,
            ..
        } = self;
        drop(cache);
        let result = storage.close();
        drop(lease);
        result
    }
}

pub enum ReopenError {
    Storage(SegmentError),
    Incomplete(Box<IntegrityReport>),
    Integrity(Box<IntegrityReport>),
}

impl ReopenError {
    pub fn kind(&self) -> ErrorKind {
        match self {
            Self::Storage(error) => error.kind(),
            Self::Incomplete(_) => ErrorKind::ResourceExhausted,
            Self::Integrity(_) => ErrorKind::Corruption,
        }
    }
    pub fn report(&self) -> Option<&IntegrityReport> {
        match self {
            Self::Incomplete(report) | Self::Integrity(report) => Some(report),
            _ => None,
        }
    }
}

impl fmt::Debug for ReopenError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ReopenError")
            .field("kind", &self.kind())
            .finish_non_exhaustive()
    }
}

impl fmt::Display for ReopenError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Storage(_) => "storage reopen validation failed",
            Self::Incomplete(_) => "storage reopen verification exceeded its scan budget",
            Self::Integrity(_) => {
                "storage reopen verification found invalid persisted pages or allocation metadata"
            }
        })
    }
}

impl StdError for ReopenError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Storage(error) => Some(error),
            _ => None,
        }
    }
}

impl From<SegmentError> for ReopenError {
    fn from(source: SegmentError) -> Self {
        Self::Storage(source)
    }
}
impl From<DirectoryError> for ReopenError {
    fn from(source: DirectoryError) -> Self {
        Self::Storage(source.into())
    }
}
impl From<ReopenError> for Error {
    fn from(source: ReopenError) -> Self {
        Self::with_source(source.kind(), source)
    }
}
