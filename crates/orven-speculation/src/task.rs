use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::Arc,
};

use crate::{ExecutionError, completion::Completion};

pub(crate) trait Task: Send {
    fn execute(&mut self);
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
    F: FnOnce() -> Result<T, ExecutionError> + Send,
    T: Send,
{
    fn execute(&mut self) {
        self.outcome = Some(match self.work.take() {
            Some(work) => {
                catch_unwind(AssertUnwindSafe(work)).unwrap_or(Err(ExecutionError::Panicked))
            }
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
        drop(work);
        completion.finish(Err(error));
    }
}
