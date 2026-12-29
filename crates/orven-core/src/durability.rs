use std::error::Error as StdError;
use std::fmt;

use crate::{Error, ErrorKind};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DurabilityMode {
    Synchronous,
    Asynchronous,
    Ephemeral,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CommitEvidence {
    pub referenced_pages_persisted: bool,
    pub commit_record_persisted: bool,
    pub head_published: bool,
}

impl CommitEvidence {
    pub fn acknowledge(
        self,
        mode: DurabilityMode,
    ) -> std::result::Result<CommitAcknowledgement, DurabilityError> {
        if !self.head_published {
            return Err(DurabilityError::HeadNotPublished);
        }
        if mode == DurabilityMode::Synchronous {
            if !self.referenced_pages_persisted {
                return Err(DurabilityError::PagesNotPersisted);
            }
            if !self.commit_record_persisted {
                return Err(DurabilityError::CommitNotPersisted);
            }
        }
        Ok(CommitAcknowledgement { mode })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CommitAcknowledgement {
    mode: DurabilityMode,
}

impl CommitAcknowledgement {
    pub const fn mode(self) -> DurabilityMode {
        self.mode
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DurabilityError {
    HeadNotPublished,
    PagesNotPersisted,
    CommitNotPersisted,
}

impl fmt::Display for DurabilityError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::HeadNotPublished => "commit head is not published",
            Self::PagesNotPersisted => "referenced pages are not durably persisted",
            Self::CommitNotPersisted => "commit record is not durably persisted",
        })
    }
}

impl StdError for DurabilityError {}

impl From<DurabilityError> for Error {
    fn from(source: DurabilityError) -> Self {
        Self::with_source(ErrorKind::Corruption, source)
    }
}

pub const CAPABILITY: crate::capability::CapabilityStatus =
    crate::capability::CapabilityStatus::ContractOnly;
