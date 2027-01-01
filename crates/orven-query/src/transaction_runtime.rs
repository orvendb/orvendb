use crate::{
    BindingValue, BoundScript, ErrorCode, ExecutionError, ParsedOperation, PinnedCatalog,
    StagedDocumentChange, TransactionHandleId, TransactionIsolation, execution_error::failure,
};
use orven_core::{cancellation::CancellationToken, clock::AuthoritativeClock, page::PageReader};
use orven_storage::AppendAllocator;
use orven_tx::journal::{Journal, JournalIo};
use orven_tx::{
    CommitReceipt, IsolationMode, Transaction, TransactionAccess, TransactionCoordinator,
    TransactionLimits, TransactionOptions,
};
use std::time::{Duration, Instant};

pub enum TransactionCompletion {
    Durable(Box<CommitReceipt>),
    ReadOnly { transaction: String },
}
pub struct TransactionLease<'reader, 'source, R: PageReader + ?Sized> {
    pub(crate) transaction: Transaction<'reader, 'source, R>,
    handle: TransactionHandleId,
    started: Instant,
    timeout: Duration,
}
impl<'reader, 'source, R: PageReader + ?Sized> TransactionLease<'reader, 'source, R> {
    pub fn with_commit_clock(mut self, clock: std::sync::Arc<dyn AuthoritativeClock>) -> Self {
        self.transaction = self.transaction.with_commit_clock(clock);
        self
    }
    pub fn begin(
        bound: &BoundScript<'_, '_>,
        catalog: &PinnedCatalog<'reader, 'source, R>,
        coordinator: &TransactionCoordinator,
        clock: &dyn AuthoritativeClock,
        cancel: &CancellationToken,
    ) -> Result<Self, ExecutionError> {
        catalog.check(bound, catalog.statement())?;
        catalog.selection().require_writable()?;
        let statement = bound
            .script
            .statements()
            .get(catalog.statement() - 1)
            .ok_or_else(|| failure(ErrorCode::InvalidArgument))?;
        let ParsedOperation::TransactionBegin(request) = statement.parsed() else {
            return Err(failure(ErrorCode::InvalidTransactionHandle));
        };
        let handle = statement
            .transaction_handle()
            .ok_or_else(|| failure(ErrorCode::InvalidTransactionHandle))?;
        let isolation = match request.isolation {
            TransactionIsolation::Snapshot => IsolationMode::Snapshot,
            TransactionIsolation::Validated => IsolationMode::Validated,
            TransactionIsolation::Binding(id) => match bound.string(id)? {
                "snapshot" => IsolationMode::Snapshot,
                "validated" => IsolationMode::Validated,
                _ => return Err(failure(ErrorCode::UnsupportedIsolation)),
            },
        };
        let timeout = match request.timeout {
            None => 30_000,
            Some(id) => match bound.script.arena().syntax(id)?.kind() {
                crate::ExprKind::DurationMillis(ms) => *ms,
                crate::ExprKind::Binding(name) => match bound.parameters().get(name.as_str()) {
                    Some(BindingValue::DurationMillis(ms)) => ms,
                    _ => return Err(failure(ErrorCode::BindingType)),
                },
                _ => return Err(failure(ErrorCode::InvalidDuration)),
            },
        };
        if timeout == 0 || timeout > 86_400_000 {
            return Err(failure(ErrorCode::InvalidDuration));
        }
        if !coordinator.uses_registry(&catalog.registry) {
            return Err(failure(ErrorCode::TransactionScope));
        }
        let transaction = coordinator.begin_with_options(
            catalog.reader(),
            catalog.selection().branch(),
            TransactionOptions {
                access: TransactionAccess::ReadWrite,
                limits: TransactionLimits::default(),
                isolation,
            },
            clock,
            cancel,
        )?;
        catalog.check_transaction(&transaction)?;
        Ok(Self {
            transaction,
            handle,
            started: Instant::now(),
            timeout: Duration::from_millis(timeout),
        })
    }
    pub(crate) fn check(
        &self,
        bound: &BoundScript<'_, '_>,
        catalog: &PinnedCatalog<'_, '_, R>,
        cancel: &CancellationToken,
    ) -> Result<(), ExecutionError> {
        crate::lexer::check_cancel(cancel, 0)?;
        catalog.check(bound, catalog.statement())?;
        if self.started.elapsed() >= self.timeout {
            return Err(failure(ErrorCode::Cancelled));
        }
        if bound
            .script
            .statements()
            .get(catalog.statement() - 1)
            .and_then(|s| s.transaction_handle())
            != Some(self.handle.clone())
        {
            return Err(failure(ErrorCode::InvalidTransactionHandle));
        }
        catalog.check_transaction(&self.transaction)
    }
    pub fn stage_document(
        self,
        bound: &BoundScript<'_, '_>,
        catalog: &PinnedCatalog<'_, '_, R>,
        cancel: &CancellationToken,
    ) -> Result<(Self, StagedDocumentChange), ExecutionError> {
        self.check(bound, catalog, cancel)?;
        let (transaction, change) =
            bound.stage_document_owned(catalog, self.transaction, cancel)?;
        Ok((
            Self {
                transaction,
                ..self
            },
            change,
        ))
    }
    pub fn stage_catalog(
        mut self,
        bound: &BoundScript<'_, '_>,
        catalog: &PinnedCatalog<'_, '_, R>,
        cancel: &CancellationToken,
    ) -> Result<(Self, crate::StagedCatalogChange), ExecutionError> {
        self.check(bound, catalog, cancel)?;
        let (transaction, change) = bound.stage_catalog(catalog, self.transaction, cancel)?;
        self.transaction = transaction;
        Ok((self, change))
    }
    pub fn read_exact(
        &mut self,
        bound: &BoundScript<'_, '_>,
        catalog: &PinnedCatalog<'_, '_, R>,
        cancel: &CancellationToken,
    ) -> Result<Option<crate::QueryRow>, ExecutionError> {
        self.check(bound, catalog, cancel)?;
        bound.read_exact_owned(catalog, Some(&mut self.transaction), cancel)
    }
    pub fn execute_query(
        &mut self,
        bound: &BoundScript<'_, '_>,
        catalog: &PinnedCatalog<'_, '_, R>,
        limits: crate::QueryExecutionLimits,
        cancel: &CancellationToken,
    ) -> Result<crate::QueryOutput, ExecutionError> {
        self.check(bound, catalog, cancel)?;
        let output =
            bound.execute_query_in(catalog, Some(&mut self.transaction), limits, cancel)?;
        self.check(bound, catalog, cancel)?;
        Ok(output)
    }
    pub fn finish<I: JournalIo>(
        self,
        bound: &BoundScript<'_, '_>,
        catalog: &PinnedCatalog<'_, '_, R>,
        coordinator: &TransactionCoordinator,
        journal: &mut Journal<I>,
        allocator: &AppendAllocator<'_>,
        cancel: &CancellationToken,
    ) -> Result<TransactionCompletion, ExecutionError> {
        self.check(bound, catalog, cancel)?;
        if !matches!(
            bound
                .script
                .statements()
                .get(catalog.statement() - 1)
                .map(|s| s.parsed()),
            Some(ParsedOperation::TransactionCommit(_))
        ) {
            return Err(failure(ErrorCode::InvalidTransactionHandle));
        }
        if self.transaction.write_set().is_empty() {
            let transaction = self.transaction.identity().id().as_str().to_owned();
            self.transaction.abort()?;
            return Ok(TransactionCompletion::ReadOnly { transaction });
        }
        self.commit(bound, catalog, coordinator, journal, allocator, cancel)
            .map(|r| TransactionCompletion::Durable(Box::new(r)))
    }
    pub fn commit<I: JournalIo>(
        self,
        bound: &BoundScript<'_, '_>,
        catalog: &PinnedCatalog<'_, '_, R>,
        coordinator: &TransactionCoordinator,
        journal: &mut Journal<I>,
        allocator: &AppendAllocator<'_>,
        cancel: &CancellationToken,
    ) -> Result<CommitReceipt, ExecutionError> {
        self.check(bound, catalog, cancel)?;
        if !matches!(
            bound
                .script
                .statements()
                .get(catalog.statement() - 1)
                .map(|s| s.parsed()),
            Some(ParsedOperation::TransactionCommit(_))
        ) {
            return Err(failure(ErrorCode::InvalidTransactionHandle));
        }
        let prepared = coordinator
            .validate(self.transaction, cancel)?
            .prepare(allocator, cancel)?;
        crate::lexer::check_cancel(cancel, 0)?;
        if self.started.elapsed() >= self.timeout {
            return Err(failure(ErrorCode::Cancelled));
        }
        Ok(journal.commit(prepared, allocator, cancel)?)
    }
    pub fn rollback(
        self,
        bound: &BoundScript<'_, '_>,
        catalog: &PinnedCatalog<'_, '_, R>,
        cancel: &CancellationToken,
    ) -> Result<(), ExecutionError> {
        self.check(bound, catalog, cancel)?;
        if !matches!(
            bound
                .script
                .statements()
                .get(catalog.statement() - 1)
                .map(|s| s.parsed()),
            Some(ParsedOperation::TransactionRollback(_))
        ) {
            return Err(failure(ErrorCode::InvalidTransactionHandle));
        }
        Ok(self.transaction.abort()?)
    }
}
