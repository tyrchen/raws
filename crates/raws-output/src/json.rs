//! JSON output formatter.
//!
//! Produces pretty-printed JSON matching awscli's JSON output behavior.
//! Uses 4-space indentation and does not escape non-ASCII characters,
//! matching Python's `json.dump(indent=4, ensure_ascii=False)`.

use serde_json::Value;

use crate::formatter::{FormatError, Formatter};

/// Formats output as pretty-printed JSON with 4-space indentation.
///
/// Matches awscli behavior:
/// - Empty dict (`{}`) produces no output
/// - Empty list (`[]`) prints `[]\n`
/// - Uses 4-space indentation (not 2-space like `serde_json` default)
#[derive(Debug)]
pub struct JsonFormatter;

impl Formatter for JsonFormatter {
    fn format(&self, value: &Value, writer: &mut dyn std::io::Write) -> Result<(), FormatError> {
        // awscli skips output for empty dict responses (e.g. s3 put-object)
        if value == &json_empty_object() {
            return Ok(());
        }

        // awscli uses 4-space indent via json.dump(indent=4)
        let buf = Vec::new();
        let pretty = serde_json::ser::PrettyFormatter::with_indent(b"    ");
        let mut ser = serde_json::Serializer::with_formatter(buf, pretty);
        serde::Serialize::serialize(value, &mut ser)?;
        let output = String::from_utf8(ser.into_inner()).map_err(|e| {
            FormatError::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, e))
        })?;
        writeln!(writer, "{output}")?;
        Ok(())
    }
}

