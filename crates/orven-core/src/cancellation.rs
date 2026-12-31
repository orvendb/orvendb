use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::{Error, ErrorKind, Result};

#[derive(Debug, Default)]
struct CancellationState {
    cancelled: AtomicBool,
    parent: Option<CancellationToken>,
    depth: u8,
    deadline: Option<std::time::Instant>,
}
#[derive(Clone, Debug, Default)]
pub struct CancellationToken {
    state: Arc<CancellationState>,
}

impl CancellationToken {
    pub fn cancel(&self) {
        self.state.cancelled.store(true, Ordering::Release);
    }

    pub fn is_cancelled(&self) -> bool {
        let mut current = Some(self);
        while let Some(token) = current {
            if token.state.cancelled.load(Ordering::Acquire)
                || token
                    .state
                    .deadline
                    .is_some_and(|d| std::time::Instant::now() >= d)
            {
                return true;
            }
            current = token.state.parent.as_ref();
        }
        false
    }
    pub fn deadline_expired(&self) -> bool {
        let now = std::time::Instant::now();
        let mut current = Some(self);
        while let Some(token) = current {
            if token.state.deadline.is_some_and(|d| now >= d) {
                return true;
            }
            current = token.state.parent.as_ref();
        }
        false
    }
    pub fn child(&self) -> Result<Self> {
        self.child_inner(None)
    }
    pub fn child_with_deadline(&self, deadline: std::time::Instant) -> Result<Self> {
        self.child_inner(Some(deadline))
    }
    fn child_inner(&self, deadline: Option<std::time::Instant>) -> Result<Self> {
        if self.state.depth >= 32 {
            return Err(Error::new(ErrorKind::ResourceExhausted));
        }
        Ok(Self {
            state: Arc::new(CancellationState {
                cancelled: AtomicBool::new(false),
                parent: Some(self.clone()),
                depth: self.state.depth + 1,
                deadline,
            }),
        })
    }

    pub fn check(&self) -> Result<()> {
        if self.is_cancelled() {
            Err(Error::new(ErrorKind::Cancelled))
        } else {
            Ok(())
        }
    }
}

pub const CAPABILITY: crate::capability::CapabilityStatus =
    crate::capability::CapabilityStatus::Available;
