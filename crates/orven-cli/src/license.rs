use std::error::Error as StdError;
use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use serde::{Deserialize, Serialize};

const MAX_METADATA_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Deserialize)]
struct Metadata {
    packages: Vec<Package>,
    workspace_members: Vec<String>,
}

#[derive(Deserialize)]
struct Package {
    id: String,
    name: String,
    version: String,
    source: Option<String>,
    license: Option<String>,
    license_file: Option<PathBuf>,
}

#[derive(Debug, Serialize)]
pub struct LicenseInventory {
    pub schema_version: u32,
    pub metadata_only: bool,
    pub target_scope: &'static str,
    pub packages: Vec<PackageLicense>,
}

#[derive(Debug, Serialize)]
pub struct PackageLicense {
    pub name: String,
    pub version: String,
    pub source: Option<String>,
    pub workspace: bool,
    pub license_expression: Option<String>,
    pub license_file_declared: bool,
    pub license_expression_missing: bool,
}

fn terminate(child: &mut Child) -> Result<(), InventoryError> {
    if child
        .try_wait()
        .map_err(|_| InventoryError::Cleanup)?
        .is_none()
        && child.kill().is_err()
        && child
            .try_wait()
            .map_err(|_| InventoryError::Cleanup)?
            .is_none()
    {
        return Err(InventoryError::Cleanup);
    }
    child.wait().map_err(|_| InventoryError::Cleanup)?;
    Ok(())
}

pub fn license_inventory(manifest_path: &Path) -> Result<LicenseInventory, InventoryError> {
    let mut child = Command::new("cargo")
        .args([
            "metadata",
            "--format-version",
            "1",
            "--locked",
            "--offline",
            "--manifest-path",
        ])
        .arg(manifest_path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| InventoryError::Spawn)?;
    let Some(stdout) = child.stdout.take() else {
        terminate(&mut child)?;
        return Err(InventoryError::Read);
    };
    let mut bytes = Vec::new();
    if stdout
        .take(MAX_METADATA_BYTES + 1)
        .read_to_end(&mut bytes)
        .is_err()
    {
        terminate(&mut child)?;
        return Err(InventoryError::Read);
    }
    if u64::try_from(bytes.len()).map_err(|_| InventoryError::TooLarge)? > MAX_METADATA_BYTES {
        terminate(&mut child)?;
        return Err(InventoryError::TooLarge);
    }
    if !child.wait().map_err(|_| InventoryError::Read)?.success() {
        return Err(InventoryError::MetadataUnavailable);
    }
    let metadata: Metadata =
        serde_json::from_slice(&bytes).map_err(|_| InventoryError::InvalidMetadata)?;
    let mut packages: Vec<_> = metadata
        .packages
        .into_iter()
        .map(|package| PackageLicense {
            workspace: metadata.workspace_members.contains(&package.id),
            name: package.name,
            version: package.version,
            source: package.source,
            license_expression_missing: package.license.as_deref().is_none_or(str::is_empty),
            license_expression: package.license,
            license_file_declared: package.license_file.is_some(),
        })
        .collect();
    packages.sort_by(|left, right| {
        (&left.name, &left.version, &left.source).cmp(&(&right.name, &right.version, &right.source))
    });
    Ok(LicenseInventory {
        schema_version: 1,
        metadata_only: true,
        target_scope: "default_features_all_resolved_targets",
        packages,
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InventoryError {
    Spawn,
    Read,
    TooLarge,
    Cleanup,
    MetadataUnavailable,
    InvalidMetadata,
}

impl fmt::Display for InventoryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Spawn => "could not start Cargo for license inventory",
            Self::Read => "could not read license inventory metadata",
            Self::TooLarge => "license inventory exceeds the metadata size limit",
            Self::Cleanup => "could not clean up the Cargo metadata process",
            Self::MetadataUnavailable => "offline locked dependency metadata is unavailable",
            Self::InvalidMetadata => "Cargo returned invalid dependency metadata",
        })
    }
}

impl StdError for InventoryError {}
