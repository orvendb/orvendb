use crate::StateTransitionId;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StateGuardRejection {
    IllegalTransition,
    Condition,
    Field,
    Time,
    Dependency,
    Indexed,
    Actor,
    Type,
    StaleEvidence,
    Missing,
    Retired,
    Terminal,
    Scope,
    Budget,
    Clock,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StateGuardFailure {
    pub transition: StateTransitionId,
    pub clause: Option<usize>,
    pub reason: StateGuardRejection,
}
