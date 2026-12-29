use std::error::Error as StdError;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use orven_core::durability::DurabilityMode;
use orven_core::{Error, ErrorKind};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PageSizeCandidate {
    KiB4,
    KiB8,
    KiB16,
}

impl PageSizeCandidate {
    pub const fn bytes(self) -> u64 {
        match self {
            Self::KiB4 => 4_096,
            Self::KiB8 => 8_192,
            Self::KiB16 => 16_384,
        }
    }
}

impl TryFrom<u64> for PageSizeCandidate {
    type Error = StorageConfigError;

    fn try_from(bytes: u64) -> Result<Self, Self::Error> {
        match bytes {
            4_096 => Ok(Self::KiB4),
            8_192 => Ok(Self::KiB8),
            16_384 => Ok(Self::KiB16),
            _ => Err(StorageConfigError::InvalidPageSize),
        }
    }
}

#[derive(Clone)]
pub struct StorageConfig {
    directory: PathBuf,
    page_size: PageSizeCandidate,
    cache_budget_bytes: u64,
    durability: DurabilityMode,
}

impl StorageConfig {
    pub fn new(
        directory: PathBuf,
        page_size_bytes: u64,
        cache_budget_bytes: u64,
        durability: DurabilityMode,
    ) -> Result<Self, StorageConfigError> {
        let page_size = PageSizeCandidate::try_from(page_size_bytes)?;
        if cache_budget_bytes < page_size.bytes() || isize::try_from(cache_budget_bytes).is_err() {
            return Err(StorageConfigError::InvalidCacheBudget);
        }
        let directory = validate_directory(&directory)?;
        Ok(Self {
            directory,
            page_size,
            cache_budget_bytes,
            durability,
        })
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    pub const fn page_size_candidate(&self) -> PageSizeCandidate {
        self.page_size
    }

    pub const fn cache_budget_bytes(&self) -> u64 {
        self.cache_budget_bytes
    }

    pub const fn durability(&self) -> DurabilityMode {
        self.durability
    }
}

impl fmt::Debug for StorageConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StorageConfig")
            .field("directory", &"[redacted]")
            .field("page_size_candidate", &self.page_size)
            .field("cache_budget_bytes", &self.cache_budget_bytes)
            .field("requested_durability", &self.durability)
            .finish()
    }
}

fn validate_directory(path: &Path) -> Result<PathBuf, StorageConfigError> {
    let invalid = || StorageConfigError::InvalidDirectory;
    let text = path.to_str().ok_or_else(invalid)?;
    if text.is_empty() || text.bytes().any(|byte| byte.is_ascii_control()) {
        return Err(invalid());
    }
    let mut has_normal_component = false;
    for component in path.components() {
        match component {
            Component::ParentDir => return Err(invalid()),
            #[cfg(windows)]
            Component::Prefix(prefix)
                if !matches!(
                    prefix.kind(),
                    std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)
                ) =>
            {
                return Err(invalid());
            }
            Component::Normal(name) => {
                has_normal_component = true;
                #[cfg(windows)]
                {
                    let name = name.to_str().ok_or_else(invalid)?;
                    let stem = name
                        .split('.')
                        .next()
                        .ok_or_else(invalid)?
                        .to_ascii_uppercase();
                    if name.ends_with(['.', ' '])
                        || name.contains(['<', '>', ':', '"', '|', '?', '*'])
                        || matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
                        || (stem.len() == 4
                            && (stem.starts_with("COM") || stem.starts_with("LPT"))
                            && stem
                                .as_bytes()
                                .last()
                                .is_some_and(|byte| (b'1'..=b'9').contains(byte)))
                    {
                        return Err(invalid());
                    }
                }
                #[cfg(not(windows))]
                let _ = name;
            }
            _ => {}
        }
    }
    if !has_normal_component || (path.has_root() && !path.is_absolute()) {
        return Err(invalid());
    }
    #[cfg(windows)]
    if path
        .components()
        .any(|part| matches!(part, Component::Prefix(_)))
        && !path.is_absolute()
    {
        return Err(invalid());
    }
    let absolute = if path.is_absolute() {
        path.to_owned()
    } else {
        std::env::current_dir()
            .map_err(|error| StorageConfigError::DirectoryInspection(error.kind()))?
            .join(path)
    };
    let normalized: PathBuf = absolute
        .components()
        .filter(|component| !matches!(component, Component::CurDir))
        .collect();
    for ancestor in normalized.ancestors() {
        match fs::symlink_metadata(ancestor) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
            Ok(_) => return Err(invalid()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(StorageConfigError::DirectoryInspection(error.kind())),
        }
    }
    Ok(normalized)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StorageConfigError {
    InvalidPageSize,
    InvalidDirectory,
    InvalidCacheBudget,
    DirectoryInspection(io::ErrorKind),
}

impl StorageConfigError {
    pub const fn kind(self) -> ErrorKind {
        match self {
            Self::DirectoryInspection(_) => ErrorKind::Io,
            _ => ErrorKind::InvalidInput,
        }
    }
}

impl fmt::Display for StorageConfigError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPageSize => formatter.write_str("invalid storage page-size candidate"),
            Self::InvalidDirectory => formatter.write_str("invalid storage data directory"),
            Self::InvalidCacheBudget => formatter.write_str("invalid storage cache budget"),
            Self::DirectoryInspection(kind) => {
                write!(formatter, "storage directory inspection failed: {kind}")
            }
        }
    }
}

impl StdError for StorageConfigError {}

impl From<StorageConfigError> for Error {
    fn from(source: StorageConfigError) -> Self {
        Self::with_source(source.kind(), source)
    }
}
