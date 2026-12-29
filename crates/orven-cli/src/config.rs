use std::collections::BTreeSet;
use std::error::Error as StdError;
use std::ffi::OsString;
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use orven_core::budget::BudgetLimits;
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
                _ => return Err(ConfigError::UnknownEnvironment),
            };
            if !seen.insert(field) {
                return Err(ConfigError::InvalidValue(field));
            }
            if field == ConfigField::DataDirectory {
                self.data_dir = PathBuf::from(value);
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
                ConfigField::DataDirectory => return Err(ConfigError::InvalidValue(field)),
            }
        }
        Ok(())
    }

    pub fn validate(self) -> Result<ValidatedConfig, ConfigError> {
        validate_path(&self.data_dir)?;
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
        Ok(ValidatedConfig(self))
    }
}

#[derive(Clone, Debug)]
pub struct ValidatedConfig(Config);

impl ValidatedConfig {
    pub fn data_dir(&self) -> &Path {
        &self.0.data_dir
    }

    pub fn request_timeout(&self) -> Duration {
        Duration::from_millis(self.0.request_timeout_ms)
    }

    pub fn budget_limits(&self) -> BudgetLimits {
        BudgetLimits {
            storage_bytes: self.0.storage_budget_bytes,
            memory_bytes: self.0.memory_budget_bytes,
            execution_units: self.0.execution_budget_units,
            branches: self.0.max_branches,
            transactions: self.0.max_transactions,
        }
    }
}

fn validate_path(path: &Path) -> Result<(), ConfigError> {
    let invalid = || ConfigError::InvalidValue(ConfigField::DataDirectory);
    let text = path.to_str().ok_or_else(invalid)?;
    if text.is_empty() || text.bytes().any(|byte| byte.is_ascii_control()) {
        return Err(invalid());
    }
    let mut has_normal_component = false;
    for component in path.components() {
        match component {
            Component::ParentDir => return Err(invalid()),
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
            .map_err(|error| ConfigError::Read(error.kind()))?
            .join(path)
    };
    for ancestor in absolute.ancestors() {
        match fs::symlink_metadata(ancestor) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
            Ok(_) => return Err(invalid()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(ConfigError::Read(error.kind())),
        }
    }
    Ok(())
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
        }
    }
}

impl StdError for ConfigError {}
