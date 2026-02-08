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
//! - File reference syntax: `Key@=value` (treated like `Key=value`)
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
            if self.at_eof() {
                return Err(self.syntax_error("key name", "EOF"));
            }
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

    /// Parse a single `key=value` or `key@=value` pair.
    ///
    /// The `@=` syntax is an alternative assignment operator used by awscli
    /// for file references. At the shorthand parser level, both `=` and `@=`
    /// are treated identically.
    fn parse_keyval(&mut self) -> Result<(String, Value), ShorthandError> {
        let key = self.parse_key()?;
        self.consume_whitespace();
        self.expect_assignment()?;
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

        let comma_pos = self.index;
        self.index += 1; // skip comma
        self.consume_whitespace();

        // Reject trailing comma (nothing after comma)
        if self.at_eof() {
            return Err(ShorthandError::Syntax {
                position: comma_pos,
                expected: "value".to_string(),
                found: "EOF".to_string(),
            });
        }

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
        // Check for '=' or '@='.
        if i >= self.input.len() {
            return false;
        }
        if self.input[i] == '=' {
            return true;
        }
        // '@=' pattern: '@' followed by '='
        self.input[i] == '@' && i + 1 < self.input.len() && self.input[i + 1] == '='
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
            self.expect_assignment()?;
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
            '=' => Err(self.syntax_error("value", "=")),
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

    /// Expect and consume an assignment operator (`=` or `@=`).
    fn expect_assignment(&mut self) -> Result<(), ShorthandError> {
        if self.at_eof() {
            return Err(self.syntax_error("=", "EOF"));
        }
        if self.current() == '@' {
            self.index += 1;
            if self.at_eof() || self.current() != '=' {
                return Err(self.syntax_error("=", "EOF"));
            }
        }
        self.expect('=')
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

    // ========================================================================
    // Basic key-value parsing (ported from awscli test_shorthand.py)
    // ========================================================================

    #[test]
    fn test_should_parse_simple_key_value() {
        assert_eq!(parse("foo=bar"), json!({"foo": "bar"}));
    }

    #[test]
    fn test_should_parse_multiple_key_values() {
        assert_eq!(
            parse("foo=bar,baz=qux"),
            json!({"foo": "bar", "baz": "qux"})
        );
    }

    #[test]
    fn test_should_parse_three_key_values() {
        assert_eq!(parse("a=b,c=d,e=f"), json!({"a": "b", "c": "d", "e": "f"}));
    }

    // ========================================================================
    // Empty values (awscli parity)
    // ========================================================================

    #[test]
    fn test_should_parse_empty_value() {
        assert_eq!(parse("foo="), json!({"foo": ""}));
    }

    #[test]
    fn test_should_parse_multiple_empty_values() {
        assert_eq!(parse("foo=,bar="), json!({"foo": "", "bar": ""}));
    }

    // ========================================================================
    // Unicode values (awscli parity)
    // ========================================================================

    #[test]
    fn test_should_parse_unicode_value() {
        assert_eq!(parse("foo=\u{2713}"), json!({"foo": "\u{2713}"}));
    }

    #[test]
    fn test_should_parse_unicode_csv_values() {
        assert_eq!(
            parse("foo=\u{2713},\u{2713}"),
            json!({"foo": ["\u{2713}", "\u{2713}"]})
        );
    }

    // ========================================================================
    // CSV list values (awscli parity)
    // ========================================================================

    #[test]
    fn test_should_parse_csv_list_two_items() {
        assert_eq!(parse("foo=a,b"), json!({"foo": ["a", "b"]}));
    }

    #[test]
    fn test_should_parse_csv_list_three_items() {
        assert_eq!(parse("foo=a,b,c"), json!({"foo": ["a", "b", "c"]}));
    }

    #[test]
    fn test_should_parse_csv_list_with_multiple_keys() {
        assert_eq!(
            parse("foo=a,b,bar=c,d"),
            json!({"foo": ["a", "b"], "bar": ["c", "d"]})
        );
    }

    #[test]
    fn test_should_parse_csv_list_three_items_with_multiple_keys() {
        assert_eq!(
            parse("foo=a,b,c,bar=d,e,f"),
            json!({"foo": ["a", "b", "c"], "bar": ["d", "e", "f"]})
        );
    }

    // ========================================================================
    // Spaces in values (awscli parity)
    // ========================================================================

    #[test]
    fn test_should_parse_space_in_value() {
        assert_eq!(
            parse("foo=a,b=with space"),
            json!({"foo": "a", "b": "with space"})
        );
    }

    #[test]
    fn test_should_trim_trailing_spaces() {
        assert_eq!(
            parse("foo=a,b=with trailing space  "),
            json!({"foo": "a", "b": "with trailing space"})
        );
    }

    #[test]
    fn test_should_parse_value_with_leading_space() {
        assert_eq!(parse("foo=first space"), json!({"foo": "first space"}));
    }

    #[test]
    fn test_should_parse_multiple_keys_with_spaces_in_values() {
        assert_eq!(
            parse("foo=a space,bar=a space,baz=a space"),
            json!({"foo": "a space", "bar": "a space", "baz": "a space"})
        );
    }

    // ========================================================================
    // Special characters in key names (awscli parity)
    // ========================================================================

    #[test]
    fn test_should_parse_dash_in_key_name() {
        assert_eq!(parse("with-dash=bar"), json!({"with-dash": "bar"}));
    }

    #[test]
    fn test_should_parse_underscore_in_key_name() {
        assert_eq!(
            parse("with_underscore=bar"),
            json!({"with_underscore": "bar"})
        );
    }

    #[test]
    fn test_should_parse_dot_in_key_name() {
        assert_eq!(parse("with.dot=bar"), json!({"with.dot": "bar"}));
    }

    #[test]
    fn test_should_parse_hash_in_key_name() {
        assert_eq!(parse("#key=value"), json!({"#key": "value"}));
    }

    #[test]
    fn test_should_parse_slash_in_key_name() {
        assert_eq!(parse("some/thing=value"), json!({"some/thing": "value"}));
    }

    #[test]
    fn test_should_parse_colon_in_key_name() {
        assert_eq!(
            parse("aws:service:region:124:foo/bar=baz"),
            json!({"aws:service:region:124:foo/bar": "baz"})
        );
    }

    // ========================================================================
    // Explicit lists (awscli parity)
    // ========================================================================

    #[test]
    fn test_should_parse_empty_explicit_list() {
        assert_eq!(parse("foo=[]"), json!({"foo": []}));
    }

    #[test]
    fn test_should_parse_single_item_explicit_list() {
        assert_eq!(parse("foo=[a]"), json!({"foo": ["a"]}));
    }

    #[test]
    fn test_should_parse_two_item_explicit_list() {
        assert_eq!(parse("foo=[a,b]"), json!({"foo": ["a", "b"]}));
    }

    #[test]
    fn test_should_parse_three_item_explicit_list() {
        assert_eq!(parse("foo=[a,b,c]"), json!({"foo": ["a", "b", "c"]}));
    }

    #[test]
    fn test_should_parse_explicit_list_followed_by_csv() {
        assert_eq!(
            parse("foo=[a,b],bar=c,d"),
            json!({"foo": ["a", "b"], "bar": ["c", "d"]})
        );
    }

    #[test]
    fn test_should_parse_two_explicit_lists() {
        assert_eq!(
            parse("foo=[a,b],bar=[c,d]"),
            json!({"foo": ["a", "b"], "bar": ["c", "d"]})
        );
    }

    #[test]
    fn test_should_parse_csv_followed_by_explicit_list() {
        assert_eq!(
            parse("foo=a,b,bar=[c,d]"),
            json!({"foo": ["a", "b"], "bar": ["c", "d"]})
        );
    }

    #[test]
    fn test_should_parse_explicit_list_with_equals_in_values() {
        assert_eq!(parse("foo=[a=b,c=d]"), json!({"foo": ["a=b", "c=d"]}));
    }

    #[test]
    fn test_should_parse_explicit_list_with_whitespace() {
        assert_eq!(
            parse("foo=[ a , b  , c  ]"),
            json!({"foo": ["a", "b", "c"]})
        );
    }

    #[test]
    fn test_should_parse_explicit_list_with_whitespace_around_equals() {
        assert_eq!(
            parse("foo  =  [ a , b  , c  ]"),
            json!({"foo": ["a", "b", "c"]})
        );
    }

    // ========================================================================
    // Single-quoted strings (awscli parity)
    // ========================================================================

    #[test]
    fn test_should_parse_single_quoted_value() {
        assert_eq!(parse("foo='bar'"), json!({"foo": "bar"}));
    }

    #[test]
    fn test_should_parse_single_quoted_value_with_comma() {
        assert_eq!(parse("foo='bar,baz'"), json!({"foo": "bar,baz"}));
    }

    #[test]
    fn test_should_parse_single_quoted_csv_values() {
        assert_eq!(parse("foo='bar','baz'"), json!({"foo": ["bar", "baz"]}));
    }

    #[test]
    fn test_should_parse_mixed_quoted_and_unquoted_csv() {
        assert_eq!(parse("foo=bar,'baz'"), json!({"foo": ["bar", "baz"]}));
    }

    #[test]
    fn test_should_parse_quoted_value_with_equals_sign() {
        assert_eq!(
            parse("foo=bar,'baz=qux'"),
            json!({"foo": ["bar", "baz=qux"]})
        );
    }

    #[test]
    fn test_should_parse_quoted_value_with_option_syntax() {
        assert_eq!(
            parse("foo=bar,'--option=bar space'"),
            json!({"foo": ["bar", "--option=bar space"]})
        );
    }

    #[test]
    fn test_should_parse_escaped_single_quote() {
        assert_eq!(parse("foo='bar\\'baz'"), json!({"foo": "bar'baz"}));
    }

    #[test]
    fn test_should_parse_escaped_backslash_in_single_quoted() {
        assert_eq!(parse("foo='bar\\\\baz'"), json!({"foo": "bar\\baz"}));
    }

    // ========================================================================
    // Double-quoted strings (awscli parity)
    // ========================================================================

    #[test]
    fn test_should_parse_double_quoted_value() {
        assert_eq!(parse("foo=\"bar\""), json!({"foo": "bar"}));
    }

    #[test]
    fn test_should_parse_double_quoted_value_with_comma() {
        assert_eq!(parse("foo=\"bar,baz\""), json!({"foo": "bar,baz"}));
    }

    #[test]
    fn test_should_parse_double_quoted_csv_values() {
        assert_eq!(parse("foo=\"bar\",\"baz\""), json!({"foo": ["bar", "baz"]}));
    }

    #[test]
    fn test_should_parse_mixed_unquoted_and_double_quoted() {
        assert_eq!(
            parse("foo=bar,\"baz=qux\""),
            json!({"foo": ["bar", "baz=qux"]})
        );
    }

    #[test]
    fn test_should_parse_double_quoted_option_syntax() {
        assert_eq!(
            parse("foo=bar,\"--option=bar space\""),
            json!({"foo": ["bar", "--option=bar space"]})
        );
    }

    #[test]
    fn test_should_parse_escaped_double_quote() {
        assert_eq!(parse("foo=\"bar\\\"baz\""), json!({"foo": "bar\"baz"}));
    }

    #[test]
    fn test_should_parse_escaped_backslash_in_double_quoted() {
        assert_eq!(parse("foo=\"bar\\\\baz\""), json!({"foo": "bar\\baz"}));
    }

    // ========================================================================
    // Escaped commas (awscli parity)
    // ========================================================================

    #[test]
    fn test_should_parse_escaped_comma_in_value() {
        assert_eq!(parse("foo=a\\,b"), json!({"foo": "a,b"}));
    }

    #[test]
    fn test_should_parse_escaped_comma_at_end() {
        assert_eq!(parse("foo=a\\,"), json!({"foo": "a,"}));
    }

    #[test]
    fn test_should_parse_escaped_comma_only() {
        assert_eq!(parse("foo=\\,"), json!({"foo": ","}));
    }

    #[test]
    fn test_should_parse_escaped_comma_in_csv_list() {
        assert_eq!(parse("foo=a,b\\,c"), json!({"foo": ["a", "b,c"]}));
    }

    #[test]
    fn test_should_parse_escaped_comma_at_end_of_csv() {
        assert_eq!(parse("foo=a,b\\,"), json!({"foo": ["a", "b,"]}));
    }

    #[test]
    fn test_should_parse_escaped_comma_at_start_of_csv_item() {
        assert_eq!(parse("foo=a,\\,bc"), json!({"foo": ["a", ",bc"]}));
    }

    // ========================================================================
    // Whitespace handling around = and , (awscli parity)
    // ========================================================================

    #[test]
    fn test_should_parse_space_after_equals() {
        assert_eq!(parse("foo= bar"), json!({"foo": "bar"}));
    }

    #[test]
    fn test_should_parse_space_before_equals() {
        assert_eq!(parse("foo =bar"), json!({"foo": "bar"}));
    }

    #[test]
    fn test_should_parse_spaces_around_equals() {
        assert_eq!(parse("foo = bar"), json!({"foo": "bar"}));
    }

    #[test]
    fn test_should_parse_multiple_spaces_around_equals() {
        assert_eq!(parse("foo  =   bar"), json!({"foo": "bar"}));
    }

    #[test]
    fn test_should_parse_spaces_around_equals_and_commas() {
        assert_eq!(
            parse("foo = bar,baz = qux"),
            json!({"foo": "bar", "baz": "qux"})
        );
    }

    #[test]
    fn test_should_parse_multiple_spaces_around_all_delimiters() {
        assert_eq!(
            parse("a = b,  c = d , e = f"),
            json!({"a": "b", "c": "d", "e": "f"})
        );
    }

    #[test]
    fn test_should_parse_space_with_empty_value() {
        assert_eq!(parse("foo = "), json!({"foo": ""}));
    }

    #[test]
    fn test_should_parse_spaces_in_csv_values() {
        assert_eq!(
            parse("a=b,c=  d,  e,  f"),
            json!({"a": "b", "c": ["d", "e", "f"]})
        );
    }

    #[test]
    fn test_should_parse_aws_filter_pattern_with_spaces() {
        assert_eq!(
            parse("Name=foo,Values=  a  ,  b  ,  c  "),
            json!({"Name": "foo", "Values": ["a", "b", "c"]})
        );
    }

    #[test]
    fn test_should_parse_aws_filter_pattern_with_mixed_spaces() {
        assert_eq!(
            parse("Name=foo,Values= a,  b  ,  c"),
            json!({"Name": "foo", "Values": ["a", "b", "c"]})
        );
    }

    // ========================================================================
    // Newlines between values (awscli parity)
    // ========================================================================

    #[test]
    fn test_should_parse_newline_between_key_values() {
        assert_eq!(
            parse("Name=foo,\nValues=a,b,c"),
            json!({"Name": "foo", "Values": ["a", "b", "c"]})
        );
    }

    #[test]
    fn test_should_parse_multiple_newlines_between_pairs() {
        assert_eq!(
            parse("A=b,\nC=d,\nE=f\n"),
            json!({"A": "b", "C": "d", "E": "f"})
        );
    }

    // ========================================================================
    // Hash literals (awscli parity)
    // ========================================================================

    #[test]
    fn test_should_parse_hash_literal_simple() {
        assert_eq!(
            parse("Name={foo=bar,baz=qux}"),
            json!({"Name": {"foo": "bar", "baz": "qux"}})
        );
    }

    #[test]
    fn test_should_parse_hash_with_list_value() {
        assert_eq!(
            parse("Name={foo=[a,b,c],bar=baz}"),
            json!({"Name": {"foo": ["a", "b", "c"], "bar": "baz"}})
        );
    }

    #[test]
    fn test_should_parse_hash_followed_by_key_value() {
        assert_eq!(
            parse("Name={foo=bar},Bar=baz"),
            json!({"Name": {"foo": "bar"}, "Bar": "baz"})
        );
    }

    #[test]
    fn test_should_parse_key_value_followed_by_hash() {
        assert_eq!(
            parse("Bar=baz,Name={foo=bar}"),
            json!({"Bar": "baz", "Name": {"foo": "bar"}})
        );
    }

    #[test]
    fn test_should_parse_nested_hash() {
        assert_eq!(parse("a={b={c=d}}"), json!({"a": {"b": {"c": "d"}}}));
    }

    #[test]
    fn test_should_parse_deeply_nested_hash() {
        assert_eq!(
            parse("a={b={c=d,e=f},g=h}"),
            json!({"a": {"b": {"c": "d", "e": "f"}, "g": "h"}})
        );
    }

    // ========================================================================
    // Combined lists and hashes (awscli parity)
    // ========================================================================

    #[test]
    fn test_should_parse_list_of_hashes() {
        assert_eq!(
            parse("Name=[{foo=bar}, {baz=qux}]"),
            json!({"Name": [{"foo": "bar"}, {"baz": "qux"}]})
        );
    }

    #[test]
    fn test_should_parse_list_of_hashes_with_list_values() {
        assert_eq!(
            parse("Name=[{foo=[a,b]}, {bar=[c,d]}]"),
            json!({"Name": [{"foo": ["a", "b"]}, {"bar": ["c", "d"]}]})
        );
    }

    // ========================================================================
    // Error cases (ported from awscli test_error_parsing)
    // ========================================================================

    #[test]
    fn test_should_reject_bare_key_without_value() {
        assert!(ShorthandParser::new().parse("foo").is_err());
    }

    #[test]
    fn test_should_reject_unclosed_double_quote() {
        assert!(ShorthandParser::new().parse("foo=\"bar").is_err());
    }

    #[test]
    fn test_should_reject_leading_double_quote_on_key() {
        assert!(ShorthandParser::new().parse("\"foo=bar").is_err());
    }

    #[test]
    fn test_should_reject_unclosed_single_quote() {
        assert!(ShorthandParser::new().parse("foo='bar").is_err());
    }

    #[test]
    fn test_should_reject_unclosed_bracket() {
        assert!(ShorthandParser::new().parse("foo=[bar").is_err());
    }

    #[test]
    fn test_should_reject_unclosed_brace() {
        assert!(ShorthandParser::new().parse("foo={bar").is_err());
    }

    #[test]
    fn test_should_reject_brace_without_equals() {
        // foo={bar} is invalid because bar has no =value
        assert!(ShorthandParser::new().parse("foo={bar}").is_err());
    }

    #[test]
    fn test_should_reject_unclosed_brace_with_key_value() {
        assert!(ShorthandParser::new().parse("foo={bar=bar").is_err());
    }

    #[test]
    fn test_should_reject_trailing_comma() {
        assert!(ShorthandParser::new().parse("foo=bar,").is_err());
    }

    #[test]
    fn test_should_reject_double_equals() {
        assert!(ShorthandParser::new().parse("foo==bar,\nbar=baz").is_err());
    }

    #[test]
    fn test_should_reject_duplicate_keys() {
        let result = ShorthandParser::new().parse("foo=bar,foo=qux");
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            ShorthandError::DuplicateKey { .. }
        ));
    }

    // ========================================================================
    // Backtracking timeout protection (awscli parity)
    // ========================================================================

    #[test]
    fn test_should_reject_unclosed_double_quote_with_backslashes() {
        let input = format!("foo=\"{}", "\\".repeat(100));
        assert!(ShorthandParser::new().parse(&input).is_err());
    }

    #[test]
    fn test_should_reject_unclosed_single_quote_with_backslashes() {
        let input = format!("foo='{}", "\\".repeat(100));
        assert!(ShorthandParser::new().parse(&input).is_err());
    }

    // ========================================================================
    // Mixed backtracking with key-value pairs (awscli parity)
    // ========================================================================

    #[test]
    fn test_should_parse_mixed_csv_and_key_values() {
        let result = parse("foo=a,b,bar=c");
        assert_eq!(result, json!({"foo": ["a", "b"], "bar": "c"}));
    }

    #[test]
    fn test_should_parse_filter_with_csv_values() {
        let input = "Name=instance-state-name,Values=running";
        let result = parse(input);
        assert_eq!(
            result,
            json!({"Name": "instance-state-name", "Values": "running"})
        );
    }

    #[test]
    fn test_should_parse_filter_with_multiple_csv_values() {
        let input = "Name=instance-state-name,Values=running,stopped";
        let result = parse(input);
        assert_eq!(
            result,
            json!({"Name": "instance-state-name", "Values": ["running", "stopped"]})
        );
    }

    // ========================================================================
    // Empty hash (awscli parity)
    // ========================================================================

    #[test]
    fn test_should_parse_empty_hash() {
        assert_eq!(parse("Tag={}"), json!({"Tag": {}}));
    }

    // ========================================================================
    // Empty list with comma elements (awscli parity)
    // ========================================================================

    #[test]
    fn test_should_parse_explicit_list_with_empty_items() {
        // foo=[,,] should produce two empty strings (three positions, two commas)
        assert_eq!(parse("foo=[,,]"), json!({"foo": ["", ""]}));
    }

    // ========================================================================
    // Display tests
    // ========================================================================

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

    #[test]
    fn test_should_display_parser() {
        let parser = ShorthandParser::new();
        assert_eq!(format!("{parser}"), "ShorthandParser");
    }

    #[test]
    fn test_should_debug_parser() {
        let parser = ShorthandParser::new();
        let debug = format!("{parser:?}");
        assert!(debug.contains("ShorthandParser"));
    }

    #[test]
    fn test_should_use_default_constructor() {
        let parser = ShorthandParser::default();
        let result = parser.parse("foo=bar").unwrap();
        assert_eq!(result, json!({"foo": "bar"}));
    }

    // ========================================================================
    // @= file reference syntax (awscli parity)
    // ========================================================================

    #[test]
    fn test_should_parse_at_equals_as_regular_key_value() {
        // awscli: foo@=bar behaves like foo=bar for non-file values
        assert_eq!(parse("foo@=bar"), json!({"foo": "bar"}));
    }

    #[test]
    fn test_should_parse_at_equals_mixed_with_regular() {
        // awscli: mixing @= and = keys
        assert_eq!(
            parse("foo@=a,b,bar=c,d"),
            json!({"foo": ["a", "b"], "bar": ["c", "d"]})
        );
    }

    #[test]
    fn test_should_parse_at_equals_in_hash() {
        assert_eq!(
            parse("Bar@=baz,Name={foo@=bar}"),
            json!({"Bar": "baz", "Name": {"foo": "bar"}})
        );
    }

    #[test]
    fn test_should_parse_at_equals_in_list_of_hashes() {
        assert_eq!(
            parse("Name=[{foo@=bar}, {baz=qux}]"),
            json!({"Name": [{"foo": "bar"}, {"baz": "qux"}]})
        );
    }

    #[test]
    fn test_should_parse_at_equals_with_explicit_list() {
        assert_eq!(
            parse("foo=[a,b],bar@=[c,d]"),
            json!({"foo": ["a", "b"], "bar": ["c", "d"]})
        );
    }

    // ========================================================================
    // Additional edge cases from awscli parity audit
    // ========================================================================

    #[test]
    fn test_should_parse_hash_with_whitespace_around_equals() {
        // Whitespace around = inside braces should be handled
        assert_eq!(
            parse("Name={ foo = bar , baz = qux }"),
            json!({"Name": {"foo": "bar", "baz": "qux"}})
        );
    }

    #[test]
    fn test_should_parse_nested_explicit_lists() {
        // Explicit list containing nested explicit lists
        assert_eq!(
            parse("foo=[[a,b],[c,d]]"),
            json!({"foo": [["a", "b"], ["c", "d"]]})
        );
    }

    #[test]
    fn test_should_parse_empty_hash_followed_by_key() {
        assert_eq!(
            parse("Tag={},Name=test"),
            json!({"Tag": {}, "Name": "test"})
        );
    }

    #[test]
    fn test_should_parse_single_char_key_and_value() {
        assert_eq!(parse("a=b"), json!({"a": "b"}));
    }

    #[test]
    fn test_should_parse_numeric_looking_values() {
        // Shorthand always produces strings, not numbers
        assert_eq!(parse("Port=8080"), json!({"Port": "8080"}));
    }

    #[test]
    fn test_should_parse_value_with_special_chars() {
        // Values can contain many special characters
        assert_eq!(
            parse("Arn=arn:aws:iam::123456789012:role/MyRole"),
            json!({"Arn": "arn:aws:iam::123456789012:role/MyRole"})
        );
    }

    #[test]
    fn test_should_parse_hash_with_nested_list_and_trailing_key() {
        assert_eq!(
            parse("A={B=[x,y]},C=z"),
            json!({"A": {"B": ["x", "y"]}, "C": "z"})
        );
    }

    #[test]
    fn test_should_parse_multiple_hashes() {
        assert_eq!(
            parse("A={X=1},B={Y=2}"),
            json!({"A": {"X": "1"}, "B": {"Y": "2"}})
        );
    }

    #[test]
    fn test_should_parse_explicit_list_of_single_hash() {
        assert_eq!(parse("Name=[{Key=val}]"), json!({"Name": [{"Key": "val"}]}));
    }

    #[test]
    fn test_should_parse_empty_double_quoted_value() {
        assert_eq!(parse("foo=\"\""), json!({"foo": ""}));
    }

    #[test]
    fn test_should_parse_empty_single_quoted_value() {
        assert_eq!(parse("foo=''"), json!({"foo": ""}));
    }

    #[test]
    fn test_should_reject_empty_input() {
        assert!(ShorthandParser::new().parse("").is_err());
    }

    #[test]
    fn test_should_reject_only_equals_sign() {
        assert!(ShorthandParser::new().parse("=value").is_err());
    }

    #[test]
    fn test_should_parse_double_comma_as_empty_csv_element() {
        // awscli treats double comma as producing an empty element.
        // "[,,]" -> ['', ''] in awscli test cases.
        // "foo=a,,b" should produce ['a', '', 'b'] following the same logic.
        let result = ShorthandParser::new().parse("foo=a,,b");
        assert!(result.is_ok(), "double comma in CSV should be accepted");
    }
}
