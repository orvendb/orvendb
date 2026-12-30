use super::{
    args::IndexCommand,
    catalog::{ScopePath, selected_collection, with_database},
    error::LocalError,
    runtime::WallClock,
};
use orven_core::{Revision, value::DocumentValue};
use orven_document::{JsonLimits, ValueLimits, parse_plain_json_body};
use orven_index::{Direction, IndexBounds, IndexDefinition, IndexField, IndexType};
use orven_storage::AppendAllocator;
use orven_tx::{DocumentSnapshot, IndexCreate, TransactionAccess, TransactionLimits};
use serde_json::{Value, json};
use std::ops::Bound;

fn definition_json(definition: &IndexDefinition) -> Result<Value, LocalError> {
    Ok(
        json!({"name":definition.name(),"collection_id":definition.collection()?.as_str(),"generation":definition.generation()?.to_string(),"fields":definition.fields(),"unique":definition.unique(),"sparse":definition.sparse(),"status":"ready","null_order":"missing_before_null_before_typed_value_for_ascending","sparse_semantics":"omit_if_any_indexed_field_is_absent; explicit_null_is_indexed"}),
    )
}
fn field(text: &str) -> Result<IndexField, LocalError> {
    let parts: Vec<_> = text.split(':').collect();
    let [path, kind, order] = parts.as_slice() else {
        return Err(LocalError::input(
            "fields use path:type:asc or path:type:desc",
        ));
    };
    let kind = serde_json::from_value::<IndexType>(json!(kind))
        .map_err(|_| LocalError::input("unsupported scalar index field type"))?;
    let direction = match *order {
        "asc" => Direction::Ascending,
        "desc" => Direction::Descending,
        _ => {
            return Err(LocalError::input(
                "index field direction must be asc or desc",
            ));
        }
    };
    Ok(IndexField {
        path: path.split('.').map(str::to_owned).collect(),
        kind,
        direction,
    })
}
fn generation(
    expected: &Option<String>,
    definition: &IndexDefinition,
) -> Result<Revision, LocalError> {
    let value = expected
        .as_deref()
        .map(str::parse)
        .transpose()
        .map_err(orven_core::Error::from)?
        .unwrap_or(definition.generation()?);
    if value != definition.generation()? {
        return Err(orven_index::IndexError::StaleGeneration.into());
    }
    Ok(value)
}
fn parse_value(text: &str) -> Result<DocumentValue, LocalError> {
    if text.len() > 8192 {
        return Err(LocalError::input("index query input exceeds 8192 bytes"));
    }
    let value = parse_plain_json_body(
        format!("{{\"value\":{text}}}").as_bytes(),
        ValueLimits::default(),
        JsonLimits::default(),
    )?
    .into_value();
    let DocumentValue::Object(mut fields) = value else {
        return Err(LocalError::input("invalid query value"));
    };
    fields
        .remove("value")
        .ok_or_else(|| LocalError::input("query value is required"))
}
fn parse_values(text: Option<&str>) -> Result<Vec<DocumentValue>, LocalError> {
    match text {
        None => Ok(Vec::new()),
        Some(text) => match parse_value(text)? {
            DocumentValue::Array(values) => Ok(values),
            _ => Err(LocalError::input(
                "index equality and prefix values must be a JSON array",
            )),
        },
    }
}
pub fn run(allocator: &AppendAllocator<'_>, command: &IndexCommand) -> Result<Value, LocalError> {
    let path = match command {
        IndexCommand::Create { path, .. }
        | IndexCommand::List { path }
        | IndexCommand::Drop { path, .. }
        | IndexCommand::Rebuild { path, .. }
        | IndexCommand::Scan { path, .. }
        | IndexCommand::Verify { path, .. }
        | IndexCommand::Stats { path, .. } => path,
    };
    let path = ScopePath::parse(path, 3)?;
    with_database(allocator, &path, |scope| {
        let branch = scope.branch(&path.branch)?;
        let collection = selected_collection(scope, &branch, &path)?;
        if matches!(
            command,
            IndexCommand::Create { .. } | IndexCommand::Drop { .. } | IndexCommand::Rebuild { .. }
        ) {
            let coordinator = scope.coordinator()?;
            let mut transaction = coordinator.begin(
                scope.reader,
                &branch,
                TransactionAccess::ReadWrite,
                TransactionLimits::default(),
                &WallClock,
                &scope.cancel,
            )?;
            let mut progress = None;
            let definition = match command {
                IndexCommand::Create {
                    name,
                    fields,
                    unique,
                    sparse,
                    ..
                } => {
                    let request = IndexCreate {
                        name,
                        fields: fields
                            .iter()
                            .map(|text| field(text))
                            .collect::<Result<_, _>>()?,
                        unique: *unique,
                        sparse: *sparse,
                    };
                    let (next, definition) = transaction.create_index(
                        collection.id(),
                        request,
                        &scope.cancel,
                        |state| progress = Some(state),
                    )?;
                    transaction = next;
                    definition
                }
                IndexCommand::Rebuild {
                    name,
                    if_generation,
                    ..
                } => {
                    let definition = transaction
                        .index(collection.id(), name, &scope.cancel)?
                        .ok_or(orven_index::IndexError::Missing)?;
                    let expected = generation(if_generation, &definition)?;
                    let (next, rebuilt) = transaction.rebuild_index(
                        collection.id(),
                        name,
                        expected,
                        &scope.cancel,
                        |state| progress = Some(state),
                    )?;
                    transaction = next;
                    rebuilt
                }
                IndexCommand::Drop {
                    name,
                    if_generation,
                    ..
                } => {
                    let definition = transaction
                        .index(collection.id(), name, &scope.cancel)?
                        .ok_or(orven_index::IndexError::Missing)?;
                    transaction = transaction.drop_index(
                        collection.id(),
                        name,
                        generation(if_generation, &definition)?,
                        &scope.cancel,
                    )?;
                    definition
                }
                _ => return Err(LocalError::input("invalid index mutation")),
            };
            let receipt = scope.commit(&coordinator, transaction)?;
            return Ok(
                json!({"index":definition_json(&definition)?,"dropped":matches!(command, IndexCommand::Drop { .. }),"commit_sequence":receipt.commit_sequence().get(),"build":progress.map(|state| json!({"examined_records":state.examined,"indexed_records":state.indexed,"generation":state.generation.to_string(),"complete":state.complete}))}),
            );
        }
        let pin = scope.registry.pin_reader(&branch, &scope.cancel)?;
        let snapshot = DocumentSnapshot::new(scope.reader, &pin)?;
        match command {
            IndexCommand::List { .. } => {
                let definitions = snapshot
                    .indexes()
                    .definitions(collection.id(), &scope.cancel)?;
                Ok(
                    json!({"indexes":definitions.iter().map(definition_json).collect::<Result<Vec<_>, _>>()?,"primary":{"kind":"record_id","order":"ascending_utf8_bytes","visibility":"live_versions_only; tombstones_retained_in_primary_tree"}}),
                )
            }
            IndexCommand::Verify {
                name,
                maximum_records,
                ..
            } => {
                let definitions = if let Some(name) = name {
                    vec![
                        snapshot
                            .indexes()
                            .definition(collection.id(), name, &scope.cancel)?
                            .ok_or(orven_index::IndexError::Missing)?,
                    ]
                } else {
                    snapshot
                        .indexes()
                        .definitions(collection.id(), &scope.cancel)?
                };
                let mut results = Vec::new();
                for definition in definitions {
                    let report =
                        snapshot.verify_index(&definition, *maximum_records, &scope.cancel)?;
                    results.push(json!({"name":definition.name(),"generation":definition.generation()?.to_string(),"examined_documents":report.examined_documents,"visible_documents":report.visible_documents,"expected_entries":report.expected_entries,"examined_entries":report.examined_entries,"clean":true}));
                }
                Ok(
                    json!({"clean":true,"scope":"pinned_collection_and_index_roots","indexes":results}),
                )
            }
            IndexCommand::Scan {
                name,
                equals_json,
                prefix_json,
                lower_json,
                upper_json,
                exclude_lower,
                exclude_upper,
                limit,
                if_generation,
                ..
            } => {
                let definition = snapshot
                    .indexes()
                    .definition(collection.id(), name, &scope.cancel)?
                    .ok_or(orven_index::IndexError::Missing)?;
                generation(if_generation, &definition)?;
                let values = parse_values(equals_json.as_deref().or(prefix_json.as_deref()))?;
                let references: Vec<_> = values.iter().map(Some).collect();
                let lower = lower_json.as_deref().map(parse_value).transpose()?;
                let upper = upper_json.as_deref().map(parse_value).transpose()?;
                let bounds = if equals_json.is_some() {
                    IndexBounds::equality(&definition, &references)?
                } else if lower.is_some() || upper.is_some() {
                    let lower = lower.as_ref().map_or(Bound::Unbounded, |v| {
                        if *exclude_lower {
                            Bound::Excluded(Some(v))
                        } else {
                            Bound::Included(Some(v))
                        }
                    });
                    let upper = upper.as_ref().map_or(Bound::Unbounded, |v| {
                        if *exclude_upper {
                            Bound::Excluded(Some(v))
                        } else {
                            Bound::Included(Some(v))
                        }
                    });
                    IndexBounds::range(&definition, &references, lower, upper)?
                } else {
                    IndexBounds::prefix(&definition, &references)?
                };
                let page =
                    snapshot
                        .indexes()
                        .scan(&definition, &bounds, *limit, None, &scope.cancel)?;
                Ok(
                    json!({"name":definition.name(),"generation":definition.generation()?.to_string(),"records":page.entries.iter().map(|entry| entry.record.as_str()).collect::<Vec<_>>(),"has_more":page.next.is_some(),"snapshot_branch":path.branch}),
                )
            }
            IndexCommand::Stats {
                name,
                maximum_entries,
                reference_branch,
                ..
            } => {
                let definition = snapshot
                    .indexes()
                    .definition(collection.id(), name, &scope.cancel)?
                    .ok_or(orven_index::IndexError::Missing)?;
                let reference_pin = reference_branch
                    .as_deref()
                    .map(|name| -> Result<_, LocalError> {
                        Ok(scope
                            .registry
                            .pin_reader(&scope.branch(name)?, &scope.cancel)?)
                    })
                    .transpose()?;
                let reference = reference_pin
                    .as_ref()
                    .map(|pin| DocumentSnapshot::new(scope.reader, pin))
                    .transpose()?;
                let storage =
                    snapshot.index_storage(&definition, reference.as_ref(), &scope.cancel)?;
                let cardinality =
                    snapshot.index_cardinality(&definition, *maximum_entries, &scope.cancel)?;
                Ok(
                    json!({"name":name,"generation":definition.generation()?.to_string(),"physical_bytes":storage.physical_bytes,"shared_bytes":reference_branch.as_ref().map(|_|storage.shared_bytes),"selected_only_bytes":reference_branch.as_ref().map(|_|storage.selected_only_bytes),"reference_only_bytes":reference_branch.as_ref().map(|_|storage.reference_only_bytes),"sharing_scope":"relative_to_reference_snapshot_only; not_global_exclusivity","examined_entries":cardinality.examined_entries,"distinct_values":cardinality.distinct_values,"cardinality_complete":cardinality.complete,"cardinality_estimate":Value::Null}),
                )
            }
            _ => Err(LocalError::input("invalid index operation")),
        }
    })
}
