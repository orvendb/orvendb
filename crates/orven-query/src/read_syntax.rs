use crate::{ExprArena, ExprId, ExprKind, FieldPath, LanguageError, PathRoot, PathSegment};

pub struct ProjectionField {
    pub path: ExprId,
    pub output: String,
}
pub enum Projection {
    All,
    Fields(Vec<ProjectionField>),
}
pub struct DocumentRead {
    pub include_invalid: bool,
    pub analyze: bool,
    pub group_by: Vec<crate::GroupKey>,
    pub aggregates: Vec<crate::AggregateSpec>,
    pub projection: Projection,
    pub filter: Option<crate::TypedFilter>,
    pub ordering: Vec<crate::SortKey>,
    pub pagination: crate::Pagination,
    pub cursor: Option<ExprId>,
    pub snapshot: Option<ExprId>,
}
impl ExprArena {
    pub(crate) fn field_path(&self, id: ExprId) -> Result<&FieldPath, LanguageError> {
        let ExprKind::Path(path) = self.syntax(id)?.kind() else {
            return Err(self.invalid(id));
        };
        if path.root() == PathRoot::Metadata && path.segments().len() != 1 {
            return Err(self.invalid(id));
        }
        for segment in path.segments() {
            if let PathSegment::Field(name) = segment {
                orven_document::check_field_name(name.as_str()).map_err(|_| self.invalid(id))?;
            }
        }
        Ok(path)
    }
    fn projection(&self, id: Option<ExprId>) -> Result<Projection, LanguageError> {
        let Some(id) = id else {
            return Ok(Projection::All);
        };
        let ExprKind::Array(entries) = self.syntax(id)?.kind() else {
            return Err(self.invalid(id));
        };
        if entries.is_empty() {
            return Err(self.invalid(id));
        }
        let mut fields: Vec<ProjectionField> = Vec::new();
        for entry in entries {
            let (path, alias) = if matches!(self.syntax(*entry)?.kind(), ExprKind::Object(_)) {
                self.arguments(*entry, &["path", "as"])?;
                (
                    self.required(*entry, "path")?,
                    Some(self.required(*entry, "as")?),
                )
            } else {
                (*entry, None)
            };
            let parsed_path = self.field_path(path)?;
            let output = if let Some(alias) = alias {
                self.string_value(alias)?
            } else {
                match parsed_path.segments().last() {
                    Some(PathSegment::Field(name)) => name.as_str(),
                    _ => return Err(self.invalid(path)),
                }
            };
            orven_document::check_field_name(output).map_err(|_| self.invalid(*entry))?;
            if output.len() > self.budget.limits().maximum_name_bytes
                || fields.iter().any(|field| field.output == output)
            {
                return Err(self.invalid(*entry));
            }
            let output = self.budget.copy(output, self.syntax(*entry)?.span())?;
            self.budget.reserve(
                &mut fields,
                1,
                self.budget.limits().maximum_fields,
                self.syntax(*entry)?.span(),
            )?;
            fields.push(ProjectionField { path, output });
        }
        Ok(Projection::Fields(fields))
    }
    pub(crate) fn document_read(
        &self,
        root: ExprId,
        cancel: &orven_core::cancellation::CancellationToken,
        explain: bool,
    ) -> Result<DocumentRead, LanguageError> {
        self.arguments(
            root,
            if explain {
                &[
                    "includeInvalid",
                    "select",
                    "filter",
                    "sort",
                    "limit",
                    "offset",
                    "cursor",
                    "snapshot",
                    "aggregate",
                    "groupBy",
                    "analyze",
                ]
            } else {
                &[
                    "includeInvalid",
                    "select",
                    "filter",
                    "sort",
                    "limit",
                    "offset",
                    "cursor",
                    "snapshot",
                    "aggregate",
                    "groupBy",
                ]
            },
        )?;
        let analyze = explain
            && self
                .argument(root, "analyze")?
                .map(|id| self.boolean(id))
                .transpose()?
                .unwrap_or(false);
        let pagination = self.pagination(root)?;
        let cursor = self.argument(root, "cursor")?;
        if let Some(id) = cursor
            && (!self.binding(id)? || pagination.offset_supplied)
        {
            return Err(self.invalid(id));
        }
        let snapshot = self.argument(root, "snapshot")?;
        if let Some(id) = snapshot
            && !self.binding(id)?
        {
            self.string_value(id)?
                .parse::<orven_core::identifier::SnapshotId>()
                .map_err(|_| self.invalid(id))?;
        }
        let aggregates = self.aggregate_specs(root, cancel)?;
        if !aggregates.is_empty()
            && (self.argument(root, "select")?.is_some()
                || self.argument(root, "sort")?.is_some()
                || self.argument(root, "offset")?.is_some()
                || cursor.is_some())
        {
            return Err(self.invalid(root));
        }
        let group_by = self.group_keys(root)?;
        if !group_by.is_empty() && aggregates.is_empty() {
            return Err(self.invalid(root));
        }
        let include_invalid = self
            .argument(root, "includeInvalid")?
            .map(|id| self.boolean(id))
            .transpose()?
            .unwrap_or(false);
        Ok(DocumentRead {
            include_invalid,
            analyze,
            group_by,
            aggregates,
            cursor,
            snapshot,
            pagination,
            ordering: self.ordering(root)?,
            projection: self.projection(self.argument(root, "select")?)?,
            filter: self
                .argument(root, "filter")?
                .map(|id| self.filter(id, cancel))
                .transpose()?,
        })
    }
}
