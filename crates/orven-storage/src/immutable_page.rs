use std::fmt;
use std::sync::Arc;

use crate::{PageHeader, PageReadBuffer};

#[derive(Clone)]
pub struct ImmutablePage {
    frame: Arc<PageReadBuffer>,
}

impl ImmutablePage {
    pub fn from_verified(frame: PageReadBuffer) -> Self {
        Self {
            frame: Arc::new(frame),
        }
    }
    pub fn header(&self) -> PageHeader {
        self.frame.header()
    }
    pub fn bytes(&self) -> &[u8] {
        self.frame.bytes()
    }
    pub fn payload(&self) -> &[u8] {
        self.frame.payload()
    }
    pub fn byte_length(&self) -> u64 {
        self.frame.bytes().len() as u64
    }
    pub fn shares_allocation(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.frame, &other.frame)
    }
}

impl fmt::Debug for ImmutablePage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ImmutablePage")
            .field("header", &self.header())
            .finish_non_exhaustive()
    }
}
