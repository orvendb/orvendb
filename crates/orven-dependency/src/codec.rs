use crate::DependencyError;
use serde::{Serialize, de::DeserializeOwned};
pub trait DependencyValue: Serialize + DeserializeOwned + Sized {
    const FORMAT: &'static str;
    fn validate(&self) -> Result<(), DependencyError>;
    fn encode(&self) -> Result<Vec<u8>, DependencyError> {
        self.validate()?;
        let mut bytes = Self::FORMAT.as_bytes().to_vec();
        bytes.extend(serde_json::to_vec(self).map_err(|_| DependencyError::Encoding)?);
        if bytes.len() > 65536 {
            return Err(DependencyError::Limit);
        }
        Ok(bytes)
    }
    fn decode(bytes: &[u8]) -> Result<Self, DependencyError> {
        if bytes.len() > 65536 || !bytes.starts_with(Self::FORMAT.as_bytes()) {
            return Err(DependencyError::Encoding);
        }
        let value: Self = serde_json::from_slice(
            bytes
                .get(Self::FORMAT.len()..)
                .ok_or(DependencyError::Encoding)?,
        )
        .map_err(|_| DependencyError::Encoding)?;
        value.validate().map_err(|_| DependencyError::Encoding)?;
        Ok(value)
    }
}
