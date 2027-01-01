mod state_cache;
pub use state_cache::StateCacheKey;
mod state_syntax;
pub use state_syntax::StateTransitionCall;
mod dependency_cache;
mod state_dispatch;
pub use dependency_cache::DependencyCacheKey;
mod lifecycle_cache;
mod lifecycle_diagnostics;
pub use lifecycle_cache::LifecycleCacheKey;
mod comparison_diagnostics;
mod lifecycle_context;
pub use comparison_diagnostics::{
    CanonicalResultDigest, ComparisonAuthorization, IncrementalComparison, PlanComparison,
};
mod join_execution;
pub use join_execution::{JoinExecutionLimits, JoinKind, JoinOutput, JoinPair, JoinRequest};
mod reference_traversal;
mod related_encoding;
mod related_scope;
pub use reference_traversal::{ReferenceLink, ReferenceTraversalOutput, RelatedExecutionLimits};
pub use related_scope::RelatedReadAuthorization;
mod plan_cache;
pub use plan_cache::{CachedQueryOutput, PlanCache, PlanCacheLimits, PlanCacheUsage};
mod plan_cache_key;
pub use plan_cache_key::PlanCacheKey;
mod explain_analyze;
mod planned_execution;
pub use explain_analyze::AnalyzeAuthorization;
mod query_statistics;
pub use query_statistics::QueryStatistics;
mod query_memory;
mod result_encoding;
pub use query_memory::QueryMemoryUsage;
mod branch_strategy;
mod query_deadline;
pub use branch_strategy::DeltaStrategyDecision;
mod shared_scan;
pub use shared_scan::SharedScanEligibility;
mod delta_composition;
pub use delta_composition::{ComposedDelta, DeltaComposition, DeltaCompositionLimits};
mod schema_compatibility;
pub use schema_compatibility::SchemaCompatibility;
mod query_semantics;
pub use query_semantics::QuerySemantics;
mod incremental_execution;
pub use incremental_execution::{IncrementalOutput, QueryBaseline, QueryStrategy};
mod incremental_eligibility;
pub use incremental_eligibility::IncrementalEligibility;
mod normalization;
pub use normalization::QUERY_SEMANTIC_VERSION;
mod group_execution;
mod group_syntax;
pub use group_syntax::GroupKey;
mod aggregate_execution;
mod aggregate_syntax;
pub use aggregate_syntax::{AggregateKind, AggregateSpec};
mod bounded_sort;
mod query_execution;
mod read_cursor;
pub use query_execution::{QueryExecutionLimits, QueryOutput};
mod batch_filter;
mod batch_projection;
mod index_operator;
pub use index_operator::IndexDocumentBatch;
mod collection_operator;
mod plan_cost;
mod plan_explain;
mod scan_selection;
pub use plan_cost::{AccessCost, CostEstimates, IndexAccessCost};
mod index_eligibility;
pub use index_eligibility::IndexCandidate;
mod plan;
mod plan_validation;
pub use plan::{
    LogicalOperator, LogicalScan, PlannedField, PlannedLimit, PlannedOrdering, PlannedProjection,
    QueryPlan,
};
mod script_results;
pub use script_results::ScriptDocumentOutcome;
mod capability_report;
pub use capability_report::language_capabilities;
mod error_envelope;
pub use error_envelope::ErrorEnvelope;
mod capability_validation;
pub use capability_validation::ExecutionCapability;
mod migration_ledger;
pub use migration_ledger::{MigrationRecord, MigrationStage};
mod migrations;
pub use migrations::{Migration, MigrationPlan, MigrationSource};
mod script_session;
pub use script_session::{
    ScriptCommitReceipt, ScriptOutcome, ScriptRuntime, StatementFailure, StatementResult,
    StatementStatus,
};
mod transaction_runtime;
pub use transaction_runtime::{TransactionCompletion, TransactionLease};
mod aggregate;
mod arguments;
mod structured;
pub use structured::{
    StructuredAssignment, StructuredAttribute, StructuredBody, StructuredField, StructuredNode,
    StructuredRequest, StructuredSchema, StructuredSegment, StructuredStatement,
};
mod document_dispatch;
pub use document_dispatch::{QueryRow, StagedDocumentChange};
mod catalog_dispatch;
mod materialize;
pub use catalog_dispatch::StagedCatalogChange;
mod authorization;
pub use authorization::{AuthorizationAction, AuthorizationRequirement, AuthorizationResource};
mod operation_types;
pub use operation_types::{InferredType, OperationTypes, OutputField, ResultType};
mod pinned_catalog;
pub use pinned_catalog::{DirectoryCatalog, PinnedCatalog};
mod explain;
pub use explain::{ExplainAvailability, ExplainDescription};
mod execution_error;
mod read_selection;
pub use execution_error::ExecutionError;
pub use orven_branch as native_branch;
pub use orven_catalog as native_catalog;
pub use orven_document as native_document;
pub use orven_index as native_index;
pub use orven_storage as native_storage;
pub use orven_tx as native_tx;
pub use read_selection::PinnedSelection;
mod execution_context;
pub use execution_context::{ExecutionContext, NameResolution, ResourceName};
mod branch_syntax;
pub use branch_syntax::{BranchCreate, BranchSource};
mod binding;
mod binding_constants;
mod binding_types;
pub use binding::{
    BindingLimits, BindingTypeResolver, BindingValue, BoundPagination, BoundParameters,
    BoundScript, NamedBinding,
};
pub use orven_document::ValueType;
mod record_context;
pub use record_context::{ParameterProvider, RecordContext, RecordMetadata};
mod evaluation;
pub use evaluation::{EvaluatedValue, EvaluationContext, EvaluationLimits, TruthValue};
mod comparison;
pub use comparison::{compare_values, comparison_types, value_type};
mod query_cursor;
pub use query_cursor::{CursorContext, CursorScope, QueryCursor};
mod pagination;
pub use pagination::{
    DEFAULT_QUERY_LIMIT, MAXIMUM_QUERY_LIMIT, MAXIMUM_QUERY_OFFSET, Pagination, QueryCount,
};
mod order_syntax;
pub use order_syntax::{SortKey, SortPath};
mod filter_syntax;
pub use filter_syntax::TypedFilter;
mod read_syntax;
pub use read_syntax::{DocumentRead, Projection, ProjectionField};
mod transaction_syntax;
pub use transaction_syntax::{
    TransactionBegin, TransactionFinish, TransactionHandle, TransactionHandleId,
    TransactionIsolation,
};
mod bulk_syntax;
pub use bulk_syntax::{BatchAtomicity, DocumentCreateMany, ExpectationCondition};
mod mutation_syntax;
pub use mutation_syntax::{
    Assignment, DocumentDelete, DocumentUpdate, MutationCardinality, MutationExpectation,
    MutationMode, MutationSelection,
};
mod index_syntax;
pub use index_syntax::{IndexAttribute, IndexCreate, IndexMaintenance};
mod operations;
mod schema_syntax;
pub use operations::{CollectionCreate, CollectionDrop, DocumentCreate, ParsedOperation};
pub use schema_syntax::{SchemaAttribute, SchemaDeclaration};
mod cursor;
mod diagnostic;
mod expression;
mod statement;
pub use statement::{
    BodyKind, Script, Statement, StatementBody, parse_script, parse_script_with_limits,
};
mod path;
pub use aggregate::{ObjectField, PureFunction};
pub use path::{FieldPath, PathRoot, PathSegment};
mod grammar;
mod lexer;
mod limits;
pub use limits::{LanguageLimits, LanguageUsage};
mod literal;
mod number;
mod operator;
pub use expression::{
    ExprArena, ExprId, ExprKind, ExprNode, Expression, parse_expression,
    parse_expression_with_limits,
};
pub use operator::{BinaryOperator, UnaryOperator};
mod parameter;
pub use parameter::NamedParameter;
mod string;
pub use literal::{parse_literal, parse_literal_with_limits};
pub use string::decode_string;
mod resource;
pub use number::{NumericLiteral, parse_numeric};
mod token;
pub use diagnostic::{Diagnostic, ErrorCode, LanguageError, Location, Position, Span};
pub use grammar::{GRAMMAR_VERSION, Operation, TargetKind};
pub use lexer::{Lexed, lex, lex_with_limits};
pub use resource::{Identifier, ResourcePath};
pub use token::{Symbol, Token, TokenKind};

pub const MAXIMUM_SOURCE_BYTES: usize = 1_048_576;
pub const MAXIMUM_TOKENS: usize = 65_536;
