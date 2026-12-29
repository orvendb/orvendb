#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CapabilityStatus {
    Available,
    ContractOnly,
    Unavailable,
}

impl CapabilityStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Available => "available",
            Self::ContractOnly => "contract_only",
            Self::Unavailable => "unavailable",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Capability {
    pub name: &'static str,
    pub status: CapabilityStatus,
}

pub const fn compiled_capabilities() -> &'static [Capability] {
    &[
        Capability {
            name: "typed_identifiers",
            status: crate::identifier::CAPABILITY,
        },
        Capability {
            name: "revision_tokens",
            status: crate::revision::CAPABILITY,
        },
        Capability {
            name: "scoped_pages",
            status: crate::page::CAPABILITY,
        },
        Capability {
            name: "durable_commits",
            status: crate::durability::CAPABILITY,
        },
        Capability {
            name: "branch_scopes",
            status: crate::scope::CAPABILITY,
        },
        Capability {
            name: "format_compatibility",
            status: crate::format::CAPABILITY,
        },
        Capability {
            name: "clock_contexts",
            status: crate::clock::CAPABILITY,
        },
        Capability {
            name: "document_values",
            status: crate::value::CAPABILITY,
        },
        Capability {
            name: "cancellation",
            status: crate::cancellation::CAPABILITY,
        },
        Capability {
            name: "resource_budgets",
            status: crate::budget::CAPABILITY,
        },
        Capability {
            name: "conflict_categories",
            status: crate::conflict::CAPABILITY,
        },
        Capability {
            name: "document_storage",
            status: CapabilityStatus::Unavailable,
        },
        Capability {
            name: "native_branching",
            status: CapabilityStatus::Unavailable,
        },
        Capability {
            name: "orvenql",
            status: CapabilityStatus::Unavailable,
        },
        Capability {
            name: "lifecycle",
            status: CapabilityStatus::Unavailable,
        },
        Capability {
            name: "live_decisions",
            status: CapabilityStatus::Unavailable,
        },
        Capability {
            name: "http_server",
            status: CapabilityStatus::Unavailable,
        },
        Capability {
            name: "authorization",
            status: CapabilityStatus::Unavailable,
        },
    ]
}
