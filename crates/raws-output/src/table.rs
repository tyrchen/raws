//! Table output formatter.
//!
//! Produces ASCII table output matching awscli's table output behavior,
//! using the `comfy-table` crate for rendering.

use comfy_table::{ContentArrangement, Table};
use serde_json::Value;

use crate::formatter::{FormatError, Formatter};

/// Formats output as an ASCII table.
#[derive(Debug)]
pub struct TableFormatter;

impl Formatter for TableFormatter {
    fn format(&self, value: &Value, writer: &mut dyn std::io::Write) -> Result<(), FormatError> {
        match value {
            Value::Array(items) if !items.is_empty() => {
                format_array_as_table(items, writer)?;
            }
            Value::Object(obj) => {
                // Check for common AWS pattern: single key with array value
                if obj.len() == 1
                    && let Some((key, Value::Array(items))) = obj.iter().next()
                    && !items.is_empty()
                {
                    writeln!(writer, "{}", separator_line(key.len() + 4))?;
                    writeln!(writer, "|  {key}")?;
                    writeln!(writer, "{}", separator_line(key.len() + 4))?;
                    format_array_as_table(items, writer)?;
                    return Ok(());
                }
                // Single object: render as key-value table
                format_single_object(obj, writer)?;
            }
            other => {
                // Scalar values: just print them
                writeln!(writer, "{}", value_to_cell(other))?;
            }
        }
        Ok(())
    }
}

/// Format an array of objects as a table with headers from object keys.
fn format_array_as_table(
    items: &[Value],
    writer: &mut dyn std::io::Write,
) -> Result<(), FormatError> {
    // Collect all unique keys from all objects to form headers
    let headers = collect_headers(items);
    if headers.is_empty() {
        return Ok(());
    }

    let mut table = Table::new();
    table.set_content_arrangement(ContentArrangement::Dynamic);
    table.set_header(&headers);

    for item in items {
        if let Value::Object(obj) = item {
            let row: Vec<String> = headers
                .iter()
                .map(|h| {
                    obj.get(h.as_str())
                        .map_or_else(|| "None".to_string(), value_to_cell)
                })
                .collect();
            table.add_row(row);
        } else {
            table.add_row(vec![value_to_cell(item)]);
        }
    }

    writeln!(writer, "{table}")?;
    Ok(())
}

/// Format a single object as a two-column key-value table.
fn format_single_object(
    obj: &serde_json::Map<String, Value>,
    writer: &mut dyn std::io::Write,
) -> Result<(), FormatError> {
    let mut table = Table::new();
    table.set_content_arrangement(ContentArrangement::Dynamic);

    for (key, value) in obj {
        table.add_row(vec![key.clone(), value_to_cell(value)]);
    }

    writeln!(writer, "{table}")?;
    Ok(())
}

/// Collect all unique keys from an array of objects, preserving insertion order.
fn collect_headers(items: &[Value]) -> Vec<String> {
    let mut headers = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for item in items {
        if let Value::Object(obj) = item {
            for key in obj.keys() {
                if seen.insert(key.clone()) {
                    headers.push(key.clone());
                }
            }
        }
    }
    headers
}

/// Convert a JSON value to a table cell string.
fn value_to_cell(value: &Value) -> String {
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
        Value::Array(_) | Value::Object(_) => serde_json::to_string(value).unwrap_or_default(),
    }
}

