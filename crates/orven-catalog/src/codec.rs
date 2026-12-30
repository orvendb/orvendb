use crate::CatalogError;

pub(crate) struct Encoder(Vec<u8>);
impl Encoder {
    pub(crate) fn new(magic: &[u8; 4]) -> Self {
        let mut bytes = magic.to_vec();
        bytes.extend_from_slice(&[1, 0]);
        Self(bytes)
    }
    pub(crate) fn raw(&mut self, bytes: &[u8]) -> Result<(), CatalogError> {
        if self.0.len().saturating_add(bytes.len()) > 2048 {
            return Err(CatalogError::Limit);
        }
        self.0.try_reserve_exact(bytes.len())?;
        self.0.extend_from_slice(bytes);
        Ok(())
    }
    pub(crate) fn text(&mut self, text: &str) -> Result<(), CatalogError> {
        if text.is_empty() || text.len() > 128 {
            return Err(CatalogError::Encoding);
        }
        self.raw(&(text.len() as u16).to_le_bytes())?;
        self.raw(text.as_bytes())
    }
    pub(crate) fn finish(self) -> Vec<u8> {
        self.0
    }
}
pub(crate) struct Decoder<'a>(&'a [u8]);
impl<'a> Decoder<'a> {
    pub(crate) fn new(bytes: &'a [u8], magic: &[u8; 4]) -> Result<Self, CatalogError> {
        if bytes.len() > 2048 {
            return Err(CatalogError::Encoding);
        }
        let mut decoder = Self(bytes);
        if decoder.raw(4)? != magic {
            return Err(CatalogError::Encoding);
        }
        if decoder.raw(2)? != [1, 0] {
            return Err(CatalogError::Version);
        }
        Ok(decoder)
    }
    pub(crate) fn raw(&mut self, count: usize) -> Result<&'a [u8], CatalogError> {
        let bytes = self.0.get(..count).ok_or(CatalogError::Encoding)?;
        self.0 = self.0.get(count..).ok_or(CatalogError::Encoding)?;
        Ok(bytes)
    }
    pub(crate) fn text(&mut self) -> Result<&'a str, CatalogError> {
        let length = u16::from_le_bytes(
            self.raw(2)?
                .try_into()
                .map_err(|_| CatalogError::Encoding)?,
        ) as usize;
        if length == 0 || length > 128 {
            return Err(CatalogError::Encoding);
        }
        std::str::from_utf8(self.raw(length)?).map_err(|_| CatalogError::Encoding)
    }
    pub(crate) fn finish(self) -> Result<(), CatalogError> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(CatalogError::Encoding)
        }
    }
}
