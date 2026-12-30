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
