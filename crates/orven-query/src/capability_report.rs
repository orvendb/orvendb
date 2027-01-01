use serde_json::{Value, json};
pub fn language_capabilities() -> Value {
    let limits = crate::LanguageLimits::default();
    let operations = [
        crate::Operation::StateTransition,
        crate::Operation::CollectionCreate,
        crate::Operation::CollectionDrop,
        crate::Operation::SchemaDefine,
        crate::Operation::SchemaAlter,
        crate::Operation::IndexCreate,
        crate::Operation::IndexDrop,
        crate::Operation::IndexRebuild,
        crate::Operation::DocumentCreate,
        crate::Operation::DocumentRead,
        crate::Operation::DocumentUpdate,
        crate::Operation::DocumentDelete,
        crate::Operation::DocumentCreateMany,
        crate::Operation::DocumentExplain,
        crate::Operation::TransactionBegin,
        crate::Operation::TransactionCommit,
        crate::Operation::TransactionRollback,
        crate::Operation::BranchCreate,
    ];
    let state = json!({"stage":"12.01-12.40","rust_api":true,"orvenql_syntax":["meta.state","meta.stateVersion","meta.stateRevision","state.transition"],"cli_mutations":false,"scoped_definitions":true,"immutable_rule_versions":true,"terminal_states":true,"protected_record_metadata":true,"atomic_initial_assignment":true,"retirement":true,"guards":["typed_fields","time_windows","dependencies","indexed_predicates","trusted_capabilities"],"guard_combination":"bounded_flat_and","native_field_paths":"schema_typed_top_level_fields","transaction_local_guard_evidence":true,"commit_validation":true,"late_time_recheck":true,"structured_guard_failures":true,"transition_execution":true,"state_aware_mutation_policies":true,"transition_events":true,"audit":true,"idempotent_requests":true,"update_previews":true,"explicit_state_mappings":true,"bounded_migrations":true,"rollback_by_new_version":true,"transition_explanations":true,"simulated_branches":true,"state_aware_cache_invalidation":true,"diagnostics":true,"maximum_transitions_per_transaction":32,"maximum_migration_records":32,"maximum_preview_page":256,"guard_limits":{"clauses":64,"dependencies":64,"indexed_queries":64,"index_entries":4096,"working_bytes":16_777_216,"registered_checks":64}});
    json!({"grammar_version":crate::GRAMMAR_VERSION,"reference":"orvenql.md","file_extension":"orvenql","transport":"offline_embedded","namespace_default":null,
        "syntax_operations":operations.iter().map(|o|o.spelling()).collect::<Vec<_>>(),
        "native_execution":{"catalog":true,"point_documents":true,"atomic_create_many":true,"computed_updates":true,"historical_point_reads":true,"explicit_transactions":true,"transactional_ddl_migrations":true,"general_queries":true,"many_all_mutations":false,"cursor_pagination":true,"cli_cursor_tokens":false,"physical_explain":true,"array_unset":false,"network_server":false,"published_sdk":false},
        "lifecycle":{"stage":"10.01-10.40","rust_api":true,"cli_mutations":false,"orvenql_syntax":["VALID","meta.valid","meta.lifecycle","includeInvalid"],"general_query_filtering":true,"scheduler":"durable_bounded_host_driven_api","background_daemon":false,"commit_time_revalidation":true,"history":true,"retention":"explicit_bounded_history_pruning","scheduler_diagnostics":"paged_persisted_work_counts","time_dependent_incremental":"direct_fallback","half_open_intervals":true,"clock_modes":["authoritative","pinned","simulated"],"protected_metadata":true,"policy_versions":true,"maximum_initial_backfill_records":256,"maximum_reactivation_references":16,"maximum_event_page":256,"events":"atomic_branch_local_native_records","graph_propagation":false},
        "dependency":{"stage":"11.01-11.40","rust_api":true,"orvenql_syntax":false,"cli_mutations":false,"conditions":["existence","exact_revision","effective_validity","and"],"invalidation_definitions":["suspend","expire","invalidate"],"forward_reverse_indexes":true,"atomic_edge_mutations":true,"policy_history":true,"cycle_rejection":true,"bounded_graph_reservations":true,"integrity_inspection":true,"transactional_propagation":true,"guarded_reactivation":true,"durable_events":true,"event_sequence":"branch_local_propagation_batch_with_transaction_id","dependency_aware_reads":true,"predicate_dependencies":true,"predicate_requirements":["indexed_field","absence","count"],"predicate_selectors":["equality","range"],"predicate_domain":"live_stored_records_on_committed_non_sparse_index_generation","predicate_guards":true,"impact_previews":true,"bounded_traversal":true,"derived_visibility_deltas":true,"scoped_dependency_cache_keys":true,"exact_direct_fallback":true},
        "state_machines": state,

        "aggregates":["count","sum","avg","min","max"],"average_decimal_policy":"exact_or_error","grouped_aggregation":true,"query_stage":"09.01-09.40","explain_analyze":true,"incremental_aggregates":{"rust_api":true,"operations":["count","sum","avg"],"numeric_scope":"bounded_integer_unsigned_fields","requires":"pinned_baseline_verified_native_change_chain_and_identical_semantics"},"plan_cache":{"rust_api":true,"bounded":true,"cached":"validated_physical_access_recipe"},"relationships":{"rust_api":true,"cli_syntax":false,"reference_hops":1,"join_kinds":["inner","left"],"join_form":"typed_flat_field_equality_on_one_selected_source_page","authorization":"explicit_source_and_related_collection_grants"},"canonical_plan_comparison":{"rust_api":true,"requires_explicit_authorization":true,"digest":"sha256_actual_canonical_results"},"physical_disk_io_attribution":false,
        "query_limits":{"batch_records":64,"batch_bytes":4_194_304,"scanned_keys":65536,"sortable_rows":10000,"sort_bytes":16_777_216,"result_bytes":16_777_216,"aggregate_comparison_work":67_108_864,"groups":1024,"group_bytes":16_777_216,"total_memory_bytes":67_108_864,"canonical_response_bytes":16_777_216,"timeout_millis":30_000},
        "schema":{"numeric_bounds":["integer","unsigned","float","decimal"],"string_enums":true,"maximum_enum_members":128,"maximum_native_fields":128,"codec_formats":[1,2]},
        "limits":{"source_bytes":limits.maximum_source_bytes,"tokens":limits.maximum_tokens,"depth":limits.maximum_depth,"nodes":limits.maximum_nodes,"statements":limits.maximum_statements,"working_bytes":limits.maximum_working_bytes,"parameters":1024,"cli_parameter_file_bytes":1_048_576,"materialized_value_bytes":1_048_576,"bulk_documents":256,"transaction_timeout_millis":limits.maximum_duration_millis},
        "transactions":{"default_isolation":"validated","default_timeout_millis":30_000,"snapshot":orven_tx::IsolationMode::Snapshot.contract(),"validated":orven_tx::IsolationMode::Validated.contract(),"serializable":false,"script_atomic_by_default":false,"automatic_retry":false,"durable_commit":"synchronous"},
        "migrations":{"maximum_files":256,"maximum_total_source_bytes":16_777_216,"maximum_file_bytes":1_048_576,"id":"NNNN_lowercase_slug","contents":"catalog_schema_index_ddl_only","atomic_unit":"one_file_with_ledger","fingerprint":"sha256_exact_utf8_source","resume":"verify_and_skip_identical_applied_files","node_required":false},
        "commands":["local query --file PATH [--check] [--params-file PATH]","local migrate plan --dir PATH --namespace NAME --database NAME [--branch NAME]","local migrate apply --dir PATH --namespace NAME --database NAME [--branch NAME]","local migrate resume --dir PATH --namespace NAME --database NAME [--branch NAME]"],
        "unsupported_execution":["many_all_mutation_selection","array_index_unset","recursive_relationships","arbitrary_join_syntax"]})
}
