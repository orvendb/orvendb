use std::error::Error as StdError;
use std::fmt;

use orven_core::ErrorKind;

use crate::config::ConfigError;
use crate::license::InventoryError;

#[derive(Debug)]
pub enum CliError {
    Local(crate::local::LocalError),
    Storage(orven_core::Error),
    Configuration(ConfigError),
    LicenseInventory(InventoryError),
    Output,
}

impl CliError {
    pub fn kind(&self) -> ErrorKind {
        match self {
            Self::Local(error) => error.kind(),
            Self::Storage(error) => error.kind(),
            Self::Output => ErrorKind::Io,
            Self::Configuration(error) => error.kind(),
            Self::LicenseInventory(_) => ErrorKind::Io,
        }
    }
}

impl fmt::Display for CliError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Local(error) => error.fmt(formatter),
            Self::Storage(_) => formatter.write_str("storage inspection failed"),
            Self::Configuration(error) => error.fmt(formatter),
            Self::LicenseInventory(error) => error.fmt(formatter),
            Self::Output => formatter.write_str("could not write command output"),
        }
    }
}

impl StdError for CliError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Local(error) => Some(error),
            Self::Storage(error) => Some(error),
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

impl From<orven_core::Error> for CliError {
    fn from(error: orven_core::Error) -> Self {
        Self::Storage(error)
    }
}
