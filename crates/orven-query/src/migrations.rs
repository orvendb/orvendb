use crate::{
    ErrorCode, ExecutionContext, ExecutionError, Operation, ResourceName, execution_error::failure,
    parse_script,
};
use orven_core::cancellation::CancellationToken;
use std::{io::Read, path::Path};
pub struct MigrationSource {
    pub id: String,
    pub source: String,
}
pub struct Migration {
    id: String,
    source: String,
}
impl Migration {
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn fingerprint(&self) -> String {
        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(self.source.as_bytes());
        digest.iter().map(|b| format!("{b:02x}")).collect()
    }
    pub fn source(&self) -> &str {
        &self.source
    }
}
pub struct MigrationPlan {
    migrations: Vec<Migration>,
    scope: ResourceName,
}
fn valid_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    id.len() >= 6
        && id.len() <= 80
        && bytes
            .get(..4)
            .is_some_and(|p| p.iter().all(u8::is_ascii_digit) && p != b"0000")
        && bytes.get(4) == Some(&b'_')
        && bytes.get(5..).is_some_and(|s| {
            s.iter()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
        })
}
impl MigrationPlan {
    pub fn new(
        mut sources: Vec<MigrationSource>,
        context: &ExecutionContext,
        cancel: &CancellationToken,
    ) -> Result<Self, ExecutionError> {
        if sources.is_empty() || sources.len() > 256 {
            return Err(failure(ErrorCode::Limit));
        }
        sources.sort_by(|a, b| a.id.cmp(&b.id));
        let mut previous = None;
        let mut bytes = 0usize;
        let mut scope: Option<ResourceName> = None;
        let mut migrations = Vec::new();
        migrations.try_reserve_exact(sources.len())?;
        for input in sources {
            crate::lexer::check_cancel(cancel, 0)?;
            let ordinal = input
                .id
                .get(..4)
                .ok_or_else(|| failure(ErrorCode::InvalidArgument))?
                .to_owned();
            if !valid_id(&input.id) || previous.as_ref() == Some(&ordinal) {
                return Err(failure(ErrorCode::InvalidArgument));
            }
            previous = Some(ordinal);
            bytes = bytes.saturating_add(input.source.len());
            if bytes > 16_777_216 {
                return Err(failure(ErrorCode::Limit));
            }
            let script = parse_script(&input.source, cancel)?;
            let bound = script.bind(&[], cancel)?;
            bound.validate_execution(cancel)?;
            let names = context.resolve(&script, cancel)?;
            if script.statements().is_empty() {
                return Err(failure(ErrorCode::InvalidArgument));
            }
            for (index, statement) in script.statements().iter().enumerate() {
                if !matches!(
                    statement.operation(),
                    Operation::CollectionCreate
                        | Operation::CollectionDrop
                        | Operation::SchemaDefine
                        | Operation::SchemaAlter
                        | Operation::IndexCreate
                        | Operation::IndexDrop
                        | Operation::IndexRebuild
                ) || statement.using().is_some()
                {
                    return Err(failure(ErrorCode::ExecutionUnsupported));
                }
                let name = names
                    .get(index + 1)
                    .ok_or_else(|| failure(ErrorCode::ContextMissing))?;
                if let Some(first) = &scope {
                    if first.store() != name.store()
                        || first.namespace() != name.namespace()
                        || first.database() != name.database()
                        || first.branch() != name.branch()
                    {
                        return Err(failure(ErrorCode::TransactionScope));
                    }
                } else {
                    scope = Some(name.clone());
                }
            }
            migrations.push(Migration {
                id: input.id,
                source: input.source,
            });
        }
        Ok(Self {
            migrations,
            scope: scope.ok_or_else(|| failure(ErrorCode::InvalidArgument))?,
        })
    }
    pub fn from_directory(
        path: &Path,
        context: &ExecutionContext,
        cancel: &CancellationToken,
    ) -> Result<Self, ExecutionError> {
        let metadata = std::fs::symlink_metadata(path).map_err(orven_core::Error::from)?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(failure(ErrorCode::InvalidArgument));
        }
        let root = path.canonicalize().map_err(orven_core::Error::from)?;
        let mut sources = Vec::new();
        let mut total = 0usize;
        for entry in std::fs::read_dir(&root).map_err(orven_core::Error::from)? {
            crate::lexer::check_cancel(cancel, 0)?;
            let entry = entry.map_err(orven_core::Error::from)?;
            let metadata =
                std::fs::symlink_metadata(entry.path()).map_err(orven_core::Error::from)?;
            if sources.len() >= 256
                || !metadata.is_file()
                || metadata.file_type().is_symlink()
                || entry.path().extension().and_then(|s| s.to_str()) != Some("orvenql")
            {
                return Err(failure(ErrorCode::InvalidArgument));
            }
            let resolved = entry
                .path()
                .canonicalize()
                .map_err(orven_core::Error::from)?;
            if resolved.parent() != Some(root.as_path()) {
                return Err(failure(ErrorCode::InvalidArgument));
            }
            let id = entry
                .path()
                .file_stem()
                .and_then(|s| s.to_str())
                .ok_or_else(|| failure(ErrorCode::InvalidArgument))?
                .to_owned();
            if !valid_id(&id) {
                return Err(failure(ErrorCode::InvalidArgument));
            }
            let mut bytes = Vec::new();
            std::fs::File::open(resolved)
                .map_err(orven_core::Error::from)?
                .take(1_048_577)
                .read_to_end(&mut bytes)
                .map_err(orven_core::Error::from)?;
            total = total.saturating_add(bytes.len());
            if bytes.len() > 1_048_576 || total > 16_777_216 {
                return Err(failure(ErrorCode::Limit));
            }
            let source =
                String::from_utf8(bytes).map_err(|_| failure(ErrorCode::InvalidArgument))?;
            sources.try_reserve(1)?;
            sources.push(MigrationSource { id, source });
        }
        Self::new(sources, context, cancel)
    }
    pub fn migrations(&self) -> &[Migration] {
        &self.migrations
    }
    pub fn scope(&self) -> &ResourceName {
        &self.scope
    }
}
