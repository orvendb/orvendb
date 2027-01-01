use crate::StateError;
use orven_core::value::DocumentValue as V;
pub use orven_dependency::DependencyIndexValue as StateGuardLiteral;
use serde::{Deserialize, Serialize};
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum StateFieldKind {
    Boolean,
    Integer,
    Unsigned,
    Float,
    Decimal,
    String,
    Timestamp,
}
impl StateFieldKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Boolean => "boolean",
            Self::Integer => "integer",
            Self::Unsigned => "unsigned",
            Self::Float => "float",
            Self::Decimal => "decimal",
            Self::String => "string",
            Self::Timestamp => "timestamp",
        }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum StateFieldView {
    Expected,
    Staged,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum StateComparison {
    Equal,
    NotEqual,
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateFieldGuard {
    pub view: StateFieldView,
    pub path: Vec<String>,
    pub kind: StateFieldKind,
    pub comparison: StateComparison,
    pub value: StateGuardLiteral,
}
impl StateFieldGuard {
    pub fn validate(&self) -> Result<(), StateError> {
        if self.path.is_empty()
            || self.path.len() > 16
            || self
                .path
                .iter()
                .any(|s| s.is_empty() || s.len() > 128 || s.chars().any(char::is_control))
        {
            return Err(StateError::Invalid);
        }
        let literal = self.value.value().map_err(|_| StateError::Invalid)?;
        if literal.kind() != self.kind.label()
            || (self.kind == StateFieldKind::Boolean
                && !matches!(
                    self.comparison,
                    StateComparison::Equal | StateComparison::NotEqual
                ))
        {
            return Err(StateError::Invalid);
        }
        Ok(())
    }
    pub fn evaluate(&self, expected: Option<&V>, staged: &V) -> Result<bool, StateError> {
        self.validate()?;
        let mut value = match self.view {
            StateFieldView::Expected => expected,
            StateFieldView::Staged => Some(staged),
        };
        for path in &self.path {
            value = match value {
                Some(V::Object(fields)) => fields.get(path),
                _ => None,
            };
        }
        let Some(value) = value else { return Ok(false) };
        if value.kind() != self.kind.label() {
            return Err(StateError::Invalid);
        }
        let literal = self.value.value().map_err(|_| StateError::Invalid)?;
        let order = match (value, &literal) {
            (V::Boolean(a), V::Boolean(b)) => a.cmp(b),
            (V::Integer(a), V::Integer(b)) => a.cmp(b),
            (V::Unsigned(a), V::Unsigned(b)) => a.cmp(b),
            (V::Float(a), V::Float(b)) => {
                a.get().partial_cmp(&b.get()).ok_or(StateError::Invalid)?
            }
            (V::Decimal(a), V::Decimal(b)) => orven_core::numeric::compare_decimal(*a, *b),
            (V::String(a), V::String(b)) => a.cmp(b),
            (V::Timestamp(a), V::Timestamp(b)) => a.cmp(b),
            _ => return Err(StateError::Invalid),
        };
        Ok(match self.comparison {
            StateComparison::Equal => order.is_eq(),
            StateComparison::NotEqual => !order.is_eq(),
            StateComparison::Less => order.is_lt(),
            StateComparison::LessEqual => !order.is_gt(),
            StateComparison::Greater => order.is_gt(),
            StateComparison::GreaterEqual => !order.is_lt(),
        })
    }
}
