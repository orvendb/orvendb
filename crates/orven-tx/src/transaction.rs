use orven_branch::{HeadVersion, RootPin};
use orven_catalog::CatalogRoots;
use orven_core::{clock::ClockContext, page::PageReader};
use orven_storage::tree::{TreeReader, TreeRoot};

use crate::{TransactionError, TransactionIdentity, coordinator::Admission};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransactionAccess {
    ReadOnly,
    ReadWrite,
}

#[derive(Clone, Copy, Debug)]
pub struct TransactionLimits {
    pub(crate) maximum_keys: usize,
    pub(crate) maximum_bytes: usize,
}

impl TransactionLimits {
    pub fn new(maximum_keys: usize, maximum_bytes: usize) -> Result<Self, TransactionError> {
        if maximum_keys == 0
            || maximum_keys > 65536
            || maximum_bytes == 0
            || maximum_bytes > 67_108_864
        {
            return Err(TransactionError::Limit);
        }
        Ok(Self {
            maximum_keys,
            maximum_bytes,
        })
    }
    pub fn maximum_keys(self) -> usize {
        self.maximum_keys
    }
    pub fn maximum_bytes(self) -> usize {
        self.maximum_bytes
    }
}

impl Default for TransactionLimits {
    fn default() -> Self {
        Self {
            maximum_keys: 4096,
            maximum_bytes: 16_777_216,
        }
    }
}

pub struct Transaction<'reader, 'source, R: PageReader + ?Sized> {
    pub(crate) decision_pin_changes: Vec<crate::decision_retention::DecisionPinChange>,
    pub(crate) mutation_epoch: u64,
    pub(crate) state_counters: std::sync::Arc<crate::state_diagnostics::StateCounters>,
    pub(crate) state_migrations: Vec<crate::state_migration::StateMigrationChange>,
    pub(crate) state_event_sequence: Option<(u64, u32)>,
    pub(crate) state_transitions: Vec<crate::state_execution::StateTransitionChange>,
    pub(crate) state_guards: Vec<crate::state_guards::StateGuardCheck>,
    pub(crate) dependency_predicate_guards: Vec<crate::DependencyPredicateObservation>,
    pub(crate) dependency_event_sequence: Option<(u64, u32)>,
    pub(crate) dependency_reactivations:
        Vec<crate::dependency_reactivation::DependencyReactivation>,
    pub(crate) dependency_reservations: Vec<crate::DependencyReservation>,
    pub(crate) dependency_guards: Vec<orven_dependency::DependencyId>,
    pub(crate) dependency_generation: u64,
    pub(crate) lifecycle_commit: crate::lifecycle_commit::LifecycleCommitCheck,
    pub(crate) lifecycle_guards: Vec<(
        orven_core::CollectionId,
        orven_core::RecordId,
        Option<orven_core::Revision>,
    )>,
    pub(crate) isolation: crate::IsolationMode,
    pub(crate) predicates: Vec<crate::PredicateObservation>,
    pub(crate) root_removals: Vec<orven_catalog::RootKey>,
    pub(crate) writes: Vec<crate::WriteEntry>,
    pub(crate) write_bytes: usize,
    pub(crate) reads: Vec<crate::ReadObservation>,
    pub(crate) read_bytes: usize,
    pub(crate) reader: &'reader TreeReader<'source, R>,
    pub(crate) admission: Admission,
    pub(crate) expected: HeadVersion,
    pub(crate) pin: RootPin,
    pub(crate) clock: ClockContext,
    pub(crate) roots: CatalogRoots,
    pub(crate) access: TransactionAccess,
    pub(crate) limits: TransactionLimits,
}

impl<'reader, 'source, R: PageReader + ?Sized> Transaction<'reader, 'source, R> {
    pub fn uses_registry(&self, registry: &orven_branch::RootRegistry) -> bool {
        registry.owns_pin(&self.pin)
    }
    pub fn abort(self) -> Result<(), TransactionError> {
        let Self {
            pin,
            admission,
            writes,
            reads,
            roots,
            ..
        } = self;
        drop(writes);
        drop(reads);
        drop(roots);
        let pin = pin.release().err();
        let admission_failed = admission.release().is_err();
        if pin.is_some() || admission_failed {
            return Err(TransactionError::AbortCleanup {
                writer: None,
                pin,
                admission_failed,
            });
        }
        Ok(())
    }

    pub fn identity(&self) -> &TransactionIdentity {
        &self.admission.identity
    }
    pub fn expected_head(&self) -> &HeadVersion {
        &self.expected
    }
    pub fn snapshot_root(&self) -> &TreeRoot {
        self.pin.root()
    }
    pub fn catalog_root(&self) -> &TreeRoot {
        self.pin.reference().catalog_root()
    }
    pub fn clock(&self) -> ClockContext {
        self.clock
    }
    pub fn access(&self) -> TransactionAccess {
        self.access
    }
    pub fn limits(&self) -> TransactionLimits {
        self.limits
    }
    pub fn roots(&self) -> &CatalogRoots {
        &self.roots
    }
    pub fn reader(&self) -> &'reader TreeReader<'source, R> {
        self.reader
    }
}
