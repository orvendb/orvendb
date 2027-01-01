struct LocalStateAuthority {
    store: orven_core::identifier::StoreId,
    database: orven_core::scope::DatabaseScope,
}
impl orven_query::native_tx::StateAuthorizer for LocalStateAuthority {
    fn actor(&self) -> Option<&str> {
        Some("local-owner")
    }
    fn authorize(&self, r: &orven_query::native_tx::StateRequirement) -> bool {
        r.branch.store_id() == &self.store && r.branch.database() == &self.database
    }
}
use super::{
    LocalError,
    args::QueryArgs,
    runtime::{WallClock, with_scope, with_store_reporting},
};
use orven_catalog::{CatalogView, directory_scope};
use orven_core::{cancellation::CancellationToken, value::DocumentValue as V};
use orven_document::{DocumentBody, JsonLimits, ValueLimits, write_json_document};
use orven_query::{
    BindingValue, DirectoryCatalog, ExecutionContext, NamedBinding, ScriptRuntime,
    StagedCatalogChange as C, StatementResult,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, Read},
    path::Path,
};
pub fn read_utf8(path: &Path, limit: usize) -> Result<String, LocalError> {
    let reader: Box<dyn Read> = if path.as_os_str() == "-" {
        Box::new(io::stdin().lock())
    } else {
        Box::new(File::open(path)?)
    };
    let mut bytes = Vec::new();
    let mut limited = reader.take(limit as u64 + 1);
    limited.read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(LocalError::input("OrvenQL input exceeds its byte limit"));
    }
    String::from_utf8(bytes).map_err(|_| LocalError::input("OrvenQL input must be UTF-8"))
}
pub fn parameters(path: Option<&Path>) -> Result<BTreeMap<String, V>, LocalError> {
    let Some(path) = path else {
        return Ok(BTreeMap::new());
    };
    let source = read_utf8(path, 1_048_576)?;
    let body = orven_document::parse_plain_json_body(
        source.as_bytes(),
        ValueLimits::default(),
        JsonLimits::default(),
    )?;
    let V::Object(values) = body.into_value() else {
        return Err(LocalError::input("parameters must be a JSON object"));
    };
    Ok(values)
}
pub fn failure(
    error: &orven_query::ExecutionError,
    source: &str,
    cancel: &CancellationToken,
) -> Value {
    json!(error.envelope(source, cancel))
}
fn row_json(row: orven_query::QueryRow) -> Result<Value, LocalError> {
    let body = DocumentBody::new(row.body, ValueLimits::default())?;
    let mut bytes = Vec::new();
    write_json_document(
        &mut bytes,
        Some(row.identity.record()),
        &body,
        ValueLimits::default(),
        8_388_608,
    )?;
    Ok(
        json!({"identity":{"store":row.identity.store().as_str(),"namespace":row.identity.database().namespace.as_str(),"database":row.identity.database().database.as_str(),"collection":row.identity.collection().as_str(),"record":row.identity.record().as_str()},"revision":row.revision.to_string(),"schema_version":row.schema.map(|s|s.version().get()),"document":({let mut decoder=serde_json::Deserializer::from_slice(&bytes);decoder.disable_recursion_limit();let value=Value::deserialize(&mut decoder).map_err(|_|LocalError::input("result encoding failed"))?;decoder.end().map_err(|_|LocalError::input("result encoding failed"))?;value})}),
    )
}
fn aggregate_json(value: orven_core::value::DocumentValue) -> Result<Value, LocalError> {
    let body = DocumentBody::new(
        V::Object(BTreeMap::from([("value".into(), value)])),
        ValueLimits::default(),
    )?;
    let mut bytes = Vec::new();
    write_json_document(&mut bytes, None, &body, ValueLimits::default(), 8_388_608)?;
    let mut decoder = serde_json::Deserializer::from_slice(&bytes);
    decoder.disable_recursion_limit();
    let mut value = Value::deserialize(&mut decoder)
        .map_err(|_| LocalError::input("aggregate output encoding failed"))?;
    value
        .as_object_mut()
        .and_then(|v| v.get_mut("body"))
        .and_then(Value::as_object_mut)
        .and_then(|v| v.get_mut("value"))
        .and_then(Value::as_object_mut)
        .and_then(|v| v.remove("value"))
        .ok_or_else(|| LocalError::input("aggregate output encoding failed"))
}
pub fn result_json(result: StatementResult) -> Result<Value, LocalError> {
    let state = match &result.document {
        Some(orven_query::StagedDocumentChange::StateTransition {
            state, replayed, ..
        }) => Some(
            json!({"name":state.state.as_str(),"revision":orven_core::Revision::from_bytes(state.revision).to_string(),"document_revision":orven_core::Revision::from_bytes(state.document).to_string(),"rule_version":state.binding.policy.version(),"replayed":replayed}),
        ),
        _ => None,
    };
    let row = result.row.map(row_json).transpose()?;
    let rows = result
        .rows
        .into_iter()
        .map(row_json)
        .collect::<Result<Vec<_>, _>>()?;
    let aggregate = result.aggregate.map(aggregate_json).transpose()?;
    let catalog = match result.catalog {
        Some(C::CollectionCreated(c) | C::CollectionRetired(c)) => {
            Some(super::catalog::collection_json(&c))
        }
        Some(C::SchemaDefined(s) | C::SchemaAltered(s)) => Some(
            json!({"version":s.identity().version().get(),"revision":s.identity().revision().to_string()}),
        ),
        Some(C::IndexCreated(i) | C::IndexRebuilt(i)) => {
            Some(json!({"name":i.name(),"generation":i.generation()?.to_string()}))
        }
        Some(C::IndexDropped { name, generation }) => {
            Some(json!({"name":name,"generation":generation.to_string()}))
        }
        None => None,
    };
    Ok(
        json!({"statement":result.statement,"state":state,"operation":result.operation.spelling(),"status":result.status,"row":row,"rows":rows,"aggregate":aggregate,"has_more":result.next_cursor.is_some(),"explain":result.explanation,"statistics":result.statistics,"documents":result.documents,"affected":result.affected,"transaction":result.transaction,"branch":result.branch.map(|b|b.id().as_str().to_owned()),"catalog":catalog,"receipt":result.receipt}),
    )
}
pub fn run(path: &Path, args: &QueryArgs) -> Result<Value, LocalError> {
    match run_inner(path, args) {
        Ok(value) => bounded_response(value),
        Err(error) => Ok(
            json!({"success":false,"results":[],"error":{"code":"orvenql.local","kind":error.kind().code(),"message":"Local query input, context or storage could not be opened.","automatic_retry":false,"durability":"unreported; reconcile any prior execution outcomes before retrying"}}),
        ),
    }
}
fn run_inner(path: &Path, args: &QueryArgs) -> Result<Value, LocalError> {
    if args.file.as_os_str() == "-"
        && args
            .params_file
            .as_deref()
            .is_some_and(|p| p.as_os_str() == "-")
    {
        return Err(LocalError::input(
            "script and parameters cannot both read stdin",
        ));
    }
    let source = read_utf8(&args.file, 1_048_576)?;
    let values = parameters(args.params_file.as_deref())?;
    let cancel = CancellationToken::default();
    let script = match orven_query::parse_script(&source, &cancel) {
        Ok(s) => s,
        Err(e) => {
            return Ok(
                json!({"success":false,"error":failure(&e.into(),&source,&cancel),"results":[]}),
            );
        }
    };
    let bindings: Vec<_> = values
        .iter()
        .map(|(name, value)| NamedBinding {
            name,
            value: BindingValue::Value(value),
        })
        .collect();
    let bound = match script.bind(&bindings, &cancel) {
        Ok(b) => b,
        Err(e) => {
            return Ok(
                json!({"success":false,"error":failure(&e.into(),&source,&cancel),"results":[]}),
            );
        }
    };
    if let Err(error) = bound.validate_execution(&cancel) {
        return Ok(json!({"success":false,"error":failure(&error,&source,&cancel),"results":[]}));
    }
    with_store_reporting(path, false, |allocator| {
        let context = ExecutionContext::new(
            allocator.store_id().clone(),
            args.namespace.as_deref(),
            args.database.as_deref(),
        )?;
        let names = context.resolve(&script, &cancel)?;
        let first = names
            .get(1)
            .ok_or_else(|| LocalError::input("script has no statements"))?;
        with_scope(allocator, &directory_scope()?, |directory_scope| {
            let directory =
                DirectoryCatalog::new(directory_scope.reader, &directory_scope.registry, &cancel)?;
            let main = directory_scope.branch("main")?;
            let pin = directory_scope.registry.pin_reader(&main, &cancel)?;
            let database = CatalogView::new(directory_scope.reader, pin.root())
                .database(first.namespace(), first.database(), &cancel)?
                .ok_or_else(|| LocalError::missing("query database does not exist"))?;
            with_scope(allocator, database.scope(), |scope| {
                if args.check {
                    return Ok(
                        match bound.check_script(
                            &names,
                            &directory,
                            (scope.reader, &scope.registry),
                            &cancel,
                        ) {
                            Ok(count) => {
                                json!({"success":true,"checked":true,"executed":false,"statements":count,"runtime_checks_remaining":true})
                            }
                            Err(e) => {
                                json!({"success":false,"checked":true,"executed":false,"error":failure(&e,&source,&cancel)})
                            }
                        },
                    );
                }
                let coordinator = scope.coordinator()?;
                let mut runtime = ScriptRuntime {
                    state_authority: Some(std::sync::Arc::new(LocalStateAuthority {
                        store: allocator.store_id().clone(),
                        database: database.scope().clone(),
                    })),
                    reader: scope.reader,
                    registry: &scope.registry,
                    coordinator: &coordinator,
                    journal: scope.journal,
                    allocator,
                    clock: std::sync::Arc::new(WallClock),
                };
                let outcome = match bound.execute_script_authorized(
                    &names,
                    &directory,
                    &mut runtime,
                    &mut |requirement| {
                        requirement.resource.store == *allocator.store_id()
                            && requirement.resource.database == *database.scope()
                            && matches!(
                                requirement.action,
                                orven_query::AuthorizationAction::Operation(
                                    orven_query::Operation::DocumentRead
                                        | orven_query::Operation::DocumentExplain
                                )
                            )
                    },
                    &cancel,
                ) {
                    Ok(out) => out,
                    Err(e) => {
                        return Ok(
                            json!({"success":false,"error":failure(&e,&source,&cancel),"results":[]}),
                        );
                    }
                };
                let results = outcome
                    .results
                    .into_iter()
                    .map(result_json)
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(
                    json!({"success":outcome.failure.is_none(),"error":outcome.failure.map(|f|json!(bound.failure_envelope(&f,&source,&cancel))),"results":results}),
                )
            })
        })
    })
}

