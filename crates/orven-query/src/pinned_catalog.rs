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
            None,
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
            Some(transaction),
            cancel,
        )
    }
    fn resolve_inner<D: PageReader + ?Sized>(
        bound: &BoundScript<'_, '_>,
        names: &NameResolution<'_, '_>,
        statement: usize,
        directory: &DirectoryCatalog<'_, '_, D>,
        source: (&'reader TreeReader<'source, R>, &RootRegistry),
        mut transaction: Option<&mut orven_tx::Transaction<'_, '_, R>>,
        cancel: &CancellationToken,
    ) -> Result<Self, ExecutionError> {
        let (reader, registry) = source;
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
        let selection = if let P::BranchCreate(request) = parsed.parsed() {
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
        let collection = match name.collection() {
            Some(name) => Some(
                match transaction.as_deref_mut() {
                    Some(tx) => tx.collection(CollectionSelector::Name(name), cancel)?,
                    None => CatalogView::new(reader, selection.pin().root())
                        .collection(CollectionSelector::Name(name), cancel)?,
                }
                .ok_or(CatalogError::Missing)?,
            ),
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
            session: bound.script.arena().budget.clone(),
            statement,
        })
    }
    pub fn root(&self) -> &TreeRoot {
        self.selection.pin().root()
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
            return Some(ValueType::String);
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
