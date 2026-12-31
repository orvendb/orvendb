use crate::{ExprArena, ExprId, ExprKind, FieldPath, LanguageError, PathRoot, PathSegment};
use orven_index::{Direction, IndexType};

pub struct IndexAttribute {
    pub path: ExprId,
    pub kind: Option<IndexType>,
    pub direction: Direction,
}
pub struct IndexCreate {
    pub name: ExprId,
    pub attributes: Vec<IndexAttribute>,
    pub unique: bool,
    pub sparse: bool,
}
pub struct IndexMaintenance {
    pub name: ExprId,
    pub if_generation: ExprId,
}
impl ExprArena {
    pub(crate) fn index_maintenance(
        &self,
        root: ExprId,
    ) -> Result<IndexMaintenance, LanguageError> {
        self.arguments(root, &["name", "ifGeneration"])?;
        let name = self.required(root, "name")?;
        self.index_name(name)?;
        let if_generation = self.required(root, "ifGeneration")?;
        self.revision(if_generation)?;
        Ok(IndexMaintenance {
            name,
            if_generation,
        })
    }
    pub(crate) fn bare_word(&self, id: ExprId) -> Result<&str, LanguageError> {
        if let ExprKind::Path(path) = self.syntax(id)?.kind()
            && path.root() == PathRoot::Document
            && let [PathSegment::Field(name)] = path.segments()
            && !name.is_quoted()
        {
            return Ok(name.as_str());
        }
        Err(self.invalid(id))
    }
    pub(crate) fn index_name(&self, id: ExprId) -> Result<(), LanguageError> {
        if self.binding(id)? {
            return Ok(());
        }
        let name = self.string_value(id)?;
        if name.is_empty()
            || name.len() > 64
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            return Err(self.invalid(id));
        }
        Ok(())
    }
    fn index_path(&self, id: ExprId) -> Result<&FieldPath, LanguageError> {
        match self.syntax(id)?.kind() {
            ExprKind::Path(path)
                if path.root() == PathRoot::Document
                    && !path.segments().is_empty()
                    && path.segments().len() <= 16
                    && path
                        .segments()
                        .iter()
                        .all(|s| matches!(s, PathSegment::Field(_))) =>
            {
                Ok(path)
            }
            _ => Err(self.invalid(id)),
        }
    }
    pub(crate) fn index_create(&self, root: ExprId) -> Result<IndexCreate, LanguageError> {
        self.arguments(root, &["name", "attributes", "unique", "sparse"])?;
        let name = self.required(root, "name")?;
        self.index_name(name)?;
        let attribute_id = self.required(root, "attributes")?;
        let ExprKind::Array(values) = self.syntax(attribute_id)?.kind() else {
            return Err(self.invalid(attribute_id));
        };
        if values.is_empty() || values.len() > 8 {
            return Err(self.invalid(attribute_id));
        }
        let mut attributes: Vec<IndexAttribute> = Vec::new();
        let mut path_bytes = 0usize;
        for id in values {
            let (path, kind, direction) = if matches!(self.syntax(*id)?.kind(), ExprKind::Object(_))
            {
                self.arguments(*id, &["path", "type", "order"])?;
                let path = self.required(*id, "path")?;
                let kind_id = self.required(*id, "type")?;
                let kind = match self.bare_word(kind_id)? {
                    "boolean" => IndexType::Boolean,
                    "integer" => IndexType::Integer,
                    "unsigned" => IndexType::Unsigned,
                    "float" => IndexType::Float,
                    "decimal" => IndexType::Decimal,
                    "string" => IndexType::String,
                    "binary" => IndexType::Binary,
                    "timestamp" => IndexType::Timestamp,
                    "uuid" => IndexType::Uuid,
                    "reference" => IndexType::Reference,
                    _ => return Err(self.invalid(kind_id)),
                };
                let direction = match self.argument(*id, "order")? {
                    None => Direction::Ascending,
                    Some(order) => match self.string_value(order)? {
                        "asc" => Direction::Ascending,
                        "desc" => Direction::Descending,
                        _ => return Err(self.invalid(order)),
                    },
                };
                (path, Some(kind), direction)
            } else {
                (*id, None, Direction::Ascending)
            };
            let parsed_path = self.index_path(path)?;
            if attributes.iter().any(|a| {
                self.index_path(a.path).is_ok_and(|p| {
                    p.segments().len() == parsed_path.segments().len()
                        && crate::arguments::path_prefix(p, parsed_path)
                })
            }) {
                return Err(self.invalid(path));
            }
            for segment in parsed_path.segments() {
                if let PathSegment::Field(field) = segment {
                    path_bytes += field.as_str().len();
                }
            }
            if path_bytes > 1024 {
                return Err(self.invalid(path));
            }
            self.budget
                .reserve(&mut attributes, 1, 8, self.syntax(*id)?.span())?;
            attributes.push(IndexAttribute {
                path,
                kind,
                direction,
            });
        }
        let unique = self
            .argument(root, "unique")?
            .map(|id| self.boolean(id))
            .transpose()?
            .unwrap_or(false);
        let sparse = self
            .argument(root, "sparse")?
            .map(|id| self.boolean(id))
            .transpose()?
            .unwrap_or(false);
        Ok(IndexCreate {
            name,
            attributes,
            unique,
            sparse,
        })
    }
}
