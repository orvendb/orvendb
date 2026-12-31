use crate::{
    DirectoryCatalog, ErrorCode, ExecutionContext, ExecutionError, Migration, MigrationPlan,
    PinnedCatalog, ScriptRuntime, execution_error::failure,
};
use orven_catalog::{RootKey, RootKind};
use orven_core::{cancellation::CancellationToken, page::PageReader, value::DocumentValue as V};
use orven_document::{ValueLimits, decode_value, encode_value};
use orven_tx::{Transaction, journal::JournalIo};
use serde::Serialize;
use std::collections::BTreeMap;
#[derive(Clone, Serialize)]
pub struct MigrationRecord {
    pub id: String,
    pub fingerprint: String,
    pub source_bytes: u64,
    pub transaction: String,
}
pub enum MigrationStage<'reader, 'source, R: PageReader + ?Sized> {
    AlreadyApplied(MigrationRecord),
    Pending {
        transaction: Box<Transaction<'reader, 'source, R>>,
        record: MigrationRecord,
    },
}
fn root() -> Result<RootKey, ExecutionError> {
    Ok(RootKey::new(RootKind::Internal, "orvenql_migrations_v1")?)
}
fn key(id: &str) -> Vec<u8> {
    let mut key = vec![b'M'];
    key.extend_from_slice(id.as_bytes());
    key
}
impl MigrationRecord {
    fn encode(&self) -> Result<Vec<u8>, ExecutionError> {
        Ok(encode_value(
            &V::Object(BTreeMap::from([
                ("format".into(), V::Unsigned(1)),
                ("id".into(), V::String(self.id.clone())),
                ("fingerprint".into(), V::String(self.fingerprint.clone())),
                ("source_bytes".into(), V::Unsigned(self.source_bytes)),
                ("transaction".into(), V::String(self.transaction.clone())),
            ])),
            ValueLimits::default(),
        )?)
    }
    fn decode(bytes: &[u8]) -> Result<Self, ExecutionError> {
        let invalid = || ExecutionError::from(orven_document::DocumentError::Encoding);
        let V::Object(fields) = decode_value(bytes, ValueLimits::default())? else {
            return Err(invalid());
        };
        let (
            Some(V::Unsigned(1)),
            Some(V::String(id)),
            Some(V::String(fingerprint)),
            Some(V::Unsigned(source_bytes)),
            Some(V::String(transaction)),
        ) = (
            fields.get("format"),
            fields.get("id"),
            fields.get("fingerprint"),
            fields.get("source_bytes"),
            fields.get("transaction"),
        )
        else {
            return Err(invalid());
        };
        if fields.len() != 5
            || fingerprint.len() != 64
            || !fingerprint
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            || *source_bytes > 1_048_576
            || transaction
                .parse::<orven_core::identifier::TransactionId>()
                .is_err()
        {
            return Err(invalid());
        }
        Ok(Self {
            id: id.clone(),
            fingerprint: fingerprint.clone(),
            source_bytes: *source_bytes,
            transaction: transaction.clone(),
        })
    }
    fn check(&self, migration: &Migration) -> Result<(), ExecutionError> {
        if self.id != migration.id()
            || self.fingerprint != migration.fingerprint()
            || self.source_bytes != migration.source().len() as u64
        {
            return Err(failure(ErrorCode::PreconditionFailed));
        }
        Ok(())
    }
}
fn read_record<R: PageReader + ?Sized>(
    tx: &mut Transaction<'_, '_, R>,
    migration: &Migration,
    cancel: &CancellationToken,
) -> Result<Option<MigrationRecord>, ExecutionError> {
    let record = tx
        .read_bytes(&root()?, &key(migration.id()), 2048, cancel)?
        .map(|bytes| MigrationRecord::decode(&bytes))
        .transpose()?;
    if let Some(record) = &record {
        record.check(migration)?;
    }
    Ok(record)
}
impl MigrationPlan {
    pub fn inspect<
        'reader,
        'source,
        R: PageReader + ?Sized,
        D: PageReader + ?Sized,
        I: JournalIo,
    >(
        &self,
        index: usize,
        context: &ExecutionContext,
        directory: &DirectoryCatalog<'_, '_, D>,
        runtime: &mut ScriptRuntime<'reader, 'source, '_, '_, R, I>,
        cancel: &CancellationToken,
    ) -> Result<Option<MigrationRecord>, ExecutionError> {
        let migration = self
            .migrations()
            .get(index)
            .ok_or_else(|| failure(ErrorCode::InvalidArgument))?;
        let script = crate::parse_script(migration.source(), cancel)?;
        let bound = script.bind(&[], cancel)?;
        let names = context.resolve(&script, cancel)?;
        if !runtime.coordinator.uses_registry(runtime.registry) {
            return Err(failure(ErrorCode::TransactionScope));
        }
        for n in 1..=script.statements().len() {
            let name = names
                .get(n)
                .ok_or_else(|| failure(ErrorCode::ContextMissing))?;
            if self.scope().store() != name.store()
                || self.scope().namespace() != name.namespace()
                || self.scope().database() != name.database()
                || self.scope().branch() != name.branch()
            {
                return Err(failure(ErrorCode::TransactionScope));
            }
        }

        let pin = PinnedCatalog::resolve_ledger(
            &bound,
            &names,
            directory,
            (runtime.reader, runtime.registry),
            cancel,
        )?;
        let mut tx = runtime.coordinator.begin(
            runtime.reader,
            pin.selection().branch(),
            orven_tx::TransactionAccess::ReadOnly,
            orven_tx::TransactionLimits::default(),
            runtime.clock.as_ref(),
            cancel,
        )?;
        if !tx.snapshot_root().same_version(pin.root()) {
            return Err(orven_tx::TransactionError::StaleHead.into());
        }
        let record = read_record(&mut tx, migration, cancel)?;
        tx.abort()?;
        Ok(record)
    }
    pub fn stage<'reader, 'source, R: PageReader + ?Sized, D: PageReader + ?Sized, I: JournalIo>(
        &self,
        index: usize,
        context: &ExecutionContext,
        directory: &DirectoryCatalog<'_, '_, D>,
        runtime: &mut ScriptRuntime<'reader, 'source, '_, '_, R, I>,
        cancel: &CancellationToken,
    ) -> Result<MigrationStage<'reader, 'source, R>, ExecutionError> {
        let migration = self
            .migrations()
            .get(index)
            .ok_or_else(|| failure(ErrorCode::InvalidArgument))?;
        let script = crate::parse_script(migration.source(), cancel)?;
        let bound = script.bind(&[], cancel)?;
        let names = context.resolve(&script, cancel)?;
        if !runtime.coordinator.uses_registry(runtime.registry) {
            return Err(failure(ErrorCode::TransactionScope));
        }
        for n in 1..=script.statements().len() {
            let name = names
                .get(n)
                .ok_or_else(|| failure(ErrorCode::ContextMissing))?;
            if self.scope().store() != name.store()
                || self.scope().namespace() != name.namespace()
                || self.scope().database() != name.database()
                || self.scope().branch() != name.branch()
            {
                return Err(failure(ErrorCode::TransactionScope));
            }
        }

        let name = names
            .get(1)
            .ok_or_else(|| failure(ErrorCode::ContextMissing))?;
        if self.scope().store() != name.store()
            || self.scope().namespace() != name.namespace()
            || self.scope().database() != name.database()
            || self.scope().branch() != name.branch()
        {
            return Err(failure(ErrorCode::TransactionScope));
        }
        let pin = PinnedCatalog::resolve_ledger(
            &bound,
            &names,
            directory,
            (runtime.reader, runtime.registry),
            cancel,
        )?;
        let mut tx = pin.begin_write(
            runtime.coordinator,
            orven_tx::TransactionLimits::default(),
            runtime.clock.as_ref(),
            cancel,
        )?;
        if let Some(record) = read_record(&mut tx, migration, cancel)? {
            tx.abort()?;
            return Ok(MigrationStage::AlreadyApplied(record));
        }
        for previous in self.migrations().iter().take(index) {
            if read_record(&mut tx, previous, cancel)?.is_none() {
                return Err(failure(ErrorCode::PreconditionFailed));
            }
        }
        if let Some(last) = tx.read_bytes(&root()?, b"last", 80, cancel)?
            && last.get(..4).is_none_or(|last| {
                migration
                    .id()
                    .as_bytes()
                    .get(..4)
                    .is_none_or(|current| current <= last)
            })
        {
            return Err(failure(ErrorCode::PreconditionFailed));
        }
        for number in 1..=script.statements().len() {
            let pinned = PinnedCatalog::resolve_staged(
                &bound,
                &names,
                number,
                directory,
                (runtime.reader, runtime.registry),
                &mut tx,
                cancel,
            )?;
            let (next, _) = bound.stage_catalog(&pinned, tx, cancel)?;
            tx = next;
        }
        let record = MigrationRecord {
            id: migration.id().into(),
            fingerprint: migration.fingerprint(),
            source_bytes: migration.source().len() as u64,
            transaction: tx.identity().id().as_str().into(),
        };
        tx.stage(
            &root()?,
            &key(migration.id()),
            Some(&record.encode()?),
            cancel,
        )?;
        tx.stage(&root()?, b"last", Some(migration.id().as_bytes()), cancel)?;
        Ok(MigrationStage::Pending {
            transaction: Box::new(tx),
            record,
        })
    }
}
