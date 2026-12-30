use std::sync::{Arc, Mutex};

use crate::{BaselineSnapshot, ExecutionError, ReferenceError};

#[derive(Clone, Copy, Debug)]
pub struct BaselineCacheLimits {
    pub maximum_entries: usize,
    pub maximum_bytes: usize,
}
impl Default for BaselineCacheLimits {
    fn default() -> Self {
        Self {
            maximum_entries: 128,
            maximum_bytes: 16_777_216,
        }
    }
}
struct CacheState {
    entries: Vec<Arc<BaselineSnapshot>>,
    bytes: usize,
}
pub struct BaselineCache {
    limits: BaselineCacheLimits,
    state: Mutex<CacheState>,
}
pub struct CacheAdmission {
    pub baseline: Arc<BaselineSnapshot>,
    pub hit: bool,
    pub evicted: usize,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BaselineCacheUsage {
    pub entries: usize,
    pub bytes: usize,
    pub in_use: usize,
}
impl BaselineCache {
    pub fn new(mut limits: BaselineCacheLimits) -> Result<Self, ReferenceError> {
        if limits.maximum_entries == 0
            || limits.maximum_entries > 4096
            || limits.maximum_bytes == 0
            || limits.maximum_bytes > 1_073_741_824
        {
            return Err(ReferenceError::Limit);
        }
        limits.maximum_entries = limits
            .maximum_entries
            .min((limits.maximum_bytes / 8192).max(1));
        let mut entries = Vec::new();
        entries.try_reserve_exact(limits.maximum_entries)?;
        let bytes = size_of::<Self>() + entries.capacity() * size_of::<Arc<BaselineSnapshot>>();
        if bytes > limits.maximum_bytes {
            return Err(ReferenceError::Limit);
        }
        Ok(Self {
            limits,
            state: Mutex::new(CacheState { entries, bytes }),
        })
    }
    pub fn admit(&self, baseline: BaselineSnapshot) -> Result<CacheAdmission, ReferenceError> {
        let mut state = self.state.lock().map_err(|_| ExecutionError::Poisoned)?;
        if let Some(position) = state
            .entries
            .iter()
            .position(|entry| entry.identity() == baseline.identity())
        {
            let entry = state.entries.remove(position);
            state.entries.push(entry.clone());
            return Ok(CacheAdmission {
                baseline: entry,
                hit: true,
                evicted: 0,
            });
        }
        let bytes = baseline.memory_bytes();
        let fixed =
            size_of::<Self>() + state.entries.capacity() * size_of::<Arc<BaselineSnapshot>>();
        if bytes.saturating_add(fixed) > self.limits.maximum_bytes {
            return Err(ReferenceError::Limit);
        }
        let mut evicted = 0;
        while state.entries.len() >= self.limits.maximum_entries
            || state.bytes.saturating_add(bytes) > self.limits.maximum_bytes
        {
            let position = state
                .entries
                .iter()
                .position(|entry| Arc::strong_count(entry) == 1)
                .ok_or(ReferenceError::Limit)?;
            let entry = state.entries.remove(position);
            state.bytes -= entry.memory_bytes();
            evicted += 1;
        }
        let baseline = Arc::new(baseline);
        state.bytes += bytes;
        state.entries.push(baseline.clone());
        Ok(CacheAdmission {
            baseline,
            hit: false,
            evicted,
        })
    }
    pub fn usage(&self) -> Result<BaselineCacheUsage, ReferenceError> {
        let state = self.state.lock().map_err(|_| ExecutionError::Poisoned)?;
        Ok(BaselineCacheUsage {
            entries: state.entries.len(),
            bytes: state.bytes,
            in_use: state
                .entries
                .iter()
                .filter(|entry| Arc::strong_count(entry) > 1)
                .count(),
        })
    }
}
