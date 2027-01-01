use crate::LifecycleError;
use serde::{Serialize, de::DeserializeOwned};
pub trait LifecycleValue: Serialize + DeserializeOwned + Sized {
    const FORMAT: &'static str;
    fn validate(&self) -> Result<(), LifecycleError>;
    fn encode(&self) -> Result<Vec<u8>, LifecycleError> {
        self.validate()?;
        let mut bytes = Self::FORMAT.as_bytes().to_vec();
        bytes.extend(serde_json::to_vec(self).map_err(|_| LifecycleError::Encoding)?);
        if bytes.len() > 65536 {
            return Err(LifecycleError::Limit);
        }
        Ok(bytes)
    }
    fn decode(bytes: &[u8]) -> Result<Self, LifecycleError> {
        if bytes.len() > 65536 || !bytes.starts_with(Self::FORMAT.as_bytes()) {
            return Err(LifecycleError::Encoding);
        }
        let value: Self = serde_json::from_slice(
            bytes
                .get(Self::FORMAT.len()..)
                .ok_or(LifecycleError::Encoding)?,
        )
        .map_err(|_| LifecycleError::Encoding)?;
        value.validate().map_err(|_| LifecycleError::Encoding)?;
        Ok(value)
    }
}
