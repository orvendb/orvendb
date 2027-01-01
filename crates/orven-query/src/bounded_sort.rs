use crate::{
    BinaryOperator as B, BoundScript, ErrorCode, ExecutionError, PinnedCatalog, QueryPlan,
    QueryRow, RecordContext, RecordMetadata, SortPath, execution_error::failure,
};
use orven_core::{
    cancellation::CancellationToken,
    page::PageReader,
    value::{DocumentValue as V, FieldValue},
};
use std::cmp::Ordering;
impl BoundScript<'_, '_> {
    pub fn sort_rows<R: PageReader + ?Sized>(
        &self,
        plan: &QueryPlan,
        catalog: &PinnedCatalog<'_, '_, R>,
        rows: Vec<QueryRow>,
        maximum_bytes: usize,
        cancel: &CancellationToken,
    ) -> Result<Vec<QueryRow>, ExecutionError> {
        Ok(self
            .sort_rows_counted(plan, catalog, rows, maximum_bytes, cancel)?
            .0)
    }
    pub(crate) fn sort_rows_counted<R: PageReader + ?Sized>(
        &self,
        plan: &QueryPlan,
        catalog: &PinnedCatalog<'_, '_, R>,
        rows: Vec<QueryRow>,
        maximum_bytes: usize,
        cancel: &CancellationToken,
    ) -> Result<(Vec<QueryRow>, usize), ExecutionError> {
        self.validate_plan(plan, catalog, cancel)?;
        let order = &self.read_request(plan.statement())?.ordering;
        let mut bytes = rows.len().saturating_mul(
            size_of::<QueryRow>()
                .saturating_mul(3)
                .saturating_add(size_of::<Option<QueryRow>>())
                .saturating_add(128),
        );
        let mut types = vec![None; order.len()];
        let mut keys = Vec::new();
        keys.try_reserve_exact(rows.len())?;
        for row in &rows {
            crate::lexer::check_cancel(cancel, 0)?;
            bytes = bytes
                .saturating_add(
                    orven_document::measure_value(
                        &row.body,
                        orven_document::ValueLimits::default(),
                    )?
                    .estimated_memory_bytes,
                )
                .saturating_add(1024)
                .saturating_add(crate::query_memory::lifecycle_bytes(row)?);
            if bytes > maximum_bytes {
                return Err(failure(ErrorCode::Limit));
            }
            let metadata = RecordMetadata::new(row.identity.record().clone(), row.revision)
                .with_lifecycle(row.lifecycle.as_ref());
            let context = RecordContext::new(&row.body, &metadata, self.parameters(), cancel)?;
            let mut row_keys = Vec::new();
            row_keys.try_reserve_exact(order.len())?;
            for (i, key) in order.iter().enumerate() {
                let metadata_id;
                let value = match key.path {
                    SortPath::RecordId => {
                        metadata_id = V::String(row.identity.record().as_str().into());
                        FieldValue::Present(&metadata_id)
                    }
                    _ => context.sort_value(self.script.arena(), key)?,
                };
                let value = match value {
                    FieldValue::Missing => None,
                    FieldValue::Present(v) => {
                        if matches!(v, V::Object(_) | V::Array(_)) {
                            return Err(failure(ErrorCode::TypeMismatch));
                        }
                        if let Some(kind) = crate::value_type(v) {
                            let known = types
                                .get_mut(i)
                                .ok_or_else(|| failure(ErrorCode::InvalidArgument))?;
                            if known.is_some_and(|k| k != kind) {
                                return Err(failure(ErrorCode::TypeMismatch));
                            }
                            *known = Some(kind);
                        }
                        let size = orven_document::measure_value(
                            v,
                            orven_document::ValueLimits::default(),
                        )?;
                        bytes = bytes
                            .saturating_add(size.estimated_memory_bytes)
                            .saturating_add(64);
                        if bytes > maximum_bytes {
                            return Err(failure(ErrorCode::Limit));
                        }
                        Some(orven_document::decode_value(
                            &orven_document::encode_value(
                                v,
                                orven_document::ValueLimits::default(),
                            )?,
                            orven_document::ValueLimits::default(),
                        )?)
                    }
                };
                row_keys.push(value);
            }
            keys.push(row_keys);
        }
        let compare = |a: usize, b: usize| -> Result<Ordering, ExecutionError> {
            crate::lexer::check_cancel(cancel, 0)?;
            let a_keys = keys
                .get(a)
                .ok_or_else(|| failure(ErrorCode::InvalidArgument))?;
            let b_keys = keys
                .get(b)
                .ok_or_else(|| failure(ErrorCode::InvalidArgument))?;
            for ((a, b), key) in a_keys.iter().zip(b_keys).zip(order) {
                let comparison = cell_order(a.as_ref(), b.as_ref())?;
                if comparison != Ordering::Equal {
                    return Ok(if key.direction == orven_index::Direction::Descending {
                        comparison.reverse()
                    } else {
                        comparison
                    });
                }
            }
            Ok(rows
                .get(a)
                .ok_or_else(|| failure(ErrorCode::InvalidArgument))?
                .identity
                .record()
                .as_str()
                .cmp(
                    rows.get(b)
                        .ok_or_else(|| failure(ErrorCode::InvalidArgument))?
                        .identity
                        .record()
                        .as_str(),
                ))
        };
        let n = rows.len();
        let mut indices = Vec::new();
        indices.try_reserve_exact(n)?;
        indices.extend(0..n);
        let mut scratch = Vec::new();
        scratch.try_reserve_exact(n)?;
        scratch.resize(n, 0);
        let mut width = 1;
        while width < n {
            for start in (0..n).step_by(width.saturating_mul(2)) {
                let middle = (start + width).min(n);
                let end = (middle + width).min(n);
                let (mut a, mut b) = (start, middle);
                for target in start..end {
                    let choose_left = a < middle
                        && (b >= end
                            || compare(
                                *indices
                                    .get(a)
                                    .ok_or_else(|| failure(ErrorCode::InvalidArgument))?,
                                *indices
                                    .get(b)
                                    .ok_or_else(|| failure(ErrorCode::InvalidArgument))?,
                            )? != Ordering::Greater);
                    let source = if choose_left {
                        let i = a;
                        a += 1;
                        i
                    } else {
                        let i = b;
                        b += 1;
                        i
                    };
                    *scratch
                        .get_mut(target)
                        .ok_or_else(|| failure(ErrorCode::InvalidArgument))? = *indices
                        .get(source)
                        .ok_or_else(|| failure(ErrorCode::InvalidArgument))?;
                }
            }
            std::mem::swap(&mut indices, &mut scratch);
            width = width.saturating_mul(2);
        }
        let mut slots: Vec<_> = rows.into_iter().map(Some).collect();
        let mut output = Vec::new();
        output.try_reserve_exact(n)?;
        for index in indices {
            output.push(
                slots
                    .get_mut(index)
                    .and_then(Option::take)
                    .ok_or_else(|| failure(ErrorCode::InvalidArgument))?,
            );
        }
        Ok((output, bytes))
    }
}
fn cell_order(a: Option<&V>, b: Option<&V>) -> Result<Ordering, ExecutionError> {
    Ok(match (a, b) {
        (None, None) | (Some(V::Null), Some(V::Null)) => Ordering::Equal,
        (None, _) => Ordering::Less,
        (_, None) => Ordering::Greater,
        (Some(V::Null), _) => Ordering::Less,
        (_, Some(V::Null)) => Ordering::Greater,
        (Some(a), Some(b)) => {
            if crate::compare_values(B::Less, a, b)? == Some(true) {
                Ordering::Less
            } else if crate::compare_values(B::Greater, a, b)? == Some(true) {
                Ordering::Greater
            } else {
                Ordering::Equal
            }
        }
    })
}
