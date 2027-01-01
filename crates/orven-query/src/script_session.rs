use crate::{
    BoundScript, DirectoryCatalog, ErrorCode, ExecutionError, NameResolution, Operation,
    ParsedOperation as P, PinnedCatalog, QueryRow, StagedCatalogChange, StagedDocumentChange,
    TransactionHandleId, TransactionLease, execution_error::failure,
};
use orven_branch::RootRegistry;
use orven_core::{cancellation::CancellationToken, clock::AuthoritativeClock, page::PageReader};
use orven_storage::AppendAllocator;
use orven_storage::tree::TreeReader;
use orven_tx::{
    CommitReceipt, TransactionCoordinator, TransactionLimits,
    journal::{Journal, JournalIo},
};
use serde::Serialize;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StatementStatus {
    Read,
    Staged,
    Committed,
    RolledBack,
    Superseded,
    Indeterminate,
    Completed,
    Failed,
    Unverified,
    Begun,
}
#[derive(Clone, Serialize)]
pub struct ScriptCommitReceipt {
    pub transaction: String,
    pub sequence: u64,
    pub cleanup_required: bool,
    pub durability: &'static str,
    pub marker_sequence: u64,
    pub marker_offset: u64,
    pub marker_end: u64,
}
impl ScriptCommitReceipt {
    pub(crate) fn from_native(receipt: &CommitReceipt) -> Self {
        Self {
            transaction: receipt.identity().id().as_str().into(),
            sequence: receipt.commit_sequence().get(),
            cleanup_required: receipt.cleanup_error().is_some(),
            durability: receipt.acknowledgement().mode().as_str(),
            marker_sequence: receipt.marker().sequence.get(),
            marker_offset: receipt.marker().offset,
            marker_end: receipt.marker().end,
        }
    }
}
pub struct StatementResult {
    pub statement: usize,
    pub operation: Operation,
    pub status: StatementStatus,
    pub row: Option<QueryRow>,
    pub rows: Vec<QueryRow>,
    pub next_cursor: Option<crate::QueryCursor>,
    pub aggregate: Option<orven_core::value::DocumentValue>,
    pub statistics: Option<crate::QueryStatistics>,
    pub explanation: Option<serde_json::Value>,
    pub document: Option<StagedDocumentChange>,
    pub catalog: Option<StagedCatalogChange>,
    pub receipt: Option<ScriptCommitReceipt>,
    pub documents: Vec<crate::ScriptDocumentOutcome>,
    pub affected: Option<usize>,
    pub transaction: Option<String>,
    pub branch: Option<orven_branch::BranchIdentity>,
    handle: Option<TransactionHandleId>,
}
pub struct StatementFailure {
    pub statement: usize,
    pub error: ExecutionError,
}
pub struct ScriptOutcome {
    pub results: Vec<StatementResult>,
    pub failure: Option<StatementFailure>,
}
pub struct ScriptRuntime<'reader, 'source, 'a, 'store, R: PageReader + ?Sized, I: JournalIo> {
    pub reader: &'reader TreeReader<'source, R>,
    pub registry: &'a RootRegistry,
    pub coordinator: &'a TransactionCoordinator,
    pub journal: &'a mut Journal<I>,
    pub allocator: &'a AppendAllocator<'store>,
    pub clock: std::sync::Arc<dyn AuthoritativeClock>,
    pub state_authority: Option<std::sync::Arc<dyn orven_tx::StateAuthorizer>>,
}
impl BoundScript<'_, '_> {
    pub fn execute_script<
        'reader,
        'source,
        R: PageReader + ?Sized,
        D: PageReader + ?Sized,
        I: JournalIo,
    >(
        &self,
        names: &NameResolution<'_, '_>,
        directory: &DirectoryCatalog<'_, '_, D>,
        runtime: &mut ScriptRuntime<'reader, 'source, '_, '_, R, I>,
        cancel: &CancellationToken,
    ) -> Result<ScriptOutcome, ExecutionError> {
        self.execute_script_authorized(names, directory, runtime, &mut |_| false, cancel)
    }
    pub fn execute_script_authorized<
        'reader,
        'source,
        R: PageReader + ?Sized,
        D: PageReader + ?Sized,
        I: JournalIo,
    >(
        &self,
        names: &NameResolution<'_, '_>,
        directory: &DirectoryCatalog<'_, '_, D>,
        runtime: &mut ScriptRuntime<'reader, 'source, '_, '_, R, I>,
        authorize_analyze: &mut dyn FnMut(&crate::AuthorizationRequirement) -> bool,
        cancel: &CancellationToken,
    ) -> Result<ScriptOutcome, ExecutionError> {
        let ScriptRuntime {
            reader,
            registry,
            coordinator,
            journal,
            allocator,
            clock,
            state_authority,
        } = runtime;
        let (reader, registry, coordinator, allocator, clock) =
            (*reader, *registry, *coordinator, *allocator, clock.clone());
        self.validate_execution(cancel)?;
        if !coordinator.uses_registry(registry) {
            return Err(failure(ErrorCode::TransactionScope));
        }
        let first = names.get(1);
        for i in 1..=self.script.statements().len() {
            let name = names
                .get(i)
                .ok_or_else(|| failure(ErrorCode::ContextMissing))?;
            if first.is_some_and(|first| {
                first.store() != name.store()
                    || first.namespace() != name.namespace()
                    || first.database() != name.database()
            }) {
                return Err(failure(ErrorCode::TransactionScope));
            }
        }
        let mut handles: Vec<(TransactionHandleId, TransactionLease<'reader, 'source, R>)> =
            Vec::new();
        let mut results: Vec<StatementResult> = Vec::new();
        results.try_reserve_exact(self.script.statements().len())?;
        let mut failure_result = None;
        for (index, statement) in self.script.statements().iter().enumerate() {
            let number = index + 1;
            let result = (|| -> Result<StatementResult, ExecutionError> {
                crate::lexer::check_cancel(cancel, statement.span().start())?;
                let handle = statement.transaction_handle();
                let slot = handle
                    .as_ref()
                    .and_then(|id| handles.iter().position(|(h, _)| h == id));
                let mut lease = slot.map(|i| handles.remove(i).1);
                let pinned = match lease.as_mut() {
                    Some(lease) => PinnedCatalog::resolve_staged(
                        self,
                        names,
                        number,
                        directory,
                        (reader, registry),
                        &mut lease.transaction,
                        cancel,
                    )?,
                    None => PinnedCatalog::resolve(
                        self, names, number, directory, reader, registry, cancel,
                    )?,
                };
                let pinned = pinned.with_lifecycle_clock(
                    clock.as_ref(),
                    coordinator.lifecycle_clock_tracker(),
                    cancel,
                )?;
                self.operation_types(&pinned, cancel)?;
                self.script.arena().budget.charge(2048, statement.span())?;
                let mut result = StatementResult {
                    statement: number,
                    operation: statement.operation(),
                    status: StatementStatus::Read,
                    row: None,
                    rows: Vec::new(),
                    next_cursor: None,
                    aggregate: None,
                    statistics: None,
                    explanation: None,
                    document: None,
                    catalog: None,
                    receipt: None,
                    documents: Vec::new(),
                    affected: Some(0),
                    transaction: lease
                        .as_ref()
                        .map(|l| l.transaction.identity().id().as_str().to_owned()),
                    branch: None,
                    handle: handle.clone(),
                };
                match statement.parsed() {
                    P::TransactionBegin(_) => {
                        let lease = TransactionLease::begin(
                            self,
                            &pinned,
                            coordinator,
                            clock.as_ref(),
                            cancel,
                        )?
                        .with_commit_clock(clock.clone());
                        result.transaction =
                            Some(lease.transaction.identity().id().as_str().to_owned());
                        handles.try_reserve(1)?;
                        handles.push((
                            handle.ok_or_else(|| failure(ErrorCode::InvalidTransactionHandle))?,
                            lease,
                        ));
                        result.status = StatementStatus::Begun;
                    }
                    P::TransactionCommit(_) => {
                        let lease =
                            lease.ok_or_else(|| failure(ErrorCode::InvalidTransactionHandle))?;
                        match lease.finish(
                            self,
                            &pinned,
                            coordinator,
                            journal,
                            allocator,
                            cancel,
                        )? {
                            crate::TransactionCompletion::Durable(receipt) => {
                                for previous in results.iter_mut().filter(|r| r.handle == handle) {
                                    previous.finalize(&receipt);
                                }
                                result.finalize(&receipt);
                            }
                            crate::TransactionCompletion::ReadOnly { transaction } => {
                                for previous in results.iter_mut().filter(|r| r.handle == handle) {
                                    previous.transaction = Some(transaction.clone());
                                    if previous.status == StatementStatus::Begun {
                                        previous.status = StatementStatus::Completed;
                                    }
                                }
                                result.transaction = Some(transaction);
                                result.status = StatementStatus::Completed;
                            }
                        }
                    }
                    P::TransactionRollback(_) => {
                        lease
                            .ok_or_else(|| failure(ErrorCode::InvalidTransactionHandle))?
                            .rollback(self, &pinned, cancel)?;
                        for previous in results.iter_mut().filter(|r| r.handle == handle) {
                            previous.mark(StatementStatus::RolledBack);
                        }
                        result.mark(StatementStatus::RolledBack);
                    }
                    P::DocumentExplain(read) => {
                        result.explanation = Some(if read.analyze {
                            let permit =
                                self.authorize_explain(&pinned, authorize_analyze, cancel)?;
                            self.explain_analyze(
                                &pinned,
                                &permit,
                                crate::QueryExecutionLimits::default(),
                                cancel,
                            )?
                        } else {
                            self.explain_plan(&pinned, cancel)?
                        });
                    }
                    P::DocumentRead(read) => {
                        let pagination = self.pagination(number)?;
                        if self.point_id(read.filter).is_ok()
                            && pagination.offset == 0
                            && read.cursor.is_none()
                            && read.aggregates.is_empty()
                        {
                            result.row = match lease.as_mut() {
                                Some(lease) => lease.read_exact(self, &pinned, cancel)?,
                                None => self.read_exact(&pinned, cancel)?,
                            };
                        } else {
                            let output = match lease.as_mut() {
                                Some(lease) => lease.execute_query(
                                    self,
                                    &pinned,
                                    crate::QueryExecutionLimits::default(),
                                    cancel,
                                )?,
                                None => self.execute_query(
                                    &pinned,
                                    crate::QueryExecutionLimits::default(),
                                    cancel,
                                )?,
                            };
                            result.statistics = Some(output.statistics);
                            result.rows = output.rows;
                            result.next_cursor = output.next;
                            result.aggregate = output.aggregate;
                        }
                        result.affected = Some(
                            result.rows.len()
                                + usize::from(result.row.is_some())
                                + usize::from(result.aggregate.is_some()),
                        );
                        if let Some(value) = &result.aggregate {
                            self.script.arena().budget.charge(
                                orven_document::measure_value(
                                    value,
                                    orven_document::ValueLimits::default(),
                                )?
                                .estimated_memory_bytes,
                                statement.span(),
                            )?;
                        }
                        for row in &result.rows {
                            self.script.arena().budget.charge(
                                orven_document::measure_value(
                                    &row.body,
                                    orven_document::ValueLimits::default(),
                                )?
                                .estimated_memory_bytes
                                .saturating_add(1024),
                                statement.span(),
                            )?;
                        }
                        if let Some(row) = &result.row {
                            self.script.arena().budget.charge(
                                orven_document::measure_value(
                                    &row.body,
                                    orven_document::ValueLimits::default(),
                                )?
                                .estimated_memory_bytes,
                                statement.span(),
                            )?;
                        }
                        if let Some(lease) = lease {
                            handles.push((
                                handle
                                    .ok_or_else(|| failure(ErrorCode::InvalidTransactionHandle))?,
                                lease,
                            ));
                        }
                    }
                    P::StateTransition(_) => {
                        let authority = state_authority
                            .clone()
                            .ok_or(orven_tx::state::StateError::Denied)?;
                        if let Some(lease) = lease.as_mut() {
                            lease.check(self, &pinned, cancel)?;
                        }
                        if let Some(mut lease) = lease {
                            let (transaction, change) = self.stage_state_transition(
                                &pinned,
                                lease.transaction,
                                authority,
                                cancel,
                            )?;
                            lease.transaction = transaction;
                            result.document = Some(change);
                            result.prepare_output(self, statement.span())?;
                            handles.push((
                                handle
                                    .ok_or_else(|| failure(ErrorCode::InvalidTransactionHandle))?,
                                lease,
                            ));
                            result.status = StatementStatus::Staged;
                        } else {
                            let tx = pinned.begin_write(
                                coordinator,
                                TransactionLimits::default(),
                                clock.as_ref(),
                                cancel,
                            )?;
                            result.transaction = Some(tx.identity().id().as_str().into());
                            let (tx, change) =
                                self.stage_state_transition(&pinned, tx, authority, cancel)?;
                            result.document = Some(change);
                            result.prepare_output(self, statement.span())?;
                            if tx.write_set().is_empty() {
                                tx.abort()?;
                                result.status = StatementStatus::Read;
                            } else {
                                let receipt = journal.commit(
                                    coordinator
                                        .validate(tx.with_commit_clock(clock.clone()), cancel)?
                                        .prepare(allocator, cancel)?,
                                    allocator,
                                    cancel,
                                )?;
                                result.finalize(&receipt);
                            }
                        }
                    }
                    P::BranchCreate(_) => {
                        let owner = orven_tx::TransactionIdentity::generate(
                            pinned.selection().branch().clone(),
                        )?
                        .allocation_owner();
                        let (prepared, branch) = self.prepare_branch(
                            &pinned,
                            registry,
                            owner,
                            allocator,
                            clock.sample()?,
                            cancel,
                        )?;
                        let receipt = journal.commit_catalog_additions(
                            prepared,
                            registry,
                            allocator,
                            clock.sample()?,
                            cancel,
                        )?;
                        result.branch = Some(branch);
                        result.affected = Some(1);
                        result.finalize(&receipt);
                    }
                    _ => {
                        let document = matches!(
                            statement.parsed(),
                            P::DocumentCreate(_)
                                | P::DocumentCreateMany(_)
                                | P::DocumentUpdate(_)
                                | P::DocumentDelete(_)
                        );
                        match lease {
                            Some(lease) => {
                                let lease = if document {
                                    let (l, c) = lease.stage_document(self, &pinned, cancel)?;
                                    result.document = Some(c);
                                    l
                                } else {
                                    let (l, c) = lease.stage_catalog(self, &pinned, cancel)?;
                                    result.catalog = Some(c);
                                    l
                                };
                                result.prepare_output(self, statement.span())?;
                                handles.push((
                                    handle.ok_or_else(|| {
                                        failure(ErrorCode::InvalidTransactionHandle)
                                    })?,
                                    lease,
                                ));
                                result.status = StatementStatus::Staged;
                            }
                            None => {
                                if handle.is_some() {
                                    return Err(failure(ErrorCode::InvalidTransactionHandle));
                                }
                                let tx = pinned.begin_write(
                                    coordinator,
                                    TransactionLimits::default(),
                                    clock.as_ref(),
                                    cancel,
                                )?;
                                result.transaction = Some(tx.identity().id().as_str().to_owned());
                                let tx = if document {
                                    let (tx, c) = self.stage_document(&pinned, tx, cancel)?;
                                    result.document = Some(c);
                                    tx
                                } else {
                                    let (tx, c) = self.stage_catalog(&pinned, tx, cancel)?;
                                    result.catalog = Some(c);
                                    tx
                                };
                                result.prepare_output(self, statement.span())?;
                                let receipt = journal.commit(
                                    coordinator
                                        .validate(tx.with_commit_clock(clock.clone()), cancel)?
                                        .prepare(allocator, cancel)?,
                                    allocator,
                                    cancel,
                                )?;
                                result.finalize(&receipt);
                            }
                        }
                    }
                }
                Ok(result)
            })();
            match result {
                Ok(result) => results.push(result),
                Err(error) => {
                    if error.commit_indeterminate() {
                        let handle = statement.transaction_handle();
                        for previous in results
                            .iter_mut()
                            .filter(|r| r.handle == handle && r.handle.is_some())
                        {
                            previous.mark(StatementStatus::Indeterminate);
                        }
                    }
                    let status = if error.commit_indeterminate() {
                        StatementStatus::Indeterminate
                    } else {
                        StatementStatus::Failed
                    };
                    let transaction = error.envelope("", cancel).transaction;
                    results.push(StatementResult {
                        statement: number,
                        operation: statement.operation(),
                        status,
                        row: None,
                        rows: Vec::new(),
                        next_cursor: None,
                        aggregate: None,
                        statistics: None,
                        explanation: None,
                        document: None,
                        catalog: None,
                        receipt: None,
                        documents: Vec::new(),
                        affected: None,
                        transaction,
                        branch: None,
                        handle: statement.transaction_handle(),
                    });
                    failure_result = Some(StatementFailure {
                        statement: number,
                        error,
                    });
                    break;
                }
            }
        }
        if !handles.is_empty() {
            for result in &mut results {
                if result
                    .handle
                    .as_ref()
                    .is_some_and(|id| handles.iter().any(|(h, _)| h == id))
                {
                    result.mark(StatementStatus::RolledBack);
                }
            }
        }
        if failure_result.is_some() {
            for result in &mut results {
                if matches!(
                    result.status,
                    StatementStatus::Begun | StatementStatus::Staged
                ) {
                    result.mark(StatementStatus::RolledBack);
                }
            }
        }
        drop(handles);
        Ok(ScriptOutcome {
            results,
            failure: failure_result,
        })
    }
}
