use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, Condvar, Mutex},
    task::{Context, Poll, Waker},
};

use crate::{ExecutionError, WorkCancellation};

struct ResultState<T> {
    outcome: Option<Result<T, ExecutionError>>,
    finished: bool,
    waker: Option<Waker>,
}
pub(crate) struct Completion<T> {
    state: Mutex<ResultState<T>>,
    ready: Condvar,
}
pub struct WorkHandle<T> {
    cancellation: WorkCancellation,
    completion: Arc<Completion<T>>,
}
impl<T> Completion<T> {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(ResultState {
                outcome: None,
                finished: false,
                waker: None,
            }),
            ready: Condvar::new(),
        })
    }
    pub(crate) fn finish(&self, outcome: Result<T, ExecutionError>) {
        let waker = {
            let mut state = match self.state.lock() {
                Ok(state) => state,
                Err(poisoned) => poisoned.into_inner(),
            };
            if state.finished {
                return;
            }
            state.outcome = Some(outcome);
            state.finished = true;
            state.waker.take()
        };
        self.ready.notify_all();
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}
impl<T> WorkHandle<T> {
    pub(crate) fn new(completion: Arc<Completion<T>>, cancellation: WorkCancellation) -> Self {
        Self {
            completion,
            cancellation,
        }
    }
    pub fn cancellation(&self) -> WorkCancellation {
        self.cancellation.clone()
    }
    pub fn cancel(&self) -> Result<bool, ExecutionError> {
        self.cancellation.cancel()
    }
    pub fn try_take(&mut self) -> Result<Option<T>, ExecutionError> {
        let mut state = self
            .completion
            .state
            .lock()
            .map_err(|_| ExecutionError::Poisoned)?;
        match state.outcome.take() {
            Some(outcome) => outcome.map(Some),
            None if state.finished => Err(ExecutionError::AlreadyConsumed),
            None => Ok(None),
        }
    }
    pub fn wait_blocking(self) -> Result<T, ExecutionError> {
        if self.cancellation.on_worker() {
            return Err(ExecutionError::WouldDeadlock);
        }
        let mut state = self
            .completion
            .state
            .lock()
            .map_err(|_| ExecutionError::Poisoned)?;
        loop {
            if let Some(outcome) = state.outcome.take() {
                return outcome;
            }
            if state.finished {
                return Err(ExecutionError::AlreadyConsumed);
            }
            state = self
                .completion
                .ready
                .wait(state)
                .map_err(|_| ExecutionError::Poisoned)?;
        }
    }
}
impl<T> Drop for WorkHandle<T> {
    fn drop(&mut self) {
        self.cancellation.cancel_on_drop();
    }
}
impl<T> Future for WorkHandle<T> {
    type Output = Result<T, ExecutionError>;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let waker = cx.waker().clone();
        let mut state = match self.completion.state.lock() {
            Ok(state) => state,
            Err(_) => return Poll::Ready(Err(ExecutionError::Poisoned)),
        };
        if let Some(outcome) = state.outcome.take() {
            return Poll::Ready(outcome);
        }
        if state.finished {
            return Poll::Ready(Err(ExecutionError::AlreadyConsumed));
        }
        let previous = state.waker.replace(waker);
        drop(state);
        drop(previous);
        Poll::Pending
    }
}
