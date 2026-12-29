use std::error::Error as StdError;
use std::{fmt, str::FromStr};

use crate::{Error, ErrorKind};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum IdentifierKind {
    Namespace,
    Database,
    Collection,
    Record,
    Deployment,
    Branch,
    Snapshot,
    Transaction,
    Store,
}

impl IdentifierKind {
    pub const fn max_bytes(self) -> usize {
        match self {
            Self::Deployment => 63,
            _ => 128,
        }
    }
}

impl fmt::Display for IdentifierKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Namespace => "namespace",
            Self::Database => "database",
            Self::Collection => "collection",
            Self::Record => "record",
            Self::Deployment => "deployment",
            Self::Branch => "branch",
            Self::Snapshot => "snapshot",
            Self::Transaction => "transaction",
            Self::Store => "store",
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum IdentifierViolation {
    Empty,
    TooLong { max_bytes: usize },
    InvalidCharacter,
    InvalidStart,
    InvalidEnd,
}

impl fmt::Display for IdentifierViolation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => formatter.write_str("must not be empty"),
            Self::TooLong { max_bytes } => write!(formatter, "exceeds {max_bytes} bytes"),
            Self::InvalidCharacter => formatter.write_str("contains a disallowed character"),
            Self::InvalidStart => formatter.write_str("must start with an ASCII letter or digit"),
            Self::InvalidEnd => formatter.write_str("must end with an ASCII letter or digit"),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IdentifierError {
    kind: IdentifierKind,
    violation: IdentifierViolation,
}

impl IdentifierError {
    pub const fn kind(&self) -> IdentifierKind {
        self.kind
    }

    pub const fn violation(&self) -> IdentifierViolation {
        self.violation
    }
}

impl fmt::Display for IdentifierError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "invalid {} identifier: {}",
            self.kind, self.violation
        )
    }
}

impl StdError for IdentifierError {}

impl From<IdentifierError> for Error {
    fn from(source: IdentifierError) -> Self {
        Self::with_source(ErrorKind::InvalidInput, source)
    }
}

fn validate(value: &str, kind: IdentifierKind) -> std::result::Result<(), IdentifierError> {
    let invalid = |violation| IdentifierError { kind, violation };

    if value.is_empty() {
        return Err(invalid(IdentifierViolation::Empty));
    }

    if value.len() > kind.max_bytes() {
        return Err(invalid(IdentifierViolation::TooLong {
            max_bytes: kind.max_bytes(),
        }));
    }

    let deployment = kind == IdentifierKind::Deployment;
    let valid_characters = value.bytes().all(|byte| {
        if deployment {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'
        } else {
            byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'
        }
    });

    if !valid_characters {
        return Err(invalid(IdentifierViolation::InvalidCharacter));
    }

    if !value
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric)
    {
        return Err(invalid(IdentifierViolation::InvalidStart));
    }

    if deployment
        && !value
            .as_bytes()
            .last()
            .is_some_and(u8::is_ascii_alphanumeric)
    {
        return Err(invalid(IdentifierViolation::InvalidEnd));
    }

    Ok(())
}

macro_rules! identifier {
    ($name:ident, $kind:ident) => {
        #[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
        pub struct $name(String);

        impl $name {
            pub fn as_str(&self) -> &str {
                &self.0
            }

            pub fn into_string(self) -> String {
                self.0
            }
        }

        impl FromStr for $name {
            type Err = IdentifierError;

            fn from_str(value: &str) -> std::result::Result<Self, Self::Err> {
                validate(value, IdentifierKind::$kind)?;
                Ok(Self(value.to_owned()))
            }
        }

        impl TryFrom<String> for $name {
            type Error = IdentifierError;

            fn try_from(value: String) -> std::result::Result<Self, Self::Error> {
                validate(&value, IdentifierKind::$kind)?;
                Ok(Self(value))
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                self.as_str()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(self.as_str())
            }
        }
    };
}

identifier!(NamespaceId, Namespace);
identifier!(DatabaseId, Database);
identifier!(CollectionId, Collection);
identifier!(RecordId, Record);
identifier!(DeploymentId, Deployment);
identifier!(BranchId, Branch);
identifier!(SnapshotId, Snapshot);
identifier!(TransactionId, Transaction);
identifier!(StoreId, Store);

pub const CAPABILITY: crate::capability::CapabilityStatus =
    crate::capability::CapabilityStatus::Available;
