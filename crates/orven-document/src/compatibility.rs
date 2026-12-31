use crate::{SchemaDefinition, ValueType};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CompatibilityIssueKind {
    VersionOrder,
    NumericBoundsNarrowed,
    EnumerationNarrowed,
    UnknownFieldsNarrowed,
    FieldRemoved,
    TypeNarrowed,
    NullabilityNarrowed,
    RequiredFieldAdded,
    ComputedRuleChanged,
    ReferenceTargetNarrowed,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CompatibilityIssue {
    pub field: Option<String>,
    pub kind: CompatibilityIssueKind,
}
pub struct SchemaCompatibility {
    pub issues: Vec<CompatibilityIssue>,
}
impl SchemaCompatibility {
    pub fn is_compatible(&self) -> bool {
        self.issues.is_empty()
    }
}
impl SchemaDefinition {
    pub fn compatibility_from(&self, previous: &Self) -> SchemaCompatibility {
        let mut issues = Vec::new();
        let mut issue = |field: Option<&str>, kind| {
            issues.push(CompatibilityIssue {
                field: field.map(str::to_owned),
                kind,
            })
        };
        if previous.version().get().checked_add(1) != Some(self.version().get()) {
            issue(None, CompatibilityIssueKind::VersionOrder)
        }
        if previous.allows_unknown() && !self.allows_unknown() {
            issue(None, CompatibilityIssueKind::UnknownFieldsNarrowed)
        }
        for (name, old) in previous.fields() {
            match self.fields().get(name) {
                None if !self.allows_unknown() => {
                    issue(Some(name), CompatibilityIssueKind::FieldRemoved)
                }
                Some(new) => {
                    if new.minimum.as_ref().is_some_and(|b| {
                        old.minimum.as_ref().is_none_or(|a| {
                            crate::schema::numeric_order(a, b).is_none_or(|o| o.is_lt())
                        })
                    }) || new.maximum.as_ref().is_some_and(|b| {
                        old.maximum.as_ref().is_none_or(|a| {
                            crate::schema::numeric_order(a, b).is_none_or(|o| o.is_gt())
                        })
                    }) {
                        issue(Some(name), CompatibilityIssueKind::NumericBoundsNarrowed);
                    }
                    if !new.enumeration.is_empty()
                        && (old.enumeration.is_empty()
                            || old.enumeration.iter().any(|v| !new.enumeration.contains(v)))
                    {
                        issue(Some(name), CompatibilityIssueKind::EnumerationNarrowed);
                    }
                    if new.kind != old.kind && new.kind != ValueType::Any {
                        issue(Some(name), CompatibilityIssueKind::TypeNarrowed)
                    }
                    if old.nullable && !new.nullable {
                        issue(Some(name), CompatibilityIssueKind::NullabilityNarrowed)
                    }
                    if !old.required && new.required && new.default.is_none() {
                        issue(Some(name), CompatibilityIssueKind::RequiredFieldAdded)
                    }
                    if old.computed != new.computed {
                        issue(Some(name), CompatibilityIssueKind::ComputedRuleChanged)
                    }
                    if new.reference_target.is_some()
                        && old.reference_target != new.reference_target
                    {
                        issue(Some(name), CompatibilityIssueKind::ReferenceTargetNarrowed)
                    }
                }
                _ => (),
            }
        }
        for (name, new) in self.fields() {
            if previous.fields().contains_key(name) {
                continue;
            }
            if new.computed.is_some() {
                issue(Some(name), CompatibilityIssueKind::ComputedRuleChanged)
            }
            if previous.allows_unknown() && (new.kind != ValueType::Any || !new.nullable) {
                issue(Some(name), CompatibilityIssueKind::TypeNarrowed)
            }
            if new.required && new.default.is_none() {
                issue(Some(name), CompatibilityIssueKind::RequiredFieldAdded)
            }
        }
        SchemaCompatibility { issues }
    }
}
