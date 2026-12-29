use std::error::Error as StdError;
use std::fmt;

use orven_core::ErrorKind;

use crate::config::ConfigError;
use crate::license::InventoryError;

#[derive(Debug)]
pub enum CliError {
    Configuration(ConfigError),
    LicenseInventory(InventoryError),
    Output,
}

impl CliError {
    pub const fn kind(&self) -> ErrorKind {
        match self {
            Self::Configuration(ConfigError::Read(_)) | Self::Output => ErrorKind::Io,
            Self::Configuration(_) => ErrorKind::InvalidInput,
            Self::LicenseInventory(_) => ErrorKind::Io,
        }
    }
}

impl fmt::Display for CliError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Configuration(error) => error.fmt(formatter),
            Self::LicenseInventory(error) => error.fmt(formatter),
            Self::Output => formatter.write_str("could not write command output"),
        }
    }
}

impl StdError for CliError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Configuration(error) => Some(error),
            Self::LicenseInventory(error) => Some(error),
            Self::Output => None,
        }
    }
}

impl From<ConfigError> for CliError {
    fn from(error: ConfigError) -> Self {
        Self::Configuration(error)
    }
}

impl From<InventoryError> for CliError {
    fn from(error: InventoryError) -> Self {
        Self::LicenseInventory(error)
    }
}
