use orven_catalog::{RootKey, RootKind};
use orven_core::page::PageReader;
use orven_storage::tree::TreeReader;

use crate::{
    AggregateSpec, Filter, ReferenceError, ScanLimits, ScanProgress, SumValue, WorkContext,
};

pub struct EvaluationQuery {
    collection: RootKey,
    filter: Filter,
    aggregate: AggregateSpec,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AggregateValue {
    Count(u64),
    Sum(SumValue),
}
impl EvaluationQuery {
    pub fn memory_bytes(&self) -> usize {
        size_of::<Self>()
            + self.collection.name().len()
            + self.filter.memory_bytes()
            + match &self.aggregate {
                AggregateSpec::Count => 0,
                AggregateSpec::Sum { field } => field.capacity(),
            }
    }
    pub fn new(
        collection: RootKey,
        filter: Filter,
        aggregate: AggregateSpec,
    ) -> Result<Self, ReferenceError> {
        if collection.kind() != RootKind::Collection {
            return Err(ReferenceError::Scope);
        }
        if let AggregateSpec::Sum { field } = &aggregate {
            crate::row::check_field(field)?;
        }
        Ok(Self {
            collection,
            filter,
            aggregate,
        })
    }
    pub fn collection(&self) -> &RootKey {
        &self.collection
    }
    pub fn filter(&self) -> &Filter {
        &self.filter
    }
    pub fn aggregate(&self) -> &AggregateSpec {
        &self.aggregate
    }
    pub fn evaluate<R: PageReader + ?Sized>(
        &self,
        reader: &TreeReader<'_, R>,
        work: &mut WorkContext,
        limits: ScanLimits,
    ) -> Result<(AggregateValue, ScanProgress), ReferenceError> {
        match &self.aggregate {
            AggregateSpec::Count => {
                let result =
                    crate::direct_count(reader, work, &self.collection, &self.filter, limits)?;
                Ok((AggregateValue::Count(result.value), result.progress))
            }
            AggregateSpec::Sum { field } => {
                let result =
                    crate::direct_sum(reader, work, &self.collection, &self.filter, field, limits)?;
                Ok((AggregateValue::Sum(result.value), result.progress))
            }
        }
    }
}
