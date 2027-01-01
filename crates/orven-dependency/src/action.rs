use serde::{Deserialize, Serialize};
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum DependencyInvalidation {
    Suspend,
    Expire,
    Invalidate,
}
impl DependencyInvalidation {
    pub fn label(self) -> &'static str {
        match self {
            Self::Suspend => "suspend",
            Self::Expire => "expire",
            Self::Invalidate => "invalidate",
        }
    }
}
