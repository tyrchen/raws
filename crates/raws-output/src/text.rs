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

    #[test]
    fn test_should_format_simple_string() {
        let value = json!("hello");
        let mut output = Vec::new();
        TextFormatter.format(&value, &mut output).unwrap();
        assert_eq!(String::from_utf8(output).unwrap(), "hello\n");
    }

    #[test]
    fn test_should_format_null_as_none() {
        let value = Value::Null;
        let mut output = Vec::new();
        TextFormatter.format(&value, &mut output).unwrap();
        assert_eq!(String::from_utf8(output).unwrap(), "None\n");
    }

    #[test]
    fn test_should_format_boolean_as_python_style() {
        let value = json!(true);
        let mut output = Vec::new();
        TextFormatter.format(&value, &mut output).unwrap();
        assert_eq!(String::from_utf8(output).unwrap(), "True\n");
    }

    #[test]
    fn test_should_format_object_with_single_list_key() {
        let value = json!({"Buckets": [{"Name": "my-bucket", "CreationDate": "2024-01-01"}]});
        let mut output = Vec::new();
        TextFormatter.format(&value, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        assert!(result.contains("BUCKETS"));
        assert!(result.contains("my-bucket"));
    }

    #[test]
    fn test_should_format_flat_object_as_tab_separated() {
        let value = json!({"Account": "123456789", "Arn": "arn:aws:iam::123456789:root", "UserId": "AIDA123"});
        let mut output = Vec::new();
        TextFormatter.format(&value, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        assert!(result.contains('\t'));
    }

    #[test]
    fn test_should_format_false_as_python_style() {
        let value = json!(false);
        let mut output = Vec::new();
        TextFormatter.format(&value, &mut output).unwrap();
        assert_eq!(String::from_utf8(output).unwrap(), "False\n");
    }

    #[test]
    fn test_should_format_number() {
        let value = json!(42);
        let mut output = Vec::new();
        TextFormatter.format(&value, &mut output).unwrap();
        assert_eq!(String::from_utf8(output).unwrap(), "42\n");
    }

    #[test]
    fn test_should_format_float_number() {
        let value = json!(3.14);
        let mut output = Vec::new();
        TextFormatter.format(&value, &mut output).unwrap();
        assert_eq!(String::from_utf8(output).unwrap(), "3.14\n");
    }

    #[test]
    fn test_should_format_array_items_on_separate_lines() {
        let value = json!(["a", "b", "c"]);
        let mut output = Vec::new();
        TextFormatter.format(&value, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        assert_eq!(result, "a\nb\nc\n");
    }

    #[test]
    fn test_should_format_multiple_buckets_with_label() {
        let value = json!({
            "Buckets": [
                {"Name": "bucket-1", "CreationDate": "2024-01-01"},
                {"Name": "bucket-2", "CreationDate": "2024-06-15"}
            ]
        });
        let mut output = Vec::new();
        TextFormatter.format(&value, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        let lines: Vec<&str> = result.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].starts_with("BUCKETS\t"));
        assert!(lines[0].contains("bucket-1"));
        assert!(lines[1].starts_with("BUCKETS\t"));
        assert!(lines[1].contains("bucket-2"));
    }

    #[test]
    fn test_should_format_single_list_with_scalar_items() {
        let value = json!({"SecurityGroupIds": ["sg-001", "sg-002", "sg-003"]});
        let mut output = Vec::new();
        TextFormatter.format(&value, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        assert!(result.contains("SECURITYGROUPIDS"));
        assert!(result.contains("sg-001"));
    }

    #[test]
    fn test_should_format_sts_get_caller_identity_response() {
        let value = json!({
            "UserId": "AIDAEXAMPLE",
            "Account": "123456789012",
            "Arn": "arn:aws:iam::123456789012:user/testuser"
        });
        let mut output = Vec::new();
        TextFormatter.format(&value, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        // Flat object => tab-separated values on a single line
        let lines: Vec<&str> = result.lines().collect();
        assert_eq!(lines.len(), 1);
        let parts: Vec<&str> = lines[0].split('\t').collect();
        assert_eq!(parts.len(), 3);
    }

    #[test]
    fn test_should_format_object_with_multi_key_not_as_label() {
        // Multiple keys => flat object mode, not label mode
        let value = json!({"A": [1, 2], "B": "test"});
        let mut output = Vec::new();
        TextFormatter.format(&value, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        // Should NOT be in LABEL mode since there are multiple keys
        assert!(!result.contains("A\t"));
        assert!(result.contains('\t'));
    }

    #[test]
    fn test_should_format_empty_array_as_nothing() {
        let value = json!([]);
        let mut output = Vec::new();
        TextFormatter.format(&value, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        assert!(result.is_empty());
    }

    #[test]
    fn test_should_format_nested_array_in_cell_as_bracket_notation() {
        let cell = value_to_text_cell(&json!(["a", "b"]));
        assert_eq!(cell, "[a, b]");
    }

    #[test]
    fn test_should_format_nested_object_in_cell_as_json() {
        let cell = value_to_text_cell(&json!({"key": "val"}));
        // Nested objects serialize as compact JSON
        assert!(cell.contains("key"));
        assert!(cell.contains("val"));
    }

    #[test]
    fn test_should_format_null_cell() {
        assert_eq!(value_to_text_cell(&Value::Null), "None");
    }

    #[test]
    fn test_should_format_boolean_cell() {
        assert_eq!(value_to_text_cell(&json!(true)), "True");
        assert_eq!(value_to_text_cell(&json!(false)), "False");
    }
}
