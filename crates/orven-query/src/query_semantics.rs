use crate::{ErrorCode, ExecutionError, execution_error::failure};
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct QuerySemantics {
    pub authorization: [u8; 32],
    pub policy: u64,
    pub lifecycle: u64,
    pub visibility: u64,
    pub clock_micros: i64,
}
impl QuerySemantics {
    pub fn validate(self) -> Result<(), ExecutionError> {
        if self.authorization == [0; 32] {
            return Err(failure(ErrorCode::TransactionScope));
        }
        Ok(())
    }
}
