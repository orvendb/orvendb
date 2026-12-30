use orven_core::durability::DurabilityMode;

use crate::TransactionError;

pub fn supported_commit_modes() -> &'static [DurabilityMode] {
    &[DurabilityMode::Synchronous]
}

pub(crate) fn require_supported(mode: DurabilityMode) -> Result<(), TransactionError> {
    match mode {
        DurabilityMode::Synchronous => Ok(()),
        DurabilityMode::Asynchronous | DurabilityMode::Ephemeral => {
            Err(TransactionError::UnsupportedDurability(mode))
        }
    }
}
