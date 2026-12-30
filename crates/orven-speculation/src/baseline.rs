use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use orven_branch::{RootPin, RootRegistry};
use orven_core::{clock::ClockContext, page::PageReader, scope::SnapshotReference};
use orven_storage::tree::{TreeReader, TreeRoot};

use crate::{
    AggregateValue, EvaluationQuery, ExecutionError, ReferenceError, ScanLimits, ScanProgress,
    WorkContext,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BaselineObservation {
    pub value: AggregateValue,
    pub progress: ScanProgress,
    pub reused: bool,
}
pub struct BaselineSnapshot {
    valid: AtomicBool,
    pin: RootPin,
    snapshot: SnapshotReference,
    identity: crate::BaselineIdentity,
    query: Arc<EvaluationQuery>,
    clock: ClockContext,
    limits: ScanLimits,
    result: Mutex<Option<BaselineObservation>>,
}
impl BaselineSnapshot {
    pub fn is_valid(&self) -> bool {
        self.valid.load(Ordering::Acquire)
    }
    pub(crate) fn invalidate(&self) {
        self.valid.store(false, Ordering::Release);
    }
    pub fn memory_bytes(&self) -> usize {
        8192usize
            .saturating_add(size_of::<Self>())
            .saturating_add(self.query.memory_bytes())
            .saturating_add(self.identity.operation.capacity())
    }
    pub fn new(
        registry: &RootRegistry,
        snapshot: &SnapshotReference,
        query: Arc<EvaluationQuery>,
        semantics: crate::SemanticScope,
        clock: ClockContext,
        limits: ScanLimits,
        cancellation: &orven_core::cancellation::CancellationToken,
    ) -> Result<Self, ReferenceError> {
        limits.validate()?;
        semantics.validate()?;
        let pin = registry
            .pin_snapshot(snapshot, cancellation)
            .map_err(ExecutionError::from)?;
        let identity = crate::BaselineIdentity {
            snapshot: snapshot.clone(),
            branch: pin
                .reference()
                .branch()
                .ok_or(ReferenceError::Scope)?
                .clone(),
            root: pin.root().clone(),
            operation: query.normalized_operation()?,
            semantics,
            clock,
        };
        Ok(Self {
            valid: AtomicBool::new(true),
            pin,
            identity,
            snapshot: snapshot.clone(),
            query,
            clock,
            limits,
            result: Mutex::new(None),
        })
    }
    pub fn root(&self) -> &TreeRoot {
        self.pin.root()
    }
    pub fn identity(&self) -> &crate::BaselineIdentity {
        &self.identity
    }
    pub fn snapshot(&self) -> &SnapshotReference {
        &self.snapshot
    }
    pub fn query(&self) -> &EvaluationQuery {
        &self.query
    }
    pub fn clock(&self) -> ClockContext {
        self.clock
    }
    pub fn observed(&self) -> Result<Option<BaselineObservation>, ReferenceError> {
        if !self.is_valid() {
            return Ok(None);
        }
        let cached = match self.result.try_lock() {
            Ok(cached) => cached,
            Err(std::sync::TryLockError::WouldBlock) => return Ok(None),
            Err(std::sync::TryLockError::Poisoned(_)) => {
                return Err(ExecutionError::Poisoned.into());
            }
        };
        Ok(if self.is_valid() { *cached } else { None })
    }
    pub fn evaluate<R: PageReader + ?Sized>(
        &self,
        reader: &TreeReader<'_, R>,
        work: &mut WorkContext,
    ) -> Result<BaselineObservation, ReferenceError> {
        work.check()?;
        if !self.is_valid() {
            return Err(ReferenceError::Scope);
        }
        if work.descriptor().root() != self.root()
            || work.descriptor().branch()
                != self.pin.reference().branch().ok_or(ReferenceError::Scope)?
            || work.descriptor().clock() != self.clock
        {
            return Err(ReferenceError::Scope);
        }
        let mut cached = loop {
            work.check()?;
            if !self.is_valid() {
                return Err(ReferenceError::Scope);
            }
            match self.result.try_lock() {
                Ok(cached) => break cached,
                Err(std::sync::TryLockError::WouldBlock) => {
                    std::thread::park_timeout(std::time::Duration::from_millis(1))
                }
                Err(std::sync::TryLockError::Poisoned(_)) => {
                    return Err(ExecutionError::Poisoned.into());
                }
            }
        };
        work.check()?;
        if !self.is_valid() {
            return Err(ReferenceError::Scope);
        }
        if let Some(result) = *cached {
            work.charge(1)?;
            return Ok(BaselineObservation {
                reused: true,
                ..result
            });
        }
        let (value, progress) = self.query.evaluate(reader, work, self.limits)?;
        if !self.is_valid() {
            return Err(ReferenceError::Scope);
        }
        let result = BaselineObservation {
            value,
            progress,
            reused: false,
        };
        *cached = Some(result);
        Ok(result)
    }
}
