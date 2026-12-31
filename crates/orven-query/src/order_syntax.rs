use crate::{ExprArena, ExprId, ExprKind, LanguageError, PathRoot, PathSegment};
use orven_index::Direction;

#[derive(Clone)]
pub enum SortPath {
    RecordId,
    Field { expression: ExprId, segments: usize },
}
#[derive(Clone)]
pub struct SortKey {
    pub path: SortPath,
    pub direction: Direction,
}
impl ExprArena {
    pub(crate) fn sort_path(
        &self,
        id: ExprId,
        suffix: bool,
    ) -> Result<(SortPath, Direction), LanguageError> {
        let ExprKind::Path(path) = self.syntax(id)?.kind() else {
            return Err(self.invalid(id));
        };
        let mut length = path.segments().len();
        let mut direction = Direction::Ascending;
        if length > 1
            && let Some(PathSegment::Field(name)) = path.segments().last()
            && !name.is_quoted()
            && matches!(name.as_str(), "asc" | "desc")
        {
            if !suffix {
                return Err(self.invalid(id));
            }
            direction = if name.as_str() == "asc" {
                Direction::Ascending
            } else {
                Direction::Descending
            };
            length -= 1;
        }
        if path.root() == PathRoot::Metadata {
            if length != 1 {
                return Err(self.invalid(id));
            }
            if matches!(path.segments().first(),Some(PathSegment::Field(name)) if name.as_str()=="id")
            {
                return Ok((SortPath::RecordId, direction));
            }
        }
        for segment in path.segments().iter().take(length) {
            if let PathSegment::Field(name) = segment {
                orven_document::check_field_name(name.as_str()).map_err(|_| self.invalid(id))?;
            }
        }
        Ok((
            SortPath::Field {
                expression: id,
                segments: length,
            },
            direction,
        ))
    }
    fn same_sort_path(&self, left: &SortPath, right: &SortPath) -> bool {
        match (left, right) {
            (SortPath::RecordId, SortPath::RecordId) => true,
            (
                SortPath::Field {
                    expression: a,
                    segments: al,
                },
                SortPath::Field {
                    expression: b,
                    segments: bl,
                },
            ) if al == bl => {
                let (Some(a), Some(b)) = (self.node(*a), self.node(*b)) else {
                    return false;
                };
                let (ExprKind::Path(a), ExprKind::Path(b)) = (a.kind(), b.kind()) else {
                    return false;
                };
                a.root() == b.root()
                    && a.segments()
                        .iter()
                        .take(*al)
                        .zip(b.segments())
                        .all(|(a, b)| match (a, b) {
                            (PathSegment::Field(a), PathSegment::Field(b)) => {
                                a.as_str() == b.as_str()
                            }
                            (PathSegment::Index(a), PathSegment::Index(b)) => a == b,
                            _ => false,
                        })
            }
            _ => false,
        }
    }
    pub(crate) fn ordering(&self, root: ExprId) -> Result<Vec<SortKey>, LanguageError> {
        let mut result: Vec<SortKey> = Vec::new();
        if let Some(id) = self.argument(root, "sort")? {
            let single = [id];
            let entries = match self.syntax(id)?.kind() {
                ExprKind::Array(values) => values.as_slice(),
                _ => &single,
            };
            if entries.is_empty() {
                return Err(self.invalid(id));
            }
            for entry in entries {
                let (path, direction) =
                    if matches!(self.syntax(*entry)?.kind(), ExprKind::Object(_)) {
                        self.arguments(*entry, &["path", "order"])?;
                        let (path, _) = self.sort_path(self.required(*entry, "path")?, false)?;
                        let direction = match self.argument(*entry, "order")? {
                            None => Direction::Ascending,
                            Some(order) => match self.string_value(order)? {
                                "asc" => Direction::Ascending,
                                "desc" => Direction::Descending,
                                _ => return Err(self.invalid(order)),
                            },
                        };
                        (path, direction)
                    } else {
                        self.sort_path(*entry, true)?
                    };
                if result
                    .iter()
                    .any(|key| self.same_sort_path(&key.path, &path))
                {
                    return Err(self.invalid(*entry));
                }
                self.budget.reserve(
                    &mut result,
                    1,
                    self.budget.limits().maximum_fields.min(32),
                    self.syntax(*entry)?.span(),
                )?;
                result.push(SortKey { path, direction });
            }
        }
        if !result
            .iter()
            .any(|key| matches!(key.path, SortPath::RecordId))
        {
            self.budget.reserve(
                &mut result,
                1,
                self.budget.limits().maximum_fields.min(32),
                self.syntax(root)?.span(),
            )?;
            result.push(SortKey {
                path: SortPath::RecordId,
                direction: Direction::Ascending,
            });
        }
        Ok(result)
    }
}
