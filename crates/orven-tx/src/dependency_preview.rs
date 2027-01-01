use crate::{
    DependencyOperation, DependencyRequirement, DocumentSnapshot, LifecycleReadTime, Transaction,
    TransactionError,
};
use orven_core::{cancellation::CancellationToken, clock::ClockContext, page::PageReader};
use orven_dependency::{
    DependencyError, DependencyFailure, DependencyInvalidation, DependencyNode, DependencyRecord,
    DependencyState,
};
#[derive(Clone, Debug)]
pub struct DependencyImpact {
    pub record: DependencyRecord,
    pub before: Option<DependencyState>,
    pub action: DependencyInvalidation,
    pub failures: Vec<DependencyFailure>,
}
pub struct DependencyImpactPreview {
    pub root: orven_storage::tree::TreeRoot,
    pub branch: orven_branch::BranchIdentity,
    pub transaction: Option<orven_core::identifier::TransactionId>,
    pub clock: ClockContext,
    pub impacts: Vec<DependencyImpact>,
}
pub(crate) fn planned_dependency_effects(
    nodes: std::collections::BTreeMap<DependencyRecord, DependencyNode>,
    maximum: usize,
    cancel: &CancellationToken,
) -> Result<Vec<DependencyImpact>, TransactionError> {
    let mut ordered: Vec<_> = nodes.into_iter().collect();
    ordered.sort_by_key(|(_, n)| n.rank);
    let mut impacts = Vec::new();
    for (record, node) in ordered {
        cancel.check()?;
        if !node.observation.present
            || node.failures.is_empty()
            || node
                .previous
                .as_ref()
                .is_some_and(|p| p.failures == node.failures && p.action == node.action())
        {
            continue;
        }
        if impacts.len() >= maximum {
            return Err(DependencyError::FanOut.into());
        }
        impacts.push(DependencyImpact {
            record,
            action: node.action(),
            before: node.previous,
            failures: node.failures,
        });
    }
    Ok(impacts)
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn preview_dependency_impact(
        &mut self,
        authorize: &mut dyn FnMut(&DependencyRequirement) -> bool,
        cancel: &CancellationToken,
    ) -> Result<DependencyImpactPreview, TransactionError> {
        self.authorize_dependency(DependencyOperation::InspectGraph, None, None, authorize)?;
        let nodes = self.dependency_graph_evaluation(cancel)?;
        let impacts = planned_dependency_effects(
            nodes,
            self.dependency_graph_limits(cancel)?.maximum_affected,
            cancel,
        )?;
        Ok(DependencyImpactPreview {
            root: self.snapshot_root().clone(),
            branch: self.identity().branch().clone(),
            transaction: Some(self.identity().id().clone()),
            clock: self.clock(),
            impacts,
        })
    }
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn preview_dependency_impact(
        &self,
        time: &LifecycleReadTime,
        authorize: &mut dyn FnMut(&DependencyRequirement) -> bool,
        cancel: &CancellationToken,
    ) -> Result<DependencyImpactPreview, TransactionError> {
        self.check_lifecycle_time(time)?;
        if !authorize(&DependencyRequirement {
            operation: DependencyOperation::InspectGraph,
            branch: self.branch().clone(),
            edge: None,
            record: None,
            collection: None,
        }) {
            return Err(DependencyError::Denied.into());
        }
        let nodes = self.dependency_graph_evaluation(time, cancel)?;
        let impacts = planned_dependency_effects(
            nodes,
            self.dependency_graph_limits(cancel)?.maximum_affected,
            cancel,
        )?;
        Ok(DependencyImpactPreview {
            root: self.root().clone(),
            branch: self.branch().clone(),
            transaction: None,
            clock: time.context(),
            impacts,
        })
    }
}
