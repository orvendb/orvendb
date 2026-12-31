use orven_core::clock::{AuthoritativeClock, ClockContext, Timestamp};
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SampledTime(Timestamp);
impl SampledTime {
    pub fn capture(clock: &dyn AuthoritativeClock) -> orven_core::Result<Self> {
        Ok(Self(clock.sample()?))
    }
    pub fn time(self) -> Timestamp {
        self.0
    }
    pub fn context(self) -> ClockContext {
        ClockContext::Authoritative(self.0)
    }
}

#[derive(Default)]
pub struct ClockTracker(std::sync::Mutex<Option<Timestamp>>);
impl ClockTracker {
    pub fn capture(
        &self,
        clock: &dyn AuthoritativeClock,
        floor: Option<Timestamp>,
    ) -> Result<SampledTime, crate::LifecycleError> {
        let mut previous = self.0.lock().map_err(|_| crate::LifecycleError::Poisoned)?;
        let sample = SampledTime::capture(clock)?;
        if previous.is_some_and(|p| sample.time() < p) || floor.is_some_and(|p| sample.time() < p) {
            return Err(crate::LifecycleError::ClockRollback);
        }
        *previous = Some(sample.time());
        Ok(sample)
    }
}