struct ResponseCounter {
    bytes: usize,
}
impl io::Write for ResponseCounter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let next = self
            .bytes
            .checked_add(bytes.len())
            .filter(|n| *n <= 16_777_216)
            .ok_or_else(|| io::Error::other("query response limit"))?;
        self.bytes = next;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
fn bounded_response(mut value: Value) -> Result<Value, LocalError> {
    if serde_json::to_writer_pretty(&mut ResponseCounter { bytes: 0 }, &value).is_ok() {
        return Ok(value);
    }
    if let Some(results) = value.get_mut("results").and_then(Value::as_array_mut) {
        for result in results {
            if let Some(fields) = result.as_object_mut() {
                for name in ["row", "rows", "aggregate", "explain", "documents"] {
                    fields.remove(name);
                }
                fields.insert("output_omitted".into(), Value::Bool(true));
            }
        }
    }
    if let Some(fields) = value.as_object_mut() {
        fields.insert("success".into(), Value::Bool(false));
        fields.insert("output_error".into(),json!({"code":"orvenql.response_limit","maximum_bytes":16_777_216,"message":"Query output exceeded its response limit. Statement outcomes and commit receipts are retained; document payloads are omitted.","automatic_retry":false}));
    }
    serde_json::to_writer_pretty(&mut ResponseCounter { bytes: 0 }, &value)
        .map_err(|_| LocalError::input("query outcome metadata exceeds response limit"))?;
    Ok(value)
}
