use crate::{ExprArena, ExprId, LanguageError};

pub enum BranchSource {
    Branch(ExprId),
    Snapshot(ExprId),
}
pub struct BranchCreate {
    pub name: ExprId,
    pub source: BranchSource,
}
impl ExprArena {
    pub(crate) fn branch_create(&self, root: ExprId) -> Result<BranchCreate, LanguageError> {
        self.arguments(root, &["name", "from", "snapshot"])?;
        let name = self.required(root, "name")?;
        self.branch_name(name)?;
        let source = match (
            self.argument(root, "from")?,
            self.argument(root, "snapshot")?,
        ) {
            (Some(id), None) => {
                self.branch_name(id)?;
                BranchSource::Branch(id)
            }
            (None, Some(id)) => {
                if !self.binding(id)? {
                    self.string_value(id)?
                        .parse::<orven_core::identifier::SnapshotId>()
                        .map_err(|_| self.invalid(id))?;
                }
                BranchSource::Snapshot(id)
            }
            _ => return Err(self.invalid(root)),
        };
        Ok(BranchCreate { name, source })
    }
    fn branch_name(&self, id: ExprId) -> Result<(), LanguageError> {
        if !self.binding(id)? {
            orven_branch::validate_branch_name(self.string_value(id)?)
                .map_err(|_| self.invalid(id))?;
        }
        Ok(())
    }
}
