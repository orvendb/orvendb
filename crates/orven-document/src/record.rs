use crate::{DocumentBody, DocumentError, RecordIdentity, SchemaIdentity, ValueLimits};
use orven_core::{Revision, scope::DatabaseScope};

pub const RECORD_MAGIC: &[u8; 8] = b"ORVDOC01";
#[derive(Clone, PartialEq)]
pub struct StoredDocument {
    identity: RecordIdentity,
    revision: Revision,
    schema: Option<SchemaIdentity>,
    body: Option<DocumentBody>,
}
impl StoredDocument {
    pub fn new(
        identity: RecordIdentity,
        revision: Revision,
        schema: Option<SchemaIdentity>,
        body: DocumentBody,
    ) -> Self {
        Self {
            identity,
            revision,
            schema,
            body: Some(body),
        }
    }
    pub fn identity(&self) -> &RecordIdentity {
        &self.identity
    }
    pub fn revision(&self) -> Revision {
        self.revision
    }
    pub fn schema(&self) -> Option<SchemaIdentity> {
        self.schema
    }
    pub fn body(&self) -> Option<&DocumentBody> {
        self.body.as_ref()
    }
    pub fn into_body(self) -> Option<DocumentBody> {
        self.body
    }
    pub fn is_deleted(&self) -> bool {
        self.body.is_none()
    }
    pub fn tombstone(&self, revision: Revision) -> Result<Self, DocumentError> {
        if self.is_deleted() {
            return Err(DocumentError::Missing);
        }
        if self.revision == revision {
            return Err(DocumentError::Conflict);
        }
        Ok(Self {
            identity: self.identity.clone(),
            revision,
            schema: self.schema,
            body: None,
        })
    }
    pub fn encode(&self, limits: ValueLimits) -> Result<Vec<u8>, DocumentError> {
        limits.validate()?;
        if let Some(body) = &self.body {
            let size = body.footprint();
            if size
                .encoded_bytes
                .saturating_mul(3)
                .saturating_add(size.nodes.saturating_mul(128))
                .saturating_add(1024)
                > limits.maximum_working_bytes
            {
                return Err(DocumentError::Limit);
            }
        }
        let body = self
            .body
            .as_ref()
            .map(|body| body.encode(limits))
            .transpose()?
            .unwrap_or_default();
        let parts = [
            self.identity.store().as_str(),
            self.identity.database().namespace.as_str(),
            self.identity.database().database.as_str(),
            self.identity.collection().as_str(),
            self.identity.record().as_str(),
        ];
        let size = 8
            + parts.iter().map(|part| part.len() + 2).sum::<usize>()
            + 16
            + 1
            + self.schema.map_or(0, |_| 24)
            + 1
            + 4
            + body.len();
        let mut out = Vec::new();
        out.try_reserve_exact(size)?;
        out.extend_from_slice(RECORD_MAGIC);
        for part in parts {
            out.extend_from_slice(&(part.len() as u16).to_le_bytes());
            out.extend_from_slice(part.as_bytes());
        }
        out.extend_from_slice(&self.revision.to_bytes());
        match self.schema {
            None => out.push(0),
            Some(schema) => {
                out.push(1);
                out.extend_from_slice(&schema.version().get().to_le_bytes());
                out.extend_from_slice(&schema.revision().to_bytes());
            }
        }
        out.push(u8::from(self.is_deleted()));
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&body);
        Ok(out)
    }
    pub fn decode(bytes: &[u8], limits: ValueLimits) -> Result<Self, DocumentError> {
        limits.validate()?;
        if bytes.len() > limits.maximum_bytes.saturating_add(1024) {
            return Err(DocumentError::Limit);
        }
        let mut input = RecordInput(bytes);
        if input.raw(8)? != RECORD_MAGIC {
            return Err(DocumentError::Version);
        }
        let store = input.text()?.parse().map_err(|_| DocumentError::Encoding)?;
        let namespace = input.text()?.parse().map_err(|_| DocumentError::Encoding)?;
        let database = input.text()?.parse().map_err(|_| DocumentError::Encoding)?;
        let collection = input.text()?.parse().map_err(|_| DocumentError::Encoding)?;
        let record = input.text()?.parse().map_err(|_| DocumentError::Encoding)?;
        let revision = Revision::try_from(input.raw(16)?).map_err(|_| DocumentError::Encoding)?;
        let schema = match input.raw(1)? {
            [0] => None,
            [1] => {
                let version = u64::from_le_bytes(
                    input
                        .raw(8)?
                        .try_into()
                        .map_err(|_| DocumentError::Encoding)?,
                );
                let revision =
                    Revision::try_from(input.raw(16)?).map_err(|_| DocumentError::Encoding)?;
                Some(SchemaIdentity::new(version, revision).map_err(|_| DocumentError::Encoding)?)
            }
            _ => return Err(DocumentError::Encoding),
        };
        let deleted = match input.raw(1)? {
            [0] => false,
            [1] => true,
            _ => return Err(DocumentError::Encoding),
        };
        let length = u32::from_le_bytes(
            input
                .raw(4)?
                .try_into()
                .map_err(|_| DocumentError::Encoding)?,
        ) as usize;
        let bytes = input.raw(length)?;
        if !input.0.is_empty() || (deleted && length != 0) {
            return Err(DocumentError::Encoding);
        }
        let body = if deleted {
            None
        } else {
            Some(DocumentBody::decode(bytes, limits)?)
        };
        Ok(Self {
            identity: RecordIdentity::new(
                store,
                DatabaseScope {
                    namespace,
                    database,
                },
                collection,
                record,
            ),
            revision,
            schema,
            body,
        })
    }
}
struct RecordInput<'a>(&'a [u8]);
impl<'a> RecordInput<'a> {
    fn raw(&mut self, length: usize) -> Result<&'a [u8], DocumentError> {
        let part = self.0.get(..length).ok_or(DocumentError::Encoding)?;
        self.0 = self.0.get(length..).ok_or(DocumentError::Encoding)?;
        Ok(part)
    }
    fn text(&mut self) -> Result<&'a str, DocumentError> {
        let length = u16::from_le_bytes(
            self.raw(2)?
                .try_into()
                .map_err(|_| DocumentError::Encoding)?,
        ) as usize;
        if length == 0 || length > 128 {
            return Err(DocumentError::Encoding);
        }
        std::str::from_utf8(self.raw(length)?).map_err(|_| DocumentError::Encoding)
    }
}
impl std::fmt::Debug for StoredDocument {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoredDocument")
            .field("revision", &self.revision)
            .field("schema", &self.schema)
            .field("deleted", &self.is_deleted())
            .finish_non_exhaustive()
    }
}
