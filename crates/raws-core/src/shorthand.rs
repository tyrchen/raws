//! Shorthand syntax parser for AWS CLI-compatible input.
//!
//! Parses shorthand syntax like `Key=Value,Other=val` into
//! [`serde_json::Value`] structures. This allows users to write:
//!
//! ```text
//! --filters Name=instance-state-name,Values=running,stopped
//! ```
//!
//! instead of verbose JSON:
//!
//! ```text
//! --filters '{"Name":"instance-state-name","Values":["running","stopped"]}'
//! ```
//!
//! # Supported syntax
//!
//! - Key-value pairs: `Key=Value`
//! - Multiple pairs: `Key1=Value1,Key2=Value2`
//! - Comma-separated lists: `Key=val1,val2,val3`
//! - Explicit lists: `Key=[val1,val2,val3]`
//! - Nested structures: `Key={SubKey=val,SubKey2=val2}`
//! - Quoted values: `Key='value with spaces'` or `Key="value with spaces"`
//! - Empty values: `Key=`

use std::fmt;

use serde_json::Value;

/// Errors that can occur during shorthand syntax parsing.
#[derive(Debug, thiserror::Error)]
pub enum ShorthandError {
    /// Syntax error with position information.
    #[error(
        "shorthand syntax error at position {position}: expected '{expected}', found '{found}'"
    )]
    Syntax {
        /// Position in the input where the error occurred.
        position: usize,
        /// What was expected at this position.
        expected: String,
        /// What was actually found.
        found: String,
    },

    /// Duplicate key in an object.
    #[error("duplicate key '{key}' at position {position}")]
    DuplicateKey {
        /// The duplicated key name.
        key: String,
        /// Position where the duplicate was found.
        position: usize,
    },
}

/// A parser for AWS CLI shorthand syntax.
///
/// # Examples
///
/// ```
/// use raws_core::shorthand::ShorthandParser;
/// use serde_json::json;
///
/// let parser = ShorthandParser::new();
/// let result = parser.parse("Name=test,Count=3").unwrap();
/// assert_eq!(result, json!({"Name": "test", "Count": "3"}));
/// ```
#[derive(Debug)]
pub struct ShorthandParser {
    input: Vec<char>,
    index: usize,
}

impl ShorthandParser {
    /// Create a new `ShorthandParser`.
    pub fn new() -> Self {
        Self {
            input: Vec::new(),
            index: 0,
        }
    }

    /// Parse a shorthand syntax string into a [`serde_json::Value`].
    ///
    /// # Errors
    ///
    /// Returns [`ShorthandError`] if the input contains invalid syntax.
    pub fn parse(&self, input: &str) -> Result<Value, ShorthandError> {
        let mut parser = Self {
            input: input.chars().collect(),
            index: 0,
        };
        parser.parse_parameter()
    }

    /// Parse `key=value` pairs at the top level.
    fn parse_parameter(&mut self) -> Result<Value, ShorthandError> {
        let mut map = serde_json::Map::new();
        let (key, val) = self.parse_keyval()?;
        map.insert(key, val);

        while !self.at_eof() {
            let pos = self.index;
            self.expect(',')?;
            self.consume_whitespace();
            let (key, val) = self.parse_keyval()?;
            if map.contains_key(&key) {
                return Err(ShorthandError::DuplicateKey {
                    key,
                    position: pos + 1,
                });
            }
            map.insert(key, val);
        }

        Ok(Value::Object(map))
    }

    /// Parse a single `key=value` pair.
    fn parse_keyval(&mut self) -> Result<(String, Value), ShorthandError> {
        let key = self.parse_key()?;
        self.consume_whitespace();
        self.expect('=')?;
        self.consume_whitespace();
        let values = self.parse_values()?;
        Ok((key, values))
    }

    /// Parse a key name (alphanumeric, dash, underscore, dot, hash, slash, colon).
    fn parse_key(&mut self) -> Result<String, ShorthandError> {
        let start = self.index;
        while !self.at_eof() {
            let ch = self.current();
            if ch.is_alphanumeric() || "-_.#/:".contains(ch) {
                self.index += 1;
            } else {
                break;
            }
        }
        if self.index == start {
            return Err(self.syntax_error("key name", "empty"));
        }
        Ok(self.input[start..self.index].iter().collect())
    }

    /// Parse the value side of a key=value pair.
    fn parse_values(&mut self) -> Result<Value, ShorthandError> {
        if self.at_eof() {
            return Ok(Value::String(String::new()));
        }
        match self.current() {
            '[' => self.parse_explicit_list(),
            '{' => self.parse_hash_literal(),
            _ => self.parse_csv_value(),
        }
    }

