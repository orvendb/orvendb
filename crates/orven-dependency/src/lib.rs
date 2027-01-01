mod source;
pub use source::{DependencyRecord, DependencySource};
mod codec;
mod error;
mod identity;
pub use codec::DependencyValue;
pub use error::DependencyError;
pub use identity::{DependencyId, DependencyScope};
