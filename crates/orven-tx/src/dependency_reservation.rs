use orven_dependency::{DependencyGraphShape, DependencyId, DependencyRecord};
pub struct DependencyReservation {
    pub edge: DependencyId,
    pub affected: Vec<DependencyRecord>,
    pub shape: DependencyGraphShape,
}
impl<R: orven_core::page::PageReader + ?Sized> crate::Transaction<'_, '_, R> {
    pub fn dependency_reservations(&self) -> &[DependencyReservation] {
        &self.dependency_reservations
    }
}