    /// Parse a comma-separated value that may become a list.
    ///
    /// `foo=bar` produces `"bar"`, `foo=bar,baz` produces `["bar", "baz"]`.
    /// Lookahead is used to handle `foo=a,b,bar=c` correctly
    /// (stops parsing list at the `bar=c` boundary).
    fn parse_csv_value(&mut self) -> Result<Value, ShorthandError> {
        let first = self.parse_first_value()?;
        self.consume_whitespace();

        if self.at_eof() || self.current() != ',' {
            return Ok(Value::String(first));
        }

        // Check if what follows the comma is a key=value pair.
        // If so, the comma is a pair separator, not a list separator.
        if self.is_key_value_ahead(self.index + 1) {
            return Ok(Value::String(first));
        }

        self.index += 1; // skip comma
        self.consume_whitespace();

        // Collect list values.
        let mut csv_list = vec![Value::String(first.clone())];
        loop {
            // Before parsing next value, check if it looks like key=value.
            if !self.at_eof() && self.is_key_value_ahead(self.index) {
                // Backtrack to the comma so the parent can parse this as key=value.
                self.backtrack_to(',');
                break;
            }

            match self.parse_second_value() {
                Ok(val) => {
                    csv_list.push(Value::String(val));
                    self.consume_whitespace();
                    if self.at_eof() || self.current() != ',' {
                        break;
                    }
                    // Check if what follows the comma is a key=value pair.
                    if self.is_key_value_ahead(self.index + 1) {
                        break;
                    }
                    self.index += 1; // skip comma
                    self.consume_whitespace();
                }
                Err(_) => {
                    break;
                }
            }
        }

        if csv_list.len() == 1 {
            return Ok(Value::String(first));
        }

        Ok(Value::Array(csv_list))
    }

    /// Check if from the given position there is a `key=value` pattern ahead.
    fn is_key_value_ahead(&self, from: usize) -> bool {
        let mut i = from;
        // Skip whitespace.
        while i < self.input.len() && self.input[i].is_whitespace() {
            i += 1;
        }
        // Read key characters.
        let key_start = i;
        while i < self.input.len() {
            let ch = self.input[i];
            if ch.is_alphanumeric() || "-_.#/:".contains(ch) {
                i += 1;
            } else {
                break;
            }
        }
        if i == key_start || i >= self.input.len() {
            return false;
        }
        // Skip whitespace before '='.
        while i < self.input.len() && self.input[i].is_whitespace() {
            i += 1;
        }
        // Check for '='.
        i < self.input.len() && self.input[i] == '='
    }

    /// Parse an explicit list: `[val1,val2,val3]`.
    fn parse_explicit_list(&mut self) -> Result<Value, ShorthandError> {
        self.expect('[')?;
        self.consume_whitespace();
        let mut values = Vec::new();

        while !self.at_eof() && self.current() != ']' {
            let val = self.parse_explicit_value()?;
            values.push(val);
            self.consume_whitespace();
            if !self.at_eof() && self.current() != ']' {
                self.expect(',')?;
                self.consume_whitespace();
            }
        }

        self.expect(']')?;
        Ok(Value::Array(values))
    }

    /// Parse a value inside an explicit list (may be nested list or hash).
    fn parse_explicit_value(&mut self) -> Result<Value, ShorthandError> {
        if self.at_eof() {
            return Err(self.syntax_error("value", "EOF"));
        }
        match self.current() {
            '[' => self.parse_explicit_list(),
            '{' => self.parse_hash_literal(),
            _ => {
                let val = self.parse_first_value()?;
                Ok(Value::String(val))
            }
        }
    }

    /// Parse a hash literal: `{Key=val,Key2=val2}`.
    fn parse_hash_literal(&mut self) -> Result<Value, ShorthandError> {
        self.expect('{')?;
        self.consume_whitespace();
        let mut map = serde_json::Map::new();

        while !self.at_eof() && self.current() != '}' {
            let key = self.parse_key()?;
            self.consume_whitespace();
            self.expect('=')?;
            self.consume_whitespace();
            let val = self.parse_explicit_value()?;
            self.consume_whitespace();
            if !self.at_eof() && self.current() != '}' {
                self.expect(',')?;
                self.consume_whitespace();
            }
            map.insert(key, val);
        }

        self.expect('}')?;
        Ok(Value::Object(map))
    }

    /// Parse a "first" value (may be quoted or unquoted).
    fn parse_first_value(&mut self) -> Result<String, ShorthandError> {
        if self.at_eof() {
            return Ok(String::new());
        }
        match self.current() {
            '\'' => self.parse_single_quoted(),
            '"' => self.parse_double_quoted(),
            _ => Ok(self.parse_unquoted_value()),
        }
    }

