use std::error::Error as StdError;
use std::fmt;

use orven_core::{Error, ErrorKind};

use crate::DirectoryError;

#[derive(Debug)]
pub struct CloseError {
    failures: Box<CloseFailures>,
}

#[derive(Debug)]
struct CloseFailures {
    verification: Option<DirectoryError>,
    manifest_flush: Option<DirectoryError>,
    directory_flush: Option<DirectoryError>,
    writer_release: Option<DirectoryError>,
}

impl CloseError {
    pub fn verification_error(&self) -> Option<&DirectoryError> {
        self.failures.verification.as_ref()
    }

    pub fn manifest_flush_error(&self) -> Option<&DirectoryError> {
        self.failures.manifest_flush.as_ref()
    }

    pub fn directory_flush_error(&self) -> Option<&DirectoryError> {
        self.failures.directory_flush.as_ref()
    }

    pub fn writer_release_error(&self) -> Option<&DirectoryError> {
        self.failures.writer_release.as_ref()
    }

    pub fn kind(&self) -> ErrorKind {
        self.first_error()
            .map(DirectoryError::kind)
            .unwrap_or(ErrorKind::Io)
    }

    pub(crate) fn finish(
        verification: Option<DirectoryError>,
        manifest_flush: Option<DirectoryError>,
        directory_flush: Option<DirectoryError>,
        writer_release: Option<DirectoryError>,
    ) -> Result<(), Self> {
        if verification.is_none()
            && manifest_flush.is_none()
            && directory_flush.is_none()
            && writer_release.is_none()
        {
            return Ok(());
        }
        Err(Self {
            failures: Box::new(CloseFailures {
                verification,
                manifest_flush,
                directory_flush,
                writer_release,
            }),
        })
    }

    fn first_error(&self) -> Option<&DirectoryError> {
        self.verification_error()
            .or(self.manifest_flush_error())
            .or(self.directory_flush_error())
            .or(self.writer_release_error())
    }
}

impl fmt::Display for CloseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(
            "storage close failed; inspect verification, flush and writer-release errors",
        )
    }
}

impl StdError for CloseError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        self.first_error().map(|error| error as &dyn StdError)
    }
}

impl From<CloseError> for Error {
    fn from(source: CloseError) -> Self {
        Self::with_source(source.kind(), source)
    }
}
