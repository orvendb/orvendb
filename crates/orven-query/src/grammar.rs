pub const GRAMMAR_VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TargetKind {
    Database,
    Branch,
    Collection,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Operation {
    StateTransition,
    CollectionCreate,
    CollectionDrop,
    SchemaDefine,
    SchemaAlter,
    IndexCreate,
    IndexDrop,
    IndexRebuild,
    DocumentCreate,
    DocumentRead,
    DocumentUpdate,
    DocumentDelete,
    DocumentCreateMany,
    DocumentExplain,
    TransactionBegin,
    TransactionCommit,
    TransactionRollback,
    BranchCreate,
}
impl Operation {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "state.transition" => Self::StateTransition,
            "collection.create" => Self::CollectionCreate,
            "collection.drop" => Self::CollectionDrop,
            "schema.define" => Self::SchemaDefine,
            "schema.alter" => Self::SchemaAlter,
            "index.create" => Self::IndexCreate,
            "index.drop" => Self::IndexDrop,
            "index.rebuild" => Self::IndexRebuild,
            "document.create" => Self::DocumentCreate,
            "document.read" => Self::DocumentRead,
            "document.update" => Self::DocumentUpdate,
            "document.delete" => Self::DocumentDelete,
            "document.createMany" => Self::DocumentCreateMany,
            "document.explain" => Self::DocumentExplain,
            "tx.begin" => Self::TransactionBegin,
            "tx.commit" => Self::TransactionCommit,
            "tx.rollback" => Self::TransactionRollback,
            "branch.create" => Self::BranchCreate,
            _ => return None,
        })
    }
    pub const fn spelling(self) -> &'static str {
        match self {
            Self::StateTransition => "state.transition",
            Self::CollectionCreate => "collection.create",
            Self::CollectionDrop => "collection.drop",
            Self::SchemaDefine => "schema.define",
            Self::SchemaAlter => "schema.alter",
            Self::IndexCreate => "index.create",
            Self::IndexDrop => "index.drop",
            Self::IndexRebuild => "index.rebuild",
            Self::DocumentCreate => "document.create",
            Self::DocumentRead => "document.read",
            Self::DocumentUpdate => "document.update",
            Self::DocumentDelete => "document.delete",
            Self::DocumentCreateMany => "document.createMany",
            Self::DocumentExplain => "document.explain",
            Self::TransactionBegin => "tx.begin",
            Self::TransactionCommit => "tx.commit",
            Self::TransactionRollback => "tx.rollback",
            Self::BranchCreate => "branch.create",
        }
    }
    pub const fn target_kind(self) -> TargetKind {
        match self {
            Self::BranchCreate => TargetKind::Database,
            Self::CollectionCreate
            | Self::TransactionBegin
            | Self::TransactionCommit
            | Self::TransactionRollback => TargetKind::Branch,
            _ => TargetKind::Collection,
        }
    }
    pub const fn allows_using(self) -> bool {
        matches!(
            self,
            Self::StateTransition
                | Self::DocumentCreate
                | Self::DocumentRead
                | Self::DocumentUpdate
                | Self::DocumentDelete
                | Self::DocumentCreateMany
        )
    }
}
