//! SDK accessor helpers for generated code.
//!
//! The AWS SDK for Rust has inconsistent getter return types: some return `T` directly
//! (e.g., `bool`, required `&str`) while others return `Option<T>`. Since botocore
//! metadata cannot reliably predict which pattern the SDK uses, generated code uses
//! this trait to uniformly handle both cases via `if let Some(v) = x.accessor().into_opt()`.

/// Trait to convert both `T` and `Option<T>` into `Option<T>`.
///
/// This allows generated code to use a single pattern for all SDK getters:
/// ```ignore
/// if let Some(v) = resp.field().into_opt() { ... }
/// ```
///
/// Implementations cover:
/// - `Option<T>` passthrough
/// - Primitive value types: `bool`, `i32`, `i64`, `f32`, `f64`
/// - `&T` blanket impl for all reference types (covers `&str`, `&DateTime`, SDK enums, etc.)
pub trait IntoOpt<T> {
    /// Convert to `Option<T>`.
    fn into_opt(self) -> Option<T>;
}

impl<T> IntoOpt<T> for Option<T> {
    #[inline]
    fn into_opt(self) -> Option<T> {
        self
    }
}

impl IntoOpt<bool> for bool {
    #[inline]
    fn into_opt(self) -> Option<bool> {
        Some(self)
    }
}

impl IntoOpt<i32> for i32 {
    #[inline]
    fn into_opt(self) -> Option<i32> {
        Some(self)
    }
}

impl IntoOpt<i64> for i64 {
    #[inline]
    fn into_opt(self) -> Option<i64> {
        Some(self)
    }
}

impl IntoOpt<f32> for f32 {
    #[inline]
    fn into_opt(self) -> Option<f32> {
        Some(self)
    }
}

impl IntoOpt<f64> for f64 {
    #[inline]
    fn into_opt(self) -> Option<f64> {
        Some(self)
    }
}

/// Blanket implementation for references to any sized type.
///
/// This covers SDK getter return types like `&DateTime`, `&StatusType`,
/// and other enum/struct references. For `&str` (unsized), see below.
impl<'a, T: Sized + 'a> IntoOpt<&'a T> for &'a T {
    #[inline]
    fn into_opt(self) -> Option<&'a T> {
        Some(self)
    }
}

/// Convert a `serde_json::Value` to an `aws_smithy_types::Document`.
///
/// Document types in the AWS SDK represent protocol-agnostic open content
/// (arbitrary JSON). This function performs a recursive conversion from
/// the standard `serde_json::Value` representation to the SDK's `Document` type.
///
/// # Errors
///
/// Returns an error if a JSON number cannot be represented as a Document number.
pub fn json_to_document(value: &serde_json::Value) -> aws_smithy_types::Document {
    match value {
        serde_json::Value::Null => aws_smithy_types::Document::Null,
        serde_json::Value::Bool(b) => aws_smithy_types::Document::Bool(*b),
        serde_json::Value::Number(n) => {
            if let Some(u) = n.as_u64() {
                aws_smithy_types::Document::Number(aws_smithy_types::Number::PosInt(u))
            } else if let Some(i) = n.as_i64() {
                aws_smithy_types::Document::Number(aws_smithy_types::Number::NegInt(i))
            } else {
                aws_smithy_types::Document::Number(aws_smithy_types::Number::Float(
                    n.as_f64().unwrap_or(0.0),
                ))
            }
        }
        serde_json::Value::String(s) => aws_smithy_types::Document::String(s.clone()),
        serde_json::Value::Array(arr) => {
            aws_smithy_types::Document::Array(arr.iter().map(json_to_document).collect())
        }
        serde_json::Value::Object(obj) => {
            let map = obj
                .iter()
                .map(|(k, v)| (k.clone(), json_to_document(v)))
                .collect();
            aws_smithy_types::Document::Object(map)
        }
    }
}

/// Specialization for `&str` references.
impl<'a> IntoOpt<&'a str> for &'a str {
    #[inline]
    fn into_opt(self) -> Option<&'a str> {
        Some(self)
    }
}

/// Specialization for `&[T]` slice references.
impl<'a, T: 'a> IntoOpt<&'a [T]> for &'a [T] {
    #[inline]
    fn into_opt(self) -> Option<&'a [T]> {
        Some(self)
    }
}

/// Implementation for `&Option<T>` that flattens to `Option<&T>`.
///
/// Some SDK getters return `&Option<T>` instead of `Option<&T>`. This
/// implementation allows `resp.field().into_opt()` to work uniformly for
/// both patterns (e.g., some services return `&Option<String>` for string
/// fields rather than `Option<&str>`).
impl<'a, T: 'a> IntoOpt<&'a T> for &'a Option<T> {
    #[inline]
    fn into_opt(self) -> Option<&'a T> {
        self.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The only non-trivial impl is `&Option<T> -> Option<&T>` (flattening via
    // `as_ref()`). All other impls are just `Some(self)` which the compiler
    // already guarantees. We only test the flattening behavior and the
    // ambiguity between `&T` blanket impl and `&Option<T>` impl which could
    // cause unexpected dispatch if trait resolution changes.

    #[test]
    fn test_should_flatten_ref_option_to_option_ref() {
        // &Option<T> -> Option<&T> is the impl that actually does work (as_ref).
        // Getting this wrong would cause generated code to see Some(&Option<T>)
        // instead of Option<&T>, breaking all field access patterns.
        let some: Option<String> = Some("hello".to_string());
        let none: Option<String> = None;

        let result: Option<&String> = (&some).into_opt();
        assert_eq!(result.map(String::as_str), Some("hello"));

        let result: Option<&String> = (&none).into_opt();
        assert!(result.is_none());
    }
}
