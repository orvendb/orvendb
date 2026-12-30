use std::error::Error as StdError;
use std::fmt;

use orven_core::{Error, ErrorKind};

use crate::{DirectoryError, SegmentError};

#[derive(Debug)]
pub struct CloseError {
    failures: Box<CloseFailures>,
}

#[derive(Debug)]
struct CloseFailures {
    verification: Option<DirectoryError>,
    segment_flush: Option<SegmentError>,
    manifest_flush: Option<DirectoryError>,
    directory_flush: Option<DirectoryError>,
    writer_release: Option<DirectoryError>,
}

impl CloseError {
    pub fn segment_flush_error(&self) -> Option<&SegmentError> {
        self.failures.segment_flush.as_ref()
    }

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
        self.verification_error()
            .map(DirectoryError::kind)
            .or_else(|| self.segment_flush_error().map(SegmentError::kind))
            .or_else(|| self.manifest_flush_error().map(DirectoryError::kind))
            .or_else(|| self.directory_flush_error().map(DirectoryError::kind))
            .or_else(|| self.writer_release_error().map(DirectoryError::kind))
            .unwrap_or(ErrorKind::Io)
    }

    pub(crate) fn finish(
        verification: Option<DirectoryError>,
        segment_flush: Option<SegmentError>,
        manifest_flush: Option<DirectoryError>,
        directory_flush: Option<DirectoryError>,
        writer_release: Option<DirectoryError>,
    ) -> Result<(), Self> {
        if verification.is_none()
            && segment_flush.is_none()
            && manifest_flush.is_none()
            && directory_flush.is_none()
            && writer_release.is_none()
        {
            return Ok(());
        }
        Err(Self {
            failures: Box::new(CloseFailures {
                verification,
                segment_flush,
                manifest_flush,
                directory_flush,
                writer_release,
            }),
        })
    }

    fn first_error(&self) -> Option<&(dyn StdError + 'static)> {
        self.verification_error()
            .map(|error| error as &dyn StdError)
            .or_else(|| {
                self.segment_flush_error()
                    .map(|error| error as &dyn StdError)
            })
            .or_else(|| {
                self.manifest_flush_error()
                    .map(|error| error as &dyn StdError)
            })
            .or_else(|| {
                self.directory_flush_error()
                    .map(|error| error as &dyn StdError)
            })
            .or_else(|| {
                self.writer_release_error()
                    .map(|error| error as &dyn StdError)
            })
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
