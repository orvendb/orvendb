use crate::StateError;
use serde::{Serialize, de::DeserializeOwned};
pub trait StateValue: Serialize + DeserializeOwned + Sized {
    const FORMAT: &'static str;
    fn validate(&self) -> Result<(), StateError>;
    fn encode(&self) -> Result<Vec<u8>, StateError> {
        self.validate()?;
        let mut bytes = Self::FORMAT.as_bytes().to_vec();
        bytes.extend(serde_json::to_vec(self).map_err(|_| StateError::Encoding)?);
        if bytes.len() > 65536 {
            return Err(StateError::Limit);
        }
        Ok(bytes)
    }
    fn decode(bytes: &[u8]) -> Result<Self, StateError> {
        if bytes.len() > 65536 || !bytes.starts_with(Self::FORMAT.as_bytes()) {
            return Err(StateError::Encoding);
        }
        let value: Self = serde_json::from_slice(
            bytes
                .get(Self::FORMAT.len()..)
                .ok_or(StateError::Encoding)?,
        )
        .map_err(|_| StateError::Encoding)?;
        value.validate().map_err(|_| StateError::Encoding)?;
        Ok(value)
    }
}
