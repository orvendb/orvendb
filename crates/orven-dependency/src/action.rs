use serde::{Deserialize, Serialize};
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum DependencyInvalidation {
    Suspend,
    Expire,
    Invalidate,
}
impl DependencyInvalidation {
    pub fn combine(self, other: Self) -> Self {
        if self == Self::Expire || other == Self::Expire {
            Self::Expire
        } else if self == Self::Suspend || other == Self::Suspend {
            Self::Suspend
        } else {
            Self::Invalidate
        }
    }
    pub fn validity(self) -> orven_lifecycle::EffectiveValidity {
        match self {
            Self::Suspend => orven_lifecycle::EffectiveValidity::Suspended,
            Self::Expire => orven_lifecycle::EffectiveValidity::Expired,
            Self::Invalidate => orven_lifecycle::EffectiveValidity::ConditionBlocked,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Suspend => "suspend",
            Self::Expire => "expire",
            Self::Invalidate => "invalidate",
        }
    }
}