/// Returns an empty JSON object for comparison.
fn json_empty_object() -> Value {
    Value::Object(serde_json::Map::new())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn format_json(value: &Value) -> String {
        let mut output = Vec::new();
        JsonFormatter.format(value, &mut output).unwrap();
        String::from_utf8(output).unwrap()
    }

    // ========================================================================
    // awscli parity: empty response handling (test_json_output.py)
    // ========================================================================

    #[test]
    fn test_should_print_nothing_for_empty_dict() {
        // awscli: empty dict response prints nothing (e.g. iam add-user-to-group)
        let result = format_json(&json!({}));
        assert_eq!(result, "");
    }

    #[test]
    fn test_should_print_empty_list() {
        // awscli: empty list prints "[]\n"
        let result = format_json(&json!([]));
        assert_eq!(result, "[]\n");
    }

    #[test]
    fn test_should_print_empty_string() {
        // awscli: empty string prints "\"\"\n"
        let result = format_json(&json!(""));
        assert_eq!(result, "\"\"\n");
    }

    // ========================================================================
    // awscli parity: 4-space indentation
    // ========================================================================

    #[test]
    fn test_should_use_four_space_indentation() {
        // awscli uses json.dump(indent=4), so 4-space indent
        let value = json!({"Key": "value"});
        let result = format_json(&value);
        assert!(result.contains("    \"Key\": \"value\""));
    }

    #[test]
    fn test_should_match_awscli_json_format_exactly() {
        let value = json!({"BinaryValue": "Zm9v"});
        let result = format_json(&value);
        assert_eq!(result, "{\n    \"BinaryValue\": \"Zm9v\"\n}\n");
    }

    // ========================================================================
    // awscli parity: JMESPath zero value
    // ========================================================================

    #[test]
    fn test_should_print_zero_value() {
        // awscli: "Even though the integer 0 is false-like, we still
        // should be printing it to stdout"
        let result = format_json(&json!(0));
        assert_eq!(result, "0\n");
    }

    // ========================================================================
    // awscli parity: unicode handling
    // ========================================================================

    #[test]
    fn test_should_output_unicode_chars_directly() {
        // awscli: ensure_ascii=False, so unicode is output directly
        let value = json!({"UserId": "\u{2713}"});
        let result = format_json(&value);
        assert!(result.contains('\u{2713}'));
        assert!(!result.contains("\\u2713"));
    }

    // ========================================================================
    // Structural format tests
    // ========================================================================

    #[test]
    fn test_should_format_simple_object() {
        let result = format_json(&json!({"Key": "value"}));
        assert!(result.contains("\"Key\": \"value\""));
        assert!(result.ends_with('\n'));
    }

    #[test]
    fn test_should_format_nested_object() {
        let result = format_json(&json!({"Instances": [{"Id": "i-123", "State": "running"}]}));
        assert!(result.contains("\"Instances\""));
        assert!(result.contains("\"i-123\""));
    }

    #[test]
    fn test_should_format_null_value() {
        let result = format_json(&Value::Null);
        assert_eq!(result, "null\n");
    }

    #[test]
    fn test_should_format_array() {
        let result = format_json(&json!([1, 2, 3]));
        assert!(result.contains('1'));
        assert!(result.contains('3'));
    }

    #[test]
    fn test_should_format_boolean_values() {
        let result = format_json(&json!({"Active": true, "Disabled": false}));
        assert!(result.contains("true"));
        assert!(result.contains("false"));
    }

    #[test]
    fn test_should_format_numeric_values() {
        let result = format_json(&json!({"Count": 42, "Price": 9.99}));
        assert!(result.contains("42"));
        assert!(result.contains("9.99"));
    }

    #[test]
    fn test_should_format_string_value() {
        let result = format_json(&json!("just a string"));
        assert_eq!(result.trim(), "\"just a string\"");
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
        let result = format_json(&value);
        assert!(result.contains("\"InstanceId\": \"i-abc123\""));
        assert!(result.contains("\"running\""));
        assert!(result.contains("\"web-1\""));
    }

    #[test]
    fn test_should_format_aws_describe_instances_round_trip() {
        let value = json!({
            "Reservations": [{
                "ReservationId": "r-abc123",
                "Instances": [
                    {"InstanceId": "i-001", "InstanceType": "t3.micro",
                     "State": {"Name": "running"}, "PublicIpAddress": "1.2.3.4"},
                    {"InstanceId": "i-002", "InstanceType": "t3.small",
                     "State": {"Name": "stopped"}, "PublicIpAddress": null}
                ]
            }]
        });
        let result = format_json(&value);
        let parsed: Value = serde_json::from_str(&result).unwrap();
        assert_eq!(
            parsed["Reservations"][0]["Instances"][1]["State"]["Name"],
            "stopped"
        );
    }

    #[test]
    fn test_should_end_output_with_newline() {
        let result = format_json(&json!({"Key": "value"}));
        assert!(result.ends_with('\n'));
    }

    #[test]
    fn test_should_format_mixed_type_array() {
        let result = format_json(&json!([1, "two", true, null, {"nested": "obj"}]));
        let parsed: Value = serde_json::from_str(&result).unwrap();
        assert_eq!(parsed.as_array().unwrap().len(), 5);
    }

    #[test]
    fn test_should_format_iam_list_users_response() {
        // Match awscli test_json_response from test_json_output.py
        let value = json!({
            "Users": [
                {
                    "UserName": "testuser-50",
                    "Path": "/",
                    "CreateDate": "2013-02-12T19:08:52Z",
                    "UserId": "EXAMPLEUSERID",
                    "Arn": "arn:aws:iam::12345:user/testuser1"
                },
                {
                    "UserName": "testuser-51",
                    "Path": "/",
                    "CreateDate": "2012-10-14T23:53:39Z",
                    "UserId": "EXAMPLEUSERID",
                    "Arn": "arn:aws:iam::123456:user/testuser2"
                }
            ]
        });
        let result = format_json(&value);
        let parsed: Value = serde_json::from_str(&result).unwrap();
        assert!(parsed["Users"].is_array());
        assert_eq!(parsed["Users"].as_array().unwrap().len(), 2);
        let first_user = &parsed["Users"][0];
        let mut keys: Vec<&str> = first_user
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            vec!["Arn", "CreateDate", "Path", "UserId", "UserName"]
        );
    }
}
