use crate::{
    DocumentSnapshot, LifecycleReadTime, Transaction, TransactionError,
    dependency_storage::dependency_scope,
};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_dependency::{
    DependencyCondition, DependencyEdge, DependencyError, DependencyEvaluation, DependencyId,
    DependencyObservation,
};
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn evaluate_dependency(
        &mut self,
        id: &DependencyId,
        cancel: &CancellationToken,
    ) -> Result<DependencyEvaluation, TransactionError> {
        let edge = self
            .dependency_edge(id, cancel)?
            .ok_or(DependencyError::Missing)?;
        if self
            .dependency_policy_version(id, edge.policy.version(), cancel)?
            .as_ref()
            != Some(&edge)
        {
            return Err(DependencyError::Policy.into());
        }
        self.evaluate_dependency_edge(&edge, cancel)
    }
    pub(crate) fn evaluate_dependency_edge(
        &mut self,
        edge: &DependencyEdge,
        cancel: &CancellationToken,
    ) -> Result<DependencyEvaluation, TransactionError> {
        edge.definition
            .validate_for(&dependency_scope(self.identity().branch())?)?;
        let source = edge.definition.source.record.reference()?;
        let document = if self
            .collection(
                orven_catalog::CollectionSelector::Id(source.collection()),
                cancel,
            )?
            .is_some()
        {
            self.document(
                source.collection(),
                source.record(),
                orven_document::ValueLimits::default(),
                cancel,
            )?
        } else {
            None
        };
        let validity = if document.is_some()
            && edge
                .definition
                .conditions
                .requires(DependencyCondition::Valid)
        {
            self.lifecycle_status(source.collection(), source.record(), cancel)?
        } else {
            None
        };
        Ok(edge.definition.conditions.evaluate(
            &edge.definition.source,
            DependencyObservation {
                present: document.is_some(),
                revision: document.as_ref().map(|d| d.revision()),
                validity,
            },
        )?)
    }
    pub(crate) fn validate_dependency_records(
        &mut self,
        edge: &DependencyEdge,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        let target = edge.definition.target.record.reference()?;
        if self
            .collection(
                orven_catalog::CollectionSelector::Id(target.collection()),
                cancel,
            )?
            .is_none()
            || self
                .document(
                    target.collection(),
                    target.record(),
                    orven_document::ValueLimits::default(),
                    cancel,
                )?
                .is_none()
        {
            return Err(DependencyError::Missing.into());
        }
        if !self.evaluate_dependency_edge(edge, cancel)?.is_satisfied() {
            return Err(DependencyError::Evidence.into());
        }
        Ok(())
    }
    pub(crate) fn validate_dependency_mutations(
        &mut self,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        self.validate_dependency_reservations(cancel)?;
        for id in std::mem::take(&mut self.dependency_guards) {
            cancel.check()?;
            let edge = self
                .dependency_edge(&id, cancel)?
                .ok_or(DependencyError::Missing)?;
            if self
                .dependency_policy_version(&id, edge.policy.version(), cancel)?
                .as_ref()
                != Some(&edge)
            {
                return Err(DependencyError::Policy.into());
            }
            self.validate_dependency_records(&edge, cancel)?;
        }
        Ok(())
    }
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn evaluate_dependency(
        &self,
        id: &DependencyId,
        time: &LifecycleReadTime,
        cancel: &CancellationToken,
    ) -> Result<DependencyEvaluation, TransactionError> {
        self.check_lifecycle_time(time)?;
        let edge = self
            .dependency_edge(id, cancel)?
            .ok_or(DependencyError::Missing)?;
        if self
            .dependency_policy_version(id, edge.policy.version(), cancel)?
            .as_ref()
            != Some(&edge)
        {
            return Err(DependencyError::Policy.into());
        }
        let source = edge.definition.source.record.reference()?;
        let collection = orven_catalog::CatalogView::new(self.reader, self.root()).collection(
            orven_catalog::CollectionSelector::Id(source.collection()),
            cancel,
        )?;
        let document = if collection.is_some_and(|c| !c.is_retired()) {
            self.document(
                source.collection(),
                source.record(),
                orven_document::ValueLimits::default(),
                cancel,
            )?
        } else {
            None
        };
        let validity = if document.is_some()
            && edge
                .definition
                .conditions
                .requires(DependencyCondition::Valid)
        {
            self.lifecycle_status(source.collection(), source.record(), time, cancel)?
        } else {
            None
        };
        Ok(edge.definition.conditions.evaluate(
            &edge.definition.source,
            DependencyObservation {
                present: document.is_some(),
                revision: document.as_ref().map(|d| d.revision()),
                validity,
            },
        )?)
    }
}
