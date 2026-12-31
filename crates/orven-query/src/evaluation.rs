use crate::{
    BinaryOperator as B, ErrorCode, ExprArena, ExprId, ExprKind, FieldPath, LanguageError,
    PureFunction, Span, UnaryOperator as U,
};
use orven_core::{
    cancellation::CancellationToken,
    value::{DocumentValue as V, FieldValue},
};

pub enum EvaluatedValue<'a> {
    Missing,
    Borrowed(&'a V),
    Computed(V),
}
impl EvaluatedValue<'_> {
    pub fn value(&self) -> Option<&V> {
        match self {
            Self::Missing => None,
            Self::Borrowed(value) => Some(value),
            Self::Computed(value) => Some(value),
        }
    }
}
pub trait EvaluationContext {
    fn field(&self, path: &FieldPath) -> Result<FieldValue<'_>, LanguageError>;
    fn parameter(&self, name: &str) -> Result<&V, LanguageError>;
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TruthValue {
    False,
    True,
    Unknown,
}
impl TruthValue {
    pub fn from_value(value: Option<&V>) -> Result<Self, LanguageError> {
        match value {
            None | Some(V::Null) => Ok(Self::Unknown),
            Some(V::Boolean(true)) => Ok(Self::True),
            Some(V::Boolean(false)) => Ok(Self::False),
            _ => Err(LanguageError::new(ErrorCode::TypeMismatch, Span::at(0, 0))),
        }
    }
    fn computed(self) -> EvaluatedValue<'static> {
        EvaluatedValue::Computed(match self {
            Self::Unknown => V::Null,
            Self::True => V::Boolean(true),
            Self::False => V::Boolean(false),
        })
    }
}
#[derive(Clone, Copy)]
pub struct EvaluationLimits {
    pub maximum_steps: usize,
    pub maximum_depth: usize,
}
impl Default for EvaluationLimits {
    fn default() -> Self {
        Self {
            maximum_steps: 65536,
            maximum_depth: 64,
        }
    }
}
struct Evaluator<'a, 'c, C: ?Sized> {
    arena: &'a ExprArena,
    context: &'a C,
    cancel: &'c CancellationToken,
    limits: EvaluationLimits,
    steps: usize,
}
impl ExprArena {
    pub fn evaluate<'a, C: EvaluationContext + ?Sized>(
        &'a self,
        root: ExprId,
        context: &'a C,
        cancel: &CancellationToken,
    ) -> Result<EvaluatedValue<'a>, LanguageError> {
        self.evaluate_with_limits(root, context, EvaluationLimits::default(), cancel)
    }
    pub fn evaluate_with_limits<'a, C: EvaluationContext + ?Sized>(
        &'a self,
        root: ExprId,
        context: &'a C,
        limits: EvaluationLimits,
        cancel: &CancellationToken,
    ) -> Result<EvaluatedValue<'a>, LanguageError> {
        if limits.maximum_steps == 0
            || limits.maximum_steps > 65536
            || limits.maximum_depth == 0
            || limits.maximum_depth > 64
        {
            return Err(LanguageError::new(ErrorCode::InvalidLimits, Span::at(0, 0)));
        }
        Evaluator {
            arena: self,
            context,
            cancel,
            limits,
            steps: 0,
        }
        .evaluate(root, 1)
    }
}
impl crate::TypedFilter {
    pub fn matches<C: EvaluationContext + ?Sized>(
        self,
        arena: &ExprArena,
        context: &C,
        cancel: &CancellationToken,
    ) -> Result<bool, LanguageError> {
        Ok(
            TruthValue::from_value(arena.evaluate(self.root(), context, cancel)?.value())?
                == TruthValue::True,
        )
    }
}
impl<'a, C: EvaluationContext + ?Sized> Evaluator<'a, '_, C> {
    fn charge(&mut self, amount: usize, span: Span) -> Result<(), LanguageError> {
        self.steps = self
            .steps
            .checked_add(amount)
            .filter(|n| *n <= self.limits.maximum_steps)
            .ok_or_else(|| LanguageError::new(ErrorCode::Limit, span))?;
        Ok(())
    }
    fn evaluate(&mut self, id: ExprId, depth: usize) -> Result<EvaluatedValue<'a>, LanguageError> {
        let node = self.arena.syntax(id)?;
        let span = node.span();
        crate::lexer::check_cancel(self.cancel, span.start())?;
        if self.steps >= self.limits.maximum_steps || depth > self.limits.maximum_depth {
            return Err(LanguageError::new(ErrorCode::Limit, span));
        }
        self.steps += 1;
        let located = |e: LanguageError| LanguageError::new(e.category(), span);
        match node.kind() {
            ExprKind::Literal(value) => Ok(EvaluatedValue::Borrowed(value)),
            ExprKind::Path(path) => {
                self.charge(path.segments().len(), span)?;
                match self.context.field(path).map_err(located)? {
                    FieldValue::Missing => Ok(EvaluatedValue::Missing),
                    FieldValue::Present(value) => Ok(EvaluatedValue::Borrowed(value)),
                }
            }
            ExprKind::Binding(name) => Ok(EvaluatedValue::Borrowed(
                self.context.parameter(name).map_err(located)?,
            )),
            ExprKind::Group(inner) => self.evaluate(*inner, depth + 1),
            ExprKind::Call { function, argument } => {
                let value = self.evaluate(*argument, depth + 1)?;
                Ok(EvaluatedValue::Computed(V::Boolean(match function {
                    PureFunction::Exists => value.value().is_some(),
                    PureFunction::IsNull => matches!(value.value(), Some(V::Null)),
                })))
            }
            ExprKind::Unary {
                operator: U::Not,
                operand,
            } => {
                let value = TruthValue::from_value(self.evaluate(*operand, depth + 1)?.value())
                    .map_err(located)?;
                Ok(match value {
                    TruthValue::True => TruthValue::False,
                    TruthValue::False => TruthValue::True,
                    TruthValue::Unknown => TruthValue::Unknown,
                }
                .computed())
            }
            ExprKind::Binary {
                operator,
                left,
                right,
            } if matches!(operator, B::And | B::Or) => {
                let left = TruthValue::from_value(self.evaluate(*left, depth + 1)?.value())
                    .map_err(located)?;
                if *operator == B::And && left == TruthValue::False {
                    return Ok(TruthValue::False.computed());
                }
                if *operator == B::Or && left == TruthValue::True {
                    return Ok(TruthValue::True.computed());
                }
                let right = TruthValue::from_value(self.evaluate(*right, depth + 1)?.value())
                    .map_err(located)?;
                let value = match (operator, left, right) {
                    (B::And, _, TruthValue::False) => TruthValue::False,
                    (B::And, TruthValue::True, TruthValue::True) => TruthValue::True,
                    (B::Or, _, TruthValue::True) => TruthValue::True,
                    (B::Or, TruthValue::False, TruthValue::False) => TruthValue::False,
                    _ => TruthValue::Unknown,
                };
                Ok(value.computed())
            }
            ExprKind::Binary {
                operator,
                left,
                right,
            } if matches!(
                operator,
                B::Equal | B::NotEqual | B::Less | B::LessEqual | B::Greater | B::GreaterEqual
            ) =>
            {
                let left = self.evaluate(*left, depth + 1)?;
                let right = self.evaluate(*right, depth + 1)?;
                let (Some(left), Some(right)) = (left.value(), right.value()) else {
                    return Ok(TruthValue::Unknown.computed());
                };
                let bytes = match (left, right) {
                    (V::String(a), V::String(b)) => a.len().saturating_add(b.len()),
                    (V::Binary(a), V::Binary(b)) => a.len().saturating_add(b.len()),
                    _ => 0,
                };
                self.charge(bytes / 64, span)?;
                Ok(
                    match crate::compare_values(*operator, left, right).map_err(located)? {
                        Some(true) => TruthValue::True,
                        Some(false) => TruthValue::False,
                        None => TruthValue::Unknown,
                    }
                    .computed(),
                )
            }
            ExprKind::Unary { operator, operand } => {
                let value = self.evaluate(*operand, depth + 1)?;
                let Some(value) = value.value() else {
                    return Ok(EvaluatedValue::Missing);
                };
                if matches!(value, V::Null) {
                    return Ok(EvaluatedValue::Computed(V::Null));
                }
                let result = match operator {
                    U::Negate => orven_core::arithmetic::negate(value),
                    U::Positive => orven_core::arithmetic::positive(value),
                    _ => return Err(LanguageError::new(ErrorCode::TypeMismatch, span)),
                };
                Ok(EvaluatedValue::Computed(
                    result.map_err(|e| numeric_error(e, span))?,
                ))
            }
            ExprKind::Binary {
                operator,
                left,
                right,
            } => {
                use orven_core::arithmetic::{ArithmeticOperator as O, arithmetic};
                let operator = match operator {
                    B::Add => O::Add,
                    B::Subtract => O::Subtract,
                    B::Multiply => O::Multiply,
                    B::Divide => O::Divide,
                    B::Remainder => O::Remainder,
                    _ => return Err(LanguageError::new(ErrorCode::TypeMismatch, span)),
                };
                let left = self.evaluate(*left, depth + 1)?;
                let right = self.evaluate(*right, depth + 1)?;
                let (Some(left), Some(right)) = (left.value(), right.value()) else {
                    return Ok(EvaluatedValue::Missing);
                };
                if matches!(left, V::Null) || matches!(right, V::Null) {
                    return Ok(EvaluatedValue::Computed(V::Null));
                }
                if matches!(left, V::Decimal(_)) {
                    let cost = if matches!(operator, O::Divide | O::Remainder) {
                        512
                    } else {
                        64
                    };
                    self.steps = self
                        .steps
                        .checked_add(cost)
                        .filter(|n| *n <= self.limits.maximum_steps)
                        .ok_or_else(|| LanguageError::new(ErrorCode::Limit, span))?;
                }
                Ok(EvaluatedValue::Computed(
                    arithmetic(operator, left, right).map_err(|e| numeric_error(e, span))?,
                ))
            }
            _ => Err(LanguageError::new(ErrorCode::ExecutionUnsupported, span)),
        }
    }
}
pub(crate) fn numeric_error(
    error: orven_core::arithmetic::ArithmeticError,
    span: Span,
) -> LanguageError {
    use orven_core::arithmetic::ArithmeticError as E;
    LanguageError::new(
        match error {
            E::Type => ErrorCode::TypeMismatch,
            E::Overflow => ErrorCode::NumericOverflow,
            E::DivisionByZero => ErrorCode::DivisionByZero,
            E::Inexact => ErrorCode::DecimalInexact,
        },
        span,
    )
}
