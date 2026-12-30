use std::collections::BTreeSet;
use std::error::Error as StdError;
use std::ffi::OsString;
use std::fmt;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

use orven_core::ErrorKind;
use orven_core::budget::BudgetLimits;
use orven_core::durability::DurabilityMode;
use orven_storage::{StorageConfig, StorageConfigError};
use serde::Deserialize;

pub const MAX_CONFIG_BYTES: usize = 65_536;

#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub data_dir: PathBuf,
    pub request_timeout_ms: u64,
    pub storage_budget_bytes: u64,
    pub memory_budget_bytes: u64,
    pub execution_budget_units: u64,
    pub max_branches: u64,
    pub max_transactions: u64,
    pub page_size_bytes: u64,
    pub page_cache_bytes: u64,
    pub durability: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            data_dir: PathBuf::from("./data"),
            request_timeout_ms: 30_000,
            storage_budget_bytes: 536_870_912,
            memory_budget_bytes: 67_108_864,
            execution_budget_units: 1_000_000,
            max_branches: 100,
            max_transactions: 32,
            page_size_bytes: 4_096,
            page_cache_bytes: 16_777_216,
            durability: "synchronous".to_owned(),
        }
    }
}

impl fmt::Debug for Config {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Config([redacted])")
    }
}

impl Config {
    pub fn decode(source: &str) -> Result<Self, ConfigError> {
        if source.len() > MAX_CONFIG_BYTES {
            return Err(ConfigError::TooLarge);
        }
        toml::from_str(source).map_err(|_| ConfigError::InvalidDocument)
    }

    pub fn read(reader: impl Read) -> Result<Self, ConfigError> {
        let maximum = u64::try_from(MAX_CONFIG_BYTES).map_err(|_| ConfigError::TooLarge)?;
        let mut source = String::new();
        reader
            .take(maximum + 1)
            .read_to_string(&mut source)
            .map_err(|error| {
                if error.kind() == io::ErrorKind::InvalidData {
                    ConfigError::InvalidDocument
                } else {
                    ConfigError::Read(error.kind())
                }
            })?;
        Self::decode(&source)
    }

    pub fn from_path(path: &Path) -> Result<Self, ConfigError> {
        let file = File::open(path).map_err(|error| ConfigError::Read(error.kind()))?;
        Self::read(file)
    }

    pub fn apply_environment(
        &mut self,
        variables: impl IntoIterator<Item = (OsString, OsString)>,
    ) -> Result<(), ConfigError> {
        let mut seen = BTreeSet::new();
        for (name, value) in variables {
            let Some(name) = name.to_str() else {
                if name.as_encoded_bytes().starts_with(b"ORVEN_") {
                    return Err(ConfigError::UnknownEnvironment);
                }
                continue;
            };
            let name = if cfg!(windows) {
                name.to_ascii_uppercase()
            } else {
                name.to_owned()
            };
            if !name.starts_with("ORVEN_") {
                continue;
            }
            let field = match name.as_str() {
                "ORVEN_DATA_DIR" => ConfigField::DataDirectory,
                "ORVEN_REQUEST_TIMEOUT_MS" => ConfigField::RequestTimeout,
                "ORVEN_STORAGE_BUDGET_BYTES" => ConfigField::StorageBudget,
                "ORVEN_MEMORY_BUDGET_BYTES" => ConfigField::MemoryBudget,
                "ORVEN_EXECUTION_BUDGET_UNITS" => ConfigField::ExecutionBudget,
                "ORVEN_MAX_BRANCHES" => ConfigField::BranchLimit,
                "ORVEN_MAX_TRANSACTIONS" => ConfigField::TransactionLimit,
                "ORVEN_PAGE_SIZE_BYTES" => ConfigField::PageSize,
                "ORVEN_PAGE_CACHE_BYTES" => ConfigField::PageCache,
                "ORVEN_DURABILITY" => ConfigField::Durability,
                _ => return Err(ConfigError::UnknownEnvironment),
            };
            if !seen.insert(field) {
                return Err(ConfigError::InvalidValue(field));
            }
            if field == ConfigField::DataDirectory {
                self.data_dir = PathBuf::from(value);
                continue;
            }
            if field == ConfigField::Durability {
                self.durability = value
                    .into_string()
                    .map_err(|_| ConfigError::InvalidValue(field))?;
                continue;
            }
            let value = value
                .into_string()
                .map_err(|_| ConfigError::InvalidValue(field))?;
            if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(ConfigError::InvalidValue(field));
            }
            let number = value
                .parse()
                .map_err(|_| ConfigError::InvalidValue(field))?;
            match field {
                ConfigField::RequestTimeout => self.request_timeout_ms = number,
                ConfigField::StorageBudget => self.storage_budget_bytes = number,
                ConfigField::MemoryBudget => self.memory_budget_bytes = number,
                ConfigField::ExecutionBudget => self.execution_budget_units = number,
                ConfigField::BranchLimit => self.max_branches = number,
                ConfigField::TransactionLimit => self.max_transactions = number,
                ConfigField::PageSize => self.page_size_bytes = number,
                ConfigField::PageCache => self.page_cache_bytes = number,
                ConfigField::DataDirectory | ConfigField::Durability => {
                    return Err(ConfigError::InvalidValue(field));
                }
            }
        }
        Ok(())
    }

    pub fn validate(self) -> Result<ValidatedConfig, ConfigError> {
        if self.request_timeout_ms == 0 || self.request_timeout_ms > 86_400_000 {
            return Err(ConfigError::InvalidValue(ConfigField::RequestTimeout));
        }
        for (field, value) in [
            (ConfigField::StorageBudget, self.storage_budget_bytes),
            (ConfigField::MemoryBudget, self.memory_budget_bytes),
            (ConfigField::ExecutionBudget, self.execution_budget_units),
            (ConfigField::BranchLimit, self.max_branches),
            (ConfigField::TransactionLimit, self.max_transactions),
        ] {
            if value == 0 {
                return Err(ConfigError::InvalidValue(field));
            }
        }
        if usize::try_from(self.memory_budget_bytes).is_err() {
            return Err(ConfigError::InvalidValue(ConfigField::MemoryBudget));
        }
        let durability: DurabilityMode = self
            .durability
            .parse()
            .map_err(|_| ConfigError::InvalidValue(ConfigField::Durability))?;
        let storage = StorageConfig::new(
            self.data_dir,
            self.page_size_bytes,
            self.page_cache_bytes,
            durability,
        )?;
        if storage.cache_budget_bytes() > self.memory_budget_bytes {
            return Err(ConfigError::InvalidValue(ConfigField::PageCache));
        }
        if storage.page_size_candidate().bytes() > self.storage_budget_bytes {
            return Err(ConfigError::InvalidValue(ConfigField::StorageBudget));
        }
        Ok(ValidatedConfig {
            storage,
            request_timeout: Duration::from_millis(self.request_timeout_ms),
            limits: BudgetLimits {
                storage_bytes: self.storage_budget_bytes,
                memory_bytes: self.memory_budget_bytes,
                execution_units: self.execution_budget_units,
                branches: self.max_branches,
                transactions: self.max_transactions,
            },
        })
    }
}

