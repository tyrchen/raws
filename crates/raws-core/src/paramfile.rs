//! Parameter file URI resolution (`file://` and `fileb://` protocols).
//!
//! The AWS CLI allows parameter values to be loaded from local files using
//! `file://` (text mode) and `fileb://` (binary mode) URI prefixes. This
//! module provides the equivalent functionality for raws.
//!
//! # Examples
//!
//! ```ignore
//! // Read a text file
//! let content = resolve_param_value("file://./config.json")?;
//!
//! // Read a binary file
//! let bytes = resolve_param_value("fileb://./image.png")?;
//!
//! // Inline value passes through unchanged
//! let inline = resolve_param_value("{\"key\": \"value\"}")?;
//! ```

use std::path::PathBuf;

use anyhow::{Context, Result};

/// Resolve a parameter value that may be a `file://` or `fileb://` URI.
///
/// If the value starts with `file://`, the file is read as UTF-8 text.
/// If the value starts with `fileb://`, the file is read as raw bytes.
/// Otherwise, the value is returned as-is as bytes.
///
/// Environment variables (`$VAR` and `${VAR}`) and `~` in file paths
/// are expanded, matching awscli behavior.
///
/// # Errors
///
/// Returns an error if the file cannot be read or the path is invalid.
pub fn resolve_param_value(input: &str) -> Result<Vec<u8>> {
    if let Some(path_str) = input.strip_prefix("file://") {
        let path = expand_path(path_str);
        let content = std::fs::read_to_string(&path)
            .with_context(|| format!("unable to load paramfile {input}"))?;
        Ok(content.into_bytes())
    } else if let Some(path_str) = input.strip_prefix("fileb://") {
        let path = expand_path(path_str);
        std::fs::read(&path).with_context(|| format!("unable to load paramfile {input}"))
    } else {
        Ok(input.as_bytes().to_vec())
    }
}

/// Check whether a string value has a `file://` or `fileb://` prefix.
pub fn is_param_file_uri(value: &str) -> bool {
    value.starts_with("file://") || value.starts_with("fileb://")
}

/// Expand `~` and environment variables in a file path.
///
/// Supports:
/// - `~` at the start of the path (replaced with the user's home directory)
/// - `$VAR` and `${VAR}` environment variable expansion
fn expand_path(path_str: &str) -> PathBuf {
    let expanded = expand_env_vars(path_str);
    let expanded = expand_tilde(&expanded);
    PathBuf::from(expanded)
}

/// Expand `~` to the user's home directory.
fn expand_tilde(path: &str) -> String {
    if let Some(rest) = path.strip_prefix('~')
        && (rest.is_empty() || rest.starts_with('/'))
        && let Some(home) = dirs::home_dir()
    {
        return format!("{}{rest}", home.display());
    }
    path.to_string()
}

