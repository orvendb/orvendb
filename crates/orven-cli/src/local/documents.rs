use super::{
    args::{DocumentCommand, WriteInput},
    catalog::{ScopePath, selected_collection, with_database},
    error::LocalError,
    runtime::WallClock,
};
use orven_core::{Revision, identifier::RecordId, value::DocumentValue as V};
use orven_document::{
    DocumentBody, FieldPath, JsonLimits, PatchOperation, PathSegment, RecordIdentity,
    SchemaIdentity, ValueLimits, parse_json_document, parse_plain_json_body, write_json_document,
};
use orven_storage::AppendAllocator;
use orven_tx::{
    DocumentExpectation, DocumentRevisionToken, DocumentSnapshot, TransactionAccess,
    TransactionLimits,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{self, Read},
};

const MAXIMUM_INPUT_BYTES: usize = 8_388_608;
fn limits() -> ValueLimits {
    ValueLimits {
        maximum_nodes: 8192,
        ..ValueLimits::default()
    }
}
fn read_input(input: &WriteInput) -> Result<DocumentBody, LocalError> {
    let bytes = if let Some(text) = &input.input.json {
        if text.len() > MAXIMUM_INPUT_BYTES {
            return Err(LocalError::input("JSON input exceeds 8 MiB"));
        }
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(text.len())?;
        bytes.extend_from_slice(text.as_bytes());
        bytes
    } else {
        let path = input
            .input
            .file
            .as_ref()
            .ok_or_else(|| LocalError::input("provide --json or --file"))?;
        let reader: Box<dyn Read> = if path.as_os_str() == "-" {
            Box::new(io::stdin().lock())
        } else {
            Box::new(File::open(path)?)
        };
        let mut bytes = Vec::new();
        let mut reader = reader.take(MAXIMUM_INPUT_BYTES as u64 + 1);
        let mut buffer = [0; 8192];
        loop {
            let read = match reader.read(&mut buffer) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                result => result?,
            };
            if read == 0 {
                break;
            }
            if bytes.len().saturating_add(read) > MAXIMUM_INPUT_BYTES {
                return Err(LocalError::input("JSON input exceeds 8 MiB"));
            }
            bytes.try_reserve(read)?;
            bytes.extend_from_slice(
                buffer
                    .get(..read)
                    .ok_or_else(|| LocalError::input("invalid input length"))?,
            );
        }
        bytes
    };
    let json = JsonLimits {
        maximum_file_bytes: MAXIMUM_INPUT_BYTES + 1024,
        maximum_record_bytes: MAXIMUM_INPUT_BYTES + 1024,
        ..JsonLimits::default()
    };
    if input.typed {
        let mut record = Vec::new();
        record.try_reserve_exact(bytes.len() + 9)?;
        record.extend_from_slice(b"{\"body\":");
        record.extend_from_slice(&bytes);
        record.push(b'}');
        Ok(parse_json_document(&record, limits(), json)?.body)
    } else {
        Ok(parse_plain_json_body(&bytes, limits(), json)?)
    }
}
fn plain(value: &V) -> Option<Value> {
    Some(match value {
        V::Null => Value::Null,
        V::Boolean(value) => Value::Bool(*value),
        V::Integer(value) => Value::Number((*value).into()),
        V::Unsigned(value) => Value::Number((*value).into()),
        V::Float(value) => Value::Number(serde_json::Number::from_f64(value.get())?),
        V::String(value) => Value::String(value.clone()),
        V::Array(values) => Value::Array(values.iter().map(plain).collect::<Option<_>>()?),
        V::Object(values) => Value::Object(
            values
                .iter()
                .map(|(key, value)| Some((key.clone(), plain(value)?)))
                .collect::<Option<_>>()?,
        ),
        _ => return None,
    })
}
pub fn schema_json(identity: Option<SchemaIdentity>) -> Value {
    identity.map_or(Value::Null, |identity| json!({"version":identity.version().get(),"revision":identity.revision().to_string()}))
}
pub fn run(
    allocator: &AppendAllocator<'_>,
    command: &DocumentCommand,
) -> Result<Value, LocalError> {
    let (path, id) = match command {
        DocumentCommand::Create { path, id, .. } => (path, id.as_deref()),
        DocumentCommand::Read { path, id, .. }
        | DocumentCommand::Replace { path, id, .. }
        | DocumentCommand::Patch { path, id, .. }
        | DocumentCommand::Delete { path, id, .. }
        | DocumentCommand::Revision { path, id } => (path, Some(id.as_str())),
    };
    let path = ScopePath::parse(path, 3)?;
    let id: Option<RecordId> = id
        .map(str::parse)
        .transpose()
        .map_err(orven_core::Error::from)?;
    let body = match command {
        DocumentCommand::Create { input, .. }
        | DocumentCommand::Replace { input, .. }
        | DocumentCommand::Patch { input, .. } => Some(read_input(input)?),
        _ => None,
    };
    let expected = match command {
        DocumentCommand::Replace { if_revision, .. }
        | DocumentCommand::Patch { if_revision, .. }
        | DocumentCommand::Delete { if_revision, .. } => if_revision.as_deref(),
        _ => None,
    };
    let expected: Option<Revision> = expected
        .map(str::parse)
        .transpose()
        .map_err(orven_core::Error::from)?;
    with_database(allocator, &path, |scope| {
        let branch = scope.branch(&path.branch)?;
        let collection = selected_collection(scope, &branch, &path)?;
        if let DocumentCommand::Read { typed, .. } = command {
            let id = id
                .as_ref()
                .ok_or_else(|| LocalError::input("record ID is required"))?;
            let pin = scope.registry.pin_reader(&branch, &scope.cancel)?;
            let coordinator = scope.coordinator()?;
            let snapshot = DocumentSnapshot::new(scope.reader, &pin)?;
            let time = snapshot.capture_lifecycle_time(
                &WallClock,
                coordinator.lifecycle_clock_tracker(),
                &scope.cancel,
            )?;
            let document = snapshot
                .effective_document(collection.id(), id, &time, &scope.cancel)?
                .ok_or_else(|| {
                    LocalError::missing("document does not exist on the selected branch")
                })?;
            let body = document
                .body()
                .ok_or_else(|| LocalError::missing("document is deleted"))?;
            let (encoding, body) = if let Some(value) =
                (!typed).then(|| plain(body.value())).flatten()
            {
                ("json", value)
            } else {
                let mut encoded = Vec::new();
                write_json_document(&mut encoded, Some(id), body, limits(), MAXIMUM_INPUT_BYTES)?;
                let mut decoder = serde_json::Deserializer::from_slice(&encoded);
                decoder.disable_recursion_limit();
                let mut record = Value::deserialize(&mut decoder)
                    .map_err(|_| LocalError::input("could not encode typed document output"))?;
                (
                    orven_document::TYPED_JSON_FORMAT,
                    record
                        .get_mut("body")
                        .ok_or_else(|| LocalError::input("missing typed document output"))?
                        .take(),
                )
            };
            return Ok(
                json!({"id":id.as_str(),"branch":path.branch,"revision":document.revision().to_string(),"schema":schema_json(document.schema()),"body_encoding":encoding,"body":body}),
            );
        }
        if let DocumentCommand::Revision { .. } = command {
            let id = id
                .as_ref()
                .ok_or_else(|| LocalError::input("record ID is required"))?;
            let pin = scope.registry.pin_reader(&branch, &scope.cancel)?;
            let diagnostic = DocumentSnapshot::new(scope.reader, &pin)?
                .document_revision_diagnostics(collection.id(), id, limits(), &scope.cancel)?
                .ok_or_else(|| LocalError::missing("document identity does not exist"))?;
            return Ok(
                json!({"id":id.as_str(),"branch":path.branch,"revision":diagnostic.revision.to_string(),
                "stored_schema":schema_json(diagnostic.stored_schema),"active_schema":schema_json(diagnostic.active_schema),
                "deleted":diagnostic.deleted,"encoded_body_bytes":diagnostic.encoded_body_bytes}),
            );
        }
        let coordinator = scope.coordinator()?;
        let tx = coordinator.begin(
            scope.reader,
            &branch,
            TransactionAccess::ReadWrite,
            TransactionLimits::default(),
            &WallClock,
            &scope.cancel,
        )?;
        let token = expected
            .map(|revision| {
                DocumentRevisionToken::new(
                    RecordIdentity::new(
                        allocator.store_id().clone(),
                        branch.database().clone(),
                        collection.id().clone(),
                        id.clone()
                            .ok_or_else(|| LocalError::input("record ID is required"))?,
                    ),
                    branch.clone(),
                    revision,
                )
                .map_err(LocalError::from)
            })
            .transpose()?;
        let expectation = token
            .as_ref()
            .map_or(DocumentExpectation::Any, DocumentExpectation::Exact);
        let (tx, pending) = match command {
            DocumentCommand::Create { .. } => tx.insert_document(
                collection.id(),
                id,
                body.ok_or_else(|| LocalError::input("document body is required"))?
                    .into_value(),
                limits(),
                &scope.cancel,
            )?,
            DocumentCommand::Replace { .. } => tx.replace_document_if(
                collection.id(),
                id.as_ref()
                    .ok_or_else(|| LocalError::input("record ID is required"))?,
                body.ok_or_else(|| LocalError::input("document body is required"))?
                    .into_value(),
                expectation,
                limits(),
                &scope.cancel,
            )?,
            DocumentCommand::Patch { .. } => {
                let V::Object(fields) = body
                    .ok_or_else(|| LocalError::input("patch object is required"))?
                    .into_value()
                else {
                    return Err(LocalError::input("patch must be an object"));
                };
                if fields.is_empty() {
                    return Err(LocalError::input("patch must supply at least one field"));
                }
                let mut operations = Vec::new();
                operations.try_reserve_exact(fields.len())?;
                for (field, value) in fields {
                    operations.push(PatchOperation::Set {
                        path: FieldPath::new(vec![PathSegment::Field(field)])?,
                        value,
                    });
                }
                tx.patch_document_if(
                    collection.id(),
                    id.as_ref()
                        .ok_or_else(|| LocalError::input("record ID is required"))?,
                    &operations,
                    expectation,
                    limits(),
                    &scope.cancel,
                )?
            }
            DocumentCommand::Delete { .. } => tx.delete_document_if(
                collection.id(),
                id.as_ref()
                    .ok_or_else(|| LocalError::input("record ID is required"))?,
                expectation,
                limits(),
                &scope.cancel,
            )?,
            _ => return Err(LocalError::input("unsupported document mutation")),
        };
        let receipt = scope.commit(&coordinator, tx)?;
        let committed = pending.committed(&receipt)?;
        Ok(
            json!({"id":committed.identity.record().as_str(),"branch":path.branch,"revision":committed.revision.to_string(),
            "schema":schema_json(committed.schema),"commit_sequence":committed.commit_sequence.get(),"committed":true,
            "deleted":matches!(command, DocumentCommand::Delete { .. })}),
        )
    })
}