    /// Parse a "second" value in a CSV list (stricter than first value).
    ///
    /// Unlike `parse_first_value`, this uses `parse_unquoted_csv_value` which
    /// also stops at `=` to avoid consuming `Key=Value` pairs as a single string.
    fn parse_second_value(&mut self) -> Result<String, ShorthandError> {
        if self.at_eof() {
            return Err(self.syntax_error("value", "EOF"));
        }
        match self.current() {
            '\'' => self.parse_single_quoted(),
            '"' => self.parse_double_quoted(),
            _ => Ok(self.parse_unquoted_csv_value()),
        }
    }

    /// Parse a single-quoted value: `'...'`.
    fn parse_single_quoted(&mut self) -> Result<String, ShorthandError> {
        self.expect('\'')?;
        let mut result = String::new();
        while !self.at_eof() {
            let ch = self.current();
            if ch == '\\' && self.peek() == Some('\'') {
                self.index += 2;
                result.push('\'');
            } else if ch == '\\' && self.peek() == Some('\\') {
                self.index += 2;
                result.push('\\');
            } else if ch == '\'' {
                break;
            } else {
                result.push(ch);
                self.index += 1;
            }
        }
        self.expect('\'')?;
        Ok(result)
    }

    /// Parse a double-quoted value: `"..."`.
    fn parse_double_quoted(&mut self) -> Result<String, ShorthandError> {
        self.expect('"')?;
        let mut result = String::new();
        while !self.at_eof() {
            let ch = self.current();
            if ch == '\\' && self.peek() == Some('"') {
                self.index += 2;
                result.push('"');
            } else if ch == '\\' && self.peek() == Some('\\') {
                self.index += 2;
                result.push('\\');
            } else if ch == '"' {
                break;
            } else {
                result.push(ch);
                self.index += 1;
            }
        }
        self.expect('"')?;
        Ok(result)
    }

    /// Parse an unquoted value (stops at comma, bracket, brace).
    fn parse_unquoted_value(&mut self) -> String {
        let start = self.index;
        while !self.at_eof() {
            let ch = self.current();
            // Escaped comma.
            if ch == '\\' && self.peek() == Some(',') {
                self.index += 2;
                continue;
            }
            if ch == ',' || ch == ']' || ch == '}' || ch == '[' || ch == '{' {
                break;
            }
            self.index += 1;
        }
        let raw: String = self.input[start..self.index].iter().collect();
        // Process escaped commas and trim trailing whitespace.
        let processed = raw.replace("\\,", ",");
        processed.trim_end().to_string()
    }

    /// Parse an unquoted value in CSV context (also stops at `=` to avoid
    /// consuming `Key=Value` pairs as a single string).
    fn parse_unquoted_csv_value(&mut self) -> String {
        let start = self.index;
        while !self.at_eof() {
            let ch = self.current();
            // Escaped comma.
            if ch == '\\' && self.peek() == Some(',') {
                self.index += 2;
                continue;
            }
            if ch == ',' || ch == ']' || ch == '}' || ch == '[' || ch == '{' || ch == '=' {
                break;
            }
            self.index += 1;
        }
        let raw: String = self.input[start..self.index].iter().collect();
        // Process escaped commas and trim trailing whitespace.
        let processed = raw.replace("\\,", ",");
        processed.trim_end().to_string()
    }

    // -- Helper methods --

    /// Get the current character.
    fn current(&self) -> char {
        self.input[self.index]
    }

    /// Peek at the next character.
    fn peek(&self) -> Option<char> {
        self.input.get(self.index + 1).copied()
    }

    /// Check if we have reached the end of input.
    fn at_eof(&self) -> bool {
        self.index >= self.input.len()
    }

    /// Expect and consume a specific character.
    fn expect(&mut self, expected: char) -> Result<(), ShorthandError> {
        if self.at_eof() {
            return Err(ShorthandError::Syntax {
                position: self.index,
                expected: expected.to_string(),
                found: "EOF".to_string(),
            });
        }
        let actual = self.current();
        if actual != expected {
            return Err(ShorthandError::Syntax {
                position: self.index,
                expected: expected.to_string(),
                found: actual.to_string(),
            });
        }
        self.index += 1;
        Ok(())
    }

    /// Consume whitespace characters.
    fn consume_whitespace(&mut self) {
        while !self.at_eof() && self.current().is_whitespace() {
            self.index += 1;
        }
    }

