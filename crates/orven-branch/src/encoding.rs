use super::BranchError;

pub(crate) struct Encoder {
    bytes: Vec<u8>,
}
impl Encoder {
    pub(crate) fn new(magic: &[u8; 4]) -> Result<Self, BranchError> {
        let mut encoder = Self { bytes: Vec::new() };
        encoder.raw(magic)?;
        encoder.raw(&1u16.to_le_bytes())?;
        Ok(encoder)
    }
    pub(crate) fn raw(&mut self, bytes: &[u8]) -> Result<(), BranchError> {
        self.bytes.try_reserve(bytes.len())?;
        self.bytes.extend_from_slice(bytes);
        Ok(())
    }
    pub(crate) fn text(&mut self, text: &str) -> Result<(), BranchError> {
        let length = u16::try_from(text.len()).map_err(|_| BranchError::InvalidEncoding)?;
        self.raw(&length.to_le_bytes())?;
        self.raw(text.as_bytes())
    }
    pub(crate) fn finish(self) -> Vec<u8> {
        self.bytes
    }
}
pub(crate) struct Decoder<'a> {
    bytes: &'a [u8],
    position: usize,
}
impl<'a> Decoder<'a> {
    pub(crate) fn new(bytes: &'a [u8], magic: &[u8; 4]) -> Result<Self, BranchError> {
        let mut decoder = Self { bytes, position: 0 };
        if decoder.raw(4)? != magic {
            return Err(BranchError::InvalidEncoding);
        }
        if decoder.raw(2)? != 1u16.to_le_bytes() {
            return Err(BranchError::UnsupportedVersion);
        }
        Ok(decoder)
    }
    pub(crate) fn raw(&mut self, length: usize) -> Result<&'a [u8], BranchError> {
        let end = self
            .position
            .checked_add(length)
            .ok_or(BranchError::InvalidEncoding)?;
        let bytes = self
            .bytes
            .get(self.position..end)
            .ok_or(BranchError::InvalidEncoding)?;
        self.position = end;
        Ok(bytes)
    }
    pub(crate) fn text(&mut self, maximum: usize) -> Result<&'a str, BranchError> {
        let length = u16::from_le_bytes(
            self.raw(2)?
                .try_into()
                .map_err(|_| BranchError::InvalidEncoding)?,
        ) as usize;
        if length == 0 || length > maximum {
            return Err(BranchError::InvalidEncoding);
        }
        std::str::from_utf8(self.raw(length)?).map_err(|_| BranchError::InvalidEncoding)
    }
    pub(crate) fn finish(self) -> Result<(), BranchError> {
        if self.position == self.bytes.len() {
            Ok(())
        } else {
            Err(BranchError::InvalidEncoding)
        }
    }
}
