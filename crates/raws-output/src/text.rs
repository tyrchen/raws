//! Text output formatter.
//!
//! Produces tab-separated text output matching awscli's text output behavior.
//! The text format flattens nested structures and prints one record per line.

use serde_json::Value;

use crate::formatter::{FormatError, Formatter};

/// Formats output as tab-separated text, matching awscli behavior.
#[derive(Debug)]
pub struct TextFormatter;

impl Formatter for TextFormatter {
    fn format(&self, value: &Value, writer: &mut dyn std::io::Write) -> Result<(), FormatError> {
        format_value(value, writer)?;
        Ok(())
    }
}

/// Recursively format a JSON value as text output.
fn format_value(value: &Value, writer: &mut dyn std::io::Write) -> Result<(), FormatError> {
    match value {
        Value::Null => {
            writeln!(writer, "None")?;
        }
        Value::Bool(b) => {
            writeln!(writer, "{}", if *b { "True" } else { "False" })?;
        }
        Value::Number(n) => {
            writeln!(writer, "{n}")?;
        }
        Value::String(s) => {
            writeln!(writer, "{s}")?;
        }
        Value::Array(arr) => {
            for item in arr {
                format_value(item, writer)?;
            }
        }
        Value::Object(obj) => {
            // awscli text format: for top-level objects, check if there's a single
            // key with a list value (common AWS response pattern like {"Buckets": [...]})
            if obj.len() == 1
                && let Some((key, Value::Array(items))) = obj.iter().next()
            {
                for item in items {
                    format_object_row(key, item, writer)?;
                }
                return Ok(());
            }

            // General case: print each key-value pair
            let values: Vec<String> = obj.values().map(value_to_text_cell).collect();
            if !values.is_empty() {
                writeln!(writer, "{}", values.join("\t"))?;
            }
        }
    }
    Ok(())
}

/// Format an object within an array as a labeled row (matching awscli's LABEL format).
fn format_object_row(
    label: &str,
    value: &Value,
    writer: &mut dyn std::io::Write,
) -> Result<(), FormatError> {
    match value {
        Value::Object(obj) => {
            let cells: Vec<String> = obj.values().map(value_to_text_cell).collect();
            writeln!(writer, "{}\t{}", label.to_uppercase(), cells.join("\t"))?;
        }
        other => {
            writeln!(
                writer,
                "{}\t{}",
                label.to_uppercase(),
                value_to_text_cell(other)
            )?;
        }
    }
    Ok(())
}

