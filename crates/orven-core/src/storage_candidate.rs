#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CandidateSupport {
    Unknown,
    Supported,
    Unsupported,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StorageRequirement {
    ImmutableSnapshots,
    ScopedPageAccess,
    PrivateWrites,
    IndependentlyWritableBranches,
    AtomicCatalogCommit,
    DurableRecovery,
    PinnedRootReclamation,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StorageCandidateCapabilities {
    pub immutable_snapshots: CandidateSupport,
    pub scoped_page_access: CandidateSupport,
    pub private_writes: CandidateSupport,
    pub independently_writable_branches: CandidateSupport,
    pub atomic_catalog_commit: CandidateSupport,
    pub durable_recovery: CandidateSupport,
    pub pinned_root_reclamation: CandidateSupport,
}

impl StorageCandidateCapabilities {
    pub const fn unverified() -> Self {
        Self {
            immutable_snapshots: CandidateSupport::Unknown,
            scoped_page_access: CandidateSupport::Unknown,
            private_writes: CandidateSupport::Unknown,
            independently_writable_branches: CandidateSupport::Unknown,
            atomic_catalog_commit: CandidateSupport::Unknown,
            durable_recovery: CandidateSupport::Unknown,
            pinned_root_reclamation: CandidateSupport::Unknown,
        }
    }

    pub fn unmet_requirements(self) -> Vec<StorageRequirement> {
        [
            (
                StorageRequirement::ImmutableSnapshots,
                self.immutable_snapshots,
            ),
            (
                StorageRequirement::ScopedPageAccess,
                self.scoped_page_access,
            ),
            (StorageRequirement::PrivateWrites, self.private_writes),
            (
                StorageRequirement::IndependentlyWritableBranches,
                self.independently_writable_branches,
            ),
            (
                StorageRequirement::AtomicCatalogCommit,
                self.atomic_catalog_commit,
            ),
            (StorageRequirement::DurableRecovery, self.durable_recovery),
            (
                StorageRequirement::PinnedRootReclamation,
                self.pinned_root_reclamation,
            ),
        ]
        .into_iter()
        .filter_map(|(requirement, support)| {
            (support != CandidateSupport::Supported).then_some(requirement)
        })
        .collect()
    }
}
