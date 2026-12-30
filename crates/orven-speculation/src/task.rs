use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::Arc,
};

use crate::telemetry::TaskStatus;
use crate::{ExecutionError, WorkContext, completion::Completion};

pub(crate) trait Task: Send {
    fn status(&self) -> TaskStatus;
    fn execute(&mut self, context: &mut WorkContext);
    fn complete(self: Box<Self>);
    fn reject(self: Box<Self>, error: ExecutionError);
}
pub(crate) struct TypedTask<F, T> {
    pub(crate) work: Option<F>,
    pub(crate) outcome: Option<Result<T, ExecutionError>>,
    pub(crate) completion: Arc<Completion<T>>,
}
impl<F, T> Task for TypedTask<F, T>
where
    F: FnOnce(&mut WorkContext) -> Result<T, ExecutionError> + Send,
    T: Send,
{
    fn status(&self) -> TaskStatus {
        match self.outcome.as_ref() {
            Some(Ok(_)) => TaskStatus::Succeeded,
            Some(Err(ExecutionError::Cancelled)) => TaskStatus::Cancelled,
            Some(Err(ExecutionError::Panicked)) | None => TaskStatus::Panicked,
            _ => TaskStatus::Failed,
        }
    }
    fn execute(&mut self, context: &mut WorkContext) {
        self.outcome = Some(match self.work.take() {
            Some(work) => catch_unwind(AssertUnwindSafe(|| {
                context.check().and_then(|()| work(context))
            }))
            .unwrap_or(Err(ExecutionError::Panicked)),
            None => Err(ExecutionError::AlreadyConsumed),
        });
    }
    fn complete(self: Box<Self>) {
        let Self {
            outcome,
            completion,
            ..
        } = *self;
        completion.finish(outcome.unwrap_or(Err(ExecutionError::Panicked)));
    }
    fn reject(self: Box<Self>, error: ExecutionError) {
        let Self {
            work, completion, ..
        } = *self;
        let dropped = catch_unwind(AssertUnwindSafe(|| drop(work)));
        completion.finish(Err(if dropped.is_err() {
            ExecutionError::Panicked
        } else {
            error
        }));
    }
}
