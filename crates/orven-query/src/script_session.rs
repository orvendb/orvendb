use crate::{
    BoundScript, DirectoryCatalog, ErrorCode, ExecutionError, NameResolution, Operation,
    ParsedOperation as P, PinnedCatalog, QueryRow, StagedCatalogChange, StagedDocumentChange,
    TransactionHandleId, TransactionLease, execution_error::failure,
};
use orven_branch::RootRegistry;
use orven_core::{cancellation::CancellationToken, clock::AuthoritativeClock, page::PageReader};
use orven_storage::tree::TreeReader;
use orven_storage::{AllocationOwner, AppendAllocator};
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
    Begun,
}
#[derive(Clone, Serialize)]
pub struct ScriptCommitReceipt {
    pub transaction: String,
    pub sequence: u64,
    pub cleanup_required: bool,
}
impl ScriptCommitReceipt {
    fn from_native(receipt: &CommitReceipt) -> Self {
        Self {
            transaction: receipt.identity().id().as_str().into(),
            sequence: receipt.commit_sequence().get(),
            cleanup_required: receipt.cleanup_error().is_some(),
        }
    }
}
pub struct StatementResult {
    pub statement: usize,
    pub operation: Operation,
    pub status: StatementStatus,
    pub row: Option<QueryRow>,
    pub document: Option<StagedDocumentChange>,
    pub catalog: Option<StagedCatalogChange>,
    pub receipt: Option<ScriptCommitReceipt>,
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
    pub clock: &'a dyn AuthoritativeClock,
}
impl BoundScript<'_, '_> {
    pub fn validate_execution(&self, cancel: &CancellationToken) -> Result<(), ExecutionError> {
        for (index, statement) in self.script.statements().iter().enumerate() {
            crate::lexer::check_cancel(cancel, statement.span().start())?;
            let unsupported = || {
                crate::LanguageError::new(ErrorCode::ExecutionUnsupported, statement.span())
                    .in_statement(index + 1)
            };
            if let Some(declaration) = statement.body().schema() {
                self.schema_definition(declaration, cancel)?;
            }
            match statement.parsed() {
                P::DocumentRead(read) => {
                    self.point_id(read.filter)?;
                    if read.cursor.is_some() || self.pagination(index + 1)?.offset != 0 {
                        return Err(unsupported().into());
                    }
                }
                P::DocumentUpdate(update) => {
                    self.point_id(update.selection.predicate)?;
                    let cardinality = self.mutation_cardinality(&update.selection)?;
                    if cardinality.maximum_matches != 1
                        || cardinality.selects_all
                        || update.unset.iter().any(|id| {
                            self.script.arena().field_path(*id).is_ok_and(|p| {
                                p.segments()
                                    .iter()
                                    .any(|s| matches!(s, crate::PathSegment::Index(_)))
                            })
                        })
                    {
                        return Err(unsupported().into());
                    }
                }
                P::DocumentDelete(delete) => {
                    self.point_id(delete.selection.predicate)?;
                    let cardinality = self.mutation_cardinality(&delete.selection)?;
                    if cardinality.maximum_matches != 1 || cardinality.selects_all {
                        return Err(unsupported().into());
                    }
                }
                P::DocumentExplain(_) => return Err(unsupported().into()),
                _ => {}
            }
        }
        Ok(())
    }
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
        let ScriptRuntime {
            reader,
            registry,
            coordinator,
            journal,
            allocator,
            clock,
        } = runtime;
        let (reader, registry, coordinator, allocator, clock) =
            (*reader, *registry, *coordinator, *allocator, *clock);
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
                self.operation_types(&pinned, cancel)?;
                self.script.arena().budget.charge(2048, statement.span())?;
                let mut result = StatementResult {
                    statement: number,
                    operation: statement.operation(),
                    status: StatementStatus::Read,
                    row: None,
                    document: None,
                    catalog: None,
                    receipt: None,
                    handle: handle.clone(),
                };
                match statement.parsed() {
                    P::TransactionBegin(_) => {
                        let lease =
                            TransactionLease::begin(self, &pinned, coordinator, clock, cancel)?;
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
                        let receipt =
                            lease.commit(self, &pinned, coordinator, journal, allocator, cancel)?;
                        let summary = ScriptCommitReceipt::from_native(&receipt);
                        for previous in results.iter_mut().filter(|r| r.handle == handle) {
                            previous.status = StatementStatus::Committed;
                            previous.receipt = Some(summary.clone());
                        }
                        result.status = StatementStatus::Committed;
                        result.receipt = Some(summary);
                    }
                    P::TransactionRollback(_) => {
                        lease
                            .ok_or_else(|| failure(ErrorCode::InvalidTransactionHandle))?
                            .rollback(self, &pinned, cancel)?;
                        for previous in results.iter_mut().filter(|r| r.handle == handle) {
                            previous.status = StatementStatus::RolledBack;
                        }
                        result.status = StatementStatus::RolledBack;
                    }
                    P::DocumentRead(_) => {
                        result.row = match lease.as_mut() {
                            Some(lease) => lease.read_exact(self, &pinned, cancel)?,
                            None => self.read_exact(&pinned, cancel)?,
                        };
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
                    P::BranchCreate(_) => {
                        let owner = AllocationOwner {
                            transaction: "orvenql-fork".parse().map_err(orven_core::Error::from)?,
                            scope: orven_core::scope::BranchScope {
                                database: pinned.database().scope().clone(),
                                branch: pinned.selection().branch().id().clone(),
                            },
                        };
                        let (prepared, _) = self.prepare_branch(
                            &pinned,
                            registry,
                            owner,
                            allocator,
                            clock.sample()?,
                            cancel,
                        )?;
                        journal.commit_catalog_additions(
                            prepared,
                            registry,
                            allocator,
                            clock.sample()?,
                            cancel,
                        )?;
                        result.status = StatementStatus::Committed;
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
                                    clock,
                                    cancel,
                                )?;
                                let tx = if document {
                                    let (tx, c) = self.stage_document(&pinned, tx, cancel)?;
                                    result.document = Some(c);
                                    tx
                                } else {
                                    let (tx, c) = self.stage_catalog(&pinned, tx, cancel)?;
                                    result.catalog = Some(c);
                                    tx
                                };
                                let receipt = journal.commit(
                                    coordinator
                                        .validate(tx, cancel)?
                                        .prepare(allocator, cancel)?,
                                    allocator,
                                    cancel,
                                )?;
                                result.receipt = Some(ScriptCommitReceipt::from_native(&receipt));
                                result.status = StatementStatus::Committed;
                            }
                        }
                    }
                }
                Ok(result)
            })();
            match result {
                Ok(result) => results.push(result),
                Err(error) => {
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
                    result.status = StatementStatus::RolledBack;
                }
            }
        }
        if failure_result.is_some() {
            for result in &mut results {
                if matches!(
                    result.status,
                    StatementStatus::Begun | StatementStatus::Staged
                ) {
                    result.status = StatementStatus::RolledBack;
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
