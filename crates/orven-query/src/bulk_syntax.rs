use crate::{ExprArena, ExprId, ExprKind, LanguageError};
use orven_core::cancellation::CancellationToken;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BatchAtomicity {
    SingleTransaction,
}
pub struct DocumentCreateMany {
    pub documents: ExprId,
    pub literal_count: Option<usize>,
    pub atomicity: BatchAtomicity,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExpectationCondition {
    Matched(ExprId),
    Revision(ExprId),
}
impl crate::MutationExpectation {
    pub fn conditions(&self) -> impl Iterator<Item = ExpectationCondition> {
        [
            self.matched.map(ExpectationCondition::Matched),
            self.revision.map(ExpectationCondition::Revision),
        ]
        .into_iter()
        .flatten()
    }
}
impl ExprArena {
    pub(crate) fn document_create_many(
        &self,
        root: ExprId,
        cancel: &CancellationToken,
    ) -> Result<DocumentCreateMany, LanguageError> {
        self.arguments(root, &["documents"])?;
        let documents = self.required(root, "documents")?;
        let literal_count = match self.syntax(documents)?.kind() {
            ExprKind::Binding(_) => None,
            ExprKind::Array(values) if !values.is_empty() && values.len() <= 256 => {
                for value in values {
                    if !matches!(
                        self.syntax(*value)?.kind(),
                        ExprKind::Object(_) | ExprKind::Binding(_)
                    ) {
                        return Err(self.invalid(*value));
                    }
                    self.data_expression(*value, true, cancel)?;
                }
                Some(values.len())
            }
            _ => return Err(self.invalid(documents)),
        };
        Ok(DocumentCreateMany {
            documents,
            literal_count,
            atomicity: BatchAtomicity::SingleTransaction,
        })
    }
}
