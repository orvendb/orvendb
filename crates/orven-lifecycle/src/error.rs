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
