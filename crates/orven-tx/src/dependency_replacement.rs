use crate::{DependencyOperation, DependencyRequirement, Transaction, TransactionError};
use orven_core::{Revision, cancellation::CancellationToken, page::PageReader};
use orven_dependency::{DependencyDefinition, DependencyEdge};
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn replace_dependency(
        mut self,
        definition: DependencyDefinition,
        expected: Revision,
        authorize: &mut dyn FnMut(&DependencyRequirement) -> bool,
        cancel: &CancellationToken,
    ) -> Result<(Self, DependencyEdge), TransactionError> {
        self.authorize_dependency_definition(DependencyOperation::Replace, &definition, authorize)?;
        let before = self.check_dependency_revision(&definition.id, expected, cancel)?;
        self.authorize_dependency_definition(
            DependencyOperation::Replace,
            &before.definition,
            authorize,
        )?;
        let after = before.replacement(definition, crate::catalog::catalog_revision()?)?;
        self.authorize_dependency(DependencyOperation::InspectGraph, None, None, authorize)?;
        self.check_dependency_change(Some(&before.definition.id), Some(&after), cancel)?;
        self.validate_dependency_records(&after, cancel)?;
        self.clear_dependency_indexes(&before, cancel)?;
        self.stage_dependency_edge(&after, cancel)?;
        Ok((self, after))
    }
}
