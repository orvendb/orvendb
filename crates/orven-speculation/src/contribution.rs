use orven_core::value::{Decimal, DocumentValue, FieldValue};

use crate::{Filter, ReferenceError, ScanRow};

pub enum AggregateSpec {
    Count,
    Sum { field: String },
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RowContribution {
    matched_rows: u64,
    numeric_rows: u64,
    sum: Option<Decimal>,
}
impl RowContribution {
    pub fn matched_rows(self) -> u64 {
        self.matched_rows
    }
    pub fn numeric_rows(self) -> u64 {
        self.numeric_rows
    }
    pub fn sum(self) -> Option<Decimal> {
        self.sum
    }
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ContributionChange {
    removed: RowContribution,
    added: RowContribution,
}
impl ContributionChange {
    pub fn removed(self) -> RowContribution {
        self.removed
    }
    pub fn added(self) -> RowContribution {
        self.added
    }
}
fn contribution(
    row: &ScanRow,
    filter: &Filter,
    aggregate: &AggregateSpec,
) -> Result<RowContribution, ReferenceError> {
    if let AggregateSpec::Sum { field } = aggregate {
        crate::row::check_field(field)?;
    }
    if !filter.matches(row)? {
        return Ok(RowContribution::default());
    }
    let mut result = RowContribution {
        matched_rows: 1,
        ..RowContribution::default()
    };
    if let AggregateSpec::Sum { field } = aggregate
        && let FieldValue::Present(value) = row.field(field)
        && !matches!(value, DocumentValue::Null)
    {
        result.sum = Some(crate::numeric::exact(value)?);
        result.numeric_rows = 1;
    }
    Ok(result)
}
pub fn insert_contribution(
    row: &ScanRow,
    filter: &Filter,
    aggregate: &AggregateSpec,
) -> Result<ContributionChange, ReferenceError> {
    Ok(ContributionChange {
        removed: RowContribution::default(),
        added: contribution(row, filter, aggregate)?,
    })
}
pub fn delete_contribution(
    row: &ScanRow,
    filter: &Filter,
    aggregate: &AggregateSpec,
) -> Result<ContributionChange, ReferenceError> {
    Ok(ContributionChange {
        removed: contribution(row, filter, aggregate)?,
        added: RowContribution::default(),
    })
}
pub fn update_contribution(
    before: &ScanRow,
    after: &ScanRow,
    filter: &Filter,
    aggregate: &AggregateSpec,
) -> Result<ContributionChange, ReferenceError> {
    if before.key() != after.key() {
        return Err(ReferenceError::Scope);
    }
    Ok(ContributionChange {
        removed: contribution(before, filter, aggregate)?,
        added: contribution(after, filter, aggregate)?,
    })
}
impl crate::RecordChange {
    pub fn contribution(
        &self,
        filter: &Filter,
        aggregate: &AggregateSpec,
    ) -> Result<ContributionChange, ReferenceError> {
        match (self.before(), self.after()) {
            (None, Some(after)) => insert_contribution(after, filter, aggregate),
            (Some(before), None) => delete_contribution(before, filter, aggregate),
            (Some(before), Some(after)) => update_contribution(before, after, filter, aggregate),
            (None, None) => Err(ReferenceError::ChangeChain),
        }
    }
}
pub struct RecordContribution<'a> {
    pub record: &'a crate::RecordChange,
    pub contribution: ContributionChange,
}
pub struct ContributionIter<'a> {
    rows: std::slice::Iter<'a, crate::RecordChange>,
    filter: &'a Filter,
    aggregate: &'a AggregateSpec,
    cancellation: orven_core::cancellation::CancellationToken,
    done: bool,
}
impl crate::CompactedChanges {
    pub fn contributions<'a>(
        &'a self,
        filter: &'a Filter,
        aggregate: &'a AggregateSpec,
        cancellation: orven_core::cancellation::CancellationToken,
    ) -> Result<ContributionIter<'a>, ReferenceError> {
        cancellation.check()?;
        if let AggregateSpec::Sum { field } = aggregate {
            crate::row::check_field(field)?;
        }
        Ok(ContributionIter {
            rows: self.records().iter(),
            filter,
            aggregate,
            cancellation,
            done: false,
        })
    }
}
impl<'a> Iterator for ContributionIter<'a> {
    type Item = Result<RecordContribution<'a>, ReferenceError>;
    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        let record = self.rows.next()?;
        let result = self
            .cancellation
            .check()
            .map_err(ReferenceError::from)
            .and_then(|()| record.contribution(self.filter, self.aggregate));
        Some(match result {
            Ok(contribution) => Ok(RecordContribution {
                record,
                contribution,
            }),
            Err(error) => {
                self.done = true;
                Err(error)
            }
        })
    }
}
impl std::iter::FusedIterator for ContributionIter<'_> {}
