use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
};

use orven_branch::{BranchIdentity, RootRegistry};
use orven_core::{
    cancellation::CancellationToken, clock::AuthoritativeClock, identifier::TransactionId,
    page::PageReader,
};
use orven_storage::tree::TreeReader;

use crate::{
    Transaction, TransactionAccess, TransactionError, TransactionIdentity, TransactionLimits,
};

#[derive(Clone)]
pub struct TransactionCoordinator {
    pub(crate) state_counters: Arc<crate::state_diagnostics::StateCounters>,
    pub(crate) registry: RootRegistry,
    clock_tracker: Arc<orven_lifecycle::ClockTracker>,
    admission: Arc<Mutex<AdmissionState>>,
}

struct AdmissionState {
    active: HashSet<TransactionId>,
    maximum: usize,
}

pub(crate) struct Admission {
    state: Arc<Mutex<AdmissionState>>,
    pub(crate) identity: TransactionIdentity,
    released: bool,
}

impl Admission {
    pub(crate) fn release(mut self) -> Result<(), TransactionError> {
        let mut state = self.state.lock().map_err(|_| TransactionError::Poisoned)?;
        if !state.active.remove(self.identity.id()) {
            return Err(TransactionError::Poisoned);
        }
        self.released = true;
        Ok(())
    }
}

impl Drop for Admission {
    fn drop(&mut self) {
        if self.released {
            return;
        }
        if let Ok(mut state) = self.state.lock() {
            state.active.remove(self.identity.id());
        }
    }
}

impl TransactionCoordinator {
    pub fn lifecycle_clock_tracker(&self) -> &orven_lifecycle::ClockTracker {
        &self.clock_tracker
    }
    pub fn uses_registry(&self, registry: &RootRegistry) -> bool {
        self.registry.same_authority(registry)
    }
    pub(crate) fn check_admission<R: PageReader + ?Sized>(
        &self,
        transaction: &Transaction<'_, '_, R>,
    ) -> Result<(), TransactionError> {
        if !Arc::ptr_eq(&self.admission, &transaction.admission.state) {
            return Err(TransactionError::ScopeMismatch);
        }
        Ok(())
    }
    pub fn validate<'reader, 'source, R: PageReader + ?Sized>(
        &self,
        mut transaction: Transaction<'reader, 'source, R>,
        cancel: &CancellationToken,
    ) -> Result<crate::ValidatedTransaction<'reader, 'source, R>, TransactionError> {
        cancel.check()?;
        if !Arc::ptr_eq(&self.admission, &transaction.admission.state) {
            return Err(TransactionError::ScopeMismatch);
        }
        if transaction.access() != TransactionAccess::ReadWrite {
            return Err(TransactionError::ReadOnly);
        }
        let permit = self.try_writer(transaction.identity(), cancel)?;
        if let Err(error) =
            crate::validation::check_head(&permit, transaction.expected_head(), cancel)
        {
            return Err(if matches!(error, TransactionError::StaleHead) {
                transaction.classify_stale(
                    self.registry
                        .head_version(transaction.identity().branch(), cancel)?
                        .head()
                        .root(),
                    cancel,
                )?
            } else {
                error
            });
        }
        transaction.validate_state_migrations(cancel)?;
        transaction.validate_state_transition_fences(cancel)?;
        transaction.validate_state_definitions(cancel)?;
        transaction.validate_state_records(cancel)?;
        transaction.validate_dependency_mutations(cancel)?;
        transaction.validate_predicate_mutations(cancel)?;
        transaction.validate_dependency_predicate_guards(cancel)?;
        transaction.propagate_dependencies(cancel)?;
        transaction.validate_dependency_reactivations(cancel)?;
        transaction.validate_state_guards(cancel)?;
        transaction.validate_state_transition_sources(cancel)?;
        transaction.validate_state_transitions(cancel)?;
        transaction.validate_lifecycle_guards(cancel)?;
        transaction.maintain_indexes(cancel)?;
        Ok(crate::ValidatedTransaction {
            transaction,
            permit,
            registry: self.registry.clone(),
        })
    }

    pub fn try_writer(
        &self,
        transaction: &crate::TransactionIdentity,
        cancel: &CancellationToken,
    ) -> Result<orven_branch::WriterPermit, TransactionError> {
        Ok(self
            .registry
            .try_writer(transaction.branch(), transaction.id().clone(), cancel)?)
    }

