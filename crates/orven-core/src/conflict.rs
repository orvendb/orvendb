use std::error::Error as StdError;
use std::fmt;

use crate::{Error, ErrorKind, Revision};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Conflict {
    StaleRevision {
        expected: Revision,
        observed: Option<Revision>,
    },
    PredicateChanged,
    UniqueConstraint,
    PermissionChanged,
}

impl Conflict {
    pub const fn code(self) -> &'static str {
        match self {
            Self::StaleRevision { .. } => "stale_revision",
            Self::PredicateChanged => "predicate_changed",
            Self::UniqueConstraint => "unique_constraint",
            Self::PermissionChanged => "permission_changed",
        }
    }
}

impl fmt::Display for Conflict {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.code())
    }
}

impl StdError for Conflict {}

impl From<Conflict> for Error {
    fn from(source: Conflict) -> Self {
        let kind = if source == Conflict::PermissionChanged {
            ErrorKind::PermissionDenied
        } else {
            ErrorKind::Conflict
        };
        Self::with_source(kind, source)
    }
}

pub const CAPABILITY: crate::capability::CapabilityStatus =
    crate::capability::CapabilityStatus::Available;
