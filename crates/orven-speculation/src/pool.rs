use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Condvar, Mutex},
    thread::{self, JoinHandle},
};

use crate::{
    Backpressure, BoundedQueue, ExecutionError, WorkContext, WorkDescriptor, WorkHandle,
    completion::Completion,
    task::{Task, TypedTask},
};

#[derive(Clone, Copy, Debug)]
pub struct PoolConfig {
    pub workers: usize,
    pub queue_capacity: usize,
    pub maximum_memory_bytes: u64,
    pub maximum_execution_units: u64,
}
impl Default for PoolConfig {
    fn default() -> Self {
        Self {
            workers: thread::available_parallelism().map_or(1, |count| count.get().min(32)),
            queue_capacity: 1024,
            maximum_memory_bytes: 67_108_864,
            maximum_execution_units: 1_000_000_000,
        }
    }
}
struct Job {
    descriptor: WorkDescriptor,
    task: Box<dyn Task>,
}
struct State {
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
impl CpuPool {
    pub fn new(config: PoolConfig) -> Result<Self, ExecutionError> {
        if config.workers == 0
            || config.workers > 256
            || config.maximum_memory_bytes == 0
            || config.maximum_memory_bytes > 1_073_741_824
            || config.maximum_execution_units == 0
        {
            return Err(ExecutionError::InvalidLimits);
        }
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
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
            let worker = thread::Builder::new()
                .name(format!("orven-cpu-{index}"))
                .spawn(move || worker_loop(shared))
                .map_err(ExecutionError::ThreadStart)?;
            pool.workers.push(worker);
        }
        Ok(pool)
    }
    pub fn executor(&self) -> CpuExecutor {
        self.executor.clone()
    }
}
impl CpuExecutor {
    pub fn submit<F, T>(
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
        let (completion, handle) = Completion::pair();
        let job = Job {
            descriptor,
            task: Box::new(TypedTask {
                work: Some(work),
                outcome: None,
                completion,
            }),
        };
        state
            .queue
            .try_push(job)
            .map_err(|_| ExecutionError::Backpressure(Backpressure::GlobalQueue))?;
        state.reserved_memory = memory;
        state.reserved_units = units;
        drop(state);
        self.shared.changed.notify_one();
        Ok(handle)
    }
}
fn worker_loop(shared: Arc<Shared>) {
    loop {
        let mut state = match shared.state.lock() {
            Ok(state) => state,
            Err(_) => {
                fail_pending(&shared);
                return;
            }
        };
        let job = loop {
            if let Some(job) = state.queue.try_pop() {
                state.active += 1;
                break job;
            }
            if state.closing {
                return;
            }
            state = match shared.changed.wait(state) {
                Ok(state) => state,
                Err(_) => {
                    fail_pending(&shared);
                    return;
                }
            };
        };
        drop(state);
        let estimate = job.descriptor.estimate();
        let mut context = WorkContext::new(job.descriptor);
        let mut task = job.task;
        task.execute(&mut context);
        drop(context);
        match shared.state.lock() {
            Ok(mut state) => {
                state.active = state.active.saturating_sub(1);
                state.reserved_memory = state
                    .reserved_memory
                    .saturating_sub(estimate.memory_bytes());
                state.reserved_units = state
                    .reserved_units
                    .saturating_sub(estimate.execution_units());
            }
            Err(_) => fail_pending(&shared),
        }
        shared.changed.notify_all();
        let _ = catch_unwind(AssertUnwindSafe(|| task.complete()));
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
            state.queue.try_pop()
        };
        match job {
            Some(job) => {
                let _ = catch_unwind(AssertUnwindSafe(|| {
                    job.task.reject(ExecutionError::Poisoned)
                }));
            }
            None => break,
        }
    }
    shared.changed.notify_all();
}
impl Drop for CpuPool {
    fn drop(&mut self) {
        {
            let mut state = match self.executor.shared.state.lock() {
                Ok(state) => state,
                Err(poisoned) => poisoned.into_inner(),
            };
            state.closing = true;
        }
        self.executor.shared.changed.notify_all();
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}