    pub fn new(registry: RootRegistry, maximum_active: usize) -> Result<Self, TransactionError> {
        if maximum_active == 0 || maximum_active > 65536 {
            return Err(TransactionError::Limit);
        }
        Ok(Self {
            state_counters: Arc::new(crate::state_diagnostics::StateCounters::default()),
            registry,
            clock_tracker: Arc::new(orven_lifecycle::ClockTracker::default()),
            admission: Arc::new(Mutex::new(AdmissionState {
                active: HashSet::new(),
                maximum: maximum_active,
            })),
        })
    }

    pub fn active_count(&self) -> Result<usize, TransactionError> {
        Ok(self
            .admission
            .lock()
            .map_err(|_| TransactionError::Poisoned)?
            .active
            .len())
    }

    fn admit(&self, branch: &BranchIdentity) -> Result<Admission, TransactionError> {
        let mut state = self
            .admission
            .lock()
            .map_err(|_| TransactionError::Poisoned)?;
        if state.active.len() >= state.maximum {
            return Err(TransactionError::Limit);
        }
        state.active.try_reserve(1)?;
        for _ in 0..8 {
            let identity = TransactionIdentity::generate(branch.clone())?;
            if state.active.insert(identity.id().clone()) {
                return Ok(Admission {
                    state: self.admission.clone(),
                    identity,
                    released: false,
                });
            }
        }
        Err(TransactionError::Limit)
    }

    pub fn begin<'reader, 'source, R: PageReader + ?Sized>(
        &self,
        reader: &'reader TreeReader<'source, R>,
        branch: &BranchIdentity,
        access: TransactionAccess,
        limits: TransactionLimits,
        clock: &dyn AuthoritativeClock,
        cancel: &CancellationToken,
    ) -> Result<Transaction<'reader, 'source, R>, TransactionError> {
        self.begin_with_options(
            reader,
            branch,
            crate::TransactionOptions {
                access,
                limits,
                isolation: crate::IsolationMode::Snapshot,
            },
            clock,
            cancel,
        )
    }
    pub fn begin_with_options<'reader, 'source, R: PageReader + ?Sized>(
        &self,
        reader: &'reader TreeReader<'source, R>,
        branch: &BranchIdentity,
        options: crate::TransactionOptions,
        clock: &dyn AuthoritativeClock,
        cancel: &CancellationToken,
    ) -> Result<Transaction<'reader, 'source, R>, TransactionError> {
        let crate::TransactionOptions {
            access,
            limits,
            isolation,
        } = options;
        cancel.check()?;
        let admission = self.admit(branch)?;
        let expected = self.registry.head_version(branch, cancel)?;
        let pin = match access {
            TransactionAccess::ReadOnly => self.registry.pin_reader(branch, cancel)?,
            TransactionAccess::ReadWrite => self.registry.pin_transaction(branch, cancel)?,
        };
        self.registry.check_head(&expected, cancel)?;
        if !pin.root().same_version(expected.head().root()) {
            return Err(TransactionError::StaleHead);
        }
        let clock_record = crate::DocumentSnapshot::new(reader, &pin)?.branch_clock(cancel)?;
        let clock = match clock_record {
            Some(record) => record.capture(&self.clock_tracker, clock)?,
            None => self.clock_tracker.capture(clock, None)?.context(),
        };
        let roots = orven_catalog::CatalogRoots::load(reader, pin.root(), cancel)?;
        cancel.check()?;
        Ok(Transaction {
            decision_pin_changes: Vec::new(),
            mutation_epoch: 0,
            state_counters: self.state_counters.clone(),
            state_migrations: Vec::new(),
            state_event_sequence: None,
            state_transitions: Vec::new(),
            state_guards: Vec::new(),
            dependency_predicate_guards: Vec::new(),
            dependency_event_sequence: None,
            dependency_reactivations: Vec::new(),
            dependency_reservations: Vec::new(),
            dependency_guards: Vec::new(),
            dependency_generation: 0,
            lifecycle_commit: crate::lifecycle_commit::LifecycleCommitCheck {
                decision_checks: Vec::new(),
                temporal_authorities: Vec::new(),
                state_authorities: Vec::new(),
                state_deadline: None,
                source: None,
                tracker: self.clock_tracker.clone(),
                context: clock,
                deadline: None,
                required: false,
            },
            lifecycle_guards: Vec::new(),
            isolation,
            predicates: Vec::new(),
            root_removals: Vec::new(),
            writes: Vec::new(),
            write_bytes: 0,
            reads: Vec::new(),
            read_bytes: 0,
            reader,
            admission,
            expected,
            pin,
            clock,
            roots,
            access,
            limits,
        })
    }
}
