use crate::StateError;
use serde::{Serialize, de::DeserializeOwned};
pub trait StateValue: Serialize + DeserializeOwned + Sized {
    const FORMAT: &'static str;
    fn validate(&self) -> Result<(), StateError>;
    fn encode(&self) -> Result<Vec<u8>, StateError> {
        self.validate()?;
        if Self::FORMAT.len() > 65536 {
            return Err(StateError::Limit);
        }
        let mut encoder = StateEncoder {
            bytes: Self::FORMAT.as_bytes().to_vec(),
            exceeded: false,
        };
        if serde_json::to_writer(&mut encoder, self).is_err() {
            return Err(if encoder.exceeded {
                StateError::Limit
            } else {
                StateError::Encoding
            });
        }
        Ok(encoder.bytes)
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

struct StateEncoder {
    bytes: Vec<u8>,
    exceeded: bool,
}
impl std::io::Write for StateEncoder {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.bytes.len().saturating_add(bytes.len()) > 65536 {
            self.exceeded = true;
            return Err(std::io::ErrorKind::WriteZero.into());
        }
        self.bytes
            .try_reserve(bytes.len())
            .map_err(|_| std::io::Error::from(std::io::ErrorKind::OutOfMemory))?;
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
