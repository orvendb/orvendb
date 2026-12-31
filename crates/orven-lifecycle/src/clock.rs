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
        ClockContext::Pinned(self.0)
    }
}
