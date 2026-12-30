use crate::{Error, ErrorKind};
use std::{fmt, str::FromStr};

#[derive(Clone, Copy, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Uuid([u8; 16]);
impl Uuid {
    pub const fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }
    pub const fn to_bytes(self) -> [u8; 16] {
        self.0
    }
}
impl FromStr for Uuid {
    type Err = Error;
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text.len() != 36 {
            return Err(Error::new(ErrorKind::InvalidInput));
        }
        let mut bytes = [0; 16];
        let mut position = 0;
        let mut high = None;
        for (index, byte) in text.bytes().enumerate() {
            if matches!(index, 8 | 13 | 18 | 23) {
                if byte != b'-' {
                    return Err(Error::new(ErrorKind::InvalidInput));
                }
                continue;
            }
            let digit = match byte {
                b'0'..=b'9' => byte - b'0',
                b'a'..=b'f' => byte - b'a' + 10,
                b'A'..=b'F' => byte - b'A' + 10,
                _ => return Err(Error::new(ErrorKind::InvalidInput)),
            };
            if let Some(previous) = high.take() {
                *bytes
                    .get_mut(position)
                    .ok_or_else(|| Error::new(ErrorKind::InvalidInput))? = previous * 16 + digit;
                position += 1
            } else {
                high = Some(digit)
            }
        }
        if position != 16 || high.is_some() {
            return Err(Error::new(ErrorKind::InvalidInput));
        }
        Ok(Self(bytes))
    }
}
impl fmt::Display for Uuid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, byte) in self.0.iter().enumerate() {
            if matches!(index, 4 | 6 | 8 | 10) {
                f.write_str("-")?;
            }
            write!(f, "{byte:02x}")?;
        }
        Ok(())
    }
}
impl fmt::Debug for Uuid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Uuid([redacted])")
    }
}