#[derive(Clone)]
pub struct ValidatedConfig {
    storage: StorageConfig,
    request_timeout: Duration,
    limits: BudgetLimits,
}

impl fmt::Debug for ValidatedConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ValidatedConfig([redacted])")
    }
}

impl ValidatedConfig {
    pub fn data_dir(&self) -> &Path {
        self.storage.directory()
    }

    pub fn request_timeout(&self) -> Duration {
        self.request_timeout
    }

    pub fn budget_limits(&self) -> BudgetLimits {
        self.limits
    }

    pub fn storage_config(&self) -> &StorageConfig {
        &self.storage
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum ConfigField {
    DataDirectory,
    RequestTimeout,
    StorageBudget,
    MemoryBudget,
    ExecutionBudget,
    BranchLimit,
    TransactionLimit,
    PageSize,
    PageCache,
    Durability,
}

impl fmt::Display for ConfigField {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::DataDirectory => "data_dir",
            Self::RequestTimeout => "request_timeout_ms",
            Self::StorageBudget => "storage_budget_bytes",
            Self::MemoryBudget => "memory_budget_bytes",
            Self::ExecutionBudget => "execution_budget_units",
            Self::BranchLimit => "max_branches",
            Self::TransactionLimit => "max_transactions",
            Self::PageSize => "page_size_bytes",
            Self::PageCache => "page_cache_bytes",
            Self::Durability => "durability",
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConfigError {
    Read(io::ErrorKind),
    TooLarge,
    InvalidDocument,
    UnknownEnvironment,
    InvalidValue(ConfigField),
    Storage(StorageConfigError),
}

impl ConfigError {
    pub const fn kind(&self) -> ErrorKind {
        match self {
            Self::Read(_) => ErrorKind::Io,
            Self::Storage(error) => error.kind(),
            _ => ErrorKind::InvalidInput,
        }
    }
}

impl fmt::Display for ConfigError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read(kind) => write!(formatter, "configuration read failed: {kind}"),
            Self::TooLarge => formatter.write_str("configuration exceeds the size limit"),
            Self::InvalidDocument => formatter.write_str("invalid configuration document"),
            Self::UnknownEnvironment => {
                formatter.write_str("unrecognized configuration environment variable")
            }
            Self::InvalidValue(field) => write!(formatter, "invalid configuration field: {field}"),
            Self::Storage(error) => error.fmt(formatter),
        }
    }
}

impl StdError for ConfigError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Storage(error) => Some(error),
            _ => None,
        }
    }
}

impl From<StorageConfigError> for ConfigError {
    fn from(error: StorageConfigError) -> Self {
        Self::Storage(error)
    }
}
