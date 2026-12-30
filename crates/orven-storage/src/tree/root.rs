use orven_core::page::PageId;

use super::{MAX_TREE_HEIGHT, TreeError};
use crate::{PagePayloadDecoder, PagePayloadEncoder, decode_page_id, encode_page_id};

pub const LOCAL_ROOT_BYTES: usize = 24;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RootLocation {
    Empty,
    Node { page: PageId, height: u8 },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LocalTreeRoot {
    location: RootLocation,
}

impl LocalTreeRoot {
    pub const fn empty() -> Self {
        Self {
            location: RootLocation::Empty,
        }
    }

    pub fn node(page: PageId, height: u8) -> Result<Self, TreeError> {
        encode_page_id(page)?;
        if !(1..=MAX_TREE_HEIGHT).contains(&height) {
            return Err(TreeError::InvalidHeight);
        }
        Ok(Self {
            location: RootLocation::Node { page, height },
        })
    }

    pub fn page_id(self) -> Option<PageId> {
        match self.location {
            RootLocation::Empty => None,
            RootLocation::Node { page, .. } => Some(page),
        }
    }
    pub fn height(self) -> u8 {
        match self.location {
            RootLocation::Empty => 0,
            RootLocation::Node { height, .. } => height,
        }
    }
    pub fn is_empty(self) -> bool {
        matches!(self.location, RootLocation::Empty)
    }

    pub fn encode(self) -> Result<[u8; LOCAL_ROOT_BYTES], TreeError> {
        let mut bytes = [0; LOCAL_ROOT_BYTES];
        let mut encoder = PagePayloadEncoder::new(&mut bytes);
        encoder.write_bytes(b"ORVR")?;
        encoder.write_u16(1)?;
        match self.location {
            RootLocation::Empty => encoder.write_bytes(&[0; 18])?,
            RootLocation::Node { page, height } => {
                encoder.write_bytes(&[1, height])?;
                encoder.write_bytes(&encode_page_id(page)?)?;
            }
        }
        Ok(bytes)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, TreeError> {
        if bytes.len() != LOCAL_ROOT_BYTES {
            return Err(TreeError::MalformedRoot);
        }
        let mut decoder = PagePayloadDecoder::new(bytes);
        if decoder.read_bytes(4)? != b"ORVR" {
            return Err(TreeError::MalformedRoot);
        }
        if decoder.read_u16()? != 1 {
            return Err(TreeError::UnsupportedVersion);
        }
        let kind = *decoder
            .read_bytes(1)?
            .first()
            .ok_or(TreeError::MalformedRoot)?;
        let height = *decoder
            .read_bytes(1)?
            .first()
            .ok_or(TreeError::MalformedRoot)?;
        let page = decoder.read_bytes(16)?;
        match kind {
            0 if height == 0 && page.iter().all(|byte| *byte == 0) => Ok(Self::empty()),
            1 if (1..=MAX_TREE_HEIGHT).contains(&height) => {
                Self::node(decode_page_id(page)?, height)
            }
            _ => Err(TreeError::MalformedRoot),
        }
    }
}
