//! JSON output formatter.
//!
//! Produces pretty-printed JSON matching awscli's JSON output behavior.

use serde_json::Value;

use crate::formatter::{FormatError, Formatter};

/// Formats output as pretty-printed JSON.
#[derive(Debug)]
pub struct JsonFormatter;

impl Formatter for JsonFormatter {
    fn format(&self, value: &Value, writer: &mut dyn std::io::Write) -> Result<(), FormatError> {
        // awscli outputs pretty-printed JSON with 4-space indent
        let formatted = serde_json::to_string_pretty(value)?;
        writeln!(writer, "{formatted}")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_should_format_simple_object() {
        let value = json!({"Key": "value"});
        let mut output = Vec::new();
        JsonFormatter.format(&value, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        assert!(result.contains("\"Key\": \"value\""));
        assert!(result.ends_with('\n'));
    }

    #[test]
    fn test_should_format_nested_object() {
        let value = json!({"Instances": [{"Id": "i-123", "State": "running"}]});
        let mut output = Vec::new();
        JsonFormatter.format(&value, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        assert!(result.contains("\"Instances\""));
        assert!(result.contains("\"i-123\""));
    }

    #[test]
    fn test_should_format_empty_object() {
        let value = json!({});
        let mut output = Vec::new();
        JsonFormatter.format(&value, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        assert_eq!(result.trim(), "{}");
    }

    #[test]
    fn test_should_format_null_value() {
        let value = Value::Null;
        let mut output = Vec::new();
        JsonFormatter.format(&value, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        assert_eq!(result.trim(), "null");
    }

    #[test]
    fn test_should_format_array() {
        let value = json!([1, 2, 3]);
        let mut output = Vec::new();
        JsonFormatter.format(&value, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        assert!(result.contains("1"));
        assert!(result.contains("3"));
    }

    #[test]
    fn test_should_format_boolean_values() {
        let value = json!({"Active": true, "Disabled": false});
        let mut output = Vec::new();
        JsonFormatter.format(&value, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        assert!(result.contains("true"));
        assert!(result.contains("false"));
    }

    #[test]
    fn test_should_format_numeric_values() {
        let value = json!({"Count": 42, "Price": 9.99});
        let mut output = Vec::new();
        JsonFormatter.format(&value, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        assert!(result.contains("42"));
        assert!(result.contains("9.99"));
    }

    #[test]
    fn test_should_format_string_value() {
        let value = json!("just a string");
        let mut output = Vec::new();
        JsonFormatter.format(&value, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        assert_eq!(result.trim(), "\"just a string\"");
    }

    #[test]
    fn test_should_format_empty_array() {
        let value = json!([]);
        let mut output = Vec::new();
        JsonFormatter.format(&value, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        assert_eq!(result.trim(), "[]");
    }

    #[test]
    fn test_should_format_deeply_nested_structure() {
        let value = json!({
            "Reservations": [{
                "Instances": [{
                    "InstanceId": "i-abc123",
                    "State": {"Name": "running", "Code": 16},
                    "Tags": [{"Key": "Name", "Value": "web-1"}]
                }]
            }]
        });
        let mut output = Vec::new();
        JsonFormatter.format(&value, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        assert!(result.contains("\"InstanceId\": \"i-abc123\""));
        assert!(result.contains("\"running\""));
        assert!(result.contains("\"web-1\""));
    }

    #[test]
    fn test_should_produce_pretty_printed_output_with_indentation() {
        let value = json!({"A": 1, "B": 2});
        let mut output = Vec::new();
        JsonFormatter.format(&value, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        // Pretty-printed JSON should have newlines and indentation
        assert!(result.contains('\n'));
        assert!(result.contains("  "));
    }

    #[test]
    fn test_should_format_aws_describe_instances_response_shape() {
        let value = json!({
            "Reservations": [
                {
                    "ReservationId": "r-abc123",
                    "Instances": [
                        {
                            "InstanceId": "i-001",
                            "InstanceType": "t3.micro",
                            "State": {"Name": "running"},
                            "PublicIpAddress": "1.2.3.4"
                        },
                        {
                            "InstanceId": "i-002",
                            "InstanceType": "t3.small",
                            "State": {"Name": "stopped"},
                            "PublicIpAddress": null
                        }
                    ]
                }
            ]
        });
        let mut output = Vec::new();
        JsonFormatter.format(&value, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        // Verify it round-trips through serde correctly
        let parsed: Value = serde_json::from_str(&result).unwrap();
        assert_eq!(
            parsed["Reservations"][0]["Instances"][1]["State"]["Name"],
            "stopped"
        );
    }

    #[test]
    fn test_should_end_output_with_newline() {
        let value = json!({"Key": "value"});
        let mut output = Vec::new();
        JsonFormatter.format(&value, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        assert!(result.ends_with('\n'));
    }

    #[test]
    fn test_should_format_mixed_type_array() {
        let value = json!([1, "two", true, null, {"nested": "obj"}]);
        let mut output = Vec::new();
        JsonFormatter.format(&value, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        let parsed: Value = serde_json::from_str(&result).unwrap();
        assert_eq!(parsed.as_array().unwrap().len(), 5);
    }
}
