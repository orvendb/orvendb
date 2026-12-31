use super::error::LocalError;
use orven_branch::{BranchCatalog, BranchIdentity, RootRegistry};
use orven_core::{
    ErrorKind, Revision,
    cancellation::CancellationToken,
    clock::{AuthoritativeClock, Timestamp},
    page::PageReader,
    scope::{BranchScope, DatabaseScope},
};
use orven_storage::{
    AllocationLimits, AllocationOwner, AppendAllocator, ControlFile, JournalFile, JournalId,
    PageSizeCandidate, SegmentLayout, StorageConfig, WritableStorage,
    tree::{AllocatorTreePages, EditLimits, LocalTreeRoot, TreeReader, TreeRoot},
};
use orven_tx::{
    Checkpoint, CheckpointStore, CommitReceipt, RecoveryLimits, Transaction,
    TransactionCoordinator,
    journal::{Journal, JournalHeader, JournalLimits},
};
use std::{
    collections::BTreeSet,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

pub const PAGES_PER_SEGMENT: u32 = 256;
pub const MAXIMUM_SEGMENTS: u32 = 512;
pub struct WallClock;
impl AuthoritativeClock for WallClock {
    fn sample(&self) -> orven_core::Result<Timestamp> {
        let duration = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| orven_core::Error::new(ErrorKind::InvalidInput))?;
        Ok(Timestamp::from_unix_micros(
            i64::try_from(duration.as_micros())
                .map_err(|_| orven_core::Error::new(ErrorKind::InvalidInput))?,
        ))
    }
}
pub fn revision() -> Result<Revision, LocalError> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes)
        .map_err(|_| LocalError::new(ErrorKind::Io, "could not generate an identity"))?;
    Ok(Revision::from_bytes(bytes))
}
pub fn with_store<T>(
    path: &Path,
    initialize: bool,
    action: impl FnOnce(&AppendAllocator<'_>) -> Result<T, LocalError>,
) -> Result<T, LocalError> {
    let (value, closed) = with_store_session(path, initialize, action)?;
    closed?;
    Ok(value)
}
pub fn with_store_reporting(
    path: &Path,
    initialize: bool,
    action: impl FnOnce(&AppendAllocator<'_>) -> Result<serde_json::Value, LocalError>,
) -> Result<serde_json::Value, LocalError> {
    let (mut value, closed) = with_store_session(path, initialize, action)?;
    if let Err(error) = closed {
        let close_error = serde_json::json!({"kind":error.kind().code(),"message":"Store cleanup failed; prior durable receipts remain valid. Reconcile outcomes before retrying.","automatic_retry":false});
        if let Some(output) = value.as_object_mut() {
            output.insert("success".into(), serde_json::Value::Bool(false));
            output.insert("store_close_error".into(), close_error);
        } else {
            value = serde_json::json!({"success":false,"prior_result":value,"store_close_error":close_error});
        }
    }
    Ok(value)
}
fn with_store_session<T>(
    path: &Path,
    initialize: bool,
    action: impl FnOnce(&AppendAllocator<'_>) -> Result<T, LocalError>,
) -> Result<(T, Result<(), LocalError>), LocalError> {
    let config = StorageConfig::new(
        path.join("engine"),
        4096,
        4_194_304,
        orven_core::durability::DurabilityMode::Synchronous,
    )
    .map_err(orven_core::Error::from)?;
    let workspace = config
        .directory()
        .parent()
        .ok_or_else(|| LocalError::input("invalid workspace location"))?;
    if initialize {
        match std::fs::symlink_metadata(workspace) {
            Ok(_) => {
                return Err(LocalError::new(
                    ErrorKind::Conflict,
                    "workspace already exists; choose a new --data-dir",
                ));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
            Err(_) => {
                return Err(LocalError::new(
                    ErrorKind::Io,
                    "could not inspect the selected workspace",
                ));
            }
        }
        private_fs::PrivateDir::ensure(workspace)
            .map_err(orven_storage::DirectoryError::Filesystem)?;
    }
    let _workspace = private_fs::PrivateDir::open(workspace)
        .map_err(orven_storage::DirectoryError::Filesystem)?;
    let mut storage = if initialize {
        WritableStorage::create(&config)?
    } else {
        WritableStorage::open(&config)?
    };
    let result = (|| {
        let allocator = AppendAllocator::open(
            &mut storage,
            SegmentLayout::new(PageSizeCandidate::KiB4, PAGES_PER_SEGMENT, MAXIMUM_SEGMENTS)?,
            AllocationLimits::new(536_870_912),
        )?;
        action(&allocator)
    })();
    let closed = storage
        .close()
        .map_err(orven_core::Error::from)
        .map_err(LocalError::from);
    result.map(|value| (value, closed))
}
pub fn checkpoints(allocator: &AppendAllocator<'_>) -> Result<Vec<Checkpoint>, LocalError> {
    let (_, controls) = allocator.control_store().inventory()?;
    let mut anchors = BTreeSet::new();
    for control in controls {
        if let ControlFile::Checkpoint { anchor, .. } = control {
            anchors.insert(anchor.to_bytes());
        }
    }
    if anchors.len() > 256 {
        return Err(LocalError::new(
            ErrorKind::ResourceExhausted,
            "local catalog limit is 256",
        ));
    }
    let mut result = Vec::new();
    result.try_reserve_exact(anchors.len())?;
    let mut scopes = BTreeSet::new();
    for anchor in anchors {
        let anchor = JournalId::from_bytes(anchor);
        let selection = CheckpointStore::new(allocator, anchor).load()?;
        let checkpoint = selection
            .selected()
            .ok_or_else(|| LocalError::new(ErrorKind::Corruption, "missing local checkpoint"))?;
        let scope = checkpoint.catalog_root().database();
        if !scopes.insert((
            scope.namespace.as_str().to_owned(),
            scope.database.as_str().to_owned(),
        )) {
            return Err(LocalError::new(
                ErrorKind::Corruption,
                "ambiguous database journal anchors",
            ));
        }
        result.push(checkpoint.clone());
    }
    Ok(result)
}
pub fn initialize_scope(
    allocator: &AppendAllocator<'_>,
    scope: &DatabaseScope,
) -> Result<BranchIdentity, LocalError> {
    let existing = checkpoints(allocator)?;
    if existing
        .iter()
        .any(|checkpoint| checkpoint.catalog_root().database() == scope)
    {
        return Err(LocalError::new(
            ErrorKind::Conflict,
            "database catalog already exists",
        ));
    }
    if existing.len() >= 256 {
        return Err(LocalError::new(
            ErrorKind::ResourceExhausted,
            "local catalog limit is 256",
        ));
    }
    let cancel = CancellationToken::default();
    let pages = AllocatorTreePages::new(allocator, scope.clone());
    let reader = TreeReader::new(
        &pages,
        allocator.store_id().clone(),
        scope.clone(),
        PageSizeCandidate::KiB4,
    );
    let empty = TreeRoot::new(
        allocator.store_id().clone(),
        scope.clone(),
        PageSizeCandidate::KiB4,
        LocalTreeRoot::empty(),
    );
    let catalog = BranchCatalog::open(&reader, &empty, &cancel)?;
    let owner = AllocationOwner {
        transaction: "local_initialize"
            .parse()
            .map_err(orven_core::Error::from)?,
        scope: BranchScope {
            database: scope.clone(),
            branch: "main".parse().map_err(orven_core::Error::from)?,
        },
    };
    let mut edit = catalog.edit(owner, EditLimits::default(), &cancel)?;
    let main = edit.initialize_main(revision()?, WallClock.sample()?, &cancel)?;
    let frozen = edit.freeze(allocator, &cancel)?;
    let catalog = BranchCatalog::open(&reader, frozen.root(), &cancel)?;
    let registry = RootRegistry::new(&catalog, &cancel)?;
    let native = allocator.create_journal()?;
    let anchor = native.id();
    let mut journal = Journal::create(
        native,
        JournalHeader::new(frozen.root().clone()),
        JournalLimits::default(),
    )?;
    CheckpointStore::new(allocator, anchor).create(&mut journal, &registry, allocator, &cancel)?;
    Ok(main)
}
pub struct Scope<'a, 'source, 'store, R: PageReader + ?Sized> {
    pub allocator: &'a AppendAllocator<'store>,
    pub reader: &'a TreeReader<'source, R>,
    pub registry: RootRegistry,
    pub journal: &'a mut Journal<JournalFile<'store>>,
    pub anchor: JournalId,
    pub cancel: CancellationToken,
}
impl<R: PageReader + ?Sized> Scope<'_, '_, '_, R> {
    pub fn coordinator(&self) -> Result<TransactionCoordinator, LocalError> {
        Ok(TransactionCoordinator::new(self.registry.clone(), 4)?)
    }
    pub fn branch(&self, name: &str) -> Result<BranchIdentity, LocalError> {
        let root = self.registry.root()?;
        let catalog = BranchCatalog::open(self.reader, &root, &self.cancel)?;
        Ok(catalog
            .resolve(
                root.database(),
                orven_branch::BranchSelector::Name(name),
                &self.cancel,
            )?
            .identity()
            .clone())
    }
    pub fn commit(
        &mut self,
        coordinator: &TransactionCoordinator,
        transaction: Transaction<'_, '_, R>,
    ) -> Result<CommitReceipt, LocalError> {
        Ok(self.journal.commit(
            coordinator
                .validate(
                    transaction.with_commit_clock(std::sync::Arc::new(WallClock)),
                    &self.cancel,
                )?
                .prepare(self.allocator, &self.cancel)?,
            self.allocator,
            &self.cancel,
        )?)
    }
    pub fn checkpoint(&mut self) -> Result<Checkpoint, LocalError> {
        Ok(CheckpointStore::new(self.allocator, self.anchor).rotate(
            self.journal,
            &self.registry,
            self.allocator,
            &self.cancel,
        )?)
    }
}
pub fn with_scope<T>(
    allocator: &AppendAllocator<'_>,
    database: &DatabaseScope,
    action: impl FnOnce(&mut Scope<'_, '_, '_, AllocatorTreePages<'_, '_>>) -> Result<T, LocalError>,
) -> Result<T, LocalError> {
    let checkpoint = checkpoints(allocator)?
        .into_iter()
        .find(|checkpoint| checkpoint.catalog_root().database() == database)
        .ok_or_else(|| {
            LocalError::missing(
                "local database catalog is missing; initialize a new disposable store",
            )
        })?;
    let cancel = CancellationToken::default();
    let (mut journal, _) = Journal::recover(
        allocator.open_journal(checkpoint.journal())?,
        checkpoint.journal_header(),
        JournalLimits::default(),
    )?;
    let recovered = journal.recover_state(
        Some(&checkpoint),
        allocator,
        RecoveryLimits::default(),
        &cancel,
        |_| {},
    )?;
    let registry = recovered.registry(allocator)?;
    let pages = AllocatorTreePages::new(allocator, database.clone());
    let reader = TreeReader::new(
        &pages,
        allocator.store_id().clone(),
        database.clone(),
        PageSizeCandidate::KiB4,
    );
    action(&mut Scope {
        allocator,
        reader: &reader,
        registry,
        journal: &mut journal,
        anchor: checkpoint.anchor(),
        cancel,
    })
}
