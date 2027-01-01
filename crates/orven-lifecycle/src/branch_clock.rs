use crate::{ClockTracker, LifecycleError, LifecycleValue};
use orven_core::{
    Revision,
    clock::{AuthoritativeClock, ClockContext, Timestamp},
};
use serde::{Deserialize, Serialize};
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ClockMode {
    Authoritative,
    Pinned,
    Simulated,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BranchClock {
    mode: ClockMode,
    at: i64,
    revision: [u8; 16],
}
impl BranchClock {
    pub fn new(mode: ClockMode, at: Timestamp, revision: Revision) -> Self {
        Self {
            mode,
            at: at.unix_micros(),
            revision: revision.to_bytes(),
        }
    }
    pub fn mode(&self) -> ClockMode {
        self.mode
    }
    pub fn time(&self) -> Timestamp {
        Timestamp::from_unix_micros(self.at)
    }
    pub fn revision(&self) -> Revision {
        Revision::from_bytes(self.revision)
    }
    pub fn capture(
        &self,
        tracker: &ClockTracker,
        clock: &dyn AuthoritativeClock,
    ) -> Result<ClockContext, LifecycleError> {
        match self.mode {
            ClockMode::Authoritative => Ok(tracker.capture(clock, Some(self.time()))?.context()),
            ClockMode::Pinned => Ok(ClockContext::Pinned(self.time())),
            ClockMode::Simulated => Ok(ClockContext::Simulated(self.time())),
        }
    }
}
impl LifecycleValue for BranchClock {
    const FORMAT: &'static str = "ORVLCLOCK1";
    fn validate(&self) -> Result<(), LifecycleError> {
        if self.revision == [0; 16] {
            return Err(LifecycleError::Invalid);
        }
        Ok(())
    }
}
