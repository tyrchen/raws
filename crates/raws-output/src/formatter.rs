//! Output formatter trait and dispatch logic.

use serde_json::Value;

use crate::json::JsonFormatter;
use crate::table::TableFormatter;
use crate::text::TextFormatter;
use crate::yaml::YamlFormatter;

/// Errors that can occur during output formatting.
#[derive(Debug, thiserror::Error)]
pub enum FormatError {
    /// JSON serialization error.
    #[error("JSON formatting error: {0}")]
    Json(#[from] serde_json::Error),

    /// I/O error writing output.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// `JMESPath` query error.
    #[error("query error: {0}")]
    Query(String),
}

/// Trait for output formatters.
pub trait Formatter: std::fmt::Debug {
    /// Format a JSON value and write it to the given writer.
    ///
    /// # Errors
    ///
    /// Returns [`FormatError`] if formatting or writing fails.
    fn format(&self, value: &Value, writer: &mut dyn std::io::Write) -> Result<(), FormatError>;
}

/// Format a JSON value using the specified format and write to stdout.
///
/// # Errors
///
/// Returns [`FormatError`] if formatting or writing fails.
pub fn format_output(
    value: &Value,
    format: &str,
    query: Option<&str>,
    writer: &mut dyn std::io::Write,
) -> Result<(), FormatError> {
    // Apply JMESPath query if provided
    let value = if let Some(query_expr) = query {
        crate::query::apply_query(value, query_expr)?
    } else {
        value.clone()
    };

    let formatter: Box<dyn Formatter> = match format {
        "text" => Box::new(TextFormatter),
        "table" => Box::new(TableFormatter),
        "yaml" => Box::new(YamlFormatter),
        _ => Box::new(JsonFormatter),
    };

    formatter.format(&value, writer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_should_format_json_output() {
        let value = json!({"Name": "test"});
        let mut output = Vec::new();
        format_output(&value, "json", None, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        assert!(result.contains("\"Name\": \"test\""));
    }

    #[test]
    fn test_should_format_yaml_output() {
        let value = json!({"Name": "test", "Count": 42});
        let mut output = Vec::new();
        format_output(&value, "yaml", None, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        assert!(result.contains("Name: test"));
        assert!(result.contains("Count: 42"));
    }

    #[test]
    fn test_should_format_text_output_for_simple_object() {
        let value = json!({"Name": "test", "Id": "123"});
        let mut output = Vec::new();
        format_output(&value, "text", None, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        // Text format produces tab-separated key values
        assert!(!result.is_empty());
    }

    #[test]
    fn test_should_format_table_output() {
        let value = json!([{"Name": "a"}, {"Name": "b"}]);
        let mut output = Vec::new();
        format_output(&value, "table", None, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        assert!(result.contains("Name"));
        assert!(result.contains("a"));
        assert!(result.contains("b"));
    }

    #[test]
    fn test_should_default_unknown_format_to_json() {
        let value = json!({"Key": "value"});
        let mut json_output = Vec::new();
        format_output(&value, "json", None, &mut json_output).unwrap();

        let mut unknown_output = Vec::new();
        format_output(&value, "unknown_format", None, &mut unknown_output).unwrap();

        // Unknown format should fall back to JSON
        assert_eq!(json_output, unknown_output);
    }

    #[test]
    fn test_should_apply_query_before_formatting() {
        let value = json!({"Account": "123456", "UserId": "AIDA"});
        let mut output = Vec::new();
        format_output(&value, "json", Some("Account"), &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        assert!(result.contains("123456"));
        assert!(!result.contains("AIDA"));
    }

    #[test]
    fn test_should_return_error_for_invalid_query() {
        let value = json!({"Key": "value"});
        let mut output = Vec::new();
        let result = format_output(&value, "json", Some("[invalid"), &mut output);
        assert!(result.is_err());
    }

    #[test]
    fn test_should_apply_query_and_format_as_text() {
        let value = json!({"Items": [{"Name": "a"}, {"Name": "b"}]});
        let mut output = Vec::new();
        format_output(&value, "text", Some("Items[*].Name"), &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        assert!(result.contains("a"));
        assert!(result.contains("b"));
    }

    #[test]
    fn test_should_format_query_result_null_as_json() {
        let value = json!({"Key": "value"});
        let mut output = Vec::new();
        format_output(&value, "json", Some("Missing"), &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        assert_eq!(result.trim(), "null");
    }

    #[test]
    fn test_should_format_yaml_with_query() {
        let value = json!({"Items": [{"Name": "a"}, {"Name": "b"}]});
        let mut output = Vec::new();
        format_output(&value, "yaml", Some("Items[0].Name"), &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        assert!(result.contains("a"));
        assert!(!result.contains("b"));
    }

    #[test]
    fn test_should_apply_query_and_format_as_table() {
        let value = json!({
            "Reservations": [{"InstanceId": "i-001"}, {"InstanceId": "i-002"}]
        });
        let mut output = Vec::new();
        format_output(&value, "table", Some("Reservations"), &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        assert!(result.contains("i-001"));
        assert!(result.contains("i-002"));
    }
}
