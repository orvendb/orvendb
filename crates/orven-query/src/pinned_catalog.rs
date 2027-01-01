use crate::{
    BindingTypeResolver, BoundScript, BranchSource, ErrorCode, ExecutionError, FieldPath,
    NameResolution, ParsedOperation as P, PathRoot, PathSegment, PinnedSelection, ResourceName,
    execution_error::failure,
};
use orven_branch::{BranchCatalog, BranchSelector, RootPin, RootPinKind, RootRegistry};
use orven_catalog::{
    CatalogError, CatalogView, CollectionMetadata, CollectionSchema, CollectionSelector,
    DatabaseMetadata, directory_scope,
};
use orven_core::{cancellation::CancellationToken, page::PageReader, value::DocumentValue};
use orven_document::ValueType;
use orven_index::{IndexDefinition, IndexSnapshot};
use orven_storage::tree::{TreeReader, TreeRoot};
use std::sync::Arc;

pub struct DirectoryCatalog<'reader, 'source, R: PageReader + ?Sized> {
    reader: &'reader TreeReader<'source, R>,
    pin: Arc<RootPin>,
}
impl<'reader, 'source, R: PageReader + ?Sized> DirectoryCatalog<'reader, 'source, R> {
    pub fn new(
        reader: &'reader TreeReader<'source, R>,
        registry: &RootRegistry,
        cancel: &CancellationToken,
    ) -> Result<Self, ExecutionError> {
        let root = registry.root()?;
        if root.database() != &directory_scope()? {
            return Err(failure(ErrorCode::TransactionScope));
        }
        let catalog = BranchCatalog::open(reader, &root, cancel)?;
        let branch = catalog
            .resolve(root.database(), BranchSelector::Name("main"), cancel)?
            .identity()
            .clone();
        Ok(Self {
            reader,
            pin: Arc::new(registry.pin_reader(&branch, cancel)?),
        })
    }
    pub fn root(&self) -> &TreeRoot {
        self.pin.root()
    }
    fn database(
        &self,
        name: &ResourceName,
        cancel: &CancellationToken,
    ) -> Result<DatabaseMetadata, ExecutionError> {
        if name.store() != self.pin.root().store_id() {
            return Err(failure(ErrorCode::TransactionScope));
        }
        Ok(CatalogView::new(self.reader, self.pin.root())
            .database(name.namespace(), name.database(), cancel)?
            .ok_or(CatalogError::Missing)?)
    }
}
pub struct PinnedCatalog<'reader, 'source, R: PageReader + ?Sized> {
    reader: &'reader TreeReader<'source, R>,
    directory: Arc<RootPin>,
    name: ResourceName,
    database: DatabaseMetadata,
    selection: PinnedSelection,
    collection: Option<CollectionMetadata>,
    schema: Option<CollectionSchema>,
    indexes: Vec<IndexDefinition>,
    pub(crate) lifecycle_time: Arc<orven_tx::LifecycleReadTime>,
    session: crate::limits::Budget,
    pub(crate) registry: RootRegistry,
    statement: usize,
}
impl<'reader, 'source, R: PageReader + ?Sized> PinnedCatalog<'reader, 'source, R> {
    pub fn resolve<D: PageReader + ?Sized>(
        bound: &BoundScript<'_, '_>,
        names: &NameResolution<'_, '_>,
        statement: usize,
        directory: &DirectoryCatalog<'_, '_, D>,
        reader: &'reader TreeReader<'source, R>,
        registry: &RootRegistry,
        cancel: &CancellationToken,
    ) -> Result<Self, ExecutionError> {
        Self::resolve_inner(
            bound,
            names,
            statement,
            directory,
            (reader, registry),
            (None, false),
            cancel,
        )
    }
    pub fn resolve_staged<D: PageReader + ?Sized>(
        bound: &BoundScript<'_, '_>,
        names: &NameResolution<'_, '_>,
        statement: usize,
        directory: &DirectoryCatalog<'_, '_, D>,
        source: (&'reader TreeReader<'source, R>, &RootRegistry),
        transaction: &mut orven_tx::Transaction<'_, '_, R>,
        cancel: &CancellationToken,
    ) -> Result<Self, ExecutionError> {
        Self::resolve_inner(
            bound,
            names,
            statement,
            directory,
            source,
            (Some(transaction), false),
            cancel,
        )
    }
    pub(crate) fn resolve_ledger<D: PageReader + ?Sized>(
        bound: &BoundScript<'_, '_>,
        names: &NameResolution<'_, '_>,
        directory: &DirectoryCatalog<'_, '_, D>,
        source: (&'reader TreeReader<'source, R>, &RootRegistry),
        cancel: &CancellationToken,
    ) -> Result<Self, ExecutionError> {
        Self::resolve_inner(bound, names, 1, directory, source, (None, true), cancel)
    }
    fn resolve_inner<D: PageReader + ?Sized>(
        bound: &BoundScript<'_, '_>,
        names: &NameResolution<'_, '_>,
        statement: usize,
        directory: &DirectoryCatalog<'_, '_, D>,
        source: (&'reader TreeReader<'source, R>, &RootRegistry),
        overlay: (Option<&mut orven_tx::Transaction<'_, '_, R>>, bool),
        cancel: &CancellationToken,
    ) -> Result<Self, ExecutionError> {
        let (reader, registry) = source;
        let (mut transaction, allow_missing) = overlay;
        crate::lexer::check_cancel(cancel, 0)?;
        if !bound
            .script
            .arena()
            .budget
            .same_session(&names.script.arena().budget)
        {
            return Err(failure(ErrorCode::TransactionScope));
        }
        let name = names
            .get(statement)
            .ok_or_else(|| failure(ErrorCode::InvalidArgument))?;
        let database = directory.database(name, cancel)?;
        let root = registry.root()?;
        if root.store_id() != name.store() || root.database() != database.scope() {
            return Err(failure(ErrorCode::TransactionScope));
        }
        let catalog = BranchCatalog::open(reader, &root, cancel)?;
        let parsed = statement
            .checked_sub(1)
            .and_then(|i| bound.script.statements().get(i))
            .ok_or_else(|| failure(ErrorCode::InvalidArgument))?;
        let mut selection = if let P::BranchCreate(request) = parsed.parsed() {
            match request.source {
                BranchSource::Branch(id) => {
                    let DocumentValue::String(source) = bound.value(id)? else {
                        return Err(bound.bad(id).into());
                    };
                    let branch = catalog
                        .resolve(database.scope(), BranchSelector::Name(source), cancel)?
                        .identity()
                        .clone();
                    PinnedSelection::live(registry, &branch, cancel)?
                }
                BranchSource::Snapshot(id) => {
                    let DocumentValue::String(id) = bound.value(id)? else {
                        return Err(bound.bad(id).into());
                    };
                    let snapshot = id
                        .parse::<orven_core::identifier::SnapshotId>()
                        .map_err(|_| failure(ErrorCode::SnapshotMismatch))?;
                    let refs = registry.references(database.scope(), 4096, cancel)?;
                    let branch = refs
                        .iter()
                        .find(|r| {
                            r.kind() == RootPinKind::NamedSnapshot
                                && r.snapshot().is_some_and(|s| s.snapshot == snapshot)
                        })
                        .and_then(|r| r.branch())
                        .ok_or_else(|| failure(ErrorCode::SnapshotMismatch))?;
                    PinnedSelection::snapshot(registry, branch, &snapshot, cancel)?
                }
            }
        } else {
            let branch = catalog
                .resolve(
                    database.scope(),
                    BranchSelector::Name(
                        name.branch()
                            .ok_or_else(|| failure(ErrorCode::InvalidTarget))?,
                    ),
                    cancel,
                )?
                .identity()
                .clone();
            if matches!(parsed.parsed(), P::DocumentRead(_) | P::DocumentExplain(_)) {
                bound.pin_read(statement, registry, &branch, cancel)?
            } else {
                PinnedSelection::live(registry, &branch, cancel)?
            }
        };
        if matches!(parsed.parsed(), P::DocumentRead(_) | P::DocumentExplain(_))
            && let Some(cursor) = bound.supplied_cursor(statement)?
        {
            let context = cursor
                .pinned
                .as_ref()
                .ok_or_else(|| failure(ErrorCode::CursorMismatch))?;
            let retained = context.selection(registry, selection.branch())?;
            if bound.read_request(statement)?.snapshot.is_some()
                && !retained.pin().root().same_version(selection.pin().root())
            {
                return Err(failure(ErrorCode::CursorMismatch));
            }
            selection = retained;
        }
        if let Some(tx) = transaction.as_deref()
            && (!tx.uses_registry(registry)
                || tx.identity().branch() != selection.branch()
                || !tx.snapshot_root().same_version(selection.pin().root()))
        {
            return Err(orven_tx::TransactionError::ScopeMismatch.into());
        }
        let collection = match name.collection() {
            Some(name) => {
                let found = match transaction.as_deref_mut() {
                    Some(tx) => tx.collection(CollectionSelector::Name(name), cancel)?,
                    None => CatalogView::new(reader, selection.pin().root())
                        .collection(CollectionSelector::Name(name), cancel)?,
                };
                if found.is_none() && !allow_missing {
                    return Err(CatalogError::Missing.into());
                }
                found
            }
            None => None,
        };
        let (schema, indexes) = match (&collection, transaction) {
            (Some(collection), Some(tx)) => (
                tx.active_schema(collection.id(), cancel)?,
                tx.indexes(collection.id(), cancel)?,
            ),
            (Some(collection), None) => (
                orven_tx::DocumentSnapshot::new(reader, selection.pin())?
                    .active_schema(collection.id(), cancel)?,
                IndexSnapshot::new(reader, selection.pin().root())
                    .definitions(collection.id(), cancel)
                    .map_err(orven_tx::TransactionError::from)?,
            ),
            _ => (None, Vec::new()),
        };
        let bytes = 1024usize
            .saturating_add(
                indexes
                    .iter()
                    .map(IndexDefinition::memory_bytes)
                    .sum::<usize>(),
            )
            .saturating_add(
                schema
                    .as_ref()
                    .map(|s| s.encode().map(|bytes| bytes.len().saturating_mul(2)))
                    .transpose()?
                    .unwrap_or(0),
            );
        bound.script.arena().budget.charge(bytes, parsed.span())?;
        let snapshot = orven_tx::DocumentSnapshot::new(reader, selection.pin())?;
        let retained_time = if matches!(parsed.parsed(), P::DocumentRead(_) | P::DocumentExplain(_))
        {
            bound
                .supplied_cursor(statement)?
                .and_then(|c| c.pinned.as_ref())
                .map(|p| p.lifecycle_time.clone())
        } else {
            None
        };
        let lifecycle_time = match retained_time {
            Some(time) => time,
            None => Arc::new(if selection.historical() {
                snapshot.capture_historical_lifecycle_time(cancel)?
            } else {
                snapshot.capture_lifecycle_time(
                    &orven_tx::lifecycle::WallClock,
                    crate::lifecycle_context::wall_tracker(),
                    cancel,
                )?
            }),
        };
        Ok(Self {
            reader,
            directory: directory.pin.clone(),
            registry: registry.clone(),
            name: name.clone(),
            database,
            selection,
            collection,
            schema,
            indexes,
            lifecycle_time,
            session: bound.script.arena().budget.clone(),
            statement,
        })
    }
    pub fn root(&self) -> &TreeRoot {
        self.selection.pin().root()
    }
    pub(crate) fn with_reader<'new>(
        &self,
        reader: &'new TreeReader<'source, R>,
    ) -> PinnedCatalog<'new, 'source, R> {
        PinnedCatalog {
            reader,
            directory: self.directory.clone(),
            name: self.name.clone(),
            database: self.database.clone(),
            selection: self.selection.clone(),
            collection: self.collection.clone(),
            schema: self.schema.clone(),
            indexes: self.indexes.clone(),
            lifecycle_time: self.lifecycle_time.clone(),
            session: self.session.clone(),
            registry: self.registry.clone(),
            statement: self.statement,
        }
    }
    pub fn directory_root(&self) -> &TreeRoot {
        self.directory.root()
    }
    pub fn name(&self) -> &ResourceName {
        &self.name
    }
    pub fn database(&self) -> &DatabaseMetadata {
        &self.database
    }
    pub fn selection(&self) -> &PinnedSelection {
        &self.selection
    }
    pub fn collection(&self) -> Option<&CollectionMetadata> {
        self.collection.as_ref()
    }
    pub fn schema(&self) -> Option<&CollectionSchema> {
        self.schema.as_ref()
    }
    pub fn indexes(&self) -> &[IndexDefinition] {
        &self.indexes
    }
    pub fn reader(&self) -> &'reader TreeReader<'source, R> {
        self.reader
    }
    pub fn statement(&self) -> usize {
        self.statement
    }
    pub fn check(
        &self,
        bound: &BoundScript<'_, '_>,
        statement: usize,
    ) -> Result<(), ExecutionError> {
        if self.statement != statement || !self.session.same_session(&bound.script.arena().budget) {
            return Err(failure(ErrorCode::TransactionScope));
        }
        Ok(())
    }
}
impl<R: PageReader + ?Sized> BindingTypeResolver for PinnedCatalog<'_, '_, R> {
    fn field_type(&self, statement: usize, path: &FieldPath) -> Option<ValueType> {
        if statement != self.statement {
            return None;
        }
        if path.root() == PathRoot::Metadata {
            return Some(crate::lifecycle_context::metadata_type(path));
        }
        let [PathSegment::Field(name)] = path.segments() else {
            return None;
        };
        self.schema
            .as_ref()?
            .definition()
            .fields()
            .get(name.as_str())
            .map(|r| r.kind)
    }
}

