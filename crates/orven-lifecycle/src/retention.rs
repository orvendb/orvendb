use crate::{LifecycleError, LifecycleValue};
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LifecycleRetention {
    pub minimum_age_micros: u64,
    pub minimum_events: u32,
    pub retain_archived: bool,
    pub revision: [u8; 16],
}
impl LifecycleValue for LifecycleRetention {
    const FORMAT: &'static str = "ORVLCRETENTION1";
    fn validate(&self) -> Result<(), LifecycleError> {
        if self.minimum_age_micros == 0
            || self.minimum_age_micros > i64::MAX as u64
            || self.minimum_events == 0
            || self.minimum_events > 65536
            || self.revision == [0; 16]
        {
            return Err(LifecycleError::Invalid);
        }
        Ok(())
    }
}
