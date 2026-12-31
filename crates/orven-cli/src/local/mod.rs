mod args;
mod catalog;
mod documents;
mod error;
mod indexes;
mod migrate;
mod query;
mod runtime;
pub use args::LocalArgs;
use args::{LocalCommand, NamespaceCommand};
pub use error::LocalError;
use orven_catalog::directory_scope;
use runtime::{
    MAXIMUM_SEGMENTS, PAGES_PER_SEGMENT, checkpoints, initialize_scope, with_scope, with_store,
};
use serde_json::{Value, json};

pub fn run(arguments: LocalArgs) -> Result<Value, LocalError> {
    if let LocalCommand::Migrate { ref command } = arguments.command {
        return migrate::run(&arguments.data_dir, command);
    }
    if let LocalCommand::Query(ref query) = arguments.command {
        return query::run(&arguments.data_dir, query);
    }
    if let LocalCommand::Init = arguments.command {
        return with_store(&arguments.data_dir, true, |allocator| {
            initialize_scope(allocator, &directory_scope()?)?;
            catalog::namespace(allocator, &NamespaceCommand::Create { name: "dev".into() })?;
            Ok(
                json!({"initialized":true,"data_dir":arguments.data_dir,"storage_dir":arguments.data_dir.join("engine"),"store_id":allocator.store_id().as_str(),"default_namespace":"dev","page_size_bytes":4096,"pages_per_segment":PAGES_PER_SEGMENT}),
            )
        });
    }
    let mut result = with_store(&arguments.data_dir, false, |allocator| {
        match &arguments.command {
            LocalCommand::Info => {
                let watermark = allocator.snapshot()?;
                Ok(
                    json!({"data_dir":arguments.data_dir,"storage_dir":arguments.data_dir.join("engine"),"store_id":allocator.store_id().as_str(),"page_size_bytes":4096,
                    "pages_per_segment":PAGES_PER_SEGMENT,"maximum_segments":MAXIMUM_SEGMENTS,"reserved_slots":watermark.next_slot(),"allocation_generation":watermark.last_generation().get(),"catalogs":checkpoints(allocator)?.len()}),
                )
            }
            LocalCommand::Check | LocalCommand::Checkpoint => {
                let entries = checkpoints(allocator)?;
                let directory = directory_scope()?;
                if !entries
                    .iter()
                    .any(|entry| entry.catalog_root().database() == &directory)
                {
                    return Err(LocalError::missing("local directory catalog is missing"));
                }
                catalog::validate_database_links(allocator, &entries)?;
                let mut details = Vec::new();
                for entry in entries {
                    with_scope(allocator, entry.catalog_root().database(), |scope| {
                        let main = scope.branch("main")?;
                        let generation = if matches!(arguments.command, LocalCommand::Checkpoint) {
                            Some(scope.checkpoint()?.generation().get())
                        } else {
                            None
                        };
                        let item = json!({"namespace_id":main.database().namespace.as_str(),"database_id":main.database().database.as_str(),"recovered":true,"checkpoint_generation":generation});
                        details.push(item);
                        Ok(())
                    })?;
                }
                Ok(json!({"catalogs":details,"clean":true,"scope":"recovered_catalog_trees"}))
            }
            LocalCommand::Namespace { command } => catalog::namespace(allocator, command),
            LocalCommand::Database { command } => catalog::database(allocator, command),
            LocalCommand::Collection { command } => catalog::collection(allocator, command),
            LocalCommand::Branch { command } => catalog::branch(allocator, command),
            LocalCommand::Document { command } => documents::run(allocator, command),
            LocalCommand::Index { command } => indexes::run(allocator, command),
            LocalCommand::Migrate { .. } => Err(LocalError::input(
                "migration input must be validated before execution",
            )),
            LocalCommand::Query(_) => Err(LocalError::input(
                "query input must be prepared before opening the store",
            )),
            LocalCommand::Init => Err(LocalError::input("store is already open")),
        }
    })?;
    if matches!(arguments.command, LocalCommand::Check) {
        let physical = crate::storage::inspect(crate::storage::InspectionArguments {
            data_dir: arguments.data_dir.join("engine"),
            page_size_bytes: 4096,
            pages_per_segment: PAGES_PER_SEGMENT,
            maximum_segments: MAXIMUM_SEGMENTS,
            maximum_pages: 65536,
            maximum_issues: 64,
        })
        .map_err(|error| LocalError::new(error.kind(), "physical storage inspection failed"))?;
        let clean = physical.get("clean").and_then(Value::as_bool) == Some(true)
            && physical.get("complete").and_then(Value::as_bool) == Some(true);
        result = json!({"clean":clean,"catalogs":result.get("catalogs"),"scope":"page_frames_and_recovered_catalog_trees","physical":physical});
    }
    Ok(result)
}
