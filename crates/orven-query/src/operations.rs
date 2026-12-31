use crate::{ExprArena, ExprId, LanguageError, Operation, StatementBody};
use orven_core::CollectionId;

pub struct CollectionCreate {
    pub name: ExprId,
}
pub struct CollectionDrop {
    pub if_revision: ExprId,
}
pub enum ParsedOperation {
    Pending,
    CollectionCreate(CollectionCreate),
    CollectionDrop(CollectionDrop),
    IndexCreate(crate::IndexCreate),
    IndexDrop(crate::IndexMaintenance),
    IndexRebuild(crate::IndexMaintenance),
}
pub(crate) fn describe(
    arena: &ExprArena,
    operation: Operation,
    body: &StatementBody,
) -> Result<ParsedOperation, LanguageError> {
    let Some(root) = body.expression() else {
        return Ok(ParsedOperation::Pending);
    };
    Ok(match operation {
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
