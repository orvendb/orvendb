use crate::{ExprArena, ExprId, ExprKind, LanguageError};
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GroupKey {
    pub alias: String,
    pub expression: ExprId,
}
impl ExprArena {
    pub(crate) fn group_keys(&self, root: ExprId) -> Result<Vec<GroupKey>, LanguageError> {
        let Some(id) = self.argument(root, "groupBy")? else {
            return Ok(Vec::new());
        };
        let ExprKind::Object(fields) = self.syntax(id)?.kind() else {
            return Err(self.invalid(id));
        };
        if fields.is_empty() || fields.len() > 8 {
            return Err(self.invalid(id));
        }
        let mut keys = Vec::new();
        keys.try_reserve_exact(fields.len())?;
        for field in fields {
            orven_document::check_field_name(field.name()).map_err(|_| self.invalid(id))?;
            self.field_path(field.value())?;
            keys.push(GroupKey {
                alias: self.budget.copy(field.name(), field.span())?,
                expression: field.value(),
            });
        }
        Ok(keys)
    }
}