impl BoundScript<'_, '_> {
    pub fn check_script<R: PageReader + ?Sized, D: PageReader + ?Sized>(
        &self,
        names: &NameResolution<'_, '_>,
        directory: &DirectoryCatalog<'_, '_, D>,
        source: (&TreeReader<'_, R>, &RootRegistry),
        cancel: &CancellationToken,
    ) -> Result<usize, ExecutionError> {
        self.validate_execution(cancel)?;
        let mut changes: std::collections::BTreeMap<
            (String, String),
            (Option<CollectionMetadata>, Option<CollectionSchema>),
        > = std::collections::BTreeMap::new();
        for (i, statement) in self.script.statements().iter().enumerate() {
            let mut pin = PinnedCatalog::resolve_inner(
                self,
                names,
                i + 1,
                directory,
                source,
                (None, true),
                cancel,
            )?;
            let branch = pin.name.branch().unwrap_or("").to_owned();
            if let Some(name) = pin.name.collection() {
                if let Some((collection, schema)) =
                    changes.get(&(branch.clone(), name.as_str().to_owned()))
                {
                    pin.collection = collection.clone();
                    pin.schema = schema.clone();
                }
                if pin.collection.is_none() {
                    return Err(CatalogError::Missing.into());
                }
            }
            self.operation_types(&pin, cancel)?;
            if let P::CollectionCreate(request) = statement.parsed() {
                let name = orven_catalog::CatalogName::new(self.string(request.name)?)?;
                let key = (branch.clone(), name.as_str().to_owned());
                if changes.get(&key).is_some_and(|(c, _)| c.is_some())
                    || CatalogView::new(source.0, pin.root())
                        .collection(CollectionSelector::Name(&name), cancel)?
                        .is_some()
                {
                    return Err(CatalogError::Duplicate.into());
                }
                let collection = CollectionMetadata::new(
                    pin.database.scope().clone(),
                    format!("cl_{:032x}", i + 1)
                        .parse()
                        .map_err(orven_core::Error::from)?,
                    name,
                    orven_core::Revision::from_bytes([1; 16]),
                    orven_core::clock::Timestamp::from_unix_micros(0),
                )?;
                changes.insert(key, (Some(collection), None));
            }
            if let Some(declaration) = statement.body().schema() {
                let mut definition = self.schema_definition(declaration, cancel)?;
                if statement.operation() == crate::Operation::SchemaDefine {
                    if pin.schema.is_some() || definition.version().get() != 1 {
                        return Err(CatalogError::Duplicate.into());
                    }
                } else {
                    let previous = pin.schema().ok_or(CatalogError::Missing)?;
                    definition = crate::catalog_dispatch::preserve_schema_rules(
                        definition,
                        previous.definition(),
                    )?;
                    if declaration
                        .if_version
                        .map(|id| self.natural(id, true))
                        .transpose()?
                        != Some(previous.identity().version().get())
                        || !definition
                            .compatibility_from(previous.definition())
                            .is_compatible()
                    {
                        return Err(failure(ErrorCode::PreconditionFailed));
                    }
                    if let Some(id) = declaration.if_revision
                        && self
                            .string(id)?
                            .parse::<orven_core::Revision>()
                            .map_err(|_| self.bad(id))?
                            != previous.identity().revision()
                    {
                        return Err(failure(ErrorCode::PreconditionFailed));
                    }
                }
                let collection = pin.collection.clone().ok_or(CatalogError::Missing)?;
                let schema = CollectionSchema::new(
                    &collection,
                    definition,
                    orven_core::Revision::from_bytes([1; 16]),
                )?;
                changes.insert(
                    (branch.clone(), collection.name().as_str().to_owned()),
                    (Some(collection), Some(schema)),
                );
            }
            if let P::IndexCreate(request) = statement.parsed() {
                self.native_index_fields(request, &pin)?;
            }
            if let P::CollectionDrop(request) = statement.parsed() {
                let collection = pin.collection().ok_or(CatalogError::Missing)?;
                if self
                    .string(request.if_revision)?
                    .parse::<orven_core::Revision>()
                    .map_err(|_| self.bad(request.if_revision))?
                    != collection.revision()
                {
                    return Err(failure(ErrorCode::PreconditionFailed));
                }
                changes.insert(
                    (branch, collection.name().as_str().to_owned()),
                    (None, None),
                );
            }
        }
        Ok(self.script.statements().len())
    }
}