/// Generate a separator line of dashes.
fn separator_line(width: usize) -> String {
    "-".repeat(width)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_should_format_array_of_objects_as_table() {
        let value = json!([
            {"Name": "bucket-1", "CreationDate": "2024-01-01"},
            {"Name": "bucket-2", "CreationDate": "2024-02-01"},
        ]);
        let mut output = Vec::new();
        TableFormatter.format(&value, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        assert!(result.contains("Name"));
        assert!(result.contains("bucket-1"));
        assert!(result.contains("bucket-2"));
    }

    #[test]
    fn test_should_format_single_object_as_key_value_table() {
        let value = json!({"Account": "123", "Arn": "arn:aws:iam::123:root"});
        let mut output = Vec::new();
        TableFormatter.format(&value, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        assert!(result.contains("Account"));
        assert!(result.contains("123"));
    }

    #[test]
    fn test_should_collect_headers_from_heterogeneous_objects() {
        let items = vec![json!({"A": 1, "B": 2}), json!({"B": 3, "C": 4})];
        let headers = collect_headers(&items);
        assert_eq!(headers, vec!["A", "B", "C"]);
    }

    #[test]
    fn test_should_format_scalar_value() {
        let value = json!("hello");
        let mut output = Vec::new();
        TableFormatter.format(&value, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        assert!(result.contains("hello"));
    }

    #[test]
    fn test_should_format_null_scalar() {
        let value = Value::Null;
        let mut output = Vec::new();
        TableFormatter.format(&value, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        assert!(result.contains("None"));
    }

    #[test]
    fn test_should_format_boolean_scalar() {
        let value = json!(true);
        let mut output = Vec::new();
        TableFormatter.format(&value, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        assert!(result.contains("True"));
    }

    #[test]
    fn test_should_format_empty_array_without_table() {
        let value = json!([]);
        let mut output = Vec::new();
        TableFormatter.format(&value, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        // Empty array should produce no table content (falls to scalar branch)
        assert!(result.is_empty() || result.trim().is_empty() || result.contains("[]"));
    }

    #[test]
    fn test_should_format_aws_pattern_single_key_array() {
        let value = json!({
            "Buckets": [
                {"Name": "bucket-a", "CreationDate": "2024-01-01"},
                {"Name": "bucket-b", "CreationDate": "2024-02-01"}
            ]
        });
        let mut output = Vec::new();
        TableFormatter.format(&value, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        // Should have section header for "Buckets"
        assert!(result.contains("Buckets"));
        assert!(result.contains("bucket-a"));
        assert!(result.contains("bucket-b"));
        assert!(result.contains("Name"));
        assert!(result.contains("CreationDate"));
    }

    #[test]
    fn test_should_fill_none_for_missing_keys() {
        let value = json!([
            {"A": 1, "B": 2},
            {"A": 3},
        ]);
        let mut output = Vec::new();
        TableFormatter.format(&value, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        // Second row should have "None" for missing "B"
        assert!(result.contains("None"));
    }

    #[test]
    fn test_should_produce_empty_output_for_non_object_array() {
        // Arrays of non-objects have no headers, so format_array_as_table
        // returns early without output.
        let value = json!([1, 2, 3]);
        let mut output = Vec::new();
        TableFormatter.format(&value, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        assert!(result.is_empty());
    }

    #[test]
    fn test_should_collect_no_headers_from_non_objects() {
        let items = vec![json!(1), json!("a")];
        let headers = collect_headers(&items);
        assert!(headers.is_empty());
    }

    #[test]
    fn test_should_generate_separator_line() {
        let sep = separator_line(10);
        assert_eq!(sep.len(), 10);
        assert!(sep.chars().all(|c| c == '-'));
    }

    #[test]
    fn test_should_convert_values_to_cells() {
        assert_eq!(value_to_cell(&Value::Null), "None");
        assert_eq!(value_to_cell(&json!(true)), "True");
        assert_eq!(value_to_cell(&json!(false)), "False");
        assert_eq!(value_to_cell(&json!(42)), "42");
        assert_eq!(value_to_cell(&json!("hello")), "hello");
    }

    #[test]
    fn test_should_serialize_complex_values_in_cells() {
        let arr_cell = value_to_cell(&json!([1, 2]));
        assert!(arr_cell.contains("1"));
        assert!(arr_cell.contains("2"));

        let obj_cell = value_to_cell(&json!({"k": "v"}));
        assert!(obj_cell.contains("k"));
        assert!(obj_cell.contains("v"));
    }

    #[test]
    fn test_should_format_single_key_empty_array_object() {
        // Single key with empty array should not produce table header
        let value = json!({"Items": []});
        let mut output = Vec::new();
        TableFormatter.format(&value, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        // Should fall through to single object format since array is empty
        assert!(result.contains("Items"));
    }

    #[test]
    fn test_should_format_multi_key_object_as_key_value() {
        let value = json!({"Region": "us-east-1", "Output": "json", "Profile": "default"});
        let mut output = Vec::new();
        TableFormatter.format(&value, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        assert!(result.contains("Region"));
        assert!(result.contains("us-east-1"));
        assert!(result.contains("Output"));
        assert!(result.contains("json"));
    }
}
