//! YAML output formatter.
//!
//! Produces YAML output matching awscli's `--output yaml` behavior.
//! Uses `serde_yaml_ng` for serialization.

use serde_json::Value;

use crate::formatter::{FormatError, Formatter};

/// Formats output as YAML, matching awscli behavior.
#[derive(Debug)]
pub struct YamlFormatter;

impl Formatter for YamlFormatter {
    fn format(&self, value: &Value, writer: &mut dyn std::io::Write) -> Result<(), FormatError> {
        let yaml = serde_yaml_ng::to_string(value)
            .map_err(|e| FormatError::Io(std::io::Error::other(e.to_string())))?;
        write!(writer, "{yaml}")?;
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
        YamlFormatter.format(&value, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        assert!(result.contains("Key: value"));
    }

    #[test]
    fn test_should_format_nested_object() {
        let value = json!({"Instances": [{"Id": "i-123", "State": "running"}]});
        let mut output = Vec::new();
        YamlFormatter.format(&value, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        assert!(result.contains("Instances:"));
        assert!(result.contains("Id: i-123"));
        assert!(result.contains("State: running"));
    }

    #[test]
    fn test_should_format_empty_object() {
        let value = json!({});
        let mut output = Vec::new();
        YamlFormatter.format(&value, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        assert_eq!(result.trim(), "{}");
    }

    #[test]
    fn test_should_format_null_value() {
        let value = Value::Null;
        let mut output = Vec::new();
        YamlFormatter.format(&value, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        assert_eq!(result.trim(), "null");
    }

    #[test]
    fn test_should_format_array() {
        let value = json!(["one", "two", "three"]);
        let mut output = Vec::new();
        YamlFormatter.format(&value, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        assert!(result.contains("- one"));
        assert!(result.contains("- two"));
        assert!(result.contains("- three"));
    }

    #[test]
    fn test_should_format_boolean_values() {
        let value = json!({"Enabled": true, "Disabled": false});
        let mut output = Vec::new();
        YamlFormatter.format(&value, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        assert!(result.contains("true"));
        assert!(result.contains("false"));
    }

    #[test]
    fn test_should_format_numeric_values() {
        let value = json!({"Count": 42, "Score": 3.14});
        let mut output = Vec::new();
        YamlFormatter.format(&value, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        assert!(result.contains("42"));
        assert!(result.contains("3.14"));
    }

    #[test]
    fn test_should_format_string_value() {
        let value = json!("just a string");
        let mut output = Vec::new();
        YamlFormatter.format(&value, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        assert!(result.contains("just a string"));
    }

    #[test]
    fn test_should_format_deeply_nested_structure() {
        let value = json!({
            "Reservations": [{
                "Instances": [{
                    "InstanceId": "i-abc",
                    "Tags": [{"Key": "Name", "Value": "web"}]
                }]
            }]
        });
        let mut output = Vec::new();
        YamlFormatter.format(&value, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        assert!(result.contains("InstanceId: i-abc"));
        assert!(result.contains("Reservations:"));
    }

    #[test]
    fn test_should_format_aws_list_buckets_response() {
        let value = json!({
            "Buckets": [
                {"Name": "bucket-1", "CreationDate": "2024-01-01T00:00:00Z"},
                {"Name": "bucket-2", "CreationDate": "2024-06-15T12:00:00Z"}
            ],
            "Owner": {"DisplayName": "testuser", "ID": "abc123"}
        });
        let mut output = Vec::new();
        YamlFormatter.format(&value, &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        assert!(result.contains("Buckets:"));
        assert!(result.contains("Name: bucket-1"));
        assert!(result.contains("Owner:"));
        assert!(result.contains("DisplayName: testuser"));
    }
}
