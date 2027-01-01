use orven_core::ErrorKind;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StateError {
    Invalid,
    Scope,
    Encoding,
    Limit,
    Conflict,
    Missing,
    Retired,
    Terminal,
    Denied,
    Guard,
}
impl StateError {
    pub fn code(self) -> &'static str {
        match self {
            Self::Invalid => "state_invalid",
            Self::Scope => "state_scope",
            Self::Encoding => "state_encoding",
            Self::Limit => "state_limit",
            Self::Conflict => "state_conflict",
            Self::Missing => "state_missing",
            Self::Retired => "state_retired",
            Self::Terminal => "state_terminal",
            Self::Denied => "state_denied",
            Self::Guard => "state_guard_failed",
        }
    }
    pub fn kind(self) -> ErrorKind {
        match self {
            Self::Scope | Self::Denied => ErrorKind::PermissionDenied,
            Self::Encoding => ErrorKind::Corruption,
            Self::Limit => ErrorKind::ResourceExhausted,
            Self::Conflict => ErrorKind::Conflict,
            Self::Missing => ErrorKind::NotFound,
            _ => ErrorKind::InvalidInput,
        }
    }
    pub fn message(self) -> &'static str {
        match self {
            Self::Invalid => "The state definition or input is invalid.",
            Self::Scope => "The state operation has incompatible scope.",
            Self::Encoding => "Stored state data is invalid.",
            Self::Limit => "The state operation exceeds its resource budget.",
            Self::Conflict => "State evidence has changed.",
            Self::Missing => "Required state metadata is missing.",
            Self::Retired => "The state rule version is retired.",
            Self::Terminal => "The state does not permit this terminal exit.",
            Self::Denied => "The state operation is not authorized.",
            Self::Guard => "A transition requirement is not satisfied.",
        }
    }
    pub fn retry_guidance(self) -> &'static str {
        match self {
            Self::Conflict => "Reload record, rule and evidence in a new transaction.",
            Self::Encoding => "Inspect and recover the stored state metadata.",
            Self::Limit => "Reduce the operation to its approved state budget.",
            _ => "Resolve the state requirement or authorization before retrying.",
        }
    }
}
impl std::fmt::Display for StateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}
impl std::error::Error for StateError {}
