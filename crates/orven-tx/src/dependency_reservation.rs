use orven_dependency::{DependencyGraphShape, DependencyId, DependencyRecord};
pub struct DependencyReservation {
    pub(crate) seeds: Vec<DependencyRecord>,
    pub(crate) targets: Vec<DependencyRecord>,
    pub edge: DependencyId,
    pub affected: Vec<DependencyRecord>,
    pub shape: DependencyGraphShape,
}
impl<R: orven_core::page::PageReader + ?Sized> crate::Transaction<'_, '_, R> {
    pub fn dependency_reservations(&self) -> &[DependencyReservation] {
        &self.dependency_reservations
    }
}

impl<R: orven_core::page::PageReader + ?Sized> crate::Transaction<'_, '_, R> {
    pub(crate) fn validate_dependency_reservations(
        &mut self,
        cancel: &orven_core::cancellation::CancellationToken,
    ) -> Result<(), crate::TransactionError> {
        if self.dependency_reservations.is_empty() {
            return Ok(());
        }
        let edges = self.dependency_graph_edges(cancel)?;
        let topology = orven_dependency::DependencyTopology::new(&edges, cancel)?;
        let shape = topology.analyze(cancel)?;
        let limits = self.dependency_graph_limits(cancel)?;
        limits.check_shape(shape)?;
        topology.validate_reservations(limits.maximum_affected, cancel)?;
        let mut reservations = std::mem::take(&mut self.dependency_reservations);
        for reservation in &mut reservations {
            let mut affected: std::collections::BTreeSet<_> =
                reservation.targets.iter().cloned().collect();
            affected.extend(
                topology
                    .reserve_union(&reservation.seeds, limits.maximum_affected, cancel)?
                    .records,
            );
            if affected.len() > limits.maximum_affected {
                return Err(orven_dependency::DependencyError::FanOut.into());
            }
            let added = affected
                .len()
                .saturating_sub(reservation.affected.len())
                .saturating_mul(1536);
            if self.tracked_bytes().saturating_add(added) > self.limits().maximum_bytes() {
                return Err(orven_dependency::DependencyError::Limit.into());
            }
            self.read_bytes += added;
            reservation.affected = affected.into_iter().collect();
            reservation.shape = shape;
        }
        self.dependency_reservations = reservations;
        Ok(())
    }
}
