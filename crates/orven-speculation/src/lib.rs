mod batch;
mod completion;
mod descriptor;
mod error;
mod governor;
mod pool;
mod queue;
mod task;
mod telemetry;
pub use batch::{BatchLimits, BatchProgress, WorkItem};
pub use descriptor::{WorkClass, WorkContext, WorkDescriptor, WorkEstimate};
pub use governor::ScopeLimits;
pub use telemetry::{QueueTelemetry, SchedulerSnapshot, ScopeLoad};

pub use completion::WorkHandle;
pub use error::{Backpressure, ExecutionError};
pub use pool::{CpuExecutor, CpuPool, PoolConfig, Shutdown, ShutdownMode, WorkCancellation};
pub use queue::{BoundedQueue, QueueFull};
