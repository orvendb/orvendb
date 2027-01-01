use orven_core::ErrorKind;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DependencyError {
    Cancelled,
    Invalid,
    Scope,
    Missing,
    Conflict,
    Encoding,
    Limit,
    Cycle,
    Depth,
    FanOut,
    Denied,
    Evidence,
    Policy,
}
impl DependencyError {
    pub fn code(self) -> &'static str {
        match self {
            Self::Cancelled => "dependency_cancelled",
            Self::Invalid => "dependency_invalid",
            Self::Scope => "dependency_scope",
            Self::Missing => "dependency_missing",
            Self::Conflict => "dependency_conflict",
            Self::Encoding => "dependency_encoding",
            Self::Limit => "dependency_limit",
            Self::Cycle => "dependency_cycle",
            Self::Depth => "dependency_depth",
            Self::FanOut => "dependency_fan_out",
            Self::Denied => "dependency_denied",
            Self::Evidence => "dependency_evidence",
            Self::Policy => "dependency_policy",
        }
    }
    pub fn message(self) -> &'static str {
        match self {
            Self::Cancelled => "The dependency operation was cancelled.",
            Self::Invalid => "The dependency definition is invalid or unsupported.",
            Self::Scope => {
                "Dependency identities must resolve within one store, namespace, database and branch."
            }
            Self::Missing => "A required dependency identity or record is missing.",
            Self::Conflict => "The dependency revision changed or its identity was already used.",
            Self::Encoding => "Stored dependency data violates its format or graph invariants.",
            Self::Limit => "The dependency operation exceeds its configured resource budget.",
            Self::Cycle => "The dependency would create a directed cycle.",
            Self::Depth => "The dependency graph exceeds its configured maximum path depth.",
            Self::FanOut => "The dependency graph exceeds its edge or affected-record budget.",
            Self::Denied => "The dependency operation is outside the authorized scope.",
            Self::Evidence => {
                "Required source existence, revision or effective validity evidence is unsatisfied."
            }
            Self::Policy => "The dependency policy version is missing or inconsistent.",
        }
    }
    pub fn kind(self) -> ErrorKind {
        match self {
            Self::Cancelled => ErrorKind::Cancelled,
            Self::Scope | Self::Denied => ErrorKind::PermissionDenied,
            Self::Missing => ErrorKind::NotFound,
            Self::Conflict => ErrorKind::Conflict,
            Self::Encoding | Self::Policy => ErrorKind::Corruption,
            Self::Limit | Self::Depth | Self::FanOut => ErrorKind::ResourceExhausted,
            _ => ErrorKind::InvalidInput,
        }
    }
    pub fn retry_guidance(self) -> &'static str {
        match self {
            Self::Conflict | Self::Evidence => {
                "Reload dependency definitions and source evidence in a new transaction before retrying."
            }
            Self::Encoding | Self::Policy => {
                "Inspect and recover the dependency graph before retrying."
            }
            Self::Cycle => "Remove the cyclic relationship before retrying.",
            Self::Depth | Self::FanOut | Self::Limit => {
                "Reduce the graph operation or explicitly configure a supported larger budget."
            }
            _ => "Resolve the dependency definition or authorization before retrying.",
        }
    }
}
impl std::fmt::Display for DependencyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}
impl std::error::Error for DependencyError {}
