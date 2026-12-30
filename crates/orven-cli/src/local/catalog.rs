use super::{
    args::{BranchCommand, CollectionCommand, DatabaseCommand, NamespaceCommand},
    error::LocalError,
    runtime::{Scope, WallClock, initialize_scope, revision, with_scope},
};
use orven_branch::BranchCatalog;
use orven_catalog::{
    CatalogName, CatalogView, CollectionMetadata, CollectionSelector, DatabaseMetadata,
    directory_scope,
};
use orven_core::{ErrorKind, clock::AuthoritativeClock, identifier::NamespaceId, page::PageReader};
use orven_storage::{
    AllocationOwner, AppendAllocator,
    tree::{AllocatorTreePages, EditLimits},
};
use orven_tx::{TransactionAccess, TransactionLimits};
use serde_json::{Value, json};

pub struct ScopePath {
    pub namespace: NamespaceId,
    pub database: CatalogName,
    pub branch: String,
    pub collection: Option<CatalogName>,
}
impl ScopePath {
    pub fn parse(path: &str, depth: usize) -> Result<Self, LocalError> {
        if path.len() > 1024 {
            return Err(LocalError::input("scope path is too long"));
        }
        let parts: Vec<_> = path.split('/').take(6).collect();
        if parts.iter().any(|part| part.is_empty()) {
            return Err(LocalError::input("scope path contains an empty component"));
        }
        let (namespace, parts) = if parts.len() == depth + 1 {
            (
                parts
                    .first()
                    .copied()
                    .ok_or_else(|| LocalError::input("invalid scope path"))?,
                parts
                    .get(1..)
                    .ok_or_else(|| LocalError::input("invalid scope path"))?,
            )
        } else if parts.len() == depth {
            ("dev", parts.as_slice())
        } else {
            return Err(LocalError::input(
                "expected [namespace/]database[/branch[/collection]]",
            ));
        };
        let namespace: NamespaceId = namespace.parse().map_err(orven_core::Error::from)?;
        CatalogName::new(namespace.as_str())?;
        let database = CatalogName::new(
            parts
                .first()
                .copied()
                .ok_or_else(|| LocalError::input("database name is required"))?,
        )?;
        let branch = parts.get(1).copied().unwrap_or("main").to_owned();
        orven_branch::validate_branch_name(&branch)?;
        let collection = parts
            .get(2)
            .map(|name| CatalogName::new(name))
            .transpose()?;
        Ok(Self {
            namespace,
            database,
            branch,
            collection,
        })
    }
    pub fn collection_name(&self) -> Result<&CatalogName, LocalError> {
        self.collection
            .as_ref()
            .ok_or_else(|| LocalError::input("collection name is required"))
    }
}
pub fn with_database<T>(
    allocator: &AppendAllocator<'_>,
    path: &ScopePath,
    action: impl FnOnce(&mut Scope<'_, '_, '_, AllocatorTreePages<'_, '_>>) -> Result<T, LocalError>,
) -> Result<T, LocalError> {
    let metadata = with_scope(allocator, &directory_scope()?, |scope| {
        let main = scope.branch("main")?;
        let pin = scope.registry.pin_reader(&main, &scope.cancel)?;
        CatalogView::new(scope.reader, pin.root())
            .database(&path.namespace, &path.database, &scope.cancel)?
            .ok_or_else(|| LocalError::missing("database does not exist in the selected namespace"))
    })?;
    with_scope(allocator, metadata.scope(), action)
}
pub fn database_json(metadata: &DatabaseMetadata) -> Value {
    json!({"namespace":metadata.scope().namespace.as_str(),"name":metadata.name().as_str(),"id":metadata.scope().database.as_str(),"revision":metadata.revision().to_string()})
}
pub fn collection_json(metadata: &CollectionMetadata) -> Value {
    json!({"name":metadata.name().as_str(),"id":metadata.id().as_str(),"revision":metadata.revision().to_string()})
}
fn listing_bound(values: &[Value]) -> Result<(), LocalError> {
    if values.len() > 1024 {
        return Err(LocalError::new(
            ErrorKind::ResourceExhausted,
            "local listings are limited to 1024 entries",
        ));
    }
    Ok(())
}
pub fn validate_database_links(
    allocator: &AppendAllocator<'_>,
    checkpoints: &[orven_tx::Checkpoint],
) -> Result<(), LocalError> {
    with_scope(allocator, &directory_scope()?, |scope| {
        let main = scope.branch("main")?;
        let pin = scope.registry.pin_reader(&main, &scope.cancel)?;
        let view = CatalogView::new(scope.reader, pin.root());
        let mut cursor = None;
        let mut examined = 0usize;
        loop {
            let namespaces = view.namespaces(128, cursor.as_ref(), &scope.cancel)?;
            for namespace in namespaces.entries() {
                examined += 1;
                if examined > 1024 {
                    return Err(LocalError::new(
                        ErrorKind::ResourceExhausted,
                        "local directory validation is limited to 1024 namespaces",
                    ));
                }
                let mut databases_cursor = None;
                let mut database_count = 0usize;
                loop {
                    let databases = view.databases(
                        namespace.id(),
                        128,
                        databases_cursor.as_ref(),
                        &scope.cancel,
                    )?;
                    database_count += databases.entries().len();
                    if database_count > 256 {
                        return Err(LocalError::new(
                            ErrorKind::ResourceExhausted,
                            "local catalog limit is 256",
                        ));
                    }
                    for database in databases.entries() {
                        if !checkpoints.iter().any(|checkpoint| {
                            checkpoint.catalog_root().database() == database.scope()
                        }) {
                            return Err(LocalError::new(
                                ErrorKind::Corruption,
                                "a database directory entry has no recoverable catalog checkpoint",
                            ));
                        }
                    }
                    databases_cursor = databases.next_cursor().cloned();
                    if databases_cursor.is_none() {
                        break;
                    }
                }
            }
            cursor = namespaces.next_cursor().cloned();
            if cursor.is_none() {
                break;
            }
        }
        Ok(())
    })
}
pub fn namespace(
    allocator: &AppendAllocator<'_>,
    command: &NamespaceCommand,
) -> Result<Value, LocalError> {
    with_scope(allocator, &directory_scope()?, |scope| {
        let main = scope.branch("main")?;
        match command {
            NamespaceCommand::Create { name } => {
                let coordinator = scope.coordinator()?;
                let tx = coordinator.begin(
                    scope.reader,
                    &main,
                    TransactionAccess::ReadWrite,
                    TransactionLimits::default(),
                    &WallClock,
                    &scope.cancel,
                )?;
                let (tx, namespace) = tx.create_namespace(
                    name.parse().map_err(orven_core::Error::from)?,
                    &scope.cancel,
                )?;
                let receipt = scope.commit(&coordinator, tx)?;
                Ok(
                    json!({"namespace":namespace.id().as_str(),"revision":namespace.revision().to_string(),"commit_sequence":receipt.commit_sequence().get()}),
                )
            }
            NamespaceCommand::List => {
                let pin = scope.registry.pin_reader(&main, &scope.cancel)?;
                let view = CatalogView::new(scope.reader, pin.root());
                let mut result = Vec::new();
                let mut cursor = None;
                loop {
                    let page = view.namespaces(128, cursor.as_ref(), &scope.cancel)?;
                    for item in page.entries() {
                        result.push(json!({"name":item.id().as_str(),"revision":item.revision().to_string()}));
                    }
                    listing_bound(&result)?;
                    cursor = page.next_cursor().cloned();
                    if cursor.is_none() {
                        break;
                    }
                }
                Ok(json!({"namespaces":result}))
            }
        }
    })
}
pub fn database(
    allocator: &AppendAllocator<'_>,
    command: &DatabaseCommand,
) -> Result<Value, LocalError> {
    with_scope(allocator, &directory_scope()?, |scope| {
        let main = scope.branch("main")?;
        match command {
            DatabaseCommand::Create { path } => {
                let path = ScopePath::parse(path, 1)?;
                let coordinator = scope.coordinator()?;
                let tx = coordinator.begin(
                    scope.reader,
                    &main,
                    TransactionAccess::ReadWrite,
                    TransactionLimits::default(),
                    &WallClock,
                    &scope.cancel,
                )?;
                let (tx, metadata) =
                    tx.create_database(&path.namespace, path.database, &scope.cancel)?;
                let branch = initialize_scope(allocator, metadata.scope())?;
                let receipt = scope.commit(&coordinator, tx)?;
                Ok(
                    json!({"database":database_json(&metadata),"main_branch_id":branch.id().as_str(),"commit_sequence":receipt.commit_sequence().get()}),
                )
            }
            DatabaseCommand::List { namespace } => {
                let namespace: NamespaceId = namespace.parse().map_err(orven_core::Error::from)?;
                CatalogName::new(namespace.as_str())?;
                let pin = scope.registry.pin_reader(&main, &scope.cancel)?;
                let view = CatalogView::new(scope.reader, pin.root());
                if view.namespace(&namespace, &scope.cancel)?.is_none() {
                    return Err(LocalError::missing("namespace does not exist"));
                }
                let mut result = Vec::new();
                let mut cursor = None;
                loop {
                    let page = view.databases(&namespace, 128, cursor.as_ref(), &scope.cancel)?;
                    for metadata in page.entries() {
                        result.push(database_json(metadata));
                    }
                    listing_bound(&result)?;
                    cursor = page.next_cursor().cloned();
                    if cursor.is_none() {
                        break;
                    }
                }
                Ok(json!({"namespace":namespace.as_str(),"databases":result}))
            }
        }
    })
}
pub fn collection(
    allocator: &AppendAllocator<'_>,
    command: &CollectionCommand,
) -> Result<Value, LocalError> {
    let path = match command {
        CollectionCommand::Create { path } => ScopePath::parse(path, 3)?,
        CollectionCommand::List { path } => ScopePath::parse(path, 2)?,
    };
    with_database(allocator, &path, |scope| {
        let branch = scope.branch(&path.branch)?;
        match command {
            CollectionCommand::Create { .. } => {
                let coordinator = scope.coordinator()?;
                let tx = coordinator.begin(
                    scope.reader,
                    &branch,
                    TransactionAccess::ReadWrite,
                    TransactionLimits::default(),
                    &WallClock,
                    &scope.cancel,
                )?;
                let (tx, metadata) =
                    tx.create_collection(path.collection_name()?.clone(), &scope.cancel)?;
                let receipt = scope.commit(&coordinator, tx)?;
                Ok(
                    json!({"collection":collection_json(&metadata),"branch":path.branch,"commit_sequence":receipt.commit_sequence().get()}),
                )
            }
            CollectionCommand::List { .. } => {
                let pin = scope.registry.pin_reader(&branch, &scope.cancel)?;
                let view = CatalogView::new(scope.reader, pin.root());
                let mut result = Vec::new();
                let mut cursor = None;
                loop {
                    let page = view.collections(128, cursor.as_ref(), &scope.cancel)?;
                    for metadata in page.entries() {
                        result.push(collection_json(metadata));
                    }
                    listing_bound(&result)?;
                    cursor = page.next_cursor().cloned();
                    if cursor.is_none() {
                        break;
                    }
                }
                Ok(json!({"branch":path.branch,"collections":result}))
            }
        }
    })
}
pub fn branch(
    allocator: &AppendAllocator<'_>,
    command: &BranchCommand,
) -> Result<Value, LocalError> {
    let path = match command {
        BranchCommand::Fork { path, .. } => ScopePath::parse(path, 2)?,
        BranchCommand::List { path } => ScopePath::parse(path, 1)?,
    };
    with_database(allocator, &path, |scope| {
        let root = scope.registry.root()?;
        let catalog = BranchCatalog::open(scope.reader, &root, &scope.cancel)?;
        match command {
            BranchCommand::Fork { name, .. } => {
                orven_branch::validate_branch_name(name)?;
                let branches = catalog.list(root.database(), 1024, None, &scope.cancel)?;
                if branches.entries().len() >= 1024 || branches.next_cursor().is_some() {
                    return Err(LocalError::new(
                        ErrorKind::ResourceExhausted,
                        "local branching is limited to 1024 branches per database",
                    ));
                }
                let source = scope.branch(&path.branch)?;
                let owner = AllocationOwner {
                    transaction: format!("local_{}", revision()?)
                        .parse()
                        .map_err(orven_core::Error::from)?,
                    scope: orven_core::scope::BranchScope {
                        database: source.database().clone(),
                        branch: source.id().clone(),
                    },
                };
                let mut edit = catalog.edit(owner, EditLimits::default(), &scope.cancel)?;
                let snapshot = edit.create_snapshot(&source, &scope.cancel)?;
                let fork = edit.fork_selected(
                    &source,
                    snapshot.reference(),
                    name,
                    WallClock.sample()?,
                    &scope.cancel,
                )?;
                let prepared = edit.prepare(scope.allocator, &scope.cancel)?;
                let receipt = scope.journal.commit_catalog_additions(
                    prepared,
                    &scope.registry,
                    scope.allocator,
                    WallClock.sample()?,
                    &scope.cancel,
                )?;
                Ok(
                    json!({"name":name,"id":fork.id().as_str(),"source":path.branch,"base_revision":snapshot.reference().revision.to_string(),"commit_sequence":receipt.commit_sequence().get()}),
                )
            }
            BranchCommand::List { .. } => {
                let mut result = Vec::new();
                let mut cursor = None;
                loop {
                    let page =
                        catalog.list(root.database(), 128, cursor.as_ref(), &scope.cancel)?;
                    for entry in page.entries() {
                        result.push(json!({"name":entry.name(),"id":entry.metadata().identity().id().as_str(),"revision":entry.metadata().head().revision().to_string(),"state":format!("{:?}",entry.metadata().state())}));
                    }
                    listing_bound(&result)?;
                    cursor = page.next_cursor().cloned();
                    if cursor.is_none() {
                        break;
                    }
                }
                Ok(json!({"branches":result}))
            }
        }
    })
}
pub fn selected_collection<R: PageReader + ?Sized>(
    scope: &Scope<'_, '_, '_, R>,
    branch: &orven_branch::BranchIdentity,
    path: &ScopePath,
) -> Result<CollectionMetadata, LocalError> {
    let pin = scope.registry.pin_reader(branch, &scope.cancel)?;
    CatalogView::new(scope.reader, pin.root())
        .collection(
            CollectionSelector::Name(path.collection_name()?),
            &scope.cancel,
        )?
        .ok_or_else(|| LocalError::missing("collection does not exist on the selected branch"))
}
