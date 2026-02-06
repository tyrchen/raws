//! Input value parsing pipeline for complex CLI parameters.
//!
//! Resolves `file://`/`fileb://` URIs, attempts JSON parsing, and falls back
//! to shorthand syntax. This is the primary entry point used by generated code
//! to convert CLI string arguments into [`serde_json::Value`] structures.
//!
//! # Examples
//!
//! ```
//! use raws_core::input::parse_input_value;
//!
//! // JSON object
//! let val = parse_input_value(r#"{"Key": "Name", "Value": "test"}"#).unwrap();
//! assert!(val.is_object());
//!
//! // Shorthand syntax
//! let val = parse_input_value("Key=Name,Value=test").unwrap();
//! assert!(val.is_object());
//! ```

use anyhow::{Context, Result};
use serde_json::Value;

use crate::paramfile::resolve_param_value;
use crate::shorthand::ShorthandParser;

/// Parse a CLI input value into a [`serde_json::Value`].
///
/// The parsing pipeline is:
/// 1. Resolve `file://` and `fileb://` prefixes (load file contents)
/// 2. If the resolved content starts with `{` or `[`, attempt JSON parsing
/// 3. If JSON parsing fails or content is not JSON-shaped, parse as shorthand syntax
///
/// # Errors
///
/// Returns an error if:
/// - A `file://`/`fileb://` URI cannot be resolved
/// - The resolved content is not valid JSON and not valid shorthand syntax
pub fn parse_input_value(input: &str) -> Result<Value> {
    if input.is_empty() {
        return Ok(Value::String(String::new()));
    }

    let resolved_bytes =
        resolve_param_value(input).with_context(|| format!("failed to resolve input: {input}"))?;
    let resolved = String::from_utf8(resolved_bytes)
        .context("input contains invalid UTF-8 after file resolution")?;

    let trimmed = resolved.trim();

    if trimmed.is_empty() {
        return Ok(Value::String(String::new()));
    }

    // Try JSON parsing for content that looks like JSON objects or arrays.
    // If JSON parsing fails, fall through to shorthand parsing.
    if (trimmed.starts_with('{') || trimmed.starts_with('['))
        && let Ok(value) = serde_json::from_str::<Value>(trimmed)
    {
        return Ok(value);
    }

    // Fall back to shorthand syntax parsing.
    let parser = ShorthandParser::new();
    parser
        .parse(trimmed)
        .with_context(|| format!("failed to parse input as JSON or shorthand syntax: {trimmed}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // ========================================================================
    // JSON object input
    // ========================================================================

    #[test]
    fn test_should_parse_json_object() {
        let result = parse_input_value(r#"{"Key": "Name", "Value": "test"}"#).unwrap();
        assert_eq!(result, json!({"Key": "Name", "Value": "test"}));
    }

    #[test]
    fn test_should_parse_json_object_with_nested_values() {
        let result = parse_input_value(r#"{"Tags": [{"Key": "env"}, {"Key": "team"}]}"#).unwrap();
        assert_eq!(result, json!({"Tags": [{"Key": "env"}, {"Key": "team"}]}));
    }

    #[test]
    fn test_should_parse_json_object_with_numeric_values() {
        let result = parse_input_value(r#"{"Count": 42, "Active": true}"#).unwrap();
        assert_eq!(result, json!({"Count": 42, "Active": true}));
    }

    // ========================================================================
    // JSON array input
    // ========================================================================

    #[test]
    fn test_should_parse_json_array() {
        let result = parse_input_value(r#"[{"Key": "a"}, {"Key": "b"}]"#).unwrap();
        assert_eq!(result, json!([{"Key": "a"}, {"Key": "b"}]));
    }

    #[test]
    fn test_should_parse_json_array_of_strings() {
        let result = parse_input_value(r#"["alpha", "beta", "gamma"]"#).unwrap();
        assert_eq!(result, json!(["alpha", "beta", "gamma"]));
    }

    #[test]
    fn test_should_parse_empty_json_array() {
        let result = parse_input_value("[]").unwrap();
        assert_eq!(result, json!([]));
    }

    #[test]
    fn test_should_parse_empty_json_object() {
        let result = parse_input_value("{}").unwrap();
        assert_eq!(result, json!({}));
    }

    // ========================================================================
    // JSON with leading/trailing whitespace
    // ========================================================================

    #[test]
    fn test_should_parse_json_with_whitespace() {
        let result = parse_input_value(r#"  {"Key": "Value"}  "#).unwrap();
        assert_eq!(result, json!({"Key": "Value"}));
    }

    #[test]
    fn test_should_parse_json_array_with_whitespace() {
        let result = parse_input_value(r#"  [1, 2, 3]  "#).unwrap();
        assert_eq!(result, json!([1, 2, 3]));
    }

    // ========================================================================
    // Shorthand input
    // ========================================================================

    #[test]
    fn test_should_parse_shorthand_key_value() {
        let result = parse_input_value("Key=Name,Value=test").unwrap();
        assert_eq!(result, json!({"Key": "Name", "Value": "test"}));
    }

    #[test]
    fn test_should_parse_shorthand_with_list() {
        let result = parse_input_value("Name=instance-type,Values=t2.micro,t2.small").unwrap();
        assert_eq!(
            result,
            json!({"Name": "instance-type", "Values": ["t2.micro", "t2.small"]})
        );
    }

    #[test]
    fn test_should_parse_shorthand_with_nested_structure() {
        let result = parse_input_value("Tag={Key=env,Value=prod}").unwrap();
        assert_eq!(result, json!({"Tag": {"Key": "env", "Value": "prod"}}));
    }

    #[test]
    fn test_should_parse_shorthand_with_explicit_list() {
        let result = parse_input_value("Names=[alpha,beta,gamma]").unwrap();
        assert_eq!(result, json!({"Names": ["alpha", "beta", "gamma"]}));
    }

    #[test]
    fn test_should_parse_shorthand_with_nested_list_of_hashes() {
        let result = parse_input_value(
            "Filters=[{Name=state,Values=[running]},{Name=type,Values=[t2.micro]}]",
        )
        .unwrap();
        assert_eq!(
            result,
            json!({"Filters": [
                {"Name": "state", "Values": ["running"]},
                {"Name": "type", "Values": ["t2.micro"]}
            ]})
        );
    }

    // ========================================================================
    // Shorthand that looks like JSON but is not
    // ========================================================================

    #[test]
    fn test_should_return_error_for_invalid_json_brace_syntax() {
        // {Key=Value} starts with '{' but is not valid JSON, and top-level braces
        // are not valid shorthand either (shorthand expects bare key=value pairs).
        let result = parse_input_value("{Key=Value,Other=test}");
        assert!(result.is_err());
    }

    // ========================================================================
    // file:// resolution
    // ========================================================================

    #[test]
    fn test_should_parse_json_from_file() {
        let dir = tempfile::tempdir().unwrap();
        let file_path = dir.path().join("input.json");
        std::fs::write(&file_path, r#"{"Key": "from-file", "Count": 10}"#).unwrap();

        let input = format!("file://{}", file_path.display());
        let result = parse_input_value(&input).unwrap();
        assert_eq!(result, json!({"Key": "from-file", "Count": 10}));
    }

    #[test]
    fn test_should_parse_shorthand_from_file() {
        let dir = tempfile::tempdir().unwrap();
        let file_path = dir.path().join("input.txt");
        std::fs::write(&file_path, "Key=from-file,Value=test").unwrap();

        let input = format!("file://{}", file_path.display());
        let result = parse_input_value(&input).unwrap();
        assert_eq!(result, json!({"Key": "from-file", "Value": "test"}));
    }

    #[test]
    fn test_should_return_error_for_missing_file() {
        let result = parse_input_value("file:///nonexistent/path/input.json");
        assert!(result.is_err());
    }

    // ========================================================================
    // Empty input
    // ========================================================================

    #[test]
    fn test_should_return_empty_string_for_empty_input() {
        let result = parse_input_value("").unwrap();
        assert_eq!(result, json!(""));
    }

    #[test]
    fn test_should_return_empty_string_for_whitespace_only_input() {
        let result = parse_input_value("   ").unwrap();
        assert_eq!(result, json!(""));
    }

    #[test]
    fn test_should_return_empty_string_from_empty_file() {
        let dir = tempfile::tempdir().unwrap();
        let file_path = dir.path().join("empty.txt");
        std::fs::write(&file_path, "").unwrap();

        let input = format!("file://{}", file_path.display());
        let result = parse_input_value(&input).unwrap();
        assert_eq!(result, json!(""));
    }

    // ========================================================================
    // Error cases
    // ========================================================================

    #[test]
    fn test_should_return_error_for_invalid_input() {
        // '=' alone is not valid shorthand (no key before =)
        let result = parse_input_value("=invalid");
        assert!(result.is_err());
    }

    #[test]
    fn test_should_return_error_for_unclosed_json_and_invalid_shorthand() {
        // '{' starts JSON attempt which fails, then shorthand also fails
        // because '{' expects key=value inside braces
        let result = parse_input_value("{unclosed");
        assert!(result.is_err());
    }
}
