use orven_core::ErrorKind;
#[derive(Debug)]
pub enum LifecycleError {
    Deleted,
    Archived,
    DependenciesInvalid,
    Expired,
    ConditionFailed,
    PolicyChanged,
    Conflict,
    Missing,
    Denied,
    Disallowed,
    Encoding,
    Invalid,
    Limit,
    ClockRollback,
    Poisoned,
    Source(orven_core::Error),
}
impl LifecycleError {
    pub fn message(&self) -> &'static str {
        match self {
            Self::Deleted => "The record was explicitly deleted.",
            Self::Archived => "The record is archived and cannot perform this transition.",
            Self::DependenciesInvalid => {
                "Required dependency evidence is missing, stale, unauthorized, or ineffective."
            }
            Self::Expired => "The effective deadline has been reached.",
            Self::ConditionFailed => {
                "The interval or declared activation conditions do not permit this transition."
            }
            Self::PolicyChanged => {
                "The record is not bound to the expected active lifecycle policy."
            }
            Self::Conflict => "The document or lifecycle revision changed.",
            Self::Missing => "Required lifecycle data or its source record is missing.",
            Self::Denied => "The lifecycle operation is outside the authorized scope.",
            Self::Disallowed => "The policy or stored lifecycle state disallows this operation.",
            Self::Encoding => "Stored lifecycle data has an invalid format or invariant.",
            Self::Invalid => "Lifecycle input or required source fields are invalid.",
            Self::Limit => "The lifecycle operation exceeds its resource limit.",
            Self::ClockRollback => {
                "Authoritative engine time moved behind its observed safe boundary."
            }
            Self::Poisoned => "The authoritative clock guard is unavailable.",
            Self::Source(_) => "A lifecycle engine source failed.",
        }
    }
    pub fn retry_guidance(&self) -> &'static str {
        match self {
            Self::ClockRollback => {
                "Restore trusted engine time to the observed boundary before retrying."
            }
            Self::Poisoned => "Inspect and reinitialize the clock guard before retrying.",
            Self::Conflict | Self::PolicyChanged | Self::DependenciesInvalid => {
                "Reload document, lifecycle, policy and dependency evidence in a new transaction before retrying."
            }
            Self::Encoding => "Inspect and recover stored lifecycle data before retrying.",
            Self::Limit => "Reduce the operation to the supported lifecycle budget.",
            _ => "Resolve the lifecycle condition or authorization before retrying.",
        }
    }
    pub fn code(&self) -> &'static str {
        match self {
            Self::Deleted => "lifecycle_deleted",
            Self::Archived => "lifecycle_archived",
            Self::DependenciesInvalid => "lifecycle_dependencies_invalid",
            Self::Expired => "lifecycle_expired",
            Self::ConditionFailed => "lifecycle_condition_failed",
            Self::PolicyChanged => "lifecycle_policy_changed",
            Self::Conflict => "lifecycle_stale_revision",
            Self::Missing => "lifecycle_missing",
            Self::Denied => "lifecycle_denied",
            Self::Disallowed => "lifecycle_disallowed",
            Self::Encoding => "lifecycle_encoding",
            Self::Invalid => "lifecycle_invalid",
            Self::Limit => "lifecycle_limit",
            Self::ClockRollback => "lifecycle_clock_rollback",
            Self::Poisoned => "lifecycle_clock_poisoned",
            Self::Source(_) => "lifecycle_source",
        }
    }
    pub fn kind(&self) -> ErrorKind {
        match self {
            Self::PolicyChanged | Self::Conflict => ErrorKind::Conflict,
            Self::Missing => ErrorKind::NotFound,
            Self::Denied => ErrorKind::PermissionDenied,
            Self::Deleted
            | Self::Archived
            | Self::DependenciesInvalid
            | Self::Expired
            | Self::ConditionFailed
            | Self::Disallowed => ErrorKind::InvalidInput,
            Self::Encoding => ErrorKind::Corruption,
            Self::Invalid => ErrorKind::InvalidInput,
            Self::Limit => ErrorKind::ResourceExhausted,
            Self::ClockRollback | Self::Poisoned => ErrorKind::Conflict,
            Self::Source(e) => e.kind(),
        }
    }
}
impl std::fmt::Display for LifecycleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}
impl std::error::Error for LifecycleError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Source(e) => Some(e),
            _ => None,
        }
    }
}
impl From<orven_core::Error> for LifecycleError {
    fn from(e: orven_core::Error) -> Self {
        Self::Source(e)
    }
}
