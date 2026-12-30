mod completion;
mod descriptor;
mod error;
mod governor;
mod pool;
mod queue;
mod task;
pub use descriptor::{WorkClass, WorkContext, WorkDescriptor, WorkEstimate};
pub use governor::ScopeLimits;

pub use completion::WorkHandle;
pub use error::{Backpressure, ExecutionError};
pub use pool::{CpuExecutor, CpuPool, PoolConfig};
pub use queue::{BoundedQueue, QueueFull};
