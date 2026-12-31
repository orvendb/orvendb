use crate::{DocumentError, ValueLimits, check_field_name, decode_value, encode_value};
use orven_core::{Revision, value::DocumentValue};
use std::{collections::BTreeMap, num::NonZeroU64};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ValueType {
    Reference,
    Any,
    Boolean,
    Integer,
    Unsigned,
    Float,
    Decimal,
    String,
    Timestamp,
    Uuid,
    Binary,
    Object,
    Array,
}
impl ValueType {
    pub fn label(self) -> &'static str {
        match self {
            Self::Reference => "reference",
            Self::Any => "any",
            Self::Boolean => "boolean",
            Self::Integer => "integer",
            Self::Unsigned => "unsigned",
            Self::Float => "float",
            Self::Decimal => "decimal",
            Self::String => "string",
            Self::Timestamp => "timestamp",
            Self::Uuid => "uuid",
            Self::Binary => "binary",
            Self::Object => "object",
            Self::Array => "array",
        }
    }
    pub fn parse(label: &str) -> Result<Self, DocumentError> {
        Ok(match label {
            "reference" => Self::Reference,
            "any" => Self::Any,
            "boolean" => Self::Boolean,
            "integer" => Self::Integer,
            "unsigned" => Self::Unsigned,
            "float" => Self::Float,
            "decimal" => Self::Decimal,
            "string" => Self::String,
            "timestamp" => Self::Timestamp,
            "uuid" => Self::Uuid,
            "binary" => Self::Binary,
            "object" => Self::Object,
            "array" => Self::Array,
            _ => return Err(DocumentError::TypeMismatch),
        })
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct FieldRule {
    pub enumeration: Vec<String>,
    pub minimum: Option<DocumentValue>,
    pub maximum: Option<DocumentValue>,
    pub reference_target: Option<crate::ReferenceTarget>,
    pub computed: Option<crate::PureExpression>,
    pub default: Option<DocumentValue>,
    pub required: bool,
    pub kind: ValueType,
    pub nullable: bool,
}
impl FieldRule {
    pub fn new(kind: ValueType) -> Self {
        Self {
            enumeration: Vec::new(),
            minimum: None,
            maximum: None,
            reference_target: None,
            computed: None,
            default: None,
            required: false,
            kind,
            nullable: false,
        }
    }
    pub fn accepts(&self, value: &DocumentValue) -> bool {
        if matches!(value, DocumentValue::Null) {
            self.nullable
        } else if self.kind == ValueType::Reference {
            matches!(value,DocumentValue::Reference(reference) if self.reference_target.as_ref().is_none_or(|target|target.accepts(reference)))
        } else {
            (self.kind == ValueType::Any || self.kind.label() == value.kind())
                && (self.enumeration.is_empty()
                    || matches!(value, DocumentValue::String(v) if self.enumeration.contains(v)))
                && self
                    .minimum
                    .as_ref()
                    .is_none_or(|bound| numeric_order(value, bound).is_some_and(|o| !o.is_lt()))
                && self
                    .maximum
                    .as_ref()
                    .is_none_or(|bound| numeric_order(value, bound).is_some_and(|o| !o.is_gt()))
        }
    }
    fn to_value(&self) -> DocumentValue {
        let mut fields = BTreeMap::from([
            ("required".into(), DocumentValue::Boolean(self.required)),
            (
                "type".into(),
                DocumentValue::String(self.kind.label().into()),
            ),
            ("nullable".into(), DocumentValue::Boolean(self.nullable)),
        ]);
        for (name, bound) in [("minimum", &self.minimum), ("maximum", &self.maximum)] {
            if let Some(value) = bound {
                fields.insert(name.into(), value.clone());
            }
        }
        if !self.enumeration.is_empty() {
            fields.insert(
                "enum".into(),
                DocumentValue::Array(
                    self.enumeration
                        .iter()
                        .cloned()
                        .map(DocumentValue::String)
                        .collect(),
                ),
            );
        }
        if let Some(value) = &self.default {
            fields.insert("default".into(), value.clone());
        }
        if let Some(expression) = &self.computed {
            fields.insert("computed".into(), expression.to_value());
        }
        if let Some(target) = &self.reference_target {
            fields.insert("reference_target".into(), target.to_value());
        }
        DocumentValue::Object(fields)
    }
    fn from_value(value: &DocumentValue) -> Result<Self, DocumentError> {
        let DocumentValue::Object(fields) = value else {
            return Err(DocumentError::Encoding);
        };
        if fields.len() < 2
            || fields.len() > 9
            || fields.keys().any(|key| {
                !matches!(
                    key.as_str(),
                    "type"
                        | "nullable"
                        | "required"
                        | "default"
                        | "computed"
                        | "reference_target"
                        | "minimum"
                        | "maximum"
                        | "enum"
                )
            })
        {
            return Err(DocumentError::Encoding);
        }
        let Some(DocumentValue::String(kind)) = fields.get("type") else {
            return Err(DocumentError::Encoding);
        };
        let Some(DocumentValue::Boolean(nullable)) = fields.get("nullable") else {
            return Err(DocumentError::Encoding);
        };
        Ok(Self {
            enumeration: match fields.get("enum") {
                None => Vec::new(),
                Some(DocumentValue::Array(values)) if !values.is_empty() && values.len() <= 128 => {
                    values
                        .iter()
                        .map(|v| {
                            if let DocumentValue::String(v) = v {
                                Ok(v.clone())
                            } else {
                                Err(DocumentError::Encoding)
                            }
                        })
                        .collect::<Result<_, _>>()?
                }
                _ => return Err(DocumentError::Encoding),
            },
            minimum: fields.get("minimum").cloned(),
            maximum: fields.get("maximum").cloned(),
            reference_target: fields
                .get("reference_target")
                .map(crate::ReferenceTarget::from_value)
                .transpose()?,
            computed: fields
                .get("computed")
                .map(crate::PureExpression::from_value)
                .transpose()?,
            default: fields.get("default").cloned(),
            required: match fields.get("required") {
                None => false,
                Some(DocumentValue::Boolean(value)) => *value,
                _ => return Err(DocumentError::Encoding),
            },
            kind: ValueType::parse(kind)?,
            nullable: *nullable,
        })
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SchemaIdentity {
    version: NonZeroU64,
    revision: Revision,
}
impl SchemaIdentity {
    pub fn new(version: u64, revision: Revision) -> Result<Self, DocumentError> {
        Ok(Self {
            version: NonZeroU64::new(version).ok_or(DocumentError::TypeMismatch)?,
            revision,
        })
    }
    pub fn version(self) -> NonZeroU64 {
        self.version
    }
    pub fn revision(self) -> Revision {
        self.revision
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct SchemaDefinition {
    version: NonZeroU64,
    fields: BTreeMap<String, FieldRule>,
    allow_unknown: bool,
}
pub fn schema_limits() -> ValueLimits {
    ValueLimits {
        maximum_bytes: 65536,
        maximum_nodes: 4096,
        maximum_fields: 256,
        maximum_array_entries: 1024,
        maximum_string_bytes: 4096,
        maximum_binary_bytes: 65536,
        maximum_working_bytes: 1_048_576,
        ..ValueLimits::default()
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SchemaViolationKind {
    MissingRequired,
    UnexpectedField,
    WrongType,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SchemaViolation {
    pub field: String,
    pub kind: SchemaViolationKind,
}
impl SchemaDefinition {
    fn computed_order(&self) -> Result<Vec<&str>, DocumentError> {
        let count = self
            .fields
            .values()
            .filter(|rule| rule.computed.is_some())
            .count();
        let mut order = Vec::new();
        order.try_reserve_exact(count)?;
        while order.len() < count {
            let before = order.len();
            for (name, rule) in &self.fields {
                if let Some(expression) = &rule.computed
                    && !order.contains(&name.as_str())
                {
                    for dependency in expression.dependencies() {
                        if !self.fields.contains_key(dependency) {
                            return Err(DocumentError::TypeMismatch);
                        }
                    }
                    if expression.dependencies().all(|dependency| {
                        self.fields
                            .get(dependency)
                            .is_some_and(|rule| rule.computed.is_none())
                            || order.contains(&dependency)
                    }) {
                        order.push(name.as_str());
                    }
                }
            }
            if order.len() == before {
                return Err(DocumentError::TypeMismatch);
            }
        }
        Ok(order)
    }
    pub fn prepare(
        &self,
        value: DocumentValue,
        limits: ValueLimits,
    ) -> Result<DocumentValue, DocumentError> {
        let mut projected = crate::measure_value(&value, limits)?;
        let DocumentValue::Object(mut fields) = value else {
            return Err(DocumentError::TypeMismatch);
        };
        let mut field_count = fields.len();
        for (name, rule) in &self.fields {
            if !fields.contains_key(name)
                && let Some(default) = &rule.default
            {
                let added = crate::measure_value(default, limits)?;
                projected.encoded_bytes = projected
                    .encoded_bytes
                    .saturating_add(2 + name.len() + added.encoded_bytes - 8);
                projected.nodes = projected.nodes.saturating_add(added.nodes);
                projected.depth = projected.depth.max(added.depth + 1);
                field_count += 1;
            }
        }
        if projected.encoded_bytes > limits.maximum_bytes
            || projected.nodes > limits.maximum_nodes
            || projected.depth > limits.maximum_depth
            || field_count > limits.maximum_fields
            || projected
                .encoded_bytes
                .saturating_mul(2)
                .saturating_add(projected.nodes.saturating_mul(128))
                > limits.maximum_working_bytes
        {
            return Err(DocumentError::Limit);
        }
        for (name, rule) in &self.fields {
            if !fields.contains_key(name)
                && let Some(default) = &rule.default
            {
                fields.insert(name.clone(), default.clone());
            }
        }
        for name in self.computed_order()? {
            let expression = self
                .fields
                .get(name)
                .and_then(|rule| rule.computed.as_ref())
                .ok_or(DocumentError::TypeMismatch)?;
            let value = expression.evaluate(&fields, limits)?;
            fields.insert(name.to_owned(), value);
            crate::value_codec::measure_object_fields(&fields, limits)?;
        }
        let value = DocumentValue::Object(fields);
        self.validate(&value, limits)?;
        Ok(value)
    }
    pub fn validate(
        &self,
        value: &DocumentValue,
        limits: ValueLimits,
    ) -> Result<crate::ValueFootprint, DocumentError> {
        let footprint = crate::measure_value(value, limits)?;
        let DocumentValue::Object(fields) = value else {
            return Err(DocumentError::TypeMismatch);
        };
        for name in fields.keys() {
            if !self.allow_unknown && !self.fields.contains_key(name) {
                return Err(DocumentError::Validation(SchemaViolation {
                    field: name.clone(),
                    kind: SchemaViolationKind::UnexpectedField,
                }));
            }
        }
        for (name, rule) in &self.fields {
            match fields.get(name) {
                None if rule.required => {
                    return Err(DocumentError::Validation(SchemaViolation {
                        field: name.clone(),
                        kind: SchemaViolationKind::MissingRequired,
                    }));
                }
                Some(value) if !rule.accepts(value) => {
                    return Err(DocumentError::Validation(SchemaViolation {
                        field: name.clone(),
                        kind: SchemaViolationKind::WrongType,
                    }));
                }
                _ => (),
            }
        }
        Ok(footprint)
    }
    pub fn new(
        version: u64,
        fields: BTreeMap<String, FieldRule>,
        allow_unknown: bool,
    ) -> Result<Self, DocumentError> {
        if fields.len() > 128 {
            return Err(DocumentError::Limit);
        }
        let mut constraint_bytes = 0usize;
        let mut constraint_nodes = 0usize;
        for rule in fields.values() {
            constraint_nodes = constraint_nodes.saturating_add(rule.enumeration.len());
            for value in &rule.enumeration {
                constraint_bytes = constraint_bytes
                    .saturating_add(8)
                    .saturating_add(value.len());
            }
            if constraint_bytes > schema_limits().maximum_bytes
                || constraint_nodes > schema_limits().maximum_nodes
            {
                return Err(DocumentError::Limit);
            }
        }
        for (name, rule) in &fields {
            check_field_name(name)?;
            if rule.enumeration.len() > 128
                || rule
                    .enumeration
                    .iter()
                    .any(|v| v.len() > schema_limits().maximum_string_bytes)
            {
                return Err(DocumentError::Limit);
            }
            if !rule.enumeration.is_empty()
                && (rule.kind != ValueType::String
                    || rule
                        .enumeration
                        .iter()
                        .enumerate()
                        .any(|(i, v)| rule.enumeration.iter().take(i).any(|p| p == v)))
            {
                return Err(DocumentError::TypeMismatch);
            }
            for bound in [&rule.minimum, &rule.maximum].into_iter().flatten() {
                if bound.kind() != rule.kind.label() || numeric_order(bound, bound).is_none() {
                    return Err(DocumentError::TypeMismatch);
                }
            }
            if let (Some(min), Some(max)) = (&rule.minimum, &rule.maximum)
                && numeric_order(min, max).is_none_or(|order| order.is_gt())
            {
                return Err(DocumentError::TypeMismatch);
            }
            if rule.reference_target.is_some() && rule.kind != ValueType::Reference {
                return Err(DocumentError::TypeMismatch);
            }
            if rule.computed.is_some() && rule.default.is_some() {
                return Err(DocumentError::TypeMismatch);
            }
            if let Some(default) = &rule.default
                && !rule.accepts(default)
            {
                return Err(DocumentError::Validation(SchemaViolation {
                    field: name.clone(),
                    kind: SchemaViolationKind::WrongType,
                }));
            }
        }
        let schema = Self {
            version: NonZeroU64::new(version).ok_or(DocumentError::TypeMismatch)?,
            fields,
            allow_unknown,
        };
        schema.encode()?;
        schema.computed_order()?;
        Ok(schema)
    }
    pub fn version(&self) -> NonZeroU64 {
        self.version
    }
    pub fn fields(&self) -> &BTreeMap<String, FieldRule> {
        &self.fields
    }
    pub fn allows_unknown(&self) -> bool {
        self.allow_unknown
    }
    pub fn encode(&self) -> Result<Vec<u8>, DocumentError> {
        let limits = schema_limits();
        let mut projected = crate::ValueFootprint {
            encoded_bytes: 61,
            nodes: 4,
            depth: 2,
            estimated_memory_bytes: 0,
        };
        for (name, rule) in &self.fields {
            for bound in [&rule.minimum, &rule.maximum].into_iter().flatten() {
                let size = crate::measure_value(bound, limits)?;
                projected.encoded_bytes = projected
                    .encoded_bytes
                    .saturating_add(16 + size.encoded_bytes);
                projected.nodes = projected.nodes.saturating_add(size.nodes);
                projected.depth = projected.depth.max(3 + size.depth);
            }
            for value in &rule.enumeration {
                if value.len() > limits.maximum_string_bytes {
                    return Err(DocumentError::Limit);
                }
                projected.encoded_bytes = projected.encoded_bytes.saturating_add(8 + value.len());
                projected.nodes = projected.nodes.saturating_add(1);
                projected.depth = projected.depth.max(5);
                projected = projected.checked(limits)?;
            }
            projected.encoded_bytes = projected
                .encoded_bytes
                .saturating_add(42 + name.len() + rule.kind.label().len());
            projected.nodes += 4;
            projected.depth = projected.depth.max(4);
            if let Some(value) = &rule.default {
                let size = crate::measure_value(value, limits)?;
                projected.encoded_bytes = projected
                    .encoded_bytes
                    .saturating_add(1 + size.encoded_bytes);
                projected.nodes = projected.nodes.saturating_add(size.nodes);
                projected.depth = projected.depth.max(3 + size.depth);
            }
            if let Some(expression) = &rule.computed {
                let size = expression.encoded_footprint(limits)?;
                projected.encoded_bytes = projected
                    .encoded_bytes
                    .saturating_add(2 + size.encoded_bytes);
                projected.nodes = projected.nodes.saturating_add(size.nodes);
                projected.depth = projected.depth.max(3 + size.depth);
            }
            if let Some(target) = &rule.reference_target {
                let size = crate::measure_value(&target.to_value(), limits)?;
                projected.encoded_bytes = projected
                    .encoded_bytes
                    .saturating_add(10 + size.encoded_bytes);
                projected.nodes = projected.nodes.saturating_add(size.nodes);
                projected.depth = projected.depth.max(3 + size.depth);
            }
            projected = projected.checked(limits)?;
        }
        let rules = self
            .fields
            .iter()
            .map(|(name, rule)| (name.clone(), rule.to_value()))
            .collect();
        let mut root = BTreeMap::from([
            (
                "version".into(),
                DocumentValue::Unsigned(self.version.get()),
            ),
            (
                "allow_unknown".into(),
                DocumentValue::Boolean(self.allow_unknown),
            ),
            ("fields".into(), DocumentValue::Object(rules)),
        ]);
        if self
            .fields
            .values()
            .any(|r| !r.enumeration.is_empty() || r.minimum.is_some() || r.maximum.is_some())
        {
            root.insert("format".into(), DocumentValue::Unsigned(2));
        }
        encode_value(&DocumentValue::Object(root), schema_limits())
    }
    pub fn decode(bytes: &[u8]) -> Result<Self, DocumentError> {
        let DocumentValue::Object(mut root) = decode_value(bytes, schema_limits())? else {
            return Err(DocumentError::Encoding);
        };
        let format = root.remove("format");
        if !matches!(format, None | Some(DocumentValue::Unsigned(2))) {
            return Err(DocumentError::Encoding);
        }
        if root.len() != 3 {
            return Err(DocumentError::Encoding);
        }
        let Some(DocumentValue::Unsigned(version)) = root.remove("version") else {
            return Err(DocumentError::Encoding);
        };
        let Some(DocumentValue::Boolean(allow_unknown)) = root.remove("allow_unknown") else {
            return Err(DocumentError::Encoding);
        };
        let Some(DocumentValue::Object(fields)) = root.remove("fields") else {
            return Err(DocumentError::Encoding);
        };
        let mut rules = BTreeMap::new();
        for (name, value) in fields {
            rules.insert(name, FieldRule::from_value(&value)?);
        }
        if format.is_none()
            && rules.values().any(|r: &FieldRule| {
                !r.enumeration.is_empty() || r.minimum.is_some() || r.maximum.is_some()
            })
        {
            return Err(DocumentError::Encoding);
        }
        Self::new(version, rules, allow_unknown)
    }
}

pub(crate) fn numeric_order(a: &DocumentValue, b: &DocumentValue) -> Option<std::cmp::Ordering> {
    use DocumentValue as V;
    Some(match (a, b) {
        (V::Integer(a), V::Integer(b)) => a.cmp(b),
        (V::Unsigned(a), V::Unsigned(b)) => a.cmp(b),
        (V::Float(a), V::Float(b)) => a.get().partial_cmp(&b.get())?,
        (V::Decimal(a), V::Decimal(b)) => orven_core::numeric::compare_decimal(*a, *b),
        _ => return None,
    })
}
