use crate::{
    BoundScript, ErrorCode, ExecutionError, ParsedOperation as P, PinnedCatalog,
    execution_error::failure,
};
use orven_branch::{BranchCatalog, BranchIdentity, PreparedCatalog, RootRegistry};
use orven_catalog::{CatalogName, CollectionMetadata, CollectionSchema};
use orven_core::{
    Revision,
    cancellation::CancellationToken,
    clock::{AuthoritativeClock, Timestamp},
    page::PageReader,
};
use orven_document::{FieldRule, SchemaDefinition, ValueType};
use orven_index::{IndexDefinition, IndexField, IndexType};
use orven_storage::{AllocationOwner, AppendAllocator, tree::EditLimits};
use orven_tx::{
    IsolationMode, Transaction, TransactionAccess, TransactionCoordinator, TransactionError,
    TransactionLimits, TransactionOptions,
};
use std::collections::BTreeMap;

pub enum StagedCatalogChange {
    CollectionCreated(CollectionMetadata),
    CollectionRetired(CollectionMetadata),
    SchemaDefined(CollectionSchema),
    SchemaAltered(CollectionSchema),
    IndexCreated(IndexDefinition),
    IndexRebuilt(IndexDefinition),
    IndexDropped { name: String, generation: Revision },
}
impl<'reader, 'source, R: PageReader + ?Sized> PinnedCatalog<'reader, 'source, R> {
    pub fn begin_write(
        &self,
        coordinator: &TransactionCoordinator,
        limits: TransactionLimits,
        clock: &dyn AuthoritativeClock,
        cancel: &CancellationToken,
    ) -> Result<Transaction<'reader, 'source, R>, ExecutionError> {
        self.selection().require_writable()?;
        if !coordinator.uses_registry(&self.registry) {
            return Err(TransactionError::ScopeMismatch.into());
        }
        let tx = coordinator.begin_with_options(
            self.reader(),
            self.selection().branch(),
            TransactionOptions {
                access: TransactionAccess::ReadWrite,
                limits,
                isolation: IsolationMode::Validated,
            },
            clock,
            cancel,
        )?;
        if !tx.snapshot_root().same_version(self.root()) {
            return Err(TransactionError::StaleHead.into());
        }
        Ok(tx)
    }
    pub(crate) fn check_transaction(
        &self,
        tx: &Transaction<'_, '_, R>,
    ) -> Result<(), ExecutionError> {
        self.selection().require_writable()?;
        if !tx.uses_registry(&self.registry)
            || tx.identity().branch() != self.selection().branch()
            || !tx.snapshot_root().same_version(self.root())
        {
            return Err(TransactionError::ScopeMismatch.into());
        }
        Ok(())
    }
}
impl BoundScript<'_, '_> {
    pub(crate) fn schema_definition(
        &self,
        declaration: &crate::SchemaDeclaration,
        cancel: &CancellationToken,
    ) -> Result<SchemaDefinition, ExecutionError> {
        let version = declaration
            .version
            .map(|id| self.natural(id, true))
            .transpose()?
            .unwrap_or(1);
        let mut fields = BTreeMap::new();
        for attribute in &declaration.attributes {
            crate::lexer::check_cancel(cancel, attribute.span.start())?;
            let mut rule = FieldRule::new(attribute.kind);
            rule.minimum = attribute
                .minimum
                .map(|id| self.materialize(id, cancel))
                .transpose()?;
            rule.maximum = attribute
                .maximum
                .map(|id| self.materialize(id, cancel))
                .transpose()?;
            rule.enumeration = attribute
                .enumeration
                .iter()
                .map(|id| self.string(*id).map(str::to_owned))
                .collect::<Result<_, _>>()?;
            rule.required = attribute.required;
            rule.nullable = attribute.nullable;
            rule.default = attribute
                .default
                .map(|id| self.materialize(id, cancel))
                .transpose()?;
            fields.insert(attribute.name.clone(), rule);
        }
        Ok(SchemaDefinition::new(version, fields, !declaration.strict)?)
    }
    pub fn native_index_fields<R: PageReader + ?Sized>(
        &self,
        request: &crate::IndexCreate,
        catalog: &PinnedCatalog<'_, '_, R>,
    ) -> Result<Vec<IndexField>, ExecutionError> {
        catalog.check(self, catalog.statement())?;
        if request.attributes.is_empty() || request.attributes.len() > 8 {
            return Err(failure(ErrorCode::Limit));
        }
        let mut fields = Vec::new();
        fields.try_reserve_exact(request.attributes.len())?;
        for attribute in &request.attributes {
            let path = self.script.arena().field_path(attribute.path)?;
            let known = catalog.path_type(path, path.segments().len())?.kind;
            let kind = match attribute.kind {
                Some(kind) => {
                    if known.is_some_and(|t| t != ValueType::Any && t.label() != kind.label()) {
                        return Err(failure(ErrorCode::TypeMismatch));
                    }
                    kind
                }
                None => match known {
                    Some(ValueType::Boolean) => IndexType::Boolean,
                    Some(ValueType::Integer) => IndexType::Integer,
                    Some(ValueType::Unsigned) => IndexType::Unsigned,
                    Some(ValueType::Float) => IndexType::Float,
                    Some(ValueType::Decimal) => IndexType::Decimal,
                    Some(ValueType::String) => IndexType::String,
                    Some(ValueType::Binary) => IndexType::Binary,
                    Some(ValueType::Timestamp) => IndexType::Timestamp,
                    Some(ValueType::Uuid) => IndexType::Uuid,
                    Some(ValueType::Reference) => IndexType::Reference,
                    _ => return Err(failure(ErrorCode::ExecutionUnsupported)),
                },
            };
            let mut segments = Vec::new();
            segments.try_reserve_exact(path.segments().len())?;
            for segment in path.segments() {
                let crate::PathSegment::Field(name) = segment else {
                    return Err(failure(ErrorCode::TypeMismatch));
                };
                segments.push(name.as_str().to_owned());
            }
            fields.push(IndexField {
                path: segments,
                kind,
                direction: attribute.direction,
            });
        }
        Ok(fields)
    }
    pub fn stage_catalog<'reader, 'source, R: PageReader + ?Sized>(
        &self,
        catalog: &PinnedCatalog<'_, '_, R>,
        tx: Transaction<'reader, 'source, R>,
        cancel: &CancellationToken,
    ) -> Result<(Transaction<'reader, 'source, R>, StagedCatalogChange), ExecutionError> {
        catalog.check(self, catalog.statement())?;
        catalog.check_transaction(&tx)?;
        self.operation_types(catalog, cancel)?;
        if !tx.write_set().is_empty() {
            return Err(failure(ErrorCode::ExecutionUnsupported));
        }
        let statement = self
            .script
            .statements()
            .get(catalog.statement() - 1)
            .ok_or_else(|| failure(ErrorCode::InvalidArgument))?;
        if let Some(declaration) = statement.body().schema() {
            let collection = catalog
                .collection()
                .ok_or_else(|| failure(ErrorCode::InvalidTarget))?;
            let mut definition = self.schema_definition(declaration, cancel)?;
            return match statement.operation() {
                crate::Operation::SchemaDefine => {
                    let (tx, schema) = tx.create_schema(collection.id(), definition, cancel)?;
                    Ok((tx, StagedCatalogChange::SchemaDefined(schema)))
                }
                crate::Operation::SchemaAlter => {
                    let current = catalog
                        .schema()
                        .ok_or(orven_catalog::CatalogError::Missing)?;
                    if declaration
                        .if_version
                        .map(|id| self.natural(id, true))
                        .transpose()?
                        != Some(current.identity().version().get())
                    {
                        return Err(failure(ErrorCode::PreconditionFailed));
                    }
                    if let Some(id) = declaration.if_revision
                        && self
                            .string(id)?
                            .parse::<Revision>()
                            .map_err(|_| self.bad(id))?
                            != current.identity().revision()
                    {
                        return Err(failure(ErrorCode::PreconditionFailed));
                    }
                    let mut fields = definition.fields().clone();
                    for (name, previous) in current.definition().fields() {
                        if previous.computed.is_some() || previous.reference_target.is_some() {
                            let Some(rule) = fields.get_mut(name) else {
                                return Err(failure(ErrorCode::ExecutionUnsupported));
                            };
                            rule.computed = previous.computed.clone();
                            rule.reference_target = previous.reference_target.clone();
                        }
                    }
                    definition = SchemaDefinition::new(
                        definition.version().get(),
                        fields,
                        definition.allows_unknown(),
                    )?;
                    let (tx, schema) =
                        tx.update_schema(collection.id(), current.identity(), definition, cancel)?;
                    Ok((tx, StagedCatalogChange::SchemaAltered(schema)))
                }
                _ => Err(failure(ErrorCode::ExecutionUnsupported)),
            };
        }
        match statement.parsed() {
            P::CollectionCreate(request) => {
                let (tx, collection) =
                    tx.create_collection(CatalogName::new(self.string(request.name)?)?, cancel)?;
                Ok((tx, StagedCatalogChange::CollectionCreated(collection)))
            }
            P::CollectionDrop(request) => {
                let collection = catalog
                    .collection()
                    .ok_or(orven_catalog::CatalogError::Missing)?;
                let expected = self
                    .string(request.if_revision)?
                    .parse::<Revision>()
                    .map_err(|_| self.bad(request.if_revision))?;
                if expected != collection.revision() {
                    return Err(TransactionError::RevisionConflict {
                        expected: Some(expected),
                        observed: Some(collection.revision()),
                    }
                    .into());
                }
                let (tx, collection) = tx.retire_collection(collection.id(), cancel)?;
                Ok((tx, StagedCatalogChange::CollectionRetired(collection)))
            }
            P::IndexCreate(request) => {
                let collection = catalog
                    .collection()
                    .ok_or(orven_catalog::CatalogError::Missing)?;
                let fields = self.native_index_fields(request, catalog)?;
                let (tx, index) = tx.create_index(
                    collection.id(),
                    orven_tx::IndexCreate {
                        name: self.string(request.name)?,
                        fields,
                        unique: request.unique,
                        sparse: request.sparse,
                    },
                    cancel,
                    |_| {},
                )?;
                Ok((tx, StagedCatalogChange::IndexCreated(index)))
            }
            P::IndexDrop(request) | P::IndexRebuild(request) => {
                let collection = catalog
                    .collection()
                    .ok_or(orven_catalog::CatalogError::Missing)?;
                let name = self.string(request.name)?;
                let generation = self
                    .string(request.if_generation)?
                    .parse()
                    .map_err(|_| self.bad(request.if_generation))?;
                if matches!(statement.parsed(), P::IndexDrop(_)) {
                    let tx = tx.drop_index(collection.id(), name, generation, cancel)?;
                    Ok((
                        tx,
                        StagedCatalogChange::IndexDropped {
                            name: name.to_owned(),
                            generation,
                        },
                    ))
                } else {
                    let (tx, index) =
                        tx.rebuild_index(collection.id(), name, generation, cancel, |_| {})?;
                    Ok((tx, StagedCatalogChange::IndexRebuilt(index)))
                }
            }
            _ => Err(failure(ErrorCode::ExecutionUnsupported)),
        }
    }
    pub fn prepare_branch<R: PageReader + ?Sized>(
        &self,
        selected: &PinnedCatalog<'_, '_, R>,
        registry: &RootRegistry,
        owner: AllocationOwner,
        allocator: &AppendAllocator<'_>,
        created_at: Timestamp,
        cancel: &CancellationToken,
    ) -> Result<(PreparedCatalog, BranchIdentity), ExecutionError> {
        selected.check(self, selected.statement())?;
        if !selected.registry.same_authority(registry) {
            return Err(failure(ErrorCode::TransactionScope));
        }
        let statement = self
            .script
            .statements()
            .get(selected.statement() - 1)
            .ok_or_else(|| failure(ErrorCode::InvalidArgument))?;
        let P::BranchCreate(request) = statement.parsed() else {
            return Err(failure(ErrorCode::ExecutionUnsupported));
        };
        if owner.scope.database != *selected.database().scope()
            || &owner.scope.branch != selected.selection().branch().id()
            || allocator.store_id() != selected.root().store_id()
        {
            return Err(failure(ErrorCode::TransactionScope));
        }
        let root = registry.root()?;
        if root.store_id() != selected.root().store_id()
            || root.database() != selected.database().scope()
        {
            return Err(failure(ErrorCode::TransactionScope));
        }
        let native = BranchCatalog::open(selected.reader(), &root, cancel)?;
        let mut edit = native.edit(owner, EditLimits::default(), cancel)?;
        let snapshot = match request.source {
            crate::BranchSource::Branch(_) => {
                let entry = native
                    .read_entry(selected.selection().branch(), cancel)?
                    .ok_or(orven_branch::BranchError::BranchMissing)?;
                if !entry.metadata().head().root().same_version(selected.root()) {
                    return Err(orven_branch::BranchError::StaleCatalog.into());
                }
                edit.create_snapshot(selected.selection().branch(), cancel)?
            }
            crate::BranchSource::Snapshot(_) => {
                let reference = selected
                    .selection()
                    .pin()
                    .reference()
                    .snapshot()
                    .ok_or_else(|| failure(ErrorCode::SnapshotMismatch))?;
                let snapshot = native
                    .read_snapshot(reference, cancel)?
                    .ok_or(orven_branch::BranchError::MissingSnapshot)?;
                if !snapshot.root().same_version(selected.root()) {
                    return Err(failure(ErrorCode::SnapshotMismatch));
                }
                snapshot
            }
        };
        let branch = edit.fork_snapshot(
            snapshot.reference(),
            self.string(request.name)?,
            created_at,
            cancel,
        )?;
        Ok((edit.prepare(allocator, cancel)?, branch))
    }
}