/// Expand environment variables in a string (`$VAR` and `${VAR}` forms).
fn expand_env_vars(input: &str) -> String {
    let mut result = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        if ch == '$' {
            if chars.peek() == Some(&'{') {
                chars.next(); // consume '{'
                let var_name: String = chars.by_ref().take_while(|&c| c != '}').collect();
                if let Ok(val) = std::env::var(&var_name) {
                    result.push_str(&val);
                } else {
                    // Keep the original if var not found
                    result.push('$');
                    result.push('{');
                    result.push_str(&var_name);
                    result.push('}');
                }
            } else {
                // Collect var name chars using peek to avoid consuming the
                // delimiter character after the variable name.
                let mut var_name = String::new();
                while let Some(&c) = chars.peek() {
                    if c.is_ascii_alphanumeric() || c == '_' {
                        var_name.push(c);
                        chars.next();
                    } else {
                        break;
                    }
                }
                if var_name.is_empty() {
                    result.push('$');
                } else if let Ok(val) = std::env::var(&var_name) {
                    result.push_str(&val);
                } else {
                    result.push('$');
                    result.push_str(&var_name);
                }
            }
        } else {
            result.push(ch);
        }
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_should_resolve_inline_value() {
        let result = resolve_param_value(r#"{"key": "value"}"#).unwrap();
        assert_eq!(result, br#"{"key": "value"}"#);
    }

    #[test]
    fn test_should_resolve_file_uri() {
        let dir = tempfile::tempdir().unwrap();
        let file_path = dir.path().join("test.json");
        std::fs::write(&file_path, r#"{"test": true}"#).unwrap();

        let input = format!("file://{}", file_path.display());
        let result = resolve_param_value(&input).unwrap();
        assert_eq!(result, br#"{"test": true}"#);
    }

    #[test]
    fn test_should_resolve_fileb_uri() {
        let dir = tempfile::tempdir().unwrap();
        let file_path = dir.path().join("binary.dat");
        let binary_data = vec![0x00, 0x01, 0x02, 0xFF];
        std::fs::write(&file_path, &binary_data).unwrap();

        let input = format!("fileb://{}", file_path.display());
        let result = resolve_param_value(&input).unwrap();
        assert_eq!(result, binary_data);
    }

    #[test]
    fn test_should_return_error_for_missing_file() {
        let result = resolve_param_value("file:///nonexistent/path/test.json");
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(err.contains("unable to load paramfile"));
    }

    #[test]
    fn test_should_return_error_for_missing_fileb() {
        let result = resolve_param_value("fileb:///nonexistent/path/data.bin");
        assert!(result.is_err());
    }

    #[test]
    fn test_should_handle_empty_inline_value() {
        let result = resolve_param_value("").unwrap();
        assert!(result.is_empty());
    }

    #[test]
    fn test_should_detect_file_uri() {
        assert!(is_param_file_uri("file://test.json"));
        assert!(is_param_file_uri("fileb://data.bin"));
        assert!(!is_param_file_uri("inline-value"));
        assert!(!is_param_file_uri("https://example.com"));
    }

    #[test]
    fn test_should_expand_tilde_to_home() {
        let expanded = expand_tilde("~/Documents/file.json");
        assert!(!expanded.starts_with('~'));
        assert!(expanded.ends_with("/Documents/file.json"));
    }

    #[test]
    fn test_should_not_expand_tilde_in_middle() {
        let input = "/path/to/~file";
        assert_eq!(expand_tilde(input), input);
    }

    #[test]
    fn test_should_expand_env_var_braced() {
        // SAFETY: test-only, single-threaded access to env var with unique name
        unsafe { std::env::set_var("RAWS_TEST_VAR_BRACED", "/tmp/testdir") };
        let result = expand_env_vars("${RAWS_TEST_VAR_BRACED}/file.json");
        assert_eq!(result, "/tmp/testdir/file.json");
        unsafe { std::env::remove_var("RAWS_TEST_VAR_BRACED") };
    }

    #[test]
    fn test_should_expand_env_var_unbraced() {
        // SAFETY: test-only, single-threaded access to env var with unique name
        unsafe { std::env::set_var("RAWS_TEST_VAR_UNBRACED", "/tmp/other") };
        let result = expand_env_vars("$RAWS_TEST_VAR_UNBRACED/file.json");
        assert_eq!(result, "/tmp/other/file.json");
        unsafe { std::env::remove_var("RAWS_TEST_VAR_UNBRACED") };
    }

    #[test]
    fn test_should_preserve_unknown_env_var() {
        let result = expand_env_vars("${RAWS_NONEXISTENT_VAR_XYZ}/file.json");
        assert_eq!(result, "${RAWS_NONEXISTENT_VAR_XYZ}/file.json");
    }

    #[test]
    fn test_should_handle_dollar_at_end() {
        let result = expand_env_vars("test$");
        assert_eq!(result, "test$");
    }

    #[test]
    fn test_should_resolve_file_with_tilde() {
        // Test the full expand_path integration
        let path = expand_path("~/test.json");
        assert!(!path.starts_with("~"));
    }

    #[test]
    fn test_should_resolve_file_with_nested_dir() {
        let dir = tempfile::tempdir().unwrap();
        let subdir = dir.path().join("nested").join("deep");
        std::fs::create_dir_all(&subdir).unwrap();
        let file_path = subdir.join("config.json");
        std::fs::write(&file_path, r#"{"region": "us-west-2"}"#).unwrap();

        let input = format!("file://{}", file_path.display());
        let result = resolve_param_value(&input).unwrap();
        assert_eq!(result, br#"{"region": "us-west-2"}"#);
    }

    #[test]
    fn test_should_handle_file_with_utf8_content() {
        let dir = tempfile::tempdir().unwrap();
        let file_path = dir.path().join("unicode.txt");
        std::fs::write(&file_path, "hello \u{2713} world").unwrap();

        let input = format!("file://{}", file_path.display());
        let result = resolve_param_value(&input).unwrap();
        assert_eq!(String::from_utf8(result).unwrap(), "hello \u{2713} world");
    }

    #[test]
    fn test_should_handle_fileb_with_binary_content() {
        let dir = tempfile::tempdir().unwrap();
        let file_path = dir.path().join("binary.dat");
        let data = vec![0x00, 0x01, 0x02, 0xFE, 0xFF];
        std::fs::write(&file_path, &data).unwrap();

        let input = format!("fileb://{}", file_path.display());
        let result = resolve_param_value(&input).unwrap();
        assert_eq!(result, data);
    }

    #[test]
    fn test_should_passthrough_inline_json() {
        let input = r#"{"Key": "Value", "Count": 42}"#;
        let result = resolve_param_value(input).unwrap();
        assert_eq!(result, input.as_bytes());
    }

    #[test]
    fn test_should_passthrough_inline_shorthand() {
        let input = "Key=Value,Other=test";
        let result = resolve_param_value(input).unwrap();
        assert_eq!(result, input.as_bytes());
    }

    #[test]
    fn test_should_detect_all_uri_types() {
        assert!(is_param_file_uri("file://path/to/file"));
        assert!(is_param_file_uri("fileb://path/to/binary"));
        assert!(!is_param_file_uri("https://example.com"));
        assert!(!is_param_file_uri("s3://bucket/key"));
        assert!(!is_param_file_uri("Key=Value"));
        assert!(!is_param_file_uri(""));
    }

    // ========================================================================
    // Additional edge cases for awscli parity
    // ========================================================================

    #[test]
    fn test_should_expand_tilde_only() {
        // Just "~" should expand to home directory
        let expanded = expand_tilde("~");
        assert!(!expanded.starts_with('~'));
        assert!(!expanded.is_empty());
    }

    #[test]
    fn test_should_not_expand_tilde_with_username() {
        // ~otheruser should not be expanded (we only expand ~/...)
        let input = "~otheruser/file.txt";
        let expanded = expand_tilde(input);
        assert_eq!(expanded, input);
    }

    #[test]
    fn test_should_expand_multiple_env_vars() {
        // SAFETY: test-only, single-threaded access to env vars with unique names
        unsafe { std::env::set_var("RAWS_TEST_DIR_A", "/home") };
        unsafe { std::env::set_var("RAWS_TEST_DIR_B", "user") };
        let result = expand_env_vars("$RAWS_TEST_DIR_A/$RAWS_TEST_DIR_B/file.json");
        assert_eq!(result, "/home/user/file.json");
        unsafe { std::env::remove_var("RAWS_TEST_DIR_A") };
        unsafe { std::env::remove_var("RAWS_TEST_DIR_B") };
    }

    #[test]
    fn test_should_handle_dollar_followed_by_special_char() {
        // $ followed by a non-alphanumeric, non-brace char should preserve $
        let result = expand_env_vars("price is $/each");
        assert_eq!(result, "price is $/each");
    }

    #[test]
    fn test_should_handle_consecutive_dollars() {
        let result = expand_env_vars("$$");
        assert_eq!(result, "$$");
    }

    #[test]
    fn test_should_preserve_unset_unbraced_env_var() {
        let result = expand_env_vars("$RAWS_DEFINITELY_NOT_SET_XYZ123/file");
        assert_eq!(result, "$RAWS_DEFINITELY_NOT_SET_XYZ123/file");
    }

    #[test]
    fn test_should_expand_env_var_at_end_of_string() {
        // SAFETY: test-only, single-threaded access
        unsafe { std::env::set_var("RAWS_TEST_SUFFIX", "end") };
        let result = expand_env_vars("start/$RAWS_TEST_SUFFIX");
        assert_eq!(result, "start/end");
        unsafe { std::env::remove_var("RAWS_TEST_SUFFIX") };
    }

    #[test]
    fn test_should_expand_braced_env_var_with_underscores() {
        // SAFETY: test-only
        unsafe { std::env::set_var("RAWS_TEST_UNDER_SCORE", "works") };
        let result = expand_env_vars("${RAWS_TEST_UNDER_SCORE}");
        assert_eq!(result, "works");
        unsafe { std::env::remove_var("RAWS_TEST_UNDER_SCORE") };
    }

    #[test]
    fn test_should_resolve_file_with_spaces_in_name() {
        let dir = tempfile::tempdir().unwrap();
        let file_path = dir.path().join("my file.json");
        std::fs::write(&file_path, "content with spaces").unwrap();

        let input = format!("file://{}", file_path.display());
        let result = resolve_param_value(&input).unwrap();
        assert_eq!(result, b"content with spaces");
    }

    #[test]
    fn test_should_resolve_file_with_empty_content() {
        let dir = tempfile::tempdir().unwrap();
        let file_path = dir.path().join("empty.json");
        std::fs::write(&file_path, "").unwrap();

        let input = format!("file://{}", file_path.display());
        let result = resolve_param_value(&input).unwrap();
        assert!(result.is_empty());
    }

    #[test]
    fn test_should_resolve_fileb_with_empty_content() {
        let dir = tempfile::tempdir().unwrap();
        let file_path = dir.path().join("empty.bin");
        std::fs::write(&file_path, b"").unwrap();

        let input = format!("fileb://{}", file_path.display());
        let result = resolve_param_value(&input).unwrap();
        assert!(result.is_empty());
    }

    #[test]
    fn test_should_passthrough_value_starting_with_file_but_not_protocol() {
        // "filename.txt" should not be treated as file:// URI
        let result = resolve_param_value("filename.txt").unwrap();
        assert_eq!(result, b"filename.txt");
    }

    #[test]
    fn test_should_not_detect_partial_file_prefix() {
        // "file:" without "//" should not be detected as file URI
        assert!(!is_param_file_uri("file:path"));
        assert!(!is_param_file_uri("fileb:path"));
    }
}