/// Convert a single JSON value to a text cell string.
fn value_to_text_cell(value: &Value) -> String {
    match value {
        Value::Null => "None".to_string(),
        Value::Bool(b) => {
            if *b {
                "True".to_string()
            } else {
                "False".to_string()
            }
        }
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        Value::Array(arr) => {
            let items: Vec<String> = arr.iter().map(value_to_text_cell).collect();
            format!("[{}]", items.join(", "))
        }
        Value::Object(_) => {
            // Nested objects are serialized as JSON in text mode
            serde_json::to_string(value).unwrap_or_default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn format_text(value: &Value) -> String {
        let mut output = Vec::new();
        TextFormatter.format(value, &mut output).unwrap();
        String::from_utf8(output).unwrap()
    }

    // ========================================================================
    // awscli parity: scalar values
    // ========================================================================

    #[test]
    fn test_should_format_simple_string() {
        assert_eq!(format_text(&json!("hello")), "hello\n");
    }

    #[test]
    fn test_should_format_null_as_none() {
        // awscli text format: None for nulls (matching Python's str(None))
        assert_eq!(format_text(&Value::Null), "None\n");
    }

    #[test]
    fn test_should_format_true_as_python_style() {
        // awscli text format: True/False (matching Python's str(True))
        assert_eq!(format_text(&json!(true)), "True\n");
    }

    #[test]
    fn test_should_format_false_as_python_style() {
        assert_eq!(format_text(&json!(false)), "False\n");
    }

    #[test]
    fn test_should_format_integer() {
        assert_eq!(format_text(&json!(42)), "42\n");
    }

    #[test]
    fn test_should_format_float() {
        assert_eq!(format_text(&json!(3.14)), "3.14\n");
    }

    // ========================================================================
    // awscli parity: list users text format (test_text_output.py)
    // ========================================================================

    #[test]
    fn test_should_format_iam_list_users_text() {
        // Ported from awscli TestListUsers.test_text_response
        let value = json!({
            "Users": [
                {
                    "UserName": "testuser-50",
                    "Path": "/",
                    "CreateDate": "2013-02-12T19:08:52Z",
                    "UserId": "EXAMPLEUSERID",
                    "Arn": "arn:aws:iam::12345:user/testuser1"
                }
            ]
        });
        let result = format_text(&value);
        // Single-key object with list => LABEL format
        assert!(result.starts_with("USERS\t"));
        // All field values should be present, tab-separated
        assert!(result.contains("arn:aws:iam::12345:user/testuser1"));
        assert!(result.contains("2013-02-12T19:08:52Z"));
        assert!(result.contains("EXAMPLEUSERID"));
        assert!(result.contains("testuser-50"));
        // Should be a single line
        assert_eq!(result.lines().count(), 1);
    }

    // ========================================================================
    // awscli parity: STS get-caller-identity
    // ========================================================================

    #[test]
    fn test_should_format_sts_get_caller_identity() {
        let value = json!({
            "UserId": "AIDAEXAMPLE",
            "Account": "123456789012",
            "Arn": "arn:aws:iam::123456789012:user/testuser"
        });
        let result = format_text(&value);
        // Flat object (multiple keys, not single-key-with-list) => tab-separated
        let lines: Vec<&str> = result.lines().collect();
        assert_eq!(lines.len(), 1);
        let parts: Vec<&str> = lines[0].split('\t').collect();
        assert_eq!(parts.len(), 3);
    }

    // ========================================================================
    // awscli parity: single-key list patterns
    // ========================================================================

    #[test]
    fn test_should_format_bucket_list_with_label() {
        let value = json!({
            "Buckets": [
                {"Name": "bucket-1", "CreationDate": "2024-01-01"},
                {"Name": "bucket-2", "CreationDate": "2024-06-15"}
            ]
        });
        let result = format_text(&value);
        let lines: Vec<&str> = result.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].starts_with("BUCKETS\t"));
        assert!(lines[0].contains("bucket-1"));
        assert!(lines[1].starts_with("BUCKETS\t"));
        assert!(lines[1].contains("bucket-2"));
    }

    #[test]
    fn test_should_format_scalar_list_with_label() {
        let value = json!({"SecurityGroupIds": ["sg-001", "sg-002", "sg-003"]});
        let result = format_text(&value);
        assert!(result.contains("SECURITYGROUPIDS"));
        assert!(result.contains("sg-001"));
        assert!(result.contains("sg-002"));
        assert!(result.contains("sg-003"));
    }

    // ========================================================================
    // awscli parity: empty containers
    // ========================================================================

    #[test]
    fn test_should_format_empty_array_as_nothing() {
        assert_eq!(format_text(&json!([])), "");
    }

    #[test]
    fn test_should_format_array_items_on_separate_lines() {
        assert_eq!(format_text(&json!(["a", "b", "c"])), "a\nb\nc\n");
    }

    // ========================================================================
    // awscli parity: multi-key objects (not label format)
    // ========================================================================

    #[test]
    fn test_should_format_multi_key_object_as_tab_separated() {
        let value = json!({"A": [1, 2], "B": "test"});
        let result = format_text(&value);
        // Multiple keys => flat object mode, not label mode
        assert!(!result.contains("A\t"));
        assert!(result.contains('\t'));
    }

    // ========================================================================
    // Cell conversion tests
    // ========================================================================

    #[test]
    fn test_should_format_null_cell() {
        assert_eq!(value_to_text_cell(&Value::Null), "None");
    }

    #[test]
    fn test_should_format_boolean_cells() {
        assert_eq!(value_to_text_cell(&json!(true)), "True");
        assert_eq!(value_to_text_cell(&json!(false)), "False");
    }

    #[test]
    fn test_should_format_array_cell_as_bracket_notation() {
        assert_eq!(value_to_text_cell(&json!(["a", "b"])), "[a, b]");
    }

    #[test]
    fn test_should_format_object_cell_as_json() {
        let cell = value_to_text_cell(&json!({"key": "val"}));
        assert!(cell.contains("key"));
        assert!(cell.contains("val"));
    }

    #[test]
    fn test_should_format_number_cell() {
        assert_eq!(value_to_text_cell(&json!(42)), "42");
    }

    #[test]
    fn test_should_format_string_cell() {
        assert_eq!(value_to_text_cell(&json!("hello")), "hello");
    }

    // ========================================================================
    // awscli parity: multi-key objects with list values
    // ========================================================================

    #[test]
    fn test_should_format_empty_object_as_nothing() {
        // awscli: empty dict produces no output in text mode
        assert_eq!(format_text(&json!({})), "");
    }

    #[test]
    fn test_should_format_single_key_string_value() {
        // Single key with scalar value (not a list) should produce tab-sep
        let value = json!({"Account": "123456789012"});
        let result = format_text(&value);
        assert_eq!(result, "123456789012\n");
    }

    #[test]
    fn test_should_format_empty_string_in_text() {
        let result = format_text(&json!(""));
        assert_eq!(result, "\n");
    }

    #[test]
    fn test_should_format_iam_list_users_text_field_count() {
        // Ported from awscli test_text_output.py: verify all 5 fields are present
        let value = json!({
            "Users": [
                {
                    "UserName": "testuser-50",
                    "Path": "/",
                    "CreateDate": "2013-02-12T19:08:52Z",
                    "UserId": "EXAMPLEUSERID",
                    "Arn": "arn:aws:iam::12345:user/testuser1"
                }
            ]
        });
        let result = format_text(&value);
        let line = result.lines().next().unwrap();
        let parts: Vec<&str> = line.split('\t').collect();
        // LABEL + 5 fields = 6 tab-separated parts
        assert_eq!(parts.len(), 6);
        assert_eq!(parts[0], "USERS");
    }

    #[test]
    fn test_should_format_multiple_users_text() {
        // Each user becomes a separate LABEL line
        let value = json!({
            "Users": [
                {"UserName": "alice", "UserId": "A1"},
                {"UserName": "bob", "UserId": "B2"}
            ]
        });
        let result = format_text(&value);
        let lines: Vec<&str> = result.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].starts_with("USERS\t"));
        assert!(lines[0].contains("alice"));
        assert!(lines[1].starts_with("USERS\t"));
        assert!(lines[1].contains("bob"));
    }

    #[test]
    fn test_should_format_unicode_in_text_value() {
        // awscli test_unicode_text: unicode chars pass through
        let result = format_text(&json!("\u{2713}"));
        assert_eq!(result, "\u{2713}\n");
    }

    #[test]
    fn test_should_format_zero_integer() {
        // Zero is falsy but should still be printed (awscli parity)
        let result = format_text(&json!(0));
        assert_eq!(result, "0\n");
    }

    #[test]
    fn test_should_format_negative_number() {
        let result = format_text(&json!(-42));
        assert_eq!(result, "-42\n");
    }

    #[test]
    fn test_should_format_single_item_list_with_label() {
        // Single key with list of scalars: each gets its own labeled line
        let value = json!({"Ids": ["id-001"]});
        let result = format_text(&value);
        assert_eq!(result, "IDS\tid-001\n");
    }

    #[test]
    fn test_should_format_nested_object_as_json_in_cell() {
        // Nested objects within a cell should be serialized as JSON
        let nested = json!({"key": "val"});
        let cell = value_to_text_cell(&nested);
        // Should be valid JSON
        let parsed: Value = serde_json::from_str(&cell).unwrap();
        assert_eq!(parsed["key"], "val");
    }

    #[test]
    fn test_should_format_empty_array_cell() {
        assert_eq!(value_to_text_cell(&json!([])), "[]");
    }

    #[test]
    fn test_should_format_null_within_object_row() {
        // Null values in object fields should appear as "None"
        let value = json!({
            "Items": [
                {"Name": "test", "Value": null}
            ]
        });
        let result = format_text(&value);
        assert!(result.contains("None"));
        assert!(result.contains("test"));
    }

    #[test]
    fn test_should_format_boolean_within_object_row() {
        let value = json!({
            "Features": [
                {"Name": "feat1", "Enabled": true},
                {"Name": "feat2", "Enabled": false}
            ]
        });
        let result = format_text(&value);
        assert!(result.contains("True"));
        assert!(result.contains("False"));
    }
}
