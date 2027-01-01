use crate::{ExprArena, ExprId, LanguageError, Operation, StatementBody};
use orven_core::CollectionId;

pub struct CollectionCreate {
    pub name: ExprId,
}
pub struct CollectionDrop {
    pub if_revision: ExprId,
}
pub struct DocumentCreate {
    pub document: ExprId,
}
pub enum ParsedOperation {
    StateTransition(crate::StateTransitionCall),
    Pending,
    BranchCreate(crate::BranchCreate),
    CollectionCreate(CollectionCreate),
    CollectionDrop(CollectionDrop),
    IndexCreate(crate::IndexCreate),
    IndexDrop(crate::IndexMaintenance),
    IndexRebuild(crate::IndexMaintenance),
    DocumentCreate(DocumentCreate),
    DocumentRead(crate::DocumentRead),
    DocumentExplain(crate::DocumentRead),
    DocumentUpdate(crate::DocumentUpdate),
    DocumentDelete(crate::DocumentDelete),
    DocumentCreateMany(crate::DocumentCreateMany),
    TransactionBegin(crate::TransactionBegin),
    TransactionCommit(crate::TransactionFinish),
    TransactionRollback(crate::TransactionFinish),
}
pub(crate) fn describe(
    arena: &ExprArena,
    operation: Operation,
    body: &StatementBody,
    cancel: &orven_core::cancellation::CancellationToken,
) -> Result<ParsedOperation, LanguageError> {
    let Some(root) = body.expression() else {
        return Ok(ParsedOperation::Pending);
    };
    crate::lexer::check_cancel(cancel, arena.syntax(root)?.span().start())?;
    Ok(match operation {
        Operation::StateTransition => {
            ParsedOperation::StateTransition(arena.state_transition_call(root)?)
        }
        Operation::BranchCreate => ParsedOperation::BranchCreate(arena.branch_create(root)?),
        Operation::DocumentRead => {
            ParsedOperation::DocumentRead(arena.document_read(root, cancel, false)?)
        }
        Operation::DocumentExplain => {
            ParsedOperation::DocumentExplain(arena.document_read(root, cancel, true)?)
        }
        Operation::TransactionBegin => {
            ParsedOperation::TransactionBegin(arena.transaction_begin(root)?)
        }
        Operation::TransactionCommit => {
            ParsedOperation::TransactionCommit(arena.transaction_finish(root)?)
        }
        Operation::TransactionRollback => {
            ParsedOperation::TransactionRollback(arena.transaction_finish(root)?)
        }
        Operation::DocumentCreateMany => {
            ParsedOperation::DocumentCreateMany(arena.document_create_many(root, cancel)?)
        }
        Operation::DocumentDelete => {
            ParsedOperation::DocumentDelete(arena.document_delete(root, cancel)?)
        }
        Operation::DocumentUpdate => {
            ParsedOperation::DocumentUpdate(arena.document_update(root, cancel)?)
        }
        Operation::DocumentCreate => {
            arena.data_expression(root, true, cancel)?;
            ParsedOperation::DocumentCreate(DocumentCreate { document: root })
        }
        Operation::IndexDrop => ParsedOperation::IndexDrop(arena.index_maintenance(root)?),
        Operation::IndexRebuild => ParsedOperation::IndexRebuild(arena.index_maintenance(root)?),
        Operation::CollectionDrop => {
            arena.arguments(root, &["ifRevision"])?;
            let if_revision = arena.required(root, "ifRevision")?;
            arena.revision(if_revision)?;
            ParsedOperation::CollectionDrop(CollectionDrop { if_revision })
        }
        Operation::IndexCreate => ParsedOperation::IndexCreate(arena.index_create(root)?),
        Operation::CollectionCreate => {
            arena.arguments(root, &["name"])?;
            let name = arena.required(root, "name")?;
            if !arena.binding(name)? {
                let value = arena.string_value(name)?;
                let owned = arena.budget.copy(value, arena.syntax(name)?.span())?;
                CollectionId::try_from(owned).map_err(|_| arena.invalid(name))?;
            }
            ParsedOperation::CollectionCreate(CollectionCreate { name })
        }
        _ => ParsedOperation::Pending,
    })
}
