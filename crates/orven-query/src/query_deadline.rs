use crate::{ErrorCode, ExecutionError, QueryExecutionLimits, execution_error::failure};
use orven_core::cancellation::CancellationToken;
use std::time::{Duration, Instant};
pub(crate) fn window(
    limits: QueryExecutionLimits,
    cancel: &CancellationToken,
) -> Result<CancellationToken, ExecutionError> {
    limits.validate()?;
    let deadline = Instant::now()
        .checked_add(Duration::from_millis(limits.timeout_millis))
        .ok_or_else(|| failure(ErrorCode::InvalidLimits))?;
    Ok(cancel.child_with_deadline(deadline)?)
}
pub(crate) fn finish<T>(
    result: Result<T, ExecutionError>,
    token: &CancellationToken,
) -> Result<T, ExecutionError> {
    if token.deadline_expired() {
        Err(failure(ErrorCode::QueryTimeout))
    } else {
        token.check()?;
        result
    }
}
