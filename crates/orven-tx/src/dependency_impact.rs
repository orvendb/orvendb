use crate::{DocumentSnapshot, Transaction, TransactionError};
use orven_core::{cancellation::CancellationToken, page::PageReader, value::DocumentValue};
use orven_dependency::{DependencyCondition, DependencyEdge, DependencyRecord};
use std::collections::BTreeSet;
#[derive(Clone, Debug)]
pub struct DependencySourceChange {
    pub record: DependencyRecord,
    pub presence_changed: bool,
    pub revision_changed: bool,
    pub validity_changed: bool,
    pub fields: BTreeSet<String>,
}
impl DependencySourceChange {
    pub fn affects(&self, edge: &DependencyEdge) -> bool {
        self.record == edge.definition.source.record
            && (self.presence_changed
                || (self.revision_changed
                    && edge
                        .definition
                        .conditions
                        .requires(DependencyCondition::Revision))
                || (self.validity_changed
                    && edge
                        .definition
                        .conditions
                        .requires(DependencyCondition::Valid)))
    }
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn dependency_source_changes(
        &mut self,
        cancel: &CancellationToken,
    ) -> Result<Vec<DependencySourceChange>, TransactionError> {
        let edges = self.dependency_graph_edges(cancel)?;
        self.changed_dependency_sources(&edges, cancel)
    }
    pub(crate) fn changed_dependency_sources(
        &mut self,
        edges: &[DependencyEdge],
        cancel: &CancellationToken,
    ) -> Result<Vec<DependencySourceChange>, TransactionError> {
        let sources: BTreeSet<_> = edges
            .iter()
            .map(|e| e.definition.source.record.clone())
            .collect();
        let mut changes = Vec::new();
        let mut bytes = 0usize;
        for record in sources {
            cancel.check()?;
            let reference = record.reference()?;
            let data_changed = self.writes.iter().any(|w| {
                w.root.kind() == orven_catalog::RootKind::Collection
                    && w.root.name() == record.collection()
                    && w.key == record.record().as_bytes()
            }) || self.root_removals.iter().any(|r| {
                r.kind() == orven_catalog::RootKind::Collection && r.name() == record.collection()
            });
            let validity_changed = self.writes.iter().any(|w| {
                w.root.kind() == orven_catalog::RootKind::Internal
                    && ((w.root.name() == "lc_clock"
                        && self.clock() != self.lifecycle_commit.context)
                        || (w.root.name() == "lc_active_policy"
                            && w.key == record.collection().as_bytes())
                        || (w.root.name() == "lc_records"
                            && w.key
                                == crate::lifecycle_storage::record_key(
                                    record.collection(),
                                    record.record().as_bytes(),
                                )))
            });
            if !data_changed && !validity_changed {
                continue;
            }
            let before = if orven_catalog::CatalogView::new(self.reader, self.snapshot_root())
                .collection(
                    orven_catalog::CollectionSelector::Id(reference.collection()),
                    cancel,
                )?
                .is_some_and(|c| !c.is_retired())
            {
                DocumentSnapshot::new(self.reader, &self.pin)?.document(
                    reference.collection(),
                    reference.record(),
                    orven_document::ValueLimits::default(),
                    cancel,
                )?
            } else {
                None
            };
            let after = if self
                .collection(
                    orven_catalog::CollectionSelector::Id(reference.collection()),
                    cancel,
                )?
                .is_some()
            {
                self.document(
                    reference.collection(),
                    reference.record(),
                    orven_document::ValueLimits::default(),
                    cancel,
                )?
            } else {
                None
            };
            let before_fields = before.as_ref().and_then(|d| d.body()).map(|b| b.value());
            let after_fields = after.as_ref().and_then(|d| d.body()).map(|b| b.value());
            let mut fields = BTreeSet::new();
            for value in before_fields.into_iter().chain(after_fields) {
                if let DocumentValue::Object(map) = value {
                    for key in map.keys() {
                        let old = before_fields.and_then(|v| {
                            if let DocumentValue::Object(m) = v {
                                m.get(key)
                            } else {
                                None
                            }
                        });
                        let new = after_fields.and_then(|v| {
                            if let DocumentValue::Object(m) = v {
                                m.get(key)
                            } else {
                                None
                            }
                        });
                        if old != new {
                            fields.insert(key.clone());
                        }
                    }
                }
            }
            bytes = fields.iter().fold(bytes.saturating_add(2048), |n, field| {
                n.saturating_add(field.len().saturating_add(64))
            });
            if changes.len() >= self.limits.maximum_keys()
                || self.tracked_bytes().saturating_add(bytes) > self.limits.maximum_bytes()
            {
                return Err(orven_dependency::DependencyError::Limit.into());
            }
            changes.try_reserve(1)?;
            changes.push(DependencySourceChange {
                record,
                presence_changed: before.is_some() != after.is_some(),
                revision_changed: before.as_ref().map(|d| d.revision())
                    != after.as_ref().map(|d| d.revision()),
                validity_changed: validity_changed || data_changed,
                fields,
            });
        }
        Ok(changes)
    }
}
