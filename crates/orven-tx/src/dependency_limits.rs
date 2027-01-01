use crate::{
    DependencyOperation, DependencyRequirement, DocumentSnapshot, Transaction, TransactionError,
    dependency_storage::dependency_root,
};
use orven_core::{Revision, cancellation::CancellationToken, page::PageReader};
use orven_dependency::{
    DependencyError, DependencyGraphConfiguration, DependencyGraphLimits, DependencyTopology,
    DependencyValue,
};
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn dependency_graph_configuration(
        &self,
        cancel: &CancellationToken,
    ) -> Result<Option<DependencyGraphConfiguration>, TransactionError> {
        crate::document_snapshot::snapshot_bytes(
            self.reader,
            self.root(),
            &dependency_root("limits")?,
            b"graph",
            4096,
            cancel,
        )?
        .map(|b| DependencyGraphConfiguration::decode(&b).map_err(TransactionError::from))
        .transpose()
    }
    pub fn dependency_graph_limits(
        &self,
        cancel: &CancellationToken,
    ) -> Result<DependencyGraphLimits, TransactionError> {
        Ok(self
            .dependency_graph_configuration(cancel)?
            .map_or_else(DependencyGraphLimits::default, |c| c.limits))
    }
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn dependency_graph_configuration(
        &mut self,
        cancel: &CancellationToken,
    ) -> Result<Option<DependencyGraphConfiguration>, TransactionError> {
        self.read_bytes(&dependency_root("limits")?, b"graph", 4096, cancel)?
            .map(|b| DependencyGraphConfiguration::decode(&b).map_err(TransactionError::from))
            .transpose()
    }
    pub fn dependency_graph_limits(
        &mut self,
        cancel: &CancellationToken,
    ) -> Result<DependencyGraphLimits, TransactionError> {
        Ok(self
            .dependency_graph_configuration(cancel)?
            .map_or_else(DependencyGraphLimits::default, |c| c.limits))
    }
    pub fn configure_dependency_graph(
        mut self,
        expected: Option<Revision>,
        limits: DependencyGraphLimits,
        authorize: &mut dyn FnMut(&DependencyRequirement) -> bool,
        cancel: &CancellationToken,
    ) -> Result<(Self, DependencyGraphConfiguration), TransactionError> {
        self.authorize_dependency(DependencyOperation::ConfigureLimits, None, None, authorize)?;
        self.authorize_dependency(DependencyOperation::InspectGraph, None, None, authorize)?;
        limits.validate()?;
        let old = self.dependency_graph_configuration(cancel)?;
        if old.as_ref().map(|c| Revision::from_bytes(c.revision)) != expected {
            return Err(DependencyError::Conflict.into());
        }
        let edges = self.dependency_graph_edges(cancel)?;
        let topology = DependencyTopology::new(&edges, cancel)?;
        limits.check_shape(topology.analyze(cancel)?)?;
        topology.validate_reservations(limits.maximum_affected, cancel)?;
        let config = DependencyGraphConfiguration {
            limits,
            revision: crate::catalog::catalog_revision()?.to_bytes(),
        };
        self.dependency_generation = self
            .dependency_generation
            .checked_add(1)
            .ok_or(DependencyError::Limit)?;
        self.stage_internal(
            &dependency_root("limits")?,
            b"graph",
            Some(&config.encode()?),
            cancel,
        )?;
        Ok((self, config))
    }
}
