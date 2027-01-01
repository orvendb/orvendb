use super::{
    LocalError,
    args::{MigrateArgs, MigrateCommand},
    query::failure,
    runtime::{WallClock, with_scope, with_store_reporting},
};
use orven_catalog::{CatalogName, CatalogView, directory_scope};
use orven_core::cancellation::CancellationToken;
use orven_query::{
    DirectoryCatalog, ExecutionContext, MigrationPlan, MigrationStage, ScriptRuntime,
};
use serde_json::{Value, json};
use std::path::Path;
pub fn run(path: &Path, command: &MigrateCommand) -> Result<Value, LocalError> {
    let (args, apply) = match command {
        MigrateCommand::Plan(a) => (a, false),
        MigrateCommand::Apply(a) | MigrateCommand::Resume(a) => (a, true),
    };
    run_args(path, args, apply)
}
fn run_args(path: &Path, args: &MigrateArgs, apply: bool) -> Result<Value, LocalError> {
    CatalogName::new(&args.namespace)?;
    CatalogName::new(&args.database)?;
    orven_branch::validate_branch_name(&args.branch)?;
    let cancel = CancellationToken::default();
    with_store_reporting(path, false, |allocator| {
        let context = ExecutionContext::new(
            allocator.store_id().clone(),
            Some(&args.namespace),
            Some(&args.database),
        )?;
        let plan = match MigrationPlan::from_directory(&args.dir, &context, &cancel) {
            Ok(plan) => plan,
            Err(e) => {
                return Ok(json!({"success":false,"error":failure(&e,"",&cancel),"results":[]}));
            }
        };
        if plan.scope().namespace().as_str() != args.namespace
            || plan.scope().database().as_str() != args.database
            || plan.scope().branch() != Some(args.branch.as_str())
        {
            return Err(LocalError::input(
                "migration scope must match the explicit namespace, database and branch",
            ));
        }
        with_scope(allocator, &directory_scope()?, |directory_scope| {
            let main = directory_scope.branch("main")?;
            let pin = directory_scope.registry.pin_reader(&main, &cancel)?;
            let directory =
                DirectoryCatalog::new(directory_scope.reader, &directory_scope.registry, &cancel)?;
            let database = CatalogView::new(directory_scope.reader, pin.root())
                .database(plan.scope().namespace(), plan.scope().database(), &cancel)?
                .ok_or_else(|| LocalError::missing("migration database does not exist"))?;
            with_scope(allocator, database.scope(), |scope| {
                let coordinator = scope.coordinator()?;
                let mut runtime = ScriptRuntime {
                    state_authority: None,
                    reader: scope.reader,
                    registry: &scope.registry,
                    coordinator: &coordinator,
                    journal: scope.journal,
                    allocator,
                    clock: std::sync::Arc::new(WallClock),
                };
                let mut results = Vec::new();
                results.try_reserve_exact(plan.migrations().len())?;
                for (index, migration) in plan.migrations().iter().enumerate() {
                    let existing = match plan.inspect(
                        index,
                        &context,
                        &directory,
                        &mut runtime,
                        &cancel,
                    ) {
                        Ok(existing) => existing,
                        Err(e) => {
                            return Ok(
                                json!({"success":false,"error":failure(&e,migration.source(),&cancel),"migration":migration.id(),"results":[]}),
                            );
                        }
                    };
                    results.push(json!({"id":migration.id(),"fingerprint":migration.fingerprint(),"source_bytes":migration.source().len(),"status":if existing.is_some(){"already_applied"}else{"pending"},"ledger":existing}));
                }
                if !apply {
                    return Ok(
                        json!({"success":true,"executed":false,"runtime_checks_remaining":true,"results":results}),
                    );
                }
                for (index, migration) in plan.migrations().iter().enumerate() {
                    let staged = match plan.stage(
                        index,
                        &context,
                        &directory,
                        &mut runtime,
                        &cancel,
                    ) {
                        Ok(staged) => staged,
                        Err(e) => {
                            return Ok(
                                json!({"success":false,"migration":migration.id(),"error":failure(&e,migration.source(),&cancel),"results":results}),
                            );
                        }
                    };
                    let result = match staged {
                        MigrationStage::AlreadyApplied(record) => {
                            json!({"id":migration.id(),"status":"already_applied","ledger":record})
                        }
                        MigrationStage::Pending {
                            transaction,
                            record,
                        } => {
                            let committed = runtime
                                .coordinator
                                .validate(*transaction, &cancel)
                                .and_then(|tx| tx.prepare(allocator, &cancel))
                                .and_then(|tx| runtime.journal.commit(tx, allocator, &cancel));
                            let receipt = match committed {
                                Ok(r) => r,
                                Err(error) => {
                                    return Ok(
                                        json!({"success":false,"migration":migration.id(),"error":failure(&error.into(),migration.source(),&cancel),"results":results}),
                                    );
                                }
                            };
                            json!({"id":migration.id(),"status":"applied","ledger":record,"receipt":{"transaction":receipt.identity().id().as_str(),"sequence":receipt.commit_sequence().get(),"cleanup_required":receipt.cleanup_error().is_some()}})
                        }
                    };
                    let slot = results
                        .get_mut(index)
                        .ok_or_else(|| LocalError::input("migration result accounting failed"))?;
                    *slot = result;
                }
                Ok(json!({"success":true,"executed":true,"results":results}))
            })
        })
    })
}
