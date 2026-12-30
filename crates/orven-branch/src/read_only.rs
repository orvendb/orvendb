use crate::{BranchError, RootRegistry};

impl RootRegistry {
    pub fn disable_writes(&self) -> Result<(), BranchError> {
        let mut state = self.lock()?;
        state.read_only = true;
        Ok(())
    }
    pub fn writes_enabled(&self) -> Result<bool, BranchError> {
        let state = self.lock()?;
        Ok(!state.read_only && !state.closed)
    }
}