    /// Backtrack to the last occurrence of a character.
    fn backtrack_to(&mut self, ch: char) {
        while self.index > 0 && self.input[self.index] != ch {
            self.index -= 1;
        }
    }

    /// Create a syntax error at the current position.
    fn syntax_error(&self, expected: &str, found: &str) -> ShorthandError {
        ShorthandError::Syntax {
            position: self.index,
            expected: expected.to_string(),
            found: found.to_string(),
        }
    }
}

impl Default for ShorthandParser {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for ShorthandParser {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ShorthandParser")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn parse(input: &str) -> Value {
        ShorthandParser::new().parse(input).unwrap()
    }

    #[test]
    fn test_should_parse_simple_key_value() {
        assert_eq!(parse("Name=test"), json!({"Name": "test"}));
    }

    #[test]
    fn test_should_parse_multiple_key_values() {
        assert_eq!(
            parse("Name=test,Region=us-east-1"),
            json!({"Name": "test", "Region": "us-east-1"})
        );
    }

    #[test]
    fn test_should_parse_empty_value() {
        assert_eq!(parse("Name="), json!({"Name": ""}));
    }

    #[test]
    fn test_should_parse_csv_list() {
        assert_eq!(parse("Values=a,b,c"), json!({"Values": ["a", "b", "c"]}));
    }

    #[test]
    fn test_should_parse_explicit_list() {
        assert_eq!(
            parse("Tags=[one,two,three]"),
            json!({"Tags": ["one", "two", "three"]})
        );
    }

    #[test]
    fn test_should_parse_hash_literal() {
        assert_eq!(
            parse("Tag={Key=Name,Value=MyServer}"),
            json!({"Tag": {"Key": "Name", "Value": "MyServer"}})
        );
    }

    #[test]
    fn test_should_parse_nested_structures() {
        let result = parse("Filters=[{Name=state,Values=[running,stopped]}]");
        let expected = json!({
            "Filters": [
                {"Name": "state", "Values": ["running", "stopped"]}
            ]
        });
        assert_eq!(result, expected);
    }

    #[test]
    fn test_should_parse_single_quoted_value() {
        assert_eq!(parse("Name='hello world'"), json!({"Name": "hello world"}));
    }

    #[test]
    fn test_should_parse_double_quoted_value() {
        assert_eq!(
            parse("Name=\"hello world\""),
            json!({"Name": "hello world"})
        );
    }

    #[test]
    fn test_should_handle_escaped_comma() {
        assert_eq!(parse("Value=a\\,b"), json!({"Value": "a,b"}));
    }

    #[test]
    fn test_should_parse_mixed_key_values_and_list() {
        // foo=a,b,bar=c should parse as foo=["a", "b"] and bar="c"
        // This tests the backtracking behavior.
        let result = parse("foo=a,b,bar=c");
        assert_eq!(result, json!({"foo": ["a", "b"], "bar": "c"}));
    }

    #[test]
    fn test_should_reject_duplicate_keys() {
        let result = ShorthandParser::new().parse("Name=a,Name=b");
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            ShorthandError::DuplicateKey { .. }
        ));
    }

    #[test]
    fn test_should_parse_escaped_quotes_in_single_quoted() {
        assert_eq!(parse("Name='it\\'s'"), json!({"Name": "it's"}));
    }

    #[test]
    fn test_should_parse_escaped_quotes_in_double_quoted() {
        assert_eq!(
            parse("Name=\"say \\\"hi\\\"\""),
            json!({"Name": "say \"hi\""})
        );
    }

    #[test]
    fn test_should_parse_complex_filters() {
        let input = "Name=instance-state-name,Values=running";
        let result = parse(input);
        assert_eq!(
            result,
            json!({"Name": "instance-state-name", "Values": "running"})
        );
    }

    #[test]
    fn test_should_parse_empty_list() {
        assert_eq!(parse("Items=[]"), json!({"Items": []}));
    }

    #[test]
    fn test_should_parse_empty_hash() {
        assert_eq!(parse("Tag={}"), json!({"Tag": {}}));
    }

    #[test]
    fn test_should_display_syntax_error() {
        let err = ShorthandError::Syntax {
            position: 5,
            expected: "=".to_string(),
            found: ",".to_string(),
        };
        assert!(err.to_string().contains("position 5"));
        assert!(err.to_string().contains("expected '='"));
    }

    #[test]
    fn test_should_display_duplicate_key_error() {
        let err = ShorthandError::DuplicateKey {
            key: "Name".to_string(),
            position: 10,
        };
        assert!(err.to_string().contains("duplicate key 'Name'"));
    }
}
