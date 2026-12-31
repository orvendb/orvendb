use crate::{
    ErrorCode, ExprArena, ExprId, ExprKind, LanguageError, ParsedOperation, ResourcePath, Span,
    Statement, TargetKind,
};
use orven_core::cancellation::CancellationToken;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransactionIsolation {
    Snapshot,
    Validated,
    Binding(ExprId),
}
pub struct TransactionBegin {
    pub isolation: TransactionIsolation,
    pub timeout: Option<ExprId>,
}
pub struct TransactionFinish {
    pub transaction: ExprId,
}
#[derive(Clone)]
pub struct TransactionHandleId {
    index: usize,
    session: crate::limits::Budget,
}
impl PartialEq for TransactionHandleId {
    fn eq(&self, other: &Self) -> bool {
        self.index == other.index && self.session.same_session(&other.session)
    }
}
impl Eq for TransactionHandleId {}
impl std::fmt::Debug for TransactionHandleId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TransactionHandleId")
            .field("index", &self.index)
            .finish_non_exhaustive()
    }
}
pub struct TransactionHandle {
    id: TransactionHandleId,
    begin_index: usize,
    completion_index: Option<usize>,
}
impl TransactionHandle {
    pub fn id(&self) -> TransactionHandleId {
        self.id.clone()
    }
    pub fn begin_statement(&self) -> usize {
        self.begin_index + 1
    }
    pub fn completion_statement(&self) -> Option<usize> {
        self.completion_index.map(|i| i + 1)
    }
}
impl ExprArena {
    pub(crate) fn transaction_begin(
        &self,
        root: ExprId,
    ) -> Result<TransactionBegin, LanguageError> {
        self.arguments(root, &["isolation", "timeout"])?;
        let isolation = match self.argument(root, "isolation")? {
            None => TransactionIsolation::Validated,
            Some(id) if self.binding(id)? => TransactionIsolation::Binding(id),
            Some(id) => match self.string_value(id)? {
                "snapshot" => TransactionIsolation::Snapshot,
                "validated" => TransactionIsolation::Validated,
                _ => {
                    return Err(LanguageError::new(
                        ErrorCode::UnsupportedIsolation,
                        self.syntax(id)?.span(),
                    ));
                }
            },
        };
        let timeout = self.argument(root, "timeout")?;
        if let Some(id) = timeout
            && !matches!(
                self.syntax(id)?.kind(),
                ExprKind::DurationMillis(_) | ExprKind::Binding(_)
            )
        {
            return Err(self.invalid(id));
        }
        Ok(TransactionBegin { isolation, timeout })
    }
    pub(crate) fn transaction_finish(
        &self,
        root: ExprId,
    ) -> Result<TransactionFinish, LanguageError> {
        self.arguments(root, &["transaction"])?;
        let transaction = self.required(root, "transaction")?;
        self.bare_word(transaction)?;
        Ok(TransactionFinish { transaction })
    }
}
fn handle_error(span: Span, statement: usize) -> LanguageError {
    LanguageError::new(ErrorCode::InvalidTransactionHandle, span).in_statement(statement + 1)
}
fn compatible_scope(begin: &ResourcePath, target: &ResourcePath, kind: TargetKind) -> bool {
    let components = target.segments();
    let target_branch = if kind == TargetKind::Collection {
        components
            .get(..components.len().saturating_sub(1))
            .unwrap_or_default()
    } else {
        components
    };
    begin
        .segments()
        .iter()
        .rev()
        .zip(target_branch.iter().rev())
        .all(|(a, b)| a.as_str() == b.as_str())
}
pub(crate) fn resolve_transactions(
    statements: &mut [Statement],
    arena: &ExprArena,
    cancel: &CancellationToken,
) -> Result<Vec<TransactionHandle>, LanguageError> {
    let mut handles: Vec<TransactionHandle> = Vec::new();
    for index in 0..statements.len() {
        let statement = statements
            .get(index)
            .ok_or_else(|| handle_error(Span::at(0, 0), index))?;
        crate::lexer::check_cancel(cancel, statement.span().start())
            .map_err(|e| e.in_statement(index + 1))?;
        let id = if matches!(statement.parsed(), ParsedOperation::TransactionBegin(_)) {
            let alias = statement
                .alias()
                .ok_or_else(|| handle_error(statement.span(), index))?;
            if handles.iter().any(|h| {
                statements
                    .get(h.begin_index)
                    .and_then(Statement::alias)
                    .is_some_and(|a| a.as_str() == alias.as_str())
            }) {
                return Err(handle_error(statement.span(), index));
            }
            arena.budget.reserve(
                &mut handles,
                1,
                arena.budget.limits().maximum_statements,
                statement.span(),
            )?;
            let id = TransactionHandleId {
                index: handles.len(),
                session: arena.budget.clone(),
            };
            handles.push(TransactionHandle {
                id: id.clone(),
                begin_index: index,
                completion_index: None,
            });
            Some(id)
        } else {
            let (name, completing) = match statement.parsed() {
                ParsedOperation::TransactionCommit(finish)
                | ParsedOperation::TransactionRollback(finish) => {
                    (Some(arena.bare_word(finish.transaction)?), true)
                }
                _ => (statement.using().map(|a| a.as_str()), false),
            };
            if let Some(name) = name {
                let handle = handles
                    .iter_mut()
                    .find(|h| {
                        statements
                            .get(h.begin_index)
                            .and_then(Statement::alias)
                            .is_some_and(|a| a.as_str() == name)
                    })
                    .ok_or_else(|| handle_error(statement.span(), index))?;
                if handle.completion_index.is_some() {
                    return Err(handle_error(statement.span(), index));
                }
                let begin = statements
                    .get(handle.begin_index)
                    .ok_or_else(|| handle_error(statement.span(), index))?;
                if !compatible_scope(
                    begin.target(),
                    statement.target(),
                    statement.operation().target_kind(),
                ) {
                    return Err(
                        LanguageError::new(ErrorCode::TransactionScope, statement.span())
                            .in_statement(index + 1),
                    );
                }
                if completing {
                    handle.completion_index = Some(index);
                }
                Some(handle.id.clone())
            } else {
                None
            }
        };
        if let Some(statement) = statements.get_mut(index) {
            statement.set_transaction_handle(id);
        }
    }
    for handle in &handles {
        if handle.completion_index.is_none() {
            let statement = statements
                .get(handle.begin_index)
                .ok_or_else(|| handle_error(Span::at(0, 0), handle.begin_index))?;
            return Err(handle_error(statement.span(), handle.begin_index));
        }
    }
    Ok(handles)
}
