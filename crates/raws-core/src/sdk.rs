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

/// Blanket implementation for references to any type.
///
/// This covers all SDK getter return types that are references:
/// `&str`, `&DateTime`, `&StatusType`, and other enum/struct references.
impl<'a, T: ?Sized + 'a> IntoOpt<&'a T> for &'a T {
    #[inline]
    fn into_opt(self) -> Option<&'a T> {
        Some(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // --- Option<T> passthrough tests ---

    #[test]
    fn test_should_pass_through_some_value() {
        let opt: Option<i32> = Some(42);
        assert_eq!(opt.into_opt(), Some(42));
    }

    #[test]
    fn test_should_pass_through_none_value() {
        let opt: Option<i32> = None;
        assert_eq!(opt.into_opt(), None);
    }

    #[test]
    fn test_should_pass_through_some_string() {
        let opt: Option<String> = Some("hello".to_string());
        assert_eq!(opt.into_opt(), Some("hello".to_string()));
    }

    #[test]
    fn test_should_pass_through_none_string() {
        let opt: Option<String> = None;
        assert_eq!(opt.into_opt(), None);
    }

    #[test]
    fn test_should_pass_through_some_bool() {
        let opt: Option<bool> = Some(true);
        assert_eq!(opt.into_opt(), Some(true));
    }

    #[test]
    fn test_should_pass_through_none_bool() {
        let opt: Option<bool> = None;
        assert_eq!(opt.into_opt(), None);
    }

    // --- bool direct tests ---

    #[test]
    fn test_should_wrap_true_in_some() {
        assert_eq!(true.into_opt(), Some(true));
    }

    #[test]
    fn test_should_wrap_false_in_some() {
        assert_eq!(false.into_opt(), Some(false));
    }

    // --- i32 direct tests ---

    #[test]
    fn test_should_wrap_i32_zero() {
        assert_eq!(0_i32.into_opt(), Some(0_i32));
    }

    #[test]
    fn test_should_wrap_i32_positive() {
        assert_eq!(42_i32.into_opt(), Some(42_i32));
    }

    #[test]
    fn test_should_wrap_i32_negative() {
        assert_eq!((-1_i32).into_opt(), Some(-1_i32));
    }

    #[test]
    fn test_should_wrap_i32_max() {
        assert_eq!(i32::MAX.into_opt(), Some(i32::MAX));
    }

    #[test]
    fn test_should_wrap_i32_min() {
        assert_eq!(i32::MIN.into_opt(), Some(i32::MIN));
    }

    // --- i64 direct tests ---

    #[test]
    fn test_should_wrap_i64_zero() {
        assert_eq!(0_i64.into_opt(), Some(0_i64));
    }

    #[test]
    fn test_should_wrap_i64_large() {
        assert_eq!(i64::MAX.into_opt(), Some(i64::MAX));
    }

    // --- f32 direct tests ---

    #[test]
    fn test_should_wrap_f32_zero() {
        assert_eq!(0.0_f32.into_opt(), Some(0.0_f32));
    }

    #[test]
    fn test_should_wrap_f32_positive() {
        assert_eq!(3.14_f32.into_opt(), Some(3.14_f32));
    }

    #[test]
    fn test_should_wrap_f32_negative() {
        assert_eq!((-1.5_f32).into_opt(), Some(-1.5_f32));
    }

    // --- f64 direct tests ---

    #[test]
    fn test_should_wrap_f64_zero() {
        assert_eq!(0.0_f64.into_opt(), Some(0.0_f64));
    }

    #[test]
    fn test_should_wrap_f64_positive() {
        assert_eq!(2.718_f64.into_opt(), Some(2.718_f64));
    }

    // --- Reference type tests ---

    #[test]
    fn test_should_wrap_str_ref_in_some() {
        let s = "hello";
        let result: Option<&str> = s.into_opt();
        assert_eq!(result, Some("hello"));
    }

    #[test]
    fn test_should_wrap_string_ref_in_some() {
        let s = String::from("world");
        let r: &String = &s;
        let result: Option<&String> = r.into_opt();
        assert_eq!(result.map(String::as_str), Some("world"));
    }

    #[test]
    fn test_should_wrap_struct_ref_in_some() {
        #[derive(Debug, PartialEq)]
        struct Foo {
            x: i32,
        }
        let foo = Foo { x: 99 };
        let result: Option<&Foo> = (&foo).into_opt();
        assert_eq!(result, Some(&Foo { x: 99 }));
    }

    #[test]
    fn test_should_wrap_slice_ref_in_some() {
        let v = vec![1, 2, 3];
        let slice: &[i32] = &v;
        let result: Option<&[i32]> = slice.into_opt();
        assert_eq!(result, Some([1, 2, 3].as_slice()));
    }

    // --- Option<&T> passthrough tests ---

    #[test]
    fn test_should_pass_through_some_str_ref() {
        let opt: Option<&str> = Some("test");
        assert_eq!(opt.into_opt(), Some("test"));
    }

    #[test]
    fn test_should_pass_through_none_str_ref() {
        let opt: Option<&str> = None;
        assert_eq!(opt.into_opt(), None);
    }

    // --- Simulating SDK getter patterns ---

    #[test]
    fn test_should_handle_sdk_required_bool_pattern() {
        // SDK: fn is_enabled(&self) -> bool
        fn mock_sdk_getter() -> bool {
            true
        }
        assert_eq!(mock_sdk_getter().into_opt(), Some(true));
    }

    #[test]
    fn test_should_handle_sdk_optional_bool_pattern() {
        // SDK: fn is_enabled(&self) -> Option<bool>
        fn mock_sdk_getter() -> Option<bool> {
            Some(false)
        }
        assert_eq!(mock_sdk_getter().into_opt(), Some(false));
    }

    #[test]
    fn test_should_handle_sdk_required_str_pattern() {
        // SDK: fn name(&self) -> &str
        fn mock_sdk_getter() -> &'static str {
            "my-bucket"
        }
        assert_eq!(mock_sdk_getter().into_opt(), Some("my-bucket"));
    }

    #[test]
    fn test_should_handle_sdk_optional_str_pattern() {
        // SDK: fn name(&self) -> Option<&str>
        fn mock_sdk_getter() -> Option<&'static str> {
            None
        }
        assert_eq!(mock_sdk_getter().into_opt(), None);
    }

    #[test]
    fn test_should_handle_sdk_required_i32_pattern() {
        // SDK: fn max_results(&self) -> i32
        fn mock_sdk_getter() -> i32 {
            100
        }
        assert_eq!(mock_sdk_getter().into_opt(), Some(100));
    }

    #[test]
    fn test_should_handle_sdk_optional_i32_pattern() {
        // SDK: fn max_results(&self) -> Option<i32>
        fn mock_sdk_getter() -> Option<i32> {
            Some(50)
        }
        assert_eq!(mock_sdk_getter().into_opt(), Some(50));
    }
}
