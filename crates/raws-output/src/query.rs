//! `JMESPath` query support.
//!
//! Provides `--query` flag functionality by evaluating `JMESPath` expressions
//! against JSON output before formatting.

use serde_json::Value;

use crate::formatter::FormatError;

/// Apply a `JMESPath` query expression to a JSON value.
///
/// # Errors
///
/// Returns [`FormatError::Query`] if the expression is invalid or evaluation fails.
pub fn apply_query(value: &Value, query_expr: &str) -> Result<Value, FormatError> {
    let expr = jmespatch::compile(query_expr)
        .map_err(|e| FormatError::Query(format!("invalid query expression: {e}")))?;

    // jmespatch can search serde_json::Value directly via ToJmespath trait
    let result = expr
        .search(value)
        .map_err(|e| FormatError::Query(format!("query evaluation failed: {e}")))?;

    // Convert Rcvar back to serde_json::Value
    let result_json = serde_json::to_value(&*result)
        .map_err(|e| FormatError::Query(format!("result conversion failed: {e}")))?;

    Ok(result_json)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_should_select_simple_field() {
        let value = json!({"Account": "123456", "UserId": "AIDA"});
        let result = apply_query(&value, "Account").unwrap();
        assert_eq!(result, json!("123456"));
    }

    #[test]
    fn test_should_select_nested_field() {
        let value = json!({"Reservations": [{"Instances": [{"InstanceId": "i-123"}]}]});
        let result = apply_query(&value, "Reservations[0].Instances[0].InstanceId").unwrap();
        assert_eq!(result, json!("i-123"));
    }

    #[test]
    fn test_should_return_error_for_invalid_expression() {
        let value = json!({"Key": "value"});
        let result = apply_query(&value, "[invalid");
        assert!(result.is_err());
    }

    #[test]
    fn test_should_return_null_for_missing_field() {
        let value = json!({"Key": "value"});
        let result = apply_query(&value, "NonExistent").unwrap();
        assert_eq!(result, Value::Null);
    }

    #[test]
    fn test_should_select_array_elements() {
        let value = json!({"Items": [{"Id": 1}, {"Id": 2}, {"Id": 3}]});
        let result = apply_query(&value, "Items[*].Id").unwrap();
        assert_eq!(result, json!([1, 2, 3]));
    }

    #[test]
    fn test_should_select_array_by_index() {
        let value = json!({"Items": ["a", "b", "c"]});
        let result = apply_query(&value, "Items[1]").unwrap();
        assert_eq!(result, json!("b"));
    }

    #[test]
    fn test_should_filter_array_with_comparison() {
        let value = json!({
            "Instances": [
                {"InstanceId": "i-001", "State": "running"},
                {"InstanceId": "i-002", "State": "stopped"},
                {"InstanceId": "i-003", "State": "running"}
            ]
        });
        let result = apply_query(&value, "Instances[?State=='running'].InstanceId").unwrap();
        assert_eq!(result, json!(["i-001", "i-003"]));
    }

    #[test]
    fn test_should_select_with_pipe_expression() {
        let value = json!({"Items": [{"Name": "a"}, {"Name": "b"}]});
        let result = apply_query(&value, "Items[*].Name | [0]").unwrap();
        assert_eq!(result, json!("a"));
    }

    #[test]
    fn test_should_handle_length_function() {
        let value = json!({"Items": [1, 2, 3, 4, 5]});
        let result = apply_query(&value, "length(Items)").unwrap();
        assert_eq!(result, json!(5));
    }

    #[test]
    fn test_should_project_multiple_fields() {
        let value = json!({
            "Reservations": [{
                "Instances": [{
                    "InstanceId": "i-123",
                    "InstanceType": "t3.micro",
                    "State": {"Name": "running"}
                }]
            }]
        });
        let result = apply_query(
            &value,
            "Reservations[0].Instances[0].{Id: InstanceId, Type: InstanceType}",
        )
        .unwrap();
        assert_eq!(result["Id"], json!("i-123"));
        assert_eq!(result["Type"], json!("t3.micro"));
    }

    #[test]
    fn test_should_handle_wildcard_on_object() {
        let value = json!({"A": 1, "B": 2, "C": 3});
        let result = apply_query(&value, "*").unwrap();
        // Wildcard on object returns array of values
        let arr = result.as_array().unwrap();
        assert_eq!(arr.len(), 3);
    }

    #[test]
    fn test_should_handle_empty_result_from_filter() {
        let value = json!({"Items": [{"Status": "active"}, {"Status": "active"}]});
        let result = apply_query(&value, "Items[?Status=='deleted']").unwrap();
        assert_eq!(result, json!([]));
    }

    #[test]
    fn test_should_handle_query_on_scalar() {
        let value = json!("just a string");
        let result = apply_query(&value, "@").unwrap();
        assert_eq!(result, json!("just a string"));
    }

    #[test]
    fn test_should_handle_query_on_null() {
        let value = Value::Null;
        let result = apply_query(&value, "@").unwrap();
        assert_eq!(result, Value::Null);
    }

    #[test]
    fn test_should_return_error_for_unclosed_bracket() {
        let value = json!({"Key": "value"});
        let result = apply_query(&value, "Key[");
        assert!(result.is_err());
    }
}
