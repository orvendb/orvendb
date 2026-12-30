use crate::PageError;

pub struct PagePayloadEncoder<'a> {
    output: &'a mut [u8],
    position: usize,
}

impl<'a> PagePayloadEncoder<'a> {
    pub fn new(output: &'a mut [u8]) -> Self {
        Self {
            output,
            position: 0,
        }
    }

    pub fn position(&self) -> usize {
        self.position
    }

    pub fn write_bytes(&mut self, bytes: &[u8]) -> Result<(), PageError> {
        let end = self
            .position
            .checked_add(bytes.len())
            .ok_or(PageError::PayloadBounds)?;
        self.output
            .get_mut(self.position..end)
            .ok_or(PageError::PayloadBounds)?
            .copy_from_slice(bytes);
        self.position = end;
        Ok(())
    }

    pub fn write_u16(&mut self, value: u16) -> Result<(), PageError> {
        self.write_bytes(&value.to_le_bytes())
    }
    pub fn write_u32(&mut self, value: u32) -> Result<(), PageError> {
        self.write_bytes(&value.to_le_bytes())
    }
    pub fn write_u64(&mut self, value: u64) -> Result<(), PageError> {
        self.write_bytes(&value.to_le_bytes())
    }
    pub fn write_i64(&mut self, value: i64) -> Result<(), PageError> {
        self.write_bytes(&value.to_le_bytes())
    }
}

pub struct PagePayloadDecoder<'a> {
    input: &'a [u8],
    position: usize,
}

impl<'a> PagePayloadDecoder<'a> {
    pub fn new(input: &'a [u8]) -> Self {
        Self { input, position: 0 }
    }

    pub fn position(&self) -> usize {
        self.position
    }

    pub fn read_bytes(&mut self, length: usize) -> Result<&'a [u8], PageError> {
        let end = self
            .position
            .checked_add(length)
            .ok_or(PageError::PayloadBounds)?;
        let bytes = self
            .input
            .get(self.position..end)
            .ok_or(PageError::PayloadBounds)?;
        self.position = end;
        Ok(bytes)
    }

    pub fn read_u16(&mut self) -> Result<u16, PageError> {
        Ok(u16::from_le_bytes(self.read_array()?))
    }
    pub fn read_u32(&mut self) -> Result<u32, PageError> {
        Ok(u32::from_le_bytes(self.read_array()?))
    }
    pub fn read_u64(&mut self) -> Result<u64, PageError> {
        Ok(u64::from_le_bytes(self.read_array()?))
    }
    pub fn read_i64(&mut self) -> Result<i64, PageError> {
        Ok(i64::from_le_bytes(self.read_array()?))
    }

    fn read_array<const N: usize>(&mut self) -> Result<[u8; N], PageError> {
        self.read_bytes(N)?
            .try_into()
            .map_err(|_| PageError::PayloadBounds)
    }
}
