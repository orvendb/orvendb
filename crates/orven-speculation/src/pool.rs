use std::{
    cell::Cell,
    collections::HashMap,
    future::Future,
    panic::{AssertUnwindSafe, catch_unwind},
    pin::Pin,
    sync::{Arc, Condvar, Mutex, Weak},
    task::{Context, Poll, Waker},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use crate::{
    Backpressure, BoundedQueue, ExecutionError, ScopeLimits, WorkClass, WorkContext,
    WorkDescriptor, WorkHandle,
    completion::Completion,
    governor::{BranchWorkKey, Governor},
    task::{Task, TypedTask},
    telemetry::{QueueTelemetry, SchedulerSnapshot, ScopeLoad, TaskStatus},
};

#[derive(Clone, Copy, Debug)]
pub struct PoolConfig {
    pub production_burst: usize,
    pub production_reserve_percent: u8,
    pub database_limits: ScopeLimits,
    pub branch_limits: ScopeLimits,
    pub workers: usize,
    pub queue_capacity: usize,
    pub maximum_memory_bytes: u64,
    pub maximum_execution_units: u64,
}
impl Default for PoolConfig {
    fn default() -> Self {
        let workers = thread::available_parallelism().map_or(1, |count| count.get().min(32));
        Self {
            production_burst: 3,
            production_reserve_percent: 12,
            database_limits: ScopeLimits {
                maximum_queued: 256,
                maximum_running: workers.div_ceil(2),
            },
            branch_limits: ScopeLimits {
                maximum_queued: 64,
                maximum_running: 2,
            },
            workers,
            queue_capacity: 1024,
            maximum_memory_bytes: 67_108_864,
            maximum_execution_units: 1_000_000_000,
        }
    }
}
struct Job {
    enqueued: Instant,
    id: u64,
    key: BranchWorkKey,
    descriptor: WorkDescriptor,
    task: Box<dyn Task>,
}
struct State {
    workers_alive: usize,
    cancel_shutdown: bool,
    shutdown_waker: Option<Waker>,
    totals: QueueTelemetry,
    next_id: u64,
    running: HashMap<u64, orven_core::cancellation::CancellationToken>,
    production_streak: usize,
    governor: Governor,
    reserved_memory: u64,
    reserved_units: u64,
    config: PoolConfig,
    queue: BoundedQueue<Job>,
    active: usize,
    closing: bool,
}
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}
#[derive(Clone)]
pub struct CpuExecutor {
    shared: Arc<Shared>,
}
pub struct CpuPool {
    executor: CpuExecutor,
    workers: Vec<JoinHandle<()>>,
}
thread_local! { static CURRENT_POOL:Cell<usize>=const {Cell::new(0)}; }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShutdownMode {
    Drain,
    Cancel,
}
pub struct Shutdown<'a> {
    pool: &'a mut CpuPool,
}
impl Future for Shutdown<'_> {
    type Output = Result<SchedulerSnapshot, ExecutionError>;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let waker = cx.waker().clone();
        let mut state = match self.pool.executor.shared.state.lock() {
            Ok(state) => state,
            Err(_) => return Poll::Ready(Err(ExecutionError::Poisoned)),
        };
        if state.workers_alive == 0 {
            drop(state);
            return Poll::Ready(self.pool.executor.snapshot());
        }
        let previous = state.shutdown_waker.replace(waker);
        drop(state);
        drop(previous);
        Poll::Pending
    }
}
struct WorkerExit {
    shared: Arc<Shared>,
}
impl Drop for WorkerExit {
    fn drop(&mut self) {
        let waker = {
            let mut state = match self.shared.state.lock() {
                Ok(state) => state,
                Err(poisoned) => poisoned.into_inner(),
            };
            state.workers_alive = state.workers_alive.saturating_sub(1);
            if state.workers_alive == 0 {
                state.shutdown_waker.take()
            } else {
                None
            }
        };
        CURRENT_POOL.with(|current| current.set(0));
        self.shared.changed.notify_all();
        if let Some(waker) = waker
            && catch_unwind(AssertUnwindSafe(|| waker.wake())).is_err()
        {
            record_wake_failure(&self.shared);
        }
    }
}
#[derive(Clone)]
pub struct WorkCancellation {
    shared: Weak<Shared>,
    id: u64,
}
impl WorkCancellation {
    pub(crate) fn on_worker(&self) -> bool {
        self.shared.upgrade().is_some_and(|shared| {
            CURRENT_POOL.with(|current| current.get() == Arc::as_ptr(&shared) as usize)
        })
    }
    pub fn cancel(&self) -> Result<bool, ExecutionError> {
        let Some(shared) = self.shared.upgrade() else {
            return Ok(false);
        };
        let mut state = shared.state.lock().map_err(|_| ExecutionError::Poisoned)?;
        let position = state.queue.iter().position(|job| job.id == self.id);
        if let Some(position) = position {
            let job = state
                .queue
                .remove(position)
                .ok_or(ExecutionError::Poisoned)?;
            state.governor.release(&job.key, false)?;
            state.reserved_memory = state
                .reserved_memory
                .checked_sub(job.descriptor.estimate().memory_bytes())
                .ok_or(ExecutionError::Poisoned)?;
            state.reserved_units = state
                .reserved_units
                .checked_sub(job.descriptor.estimate().execution_units())
                .ok_or(ExecutionError::Poisoned)?;
            state.totals.waited(job.enqueued.elapsed());
            state.totals.finished(TaskStatus::Cancelled, Duration::ZERO);
            drop(state);
            job.descriptor.cancellation().cancel();
            drop(job.descriptor);
            shared.changed.notify_all();
            if catch_unwind(AssertUnwindSafe(|| {
                job.task.reject(ExecutionError::Cancelled)
            }))
            .is_err()
            {
                record_wake_failure(&shared);
                return Err(ExecutionError::Panicked);
            }
            Ok(true)
        } else if let Some(token) = state.running.get(&self.id) {
            token.cancel();
            Ok(true)
        } else {
            Ok(false)
        }
    }
    pub(crate) fn cancel_on_drop(&self) {
        if self.cancel().is_err()
            && let Some(shared) = self.shared.upgrade()
        {
            fail_pending(&shared);
        }
    }
}
impl CpuPool {
    pub fn new(config: PoolConfig) -> Result<Self, ExecutionError> {
        config.branch_limits.validate()?;
        config.database_limits.validate()?;
        if config.production_burst == 0
            || config.production_burst > 1024
            || config.production_reserve_percent > 50
        {
            return Err(ExecutionError::InvalidLimits);
        }
        if config.workers == 0
            || config.workers > 256
            || config.maximum_memory_bytes == 0
            || config.maximum_memory_bytes > 1_073_741_824
            || config.maximum_execution_units == 0
        {
            return Err(ExecutionError::InvalidLimits);
        }
        let mut running = HashMap::new();
        running.try_reserve(config.workers).map_err(|error| {
            orven_core::Error::with_source(orven_core::ErrorKind::ResourceExhausted, error)
        })?;
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                workers_alive: 0,
                cancel_shutdown: false,
                shutdown_waker: None,
                totals: QueueTelemetry::default(),
                next_id: 0,
                running,
                production_streak: 0,
                governor: Governor::default(),
                reserved_memory: 0,
                reserved_units: 0,
                config,
                queue: BoundedQueue::new(config.queue_capacity)?,
                active: 0,
                closing: false,
            }),
            changed: Condvar::new(),
        });
        let mut pool = Self {
            executor: CpuExecutor { shared },
            workers: Vec::new(),
        };
        pool.workers
            .try_reserve_exact(config.workers)
            .map_err(|error| {
                orven_core::Error::with_source(orven_core::ErrorKind::ResourceExhausted, error)
            })?;
        for index in 0..config.workers {
            let shared = pool.executor.shared.clone();
            {
                let mut state = shared.state.lock().map_err(|_| ExecutionError::Poisoned)?;
                state.workers_alive += 1;
            }
            let worker = match thread::Builder::new()
                .name(format!("orven-cpu-{index}"))
                .spawn(move || worker_loop(shared))
            {
                Ok(worker) => worker,
                Err(error) => {
                    let mut state = pool
                        .executor
                        .shared
                        .state
                        .lock()
                        .map_err(|_| ExecutionError::Poisoned)?;
                    state.workers_alive = state.workers_alive.saturating_sub(1);
                    return Err(ExecutionError::ThreadStart(error));
                }
            };
            pool.workers.push(worker);
        }
        Ok(pool)
    }
    pub fn executor(&self) -> CpuExecutor {
        self.executor.clone()
    }
    pub fn shutdown(&mut self, mode: ShutdownMode) -> Result<Shutdown<'_>, ExecutionError> {
        if CURRENT_POOL.with(|current| current.get() == Arc::as_ptr(&self.executor.shared) as usize)
        {
            return Err(ExecutionError::WouldDeadlock);
        }
        self.executor.begin_shutdown(mode)?;
        Ok(Shutdown { pool: self })
    }
    pub fn shutdown_blocking(
        &mut self,
        mode: ShutdownMode,
        timeout: Duration,
    ) -> Result<SchedulerSnapshot, ExecutionError> {
        if CURRENT_POOL.with(|current| current.get() == Arc::as_ptr(&self.executor.shared) as usize)
        {
            return Err(ExecutionError::WouldDeadlock);
        }
        let deadline = Instant::now()
            .checked_add(timeout)
            .ok_or(ExecutionError::InvalidLimits)?;
        self.executor.begin_shutdown(mode)?;
        let mut state = self
            .executor
            .shared
            .state
            .lock()
            .map_err(|_| ExecutionError::Poisoned)?;
        while state.workers_alive > 0 {
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .ok_or(ExecutionError::ShutdownTimeout)?;
            let (next, wait) = self
                .executor
                .shared
                .changed
                .wait_timeout(state, remaining)
                .map_err(|_| ExecutionError::Poisoned)?;
            state = next;
            if wait.timed_out() && state.workers_alive > 0 {
                return Err(ExecutionError::ShutdownTimeout);
            }
        }
        drop(state);
        let mut failed = false;
        for worker in self.workers.drain(..) {
            if worker.join().is_err() {
                failed = true;
            }
        }
        if failed {
            return Err(ExecutionError::WorkerJoin);
        }
        self.executor.snapshot()
    }
}
impl CpuExecutor {
    pub fn begin_shutdown(&self, mode: ShutdownMode) -> Result<(), ExecutionError> {
        {
            let mut state = self
                .shared
                .state
                .lock()
                .map_err(|_| ExecutionError::Poisoned)?;
            state.closing = true;
            state.cancel_shutdown |= mode == ShutdownMode::Cancel;
            if state.cancel_shutdown {
                for token in state.running.values() {
                    token.cancel();
                }
            }
        }
        self.shared.changed.notify_all();
        if mode == ShutdownMode::Cancel {
            loop {
                let id = {
                    let state = self
                        .shared
                        .state
                        .lock()
                        .map_err(|_| ExecutionError::Poisoned)?;
                    state.queue.iter().next().map(|job| job.id)
                };
                let Some(id) = id else { break };
                WorkCancellation {
                    shared: Arc::downgrade(&self.shared),
                    id,
                }
                .cancel()?;
            }
        }
        Ok(())
    }
    pub fn snapshot(&self) -> Result<SchedulerSnapshot, ExecutionError> {
        let state = self
            .shared
            .state
            .lock()
            .map_err(|_| ExecutionError::Poisoned)?;
        let (tracked_branches, tracked_databases) = state.governor.tracked();
        Ok(SchedulerSnapshot {
            workers_alive: state.workers_alive,
            queued: state.queue.len(),
            running: state.active,
            reserved_memory_bytes: state.reserved_memory,
            reserved_execution_units: state.reserved_units,
            tracked_branches,
            tracked_databases,
            accepting: !state.closing,
            totals: state.totals,
        })
    }
    pub fn branch_load(
        &self,
        branch: &orven_branch::BranchIdentity,
    ) -> Result<ScopeLoad, ExecutionError> {
        let key = BranchWorkKey::for_branch(branch)?;
        Ok(self
            .shared
            .state
            .lock()
            .map_err(|_| ExecutionError::Poisoned)?
            .governor
            .branch_load(&key))
    }
    pub fn database_load(
        &self,
        store: &orven_core::identifier::StoreId,
        database: &orven_core::scope::DatabaseScope,
    ) -> Result<ScopeLoad, ExecutionError> {
        Ok(self
            .shared
            .state
            .lock()
            .map_err(|_| ExecutionError::Poisoned)?
            .governor
            .database_load(store, database))
    }
    pub fn submit<F, T>(
        &self,
        descriptor: WorkDescriptor,
        work: F,
    ) -> Result<WorkHandle<T>, ExecutionError>
    where
        F: FnOnce(&mut WorkContext) -> Result<T, ExecutionError> + Send + 'static,
        T: Send + 'static,
    {
        let result = self.submit_inner(descriptor, work);
        if result.is_err() {
            let mut state = self
                .shared
                .state
                .lock()
                .map_err(|_| ExecutionError::Poisoned)?;
            state.totals.rejected = state.totals.rejected.saturating_add(1);
        }
        result
    }
    fn submit_inner<F, T>(
        &self,
        descriptor: WorkDescriptor,
        work: F,
    ) -> Result<WorkHandle<T>, ExecutionError>
    where
        F: FnOnce(&mut WorkContext) -> Result<T, ExecutionError> + Send + 'static,
        T: Send + 'static,
    {
        let mut state = self
            .shared
            .state
            .lock()
            .map_err(|_| ExecutionError::Poisoned)?;
        if state.closing {
            return Err(ExecutionError::Closed);
        }
        if descriptor.cancellation().is_cancelled() {
            return Err(ExecutionError::Cancelled);
        }
        let estimate = descriptor.estimate();
        let memory = state
            .reserved_memory
            .checked_add(estimate.memory_bytes())
            .filter(|used| *used <= state.config.maximum_memory_bytes)
            .ok_or(ExecutionError::Backpressure(Backpressure::Memory))?;
        let units = state
            .reserved_units
            .checked_add(estimate.execution_units())
            .filter(|used| *used <= state.config.maximum_execution_units)
            .ok_or(ExecutionError::Backpressure(Backpressure::Execution))?;
        if state.queue.len() >= state.queue.capacity() {
            return Err(ExecutionError::Backpressure(Backpressure::GlobalQueue));
        }
        if descriptor.class() == WorkClass::Speculative {
            let reserve =
                state.queue.capacity() * usize::from(state.config.production_reserve_percent) / 100;
            let speculative = state
                .queue
                .iter()
                .filter(|job| job.descriptor.class() == WorkClass::Speculative)
                .count();
            if speculative >= state.queue.capacity() - reserve {
                return Err(ExecutionError::Backpressure(
                    Backpressure::ProductionReserve,
                ));
            }
        }
        let id = state.next_id.checked_add(1).ok_or(ExecutionError::Closed)?;
        let key = BranchWorkKey::new(&descriptor)?;
        let limits = state.config.branch_limits;
        let database_limits = state.config.database_limits;
        state.governor.admit(&key, limits, database_limits)?;
        let completion = Completion::new();
        let job = Job {
            enqueued: Instant::now(),
            id,
            key,
            descriptor,
            task: Box::new(TypedTask {
                work: Some(work),
                outcome: None,
                completion: completion.clone(),
            }),
        };
        state
            .queue
            .try_push(job)
            .map_err(|_| ExecutionError::Backpressure(Backpressure::GlobalQueue))?;
        state.reserved_memory = memory;
        state.reserved_units = units;
        state.next_id = id;
        state.totals.accepted = state.totals.accepted.saturating_add(1);
        drop(state);
        self.shared.changed.notify_one();
        Ok(WorkHandle::new(
            completion,
            WorkCancellation {
                shared: Arc::downgrade(&self.shared),
                id,
            },
        ))
    }
}
fn worker_loop(shared: Arc<Shared>) {
    CURRENT_POOL.with(|current| current.set(Arc::as_ptr(&shared) as usize));
    let _exit = WorkerExit {
        shared: shared.clone(),
    };
    loop {
        let mut state = match shared.state.lock() {
            Ok(state) => state,
            Err(poisoned) => {
                drop(poisoned.into_inner());
                fail_pending(&shared);
                return;
            }
        };
        let job = loop {
            let mut production = None;
            let mut speculative = None;
            for (position, job) in state.queue.iter().enumerate() {
                if state.governor.can_run(
                    &job.key,
                    state.config.branch_limits,
                    state.config.database_limits,
                ) {
                    match job.descriptor.class() {
                        WorkClass::Production if production.is_none() => {
                            production = Some(position)
                        }
                        WorkClass::Speculative if speculative.is_none() => {
                            speculative = Some(position)
                        }
                        _ => (),
                    }
                }
                if production.is_some() && speculative.is_some() {
                    break;
                }
            }
            let position = match (production, speculative) {
                (Some(production), Some(speculative)) => Some(
                    if state.production_streak >= state.config.production_burst {
                        speculative
                    } else {
                        production
                    },
                ),
                (production, speculative) => production.or(speculative),
            };
            if let Some(position) = position
                && let Some(job) = state.queue.remove(position)
            {
                if state.governor.start(&job.key).is_err() {
                    state.closing = true;
                    drop(state);
                    drop(job.descriptor);
                    job.task.reject(ExecutionError::Poisoned);
                    fail_pending(&shared);
                    return;
                }
                state.active += 1;
                if state.cancel_shutdown {
                    job.descriptor.cancellation().cancel();
                }
                state.totals.started = state.totals.started.saturating_add(1);
                state.totals.waited(job.enqueued.elapsed());
                state
                    .running
                    .insert(job.id, job.descriptor.cancellation().clone());
                state.production_streak = if job.descriptor.class() == WorkClass::Production {
                    state
                        .production_streak
                        .saturating_add(1)
                        .min(state.config.production_burst)
                } else {
                    0
                };
                break job;
            }
            if state.closing && state.queue.is_empty() {
                return;
            }
            state = match shared.changed.wait(state) {
                Ok(state) => state,
                Err(poisoned) => {
                    drop(poisoned.into_inner());
                    fail_pending(&shared);
                    return;
                }
            };
        };
        drop(state);
        let estimate = job.descriptor.estimate();
        let mut context = WorkContext::new(job.descriptor);
        let mut task = job.task;
        let started = Instant::now();
        task.execute(&mut context);
        drop(context);
        match shared.state.lock() {
            Ok(mut state) => {
                state.totals.finished(task.status(), started.elapsed());
                state.running.remove(&job.id);
                if state.governor.release(&job.key, true).is_err() {
                    state.closing = true;
                }
                state.active = state.active.saturating_sub(1);
                state.reserved_memory = state
                    .reserved_memory
                    .saturating_sub(estimate.memory_bytes());
                state.reserved_units = state
                    .reserved_units
                    .saturating_sub(estimate.execution_units());
            }
            Err(poisoned) => {
                drop(poisoned.into_inner());
                fail_pending(&shared)
            }
        }
        shared.changed.notify_all();
        if catch_unwind(AssertUnwindSafe(|| task.complete())).is_err() {
            record_wake_failure(&shared);
        }
    }
}
fn fail_pending(shared: &Shared) {
    loop {
        let job = {
            let mut state = match shared.state.lock() {
                Ok(state) => state,
                Err(poisoned) => poisoned.into_inner(),
            };
            state.closing = true;
            let job = state.queue.try_pop();
            if let Some(job) = &job {
                state.totals.waited(job.enqueued.elapsed());
                state.totals.finished(TaskStatus::Failed, Duration::ZERO);
                if state.governor.release(&job.key, false).is_err() {
                    state.closing = true;
                }
                state.reserved_memory = state
                    .reserved_memory
                    .saturating_sub(job.descriptor.estimate().memory_bytes());
                state.reserved_units = state
                    .reserved_units
                    .saturating_sub(job.descriptor.estimate().execution_units());
            }
            job
        };
        match job {
            Some(job) => {
                drop(job.descriptor);
                if catch_unwind(AssertUnwindSafe(|| {
                    job.task.reject(ExecutionError::Poisoned)
                }))
                .is_err()
                {
                    record_wake_failure(shared);
                }
            }
            None => break,
        }
    }
    shared.changed.notify_all();
}
fn record_wake_failure(shared: &Shared) {
    let mut state = match shared.state.lock() {
        Ok(state) => state,
        Err(poisoned) => poisoned.into_inner(),
    };
    state.totals.wake_failures = state.totals.wake_failures.saturating_add(1);
}
impl Drop for CpuPool {
    fn drop(&mut self) {
        if self.executor.begin_shutdown(ShutdownMode::Cancel).is_err() {
            fail_pending(&self.executor.shared);
        }
        let current = thread::current().id();
        for worker in self.workers.drain(..) {
            if worker.thread().id() != current && worker.join().is_err() {
                fail_pending(&self.executor.shared);
            }
        }
    }
}
