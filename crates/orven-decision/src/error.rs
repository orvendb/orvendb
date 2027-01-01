use orven_core::ErrorKind;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DecisionError {
    ClockRequired,
    Invalid,
    Scope,
    Limit,
    Encoding,
    Denied,
    Missing,
    Conflict,
    Stale,
    Expired,
    Conflicted,
    Approvals,
    Unsupported,
}
impl DecisionError {
    pub fn code(self) -> &'static str {
        match self {
            Self::ClockRequired => "decision_authoritative_clock_required",
            Self::Invalid => "decision_invalid",
            Self::Scope => "decision_scope",
            Self::Limit => "decision_limit",
            Self::Encoding => "decision_encoding",
            Self::Denied => "decision_unauthorized",
            Self::Missing => "decision_missing",
            Self::Conflict => "decision_conflict",
            Self::Stale => "decision_stale",
            Self::Expired => "decision_expired",
            Self::Conflicted => "decision_merge_conflicted",
            Self::Approvals => "decision_approvals",
            Self::Unsupported => "decision_unsupported",
        }
    }
    pub fn kind(self) -> ErrorKind {
        match self {
            Self::ClockRequired | Self::Invalid => ErrorKind::InvalidInput,
            Self::Scope | Self::Denied => ErrorKind::PermissionDenied,
            Self::Limit => ErrorKind::ResourceExhausted,
            Self::Encoding => ErrorKind::Corruption,
            Self::Missing => ErrorKind::NotFound,
            Self::Unsupported => ErrorKind::Unsupported,
            _ => ErrorKind::Conflict,
        }
    }
}
impl std::fmt::Display for DecisionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}
impl std::error::Error for DecisionError {}
