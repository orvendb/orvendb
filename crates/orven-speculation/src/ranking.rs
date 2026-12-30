use std::cmp::Ordering;

use crate::{AggregateValue, CandidateResult, ComparisonGroup, ReferenceError};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RankingDirection {
    Ascending,
    Descending,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NullOrder {
    First,
    Last,
    Reject,
}
pub struct RankedCandidates<'a> {
    ordered: Vec<&'a CandidateResult>,
}
impl<'a> RankedCandidates<'a> {
    pub fn new(
        group: &'a ComparisonGroup,
        direction: RankingDirection,
        nulls: NullOrder,
    ) -> Result<Self, ReferenceError> {
        let first = group.results().first().ok_or(ReferenceError::Limit)?;
        let is_count = matches!(first.value(), AggregateValue::Count(_));
        let mut ordered = Vec::new();
        ordered.try_reserve_exact(group.results().len())?;
        for result in group.results() {
            if matches!(result.value(), AggregateValue::Count(_)) != is_count
                || (nulls == NullOrder::Reject
                    && matches!(result.value(), AggregateValue::Sum(value) if value.sum.is_none()))
            {
                return Err(ReferenceError::TypeMismatch);
            }
            ordered.push(result);
        }
        ordered.sort_unstable_by(|left, right| {
            let metric = match (left.value(), right.value()) {
                (AggregateValue::Count(left), AggregateValue::Count(right)) => {
                    directional(left.cmp(&right), direction)
                }
                (AggregateValue::Sum(left), AggregateValue::Sum(right)) => {
                    match (left.sum, right.sum) {
                        (Some(left), Some(right)) => {
                            directional(crate::numeric::compare(left, right), direction)
                        }
                        (None, None) => Ordering::Equal,
                        (None, Some(_)) => {
                            if nulls == NullOrder::First {
                                Ordering::Less
                            } else {
                                Ordering::Greater
                            }
                        }
                        (Some(_), None) => {
                            if nulls == NullOrder::First {
                                Ordering::Greater
                            } else {
                                Ordering::Less
                            }
                        }
                    }
                }
                _ => Ordering::Equal,
            };
            metric.then_with(|| {
                left.attribution()
                    .branch()
                    .id()
                    .as_str()
                    .cmp(right.attribution().branch().id().as_str())
            })
        });
        Ok(Self { ordered })
    }
    pub fn ordered(&self) -> &[&'a CandidateResult] {
        &self.ordered
    }
    pub fn winner(&self) -> Option<&'a CandidateResult> {
        self.ordered.first().copied()
    }
}
fn directional(order: Ordering, direction: RankingDirection) -> Ordering {
    if direction == RankingDirection::Descending {
        order.reverse()
    } else {
        order
    }
}
