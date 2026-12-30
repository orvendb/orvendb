use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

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
    fences: BTreeMap<Vec<u8>, crate::SemanticScope>,
    blocked: bool,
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
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CacheInvalidation {
    pub invalidated: usize,
    pub evicted: usize,
}
impl BaselineCache {
    fn scope_key(
        scope: &orven_branch::BranchIdentity,
        authorization: [u8; 16],
    ) -> Result<Vec<u8>, ReferenceError> {
        let mut key = Vec::new();
        for part in [
            scope.store_id().as_str().as_bytes(),
            scope.database().namespace.as_str().as_bytes(),
            scope.database().database.as_str().as_bytes(),
            &authorization,
        ] {
            key.try_reserve_exact(4 + part.len())?;
            key.extend_from_slice(&(part.len() as u32).to_be_bytes());
            key.extend_from_slice(part);
        }
        Ok(key)
    }
    pub fn invalidate_scope(
        &self,
        scope: &orven_branch::BranchIdentity,
        current: crate::SemanticScope,
    ) -> Result<CacheInvalidation, ReferenceError> {
        if current.authorization == [0; 16] {
            return Err(ReferenceError::Scope);
        }
        let mut state = self.state.lock().map_err(|_| ExecutionError::Poisoned)?;
        if state.blocked {
            return Err(ReferenceError::Scope);
        }
        let key = Self::scope_key(scope, current.authorization)?;
        if let Some(previous) = state.fences.get(&key)
            && (current.schema < previous.schema
                || current.policy < previous.policy
                || current.lifecycle < previous.lifecycle
                || current.dependencies < previous.dependencies
                || current.visibility < previous.visibility
                || current.format < previous.format)
        {
            return Err(ReferenceError::Scope);
        }
        let fence_bytes = if state.fences.contains_key(&key) {
            0
        } else {
            key.capacity() + size_of::<crate::SemanticScope>() + 256
        };
        let mut invalidated = 0;
        for entry in &state.entries {
            let identity = entry.identity();
            if identity.branch().store_id() == scope.store_id()
                && identity.branch().database() == scope.database()
                && identity.semantics().authorization == current.authorization
                && identity.semantics() != current
                && entry.is_valid()
            {
                entry.invalidate();
                invalidated += 1;
            }
        }
        let mut evicted = 0;
        let mut position = 0;
        while position < state.entries.len() {
            let entry = state
                .entries
                .get(position)
                .ok_or(ReferenceError::ChangeChain)?;
            if !entry.is_valid() && Arc::strong_count(entry) == 1 {
                let entry = state.entries.remove(position);
                state.bytes -= entry.memory_bytes();
                evicted += 1;
            } else {
                position += 1;
            }
        }
        while state.bytes.saturating_add(fence_bytes) > self.limits.maximum_bytes {
            let Some(position) = state
                .entries
                .iter()
                .position(|entry| Arc::strong_count(entry) == 1)
            else {
                for entry in &state.entries {
                    entry.invalidate();
                }
                state.blocked = true;
                return Err(ReferenceError::Limit);
            };
            let entry = state.entries.remove(position);
            state.bytes -= entry.memory_bytes();
            evicted += 1;
        }
        if state.fences.len() >= 4096 && fence_bytes != 0 {
            for entry in &state.entries {
                entry.invalidate();
            }
            state.blocked = true;
            return Err(ReferenceError::Limit);
        }
        state.bytes += fence_bytes;
        state.fences.insert(key, current);
        Ok(CacheInvalidation {
            invalidated,
            evicted,
        })
    }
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
            state: Mutex::new(CacheState {
                entries,
                bytes,
                fences: BTreeMap::new(),
                blocked: false,
            }),
        })
    }
    pub fn admit(&self, baseline: BaselineSnapshot) -> Result<CacheAdmission, ReferenceError> {
        if !baseline.is_valid() {
            return Err(ReferenceError::Scope);
        }
        let mut state = self.state.lock().map_err(|_| ExecutionError::Poisoned)?;
        if state.blocked {
            return Err(ReferenceError::Scope);
        }
        let key = Self::scope_key(
            baseline.identity().branch(),
            baseline.identity().semantics().authorization,
        )?;
        if state
            .fences
            .get(&key)
            .is_some_and(|current| current != &baseline.identity().semantics())
        {
            return Err(ReferenceError::Scope);
        }
        if let Some(position) = state
            .entries
            .iter()
            .position(|entry| entry.is_valid() && entry.identity() == baseline.identity())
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
