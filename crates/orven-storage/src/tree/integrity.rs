use std::{error::Error as StdError, fmt};

use orven_core::{ErrorKind, page::PageId};

use super::{TreeError, TreeRoot};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IntegrityViolation {
    Checksum,
    PageIdentity,
    PageEncoding,
    UnsupportedFormat,
    MissingPage,
    ReadFailure,
    KeyOrder,
    ChildRange,
    Height,
    NodeType,
    RepeatedPage,
    LeafLayout,
    InternalLayout,
    OverflowLayout,
    OverflowLength,
    OverflowDescriptor,
    RootLayout,
}

pub struct IntegrityContext {
    root: TreeRoot,
    page: Option<PageId>,
    violation: IntegrityViolation,
    code: &'static str,
}
impl IntegrityContext {
    pub fn root(&self) -> &TreeRoot {
        &self.root
    }
    pub fn page_id(&self) -> Option<PageId> {
        self.page
    }
    pub fn violation(&self) -> IntegrityViolation {
        self.violation
    }
    pub fn code(&self) -> &'static str {
        self.code
    }
}
impl fmt::Debug for IntegrityContext {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("IntegrityContext")
            .field("root", &self.root.local())
            .field("page", &self.page)
            .field("violation", &self.violation)
            .field("code", &self.code)
            .finish()
    }
}

impl TreeError {
    pub fn integrity_context(&self) -> Option<&IntegrityContext> {
        let mut error = self;
        loop {
            match error {
                Self::Integrity { context, .. } => return Some(context),
                Self::AtPage { source, .. }
                | Self::Batch { source, .. }
                | Self::Preparation { source, .. } => error = source,
                _ => return None,
            }
        }
    }
    pub(crate) fn with_integrity(self, root: &TreeRoot, fallback_page: Option<PageId>) -> Self {
        if (!matches!(
            self.kind(),
            ErrorKind::Corruption | ErrorKind::Unsupported | ErrorKind::Io | ErrorKind::NotFound
        ) && self.code() != "tree_key_order")
            || self.integrity_context().is_some()
        {
            return self;
        }
        let mut code = self.code();
        let mut cause: Option<&(dyn StdError + 'static)> = Some(&self);
        while let Some(error) = cause {
            if let Some(error) = error.downcast_ref::<crate::PageDecodeError>() {
                code = error.code();
            }
            if let Some(error) = error.downcast_ref::<crate::PageError>() {
                code = error.code();
            }
            cause = error.source();
        }
        let violation = match code {
            "page_checksum" => IntegrityViolation::Checksum,
            "page_identity" | "page_generation_zero" | "page_id_length" | "page_slot_range" => {
                IntegrityViolation::PageIdentity
            }
            "page_version" | "tree_node_version" | "tree_value_kind" | "page_type_unknown" => {
                IntegrityViolation::UnsupportedFormat
            }
            "tree_key_order" => IntegrityViolation::KeyOrder,
            "tree_key_range" => IntegrityViolation::ChildRange,
            "tree_height_mismatch" | "tree_height" => IntegrityViolation::Height,
            "tree_node_type" => IntegrityViolation::NodeType,
            "tree_cycle" | "tree_duplicate_child" => IntegrityViolation::RepeatedPage,
            "tree_leaf_layout" => IntegrityViolation::LeafLayout,
            "tree_internal_layout" => IntegrityViolation::InternalLayout,
            "tree_overflow_layout" | "tree_overflow_chunk" => IntegrityViolation::OverflowLayout,
            "tree_overflow_length" => IntegrityViolation::OverflowLength,
            "tree_overflow_descriptor" => IntegrityViolation::OverflowDescriptor,
            "tree_root_layout" => IntegrityViolation::RootLayout,
            _ if self.kind() == ErrorKind::NotFound => IntegrityViolation::MissingPage,
            _ if self.kind() == ErrorKind::Io => IntegrityViolation::ReadFailure,
            _ => IntegrityViolation::PageEncoding,
        };
        let context = IntegrityContext {
            root: root.clone(),
            page: self.page_id().or(fallback_page),
            violation,
            code,
        };
        Self::Integrity {
            context: Box::new(context),
            source: Box::new(self),
        }
    }
}
