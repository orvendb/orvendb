use orven_catalog::RootKey;
use orven_core::{
    page::PageReader,
    value::{Decimal, DocumentValue, FieldValue},
};
use orven_storage::tree::TreeReader;

use crate::{DirectResult, Filter, ReferenceError, ScanLimits, ScanRow, TypedScan, WorkContext};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SumValue {
    pub sum: Option<Decimal>,
    pub contributing_rows: u64,
}
pub struct SumAccumulator {
    value: SumValue,
}
impl Default for SumAccumulator {
    fn default() -> Self {
        Self {
            value: SumValue {
                sum: None,
                contributing_rows: 0,
            },
        }
    }
}
impl SumAccumulator {
    pub fn value(&self) -> SumValue {
        self.value
    }
    pub fn add_value(&mut self, value: &DocumentValue) -> Result<(), ReferenceError> {
        if matches!(value, DocumentValue::Null) {
            return Ok(());
        }
        let number = crate::numeric::exact(value)?;
        let sum = match self.value.sum {
            None => number,
            Some(previous) => crate::numeric::add(previous, number)?,
        };
        let contributing_rows = self
            .value
            .contributing_rows
            .checked_add(1)
            .ok_or(ReferenceError::NumericOverflow)?;
        self.value = SumValue {
            sum: Some(sum),
            contributing_rows,
        };
        Ok(())
    }
    pub fn consider(
        &mut self,
        row: &ScanRow,
        filter: &Filter,
        field: &str,
    ) -> Result<(), ReferenceError> {
        if filter.matches(row)?
            && let FieldValue::Present(value) = row.field(field)
        {
            self.add_value(value)?;
        }
        Ok(())
    }
}
pub fn direct_sum<R: PageReader + ?Sized>(
    reader: &TreeReader<'_, R>,
    work: &mut WorkContext,
    collection: &RootKey,
    filter: &Filter,
    field: &str,
    limits: ScanLimits,
) -> Result<DirectResult<SumValue>, ReferenceError> {
    crate::row::check_field(field)?;
    work.check()?;
    if limits.maximum_working_bytes as u64 > work.descriptor().estimate().memory_bytes() {
        return Err(ReferenceError::Limit);
    }
    let mut scan = TypedScan::for_work(reader, work.descriptor(), collection, limits)?;
    let mut sum = crate::wide_sum::WideSum::default();
    let mut contributing_rows = 0u64;
    for row in scan.by_ref() {
        work.charge(2 + filter.cost())?;
        let row = row?;
        if filter.matches(&row)?
            && let FieldValue::Present(value) = row.field(field)
            && !matches!(value, DocumentValue::Null)
        {
            sum.add(crate::numeric::exact(value)?, false)?;
            contributing_rows = contributing_rows
                .checked_add(1)
                .ok_or(ReferenceError::NumericOverflow)?;
        }
    }
    work.check()?;
    Ok(DirectResult {
        value: SumValue {
            sum: if contributing_rows == 0 {
                None
            } else {
                Some(sum.finish()?)
            },
            contributing_rows,
        },
        progress: scan.progress(),
        branch_root: work.descriptor().root().clone(),
        collection_root: scan.root().clone(),
        clock: work.descriptor().clock(),
    })
}
