use crate::{ErrorCode, LanguageError, Span};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

#[derive(Clone, Copy, Debug)]
pub struct LanguageLimits {
    pub maximum_source_bytes: usize,
    pub maximum_tokens: usize,
    pub maximum_depth: usize,
    pub maximum_nodes: usize,
    pub maximum_statements: usize,
    pub maximum_fields: usize,
    pub maximum_array_entries: usize,
    pub maximum_name_bytes: usize,
    pub maximum_string_bytes: usize,
    pub maximum_literal_bytes: usize,
    pub maximum_duration_millis: u64,
    pub maximum_working_bytes: usize,
}
impl Default for LanguageLimits {
    fn default() -> Self {
        Self {
            maximum_source_bytes: 1_048_576,
            maximum_tokens: 65536,
            maximum_depth: 64,
            maximum_nodes: 32768,
            maximum_statements: 1024,
            maximum_fields: 1024,
            maximum_array_entries: 4096,
            maximum_name_bytes: 128,
            maximum_string_bytes: 1_048_576,
            maximum_literal_bytes: 128,
            maximum_duration_millis: 86_400_000,
            maximum_working_bytes: 16_777_216,
        }
    }
}
impl LanguageLimits {
    pub fn validate(self) -> Result<Self, LanguageError> {
        let bounds = [
            (self.maximum_source_bytes, 1_048_576),
            (self.maximum_tokens, 65536),
            (self.maximum_depth, 64),
            (self.maximum_nodes, 32768),
            (self.maximum_statements, 1024),
            (self.maximum_fields, 1024),
            (self.maximum_array_entries, 32768),
            (self.maximum_name_bytes, 128),
            (self.maximum_string_bytes, 1_048_576),
            (self.maximum_literal_bytes, 128),
            (self.maximum_working_bytes, 67_108_864),
        ];
        if bounds.into_iter().any(|(n, max)| n == 0 || n > max)
            || self.maximum_duration_millis == 0
            || self.maximum_duration_millis > 86_400_000
        {
            return Err(LanguageError::new(ErrorCode::InvalidLimits, Span::at(0, 0)));
        }
        Ok(self)
    }
}
#[derive(Clone, Copy, Debug, Default)]
pub struct LanguageUsage {
    pub source_bytes: usize,
    pub tokens: usize,
    pub nodes: usize,
    pub statements: usize,
    pub maximum_depth: usize,
    pub accounted_bytes: usize,
    pub peak_accounted_bytes: usize,
}
struct State {
    limits: LanguageLimits,
    source_bytes: usize,
    bytes: AtomicUsize,
    peak: AtomicUsize,
    tokens: AtomicUsize,
    nodes: AtomicUsize,
    statements: AtomicUsize,
    depth: AtomicUsize,
}
#[derive(Clone)]
pub(crate) struct Budget(Arc<State>);
pub(crate) struct Temporary {
    budget: Budget,
    bytes: usize,
}
impl Temporary {
    pub(crate) fn add(&mut self, bytes: usize, span: Span) -> Result<(), LanguageError> {
        self.budget.charge(bytes, span)?;
        self.bytes += bytes;
        Ok(())
    }
}
impl Drop for Temporary {
    fn drop(&mut self) {
        self.budget.release(self.bytes);
    }
}
impl Budget {
    pub(crate) fn same_session(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
    pub(crate) fn new(source_bytes: usize, limits: LanguageLimits) -> Result<Self, LanguageError> {
        let limits = limits.validate()?;
        let initial = source_bytes
            .saturating_add(size_of::<State>())
            .saturating_add(2 * size_of::<usize>());
        if source_bytes > limits.maximum_source_bytes || initial > limits.maximum_working_bytes {
            return Err(LanguageError::new(
                ErrorCode::Limit,
                Span::at(0, source_bytes),
            ));
        }
        Ok(Self(Arc::new(State {
            limits,
            source_bytes,
            bytes: AtomicUsize::new(initial),
            peak: AtomicUsize::new(initial),
            tokens: AtomicUsize::new(0),
            nodes: AtomicUsize::new(0),
            statements: AtomicUsize::new(0),
            depth: AtomicUsize::new(0),
        })))
    }
    pub(crate) fn limits(&self) -> LanguageLimits {
        self.0.limits
    }
    pub(crate) fn usage(&self) -> LanguageUsage {
        LanguageUsage {
            source_bytes: self.0.source_bytes,
            tokens: self.0.tokens.load(Ordering::Relaxed),
            nodes: self.0.nodes.load(Ordering::Relaxed),
            statements: self.0.statements.load(Ordering::Relaxed),
            maximum_depth: self.0.depth.load(Ordering::Relaxed),
            accounted_bytes: self.0.bytes.load(Ordering::Relaxed),
            peak_accounted_bytes: self.0.peak.load(Ordering::Relaxed),
        }
    }
    pub(crate) fn charge(&self, bytes: usize, span: Span) -> Result<(), LanguageError> {
        let before = self
            .0
            .bytes
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                n.checked_add(bytes)
                    .filter(|n| *n <= self.0.limits.maximum_working_bytes)
            })
            .map_err(|_| LanguageError::new(ErrorCode::Limit, span))?;
        self.0.peak.fetch_max(before + bytes, Ordering::Relaxed);
        Ok(())
    }
    pub(crate) fn release(&self, bytes: usize) {
        self.0.bytes.fetch_sub(bytes, Ordering::Relaxed);
    }
    pub(crate) fn temporary(&self, bytes: usize, span: Span) -> Result<Temporary, LanguageError> {
        self.charge(bytes, span)?;
        Ok(Temporary {
            budget: self.clone(),
            bytes,
        })
    }
    fn count(counter: &AtomicUsize, maximum: usize, span: Span) -> Result<(), LanguageError> {
        counter
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                (n < maximum).then_some(n + 1)
            })
            .map_err(|_| LanguageError::new(ErrorCode::Limit, span))?;
        Ok(())
    }
    pub(crate) fn token(&self, span: Span) -> Result<(), LanguageError> {
        Self::count(&self.0.tokens, self.0.limits.maximum_tokens, span)
    }
    pub(crate) fn statement(&self, span: Span) -> Result<(), LanguageError> {
        Self::count(&self.0.statements, self.0.limits.maximum_statements, span)
    }
    pub(crate) fn depth(&self, depth: usize, span: Span) -> Result<(), LanguageError> {
        if depth > self.0.limits.maximum_depth {
            return Err(LanguageError::new(ErrorCode::Limit, span));
        }
        self.0.depth.fetch_max(depth, Ordering::Relaxed);
        Ok(())
    }
    pub(crate) fn node(&self, depth: usize, span: Span) -> Result<(), LanguageError> {
        self.depth(depth, span)?;
        Self::count(&self.0.nodes, self.0.limits.maximum_nodes, span)
    }
    pub(crate) fn reserve<T>(
        &self,
        values: &mut Vec<T>,
        additional: usize,
        maximum: usize,
        span: Span,
    ) -> Result<(), LanguageError> {
        let needed = values
            .len()
            .checked_add(additional)
            .filter(|n| *n <= maximum)
            .ok_or_else(|| LanguageError::new(ErrorCode::Limit, span))?;
        if needed <= values.capacity() {
            return Ok(());
        }
        let available = self
            .0
            .limits
            .maximum_working_bytes
            .saturating_sub(self.0.bytes.load(Ordering::Relaxed));
        let size = size_of::<T>().max(1);
        let target = values
            .capacity()
            .saturating_mul(2)
            .max(needed)
            .max(4)
            .min(maximum)
            .min(values.capacity().saturating_add(available / size));
        if target < needed {
            return Err(LanguageError::new(ErrorCode::Limit, span));
        }
        let old = values.capacity();
        self.charge((target - old) * size, span)?;
        values
            .try_reserve_exact(target - values.len())
            .map_err(|_| LanguageError::new(ErrorCode::Allocation, span))?;
        if values.capacity() > target {
            self.charge((values.capacity() - target) * size, span)?;
        }
        Ok(())
    }
    pub(crate) fn copy(&self, text: &str, span: Span) -> Result<String, LanguageError> {
        self.charge(text.len(), span)?;
        let mut value = String::new();
        value
            .try_reserve_exact(text.len())
            .map_err(|_| LanguageError::new(ErrorCode::Allocation, span))?;
        value.push_str(text);
        if value.capacity() > text.len() {
            self.charge(value.capacity() - text.len(), span)?;
        }
        Ok(value)
    }
    pub(crate) fn string(&self, raw: &str, span: Span) -> Result<String, LanguageError> {
        if raw.len()
            > self
                .0
                .limits
                .maximum_string_bytes
                .saturating_mul(6)
                .saturating_add(2)
        {
            return Err(LanguageError::new(ErrorCode::Limit, span));
        }
        let temporary = self.temporary(raw.len().saturating_mul(4).saturating_add(256), span)?;
        let value =
            crate::decode_string(raw).map_err(|e| LanguageError::new(e.category(), span))?;
        if value.len() > self.0.limits.maximum_string_bytes {
            return Err(LanguageError::new(ErrorCode::Limit, span));
        }
        drop(temporary);
        self.charge(value.capacity(), span)?;
        Ok(value)
    }
    pub(crate) fn numeric(
        &self,
        raw: &str,
        span: Span,
    ) -> Result<crate::NumericLiteral, LanguageError> {
        if raw.len() > self.0.limits.maximum_literal_bytes {
            return Err(LanguageError::new(ErrorCode::Limit, span));
        }
        let _temporary = self.temporary(raw.len().saturating_mul(2), span)?;
        let value =
            crate::parse_numeric(raw).map_err(|e| LanguageError::new(e.category(), span))?;
        if matches!(value, crate::NumericLiteral::DurationMillis(n) if n > self.0.limits.maximum_duration_millis)
        {
            return Err(LanguageError::new(ErrorCode::Limit, span));
        }
        Ok(value)
    }
}
