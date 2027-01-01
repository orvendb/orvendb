#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TemporalError {
    NoCommonAncestor,
    UnresolvedConflicts,
    InvalidResolution,
    Denied,
    StalePlan,
}
impl TemporalError {
    pub fn code(self) -> &'static str {
        match self {
            Self::NoCommonAncestor => "temporal_no_common_ancestor",
            Self::UnresolvedConflicts => "temporal_unresolved_conflicts",
            Self::InvalidResolution => "temporal_invalid_resolution",
            Self::Denied => "temporal_access_denied",
            Self::StalePlan => "temporal_stale_plan",
        }
    }
    pub fn kind(self) -> orven_core::ErrorKind {
        match self {
            Self::Denied => orven_core::ErrorKind::PermissionDenied,
            Self::InvalidResolution => orven_core::ErrorKind::InvalidInput,
            _ => orven_core::ErrorKind::Conflict,
        }
    }
}
impl std::fmt::Display for TemporalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}
impl std::error::Error for TemporalError {}
