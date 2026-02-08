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

    fn fmt(value: &Value, format: &str, query: Option<&str>) -> String {
        let mut output = Vec::new();
        format_output(value, format, query, &mut output).unwrap();
        String::from_utf8(output).unwrap()
    }

    // ========================================================================
    // Basic format dispatch
    // ========================================================================

    #[test]
    fn test_should_format_json_output() {
        let result = fmt(&json!({"Name": "test"}), "json", None);
        assert!(result.contains("\"Name\": \"test\""));
    }

    #[test]
    fn test_should_format_yaml_output() {
        let result = fmt(&json!({"Name": "test", "Count": 42}), "yaml", None);
        assert!(result.contains("Name: test"));
        assert!(result.contains("Count: 42"));
    }

    #[test]
    fn test_should_format_text_output_for_simple_object() {
        let result = fmt(&json!({"Name": "test", "Id": "123"}), "text", None);
        assert!(!result.is_empty());
    }

    #[test]
    fn test_should_format_table_output() {
        let result = fmt(&json!([{"Name": "a"}, {"Name": "b"}]), "table", None);
        assert!(result.contains("Name"));
        assert!(result.contains('a'));
        assert!(result.contains('b'));
    }

    #[test]
    fn test_should_default_unknown_format_to_json() {
        let value = json!({"Key": "value"});
        let json_out = fmt(&value, "json", None);
        let unknown_out = fmt(&value, "unknown_format", None);
        assert_eq!(json_out, unknown_out);
    }

    // ========================================================================
    // JMESPath query integration (awscli parity)
    // ========================================================================

    #[test]
    fn test_should_apply_query_before_json_formatting() {
        let result = fmt(
            &json!({"Account": "123456", "UserId": "AIDA"}),
            "json",
            Some("Account"),
        );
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
        let result = fmt(
            &json!({"Items": [{"Name": "a"}, {"Name": "b"}]}),
            "text",
            Some("Items[*].Name"),
        );
        assert!(result.contains('a'));
        assert!(result.contains('b'));
    }

    #[test]
    fn test_should_format_query_result_null_as_json() {
        let result = fmt(&json!({"Key": "value"}), "json", Some("Missing"));
        assert_eq!(result.trim(), "null");
    }

    #[test]
    fn test_should_format_yaml_with_query() {
        let result = fmt(
            &json!({"Items": [{"Name": "a"}, {"Name": "b"}]}),
            "yaml",
            Some("Items[0].Name"),
        );
        assert!(result.contains('a'));
        assert!(!result.contains('b'));
    }

    #[test]
    fn test_should_apply_query_and_format_as_table() {
        let result = fmt(
            &json!({"Reservations": [{"InstanceId": "i-001"}, {"InstanceId": "i-002"}]}),
            "table",
            Some("Reservations"),
        );
        assert!(result.contains("i-001"));
        assert!(result.contains("i-002"));
    }

    // ========================================================================
    // awscli parity: JMESPath query with all formats
    // ========================================================================

    #[test]
    fn test_should_apply_jmespath_user_names_query_json() {
        // Ported from awscli test_jmespath_json_response
        let value = json!({
            "Users": [
                {"UserName": "testuser-50", "UserId": "AIDA1"},
                {"UserName": "testuser-51", "UserId": "AIDA2"}
            ]
        });
        let result = fmt(&value, "json", Some("Users[*].UserName"));
        let parsed: Value = serde_json::from_str(&result).unwrap();
        assert_eq!(parsed, json!(["testuser-50", "testuser-51"]));
    }

    #[test]
    fn test_should_apply_jmespath_zero_value_query_json() {
        // Ported from awscli: "Even though the integer 0 is false-like,
        // we still should be printing it"
        let value = json!({"Users": []});
        let result = fmt(&value, "json", Some("`0`"));
        assert_eq!(result, "0\n");
    }

    #[test]
    fn test_should_apply_jmespath_filter_query_text() {
        let value = json!({
            "Instances": [
                {"InstanceId": "i-001", "State": "running"},
                {"InstanceId": "i-002", "State": "stopped"},
                {"InstanceId": "i-003", "State": "running"}
            ]
        });
        let result = fmt(
            &value,
            "text",
            Some("Instances[?State=='running'].InstanceId"),
        );
        assert!(result.contains("i-001"));
        assert!(result.contains("i-003"));
        assert!(!result.contains("i-002"));
    }

    #[test]
    fn test_should_apply_jmespath_filter_query_table() {
        let value = json!({
            "Instances": [
                {"InstanceId": "i-001", "State": "running"},
                {"InstanceId": "i-002", "State": "stopped"}
            ]
        });
        let result = fmt(&value, "table", Some("Instances[?State=='running']"));
        assert!(result.contains("i-001"));
        assert!(!result.contains("i-002"));
    }

    #[test]
    fn test_should_apply_jmespath_filter_query_yaml() {
        let value = json!({
            "Items": [
                {"Name": "a", "Active": true},
                {"Name": "b", "Active": false}
            ]
        });
        let result = fmt(&value, "yaml", Some("Items[?Active==`true`].Name"));
        assert!(result.contains('a'));
        assert!(!result.contains('b'));
    }

    // ========================================================================
    // awscli parity: JMESPath multi-select and function queries
    // ========================================================================

    #[test]
    fn test_should_apply_jmespath_multi_select_list() {
        // awscli: --query '[Account, UserId]' returns an array
        let value = json!({"Account": "123456", "UserId": "AIDA", "Arn": "arn:aws"});
        let result = fmt(&value, "json", Some("[Account, UserId]"));
        let parsed: Value = serde_json::from_str(&result).unwrap();
        assert_eq!(parsed, json!(["123456", "AIDA"]));
    }

    #[test]
    fn test_should_apply_jmespath_multi_select_hash() {
        // awscli: --query '{id: Account, user: UserId}'
        let value = json!({"Account": "123456", "UserId": "AIDA", "Arn": "arn:aws"});
        let result = fmt(&value, "json", Some("{id: Account, user: UserId}"));
        let parsed: Value = serde_json::from_str(&result).unwrap();
        assert_eq!(parsed["id"], "123456");
        assert_eq!(parsed["user"], "AIDA");
    }

    #[test]
    fn test_should_apply_jmespath_sort_by_function() {
        let value = json!({
            "Items": [
                {"Name": "charlie", "Id": 3},
                {"Name": "alice", "Id": 1},
                {"Name": "bob", "Id": 2}
            ]
        });
        let result = fmt(&value, "json", Some("sort_by(Items, &Name)"));
        let parsed: Value = serde_json::from_str(&result).unwrap();
        let names: Vec<&str> = parsed
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["Name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["alice", "bob", "charlie"]);
    }

    #[test]
    fn test_should_apply_jmespath_contains_filter() {
        let value = json!({
            "Tags": [
                {"Key": "Name", "Value": "web-server"},
                {"Key": "Env", "Value": "prod"},
                {"Key": "Team", "Value": "platform"}
            ]
        });
        let result = fmt(&value, "json", Some("Tags[?contains(Key, 'Name')].Value"));
        let parsed: Value = serde_json::from_str(&result).unwrap();
        assert_eq!(parsed, json!(["web-server"]));
    }

    #[test]
    fn test_should_apply_jmespath_length_with_pipe() {
        let value = json!({
            "Items": [
                {"Id": 1},
                {"Id": 2},
                {"Id": 3}
            ]
        });
        let result = fmt(&value, "json", Some("Items | length(@)"));
        assert_eq!(result.trim(), "3");
    }

    // ========================================================================
    // awscli parity: empty response handling across formats
    // ========================================================================

    #[test]
    fn test_should_produce_empty_output_for_empty_dict_json() {
        // awscli: empty dict response prints nothing
        let result = fmt(&json!({}), "json", None);
        assert_eq!(result, "");
    }

    #[test]
    fn test_should_produce_output_for_empty_list_json() {
        // awscli: empty list prints "[]\n"
        let result = fmt(&json!([]), "json", None);
        assert_eq!(result, "[]\n");
    }

    #[test]
    fn test_should_produce_output_for_empty_string_json() {
        // awscli: empty string prints "\"\"\n"
        let result = fmt(&json!(""), "json", None);
        assert_eq!(result, "\"\"\n");
    }

    // ========================================================================
    // awscli parity: unicode handling across formats
    // ========================================================================

    #[test]
    fn test_should_output_unicode_in_json_without_escaping() {
        let value = json!({"Name": "\u{2713} check"});
        let result = fmt(&value, "json", None);
        assert!(result.contains('\u{2713}'));
        assert!(!result.contains("\\u2713"));
    }

    #[test]
    fn test_should_output_unicode_in_text() {
        let value = json!({"Name": "\u{2713} check"});
        let result = fmt(&value, "text", None);
        assert!(result.contains('\u{2713}'));
    }

    #[test]
    fn test_should_output_unicode_in_yaml() {
        let value = json!({"Name": "\u{2713} check"});
        let result = fmt(&value, "yaml", None);
        assert!(result.contains('\u{2713}'));
    }
}
