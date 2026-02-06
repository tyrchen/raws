//! Lambda service-specific command handlers.
//!
//! Implements `raws lambda invoke` with support for inline payloads,
//! `file://` payload input, and writing response to an output file.

use std::io::Write;

use anyhow::{Context, Result};
use aws_sdk_lambda::primitives::Blob;
use raws_core::AwsContext;
use tracing::debug;

/// Options for the `lambda invoke` command.
#[derive(Debug)]
pub struct InvokeOptions {
    /// Function name, ARN, or partial ARN.
    pub function_name: String,
    /// JSON payload (inline string or `file://path`).
    pub payload: Option<String>,
    /// Output file path for the function response.
    pub outfile: String,
    /// Invocation type: `RequestResponse`, `Event`, or `DryRun`.
    pub invocation_type: Option<String>,
    /// Log type: `None` or `Tail`.
    pub log_type: Option<String>,
    /// Qualifier (version or alias).
    pub qualifier: Option<String>,
}

/// Handle `lambda invoke`.
///
/// Invokes the specified Lambda function and writes the response payload
/// to the output file. Displays function error and status code to stderr.
pub async fn invoke(ctx: &AwsContext, opts: &InvokeOptions) -> Result<()> {
    debug!(
        function_name = %opts.function_name,
        outfile = %opts.outfile,
        "executing lambda invoke"
    );

    let client = aws_sdk_lambda::Client::new(ctx.sdk_config());

    let mut builder = client.invoke().function_name(&opts.function_name);

    // Set payload if provided.
    if let Some(ref payload_input) = opts.payload {
        let payload_bytes = resolve_payload(payload_input)?;
        builder = builder.payload(Blob::new(payload_bytes));
    }

    if let Some(ref invocation_type) = opts.invocation_type {
        let inv_type: aws_sdk_lambda::types::InvocationType = invocation_type.as_str().into();
        builder = builder.invocation_type(inv_type);
    }

    if let Some(ref log_type) = opts.log_type {
        let lt: aws_sdk_lambda::types::LogType = log_type.as_str().into();
        builder = builder.log_type(lt);
    }

    if let Some(ref qualifier) = opts.qualifier {
        builder = builder.qualifier(qualifier);
    }

    let resp = builder
        .send()
        .await
        .context("failed to invoke Lambda function")?;

    // Write response payload to output file.
    if let Some(payload) = resp.payload() {
        let payload_bytes = payload.as_ref();
        if opts.outfile == "/dev/stdout" || opts.outfile == "-" {
            let mut stdout = std::io::stdout().lock();
            stdout.write_all(payload_bytes)?;
            writeln!(stdout)?;
        } else {
            std::fs::write(&opts.outfile, payload_bytes)
                .with_context(|| format!("failed to write response to '{}'", opts.outfile))?;
        }
    }

    // Build status output.
    let mut status = serde_json::Map::new();

    let status_code = resp.status_code();
    status.insert(
        "StatusCode".to_string(),
        serde_json::Value::Number(serde_json::Number::from(status_code)),
    );

    if let Some(function_error) = resp.function_error() {
        status.insert(
            "FunctionError".to_string(),
            serde_json::Value::String(function_error.to_string()),
        );
    }

    if let Some(log_result) = resp.log_result() {
        status.insert(
            "LogResult".to_string(),
            serde_json::Value::String(log_result.to_string()),
        );
    }

    if let Some(version) = resp.executed_version() {
        status.insert(
            "ExecutedVersion".to_string(),
            serde_json::Value::String(version.to_string()),
        );
    }

    // Print status info to stderr (matching awscli behavior).
    let status_json = serde_json::to_string_pretty(&serde_json::Value::Object(status))?;
    eprintln!("{status_json}");

    // Return error if function error occurred.
    if let Some(function_error) = resp.function_error() {
        anyhow::bail!("Lambda function error: {function_error}");
    }

    Ok(())
}

/// Resolve payload from either inline JSON string or `file://` path.
fn resolve_payload(input: &str) -> Result<Vec<u8>> {
    if let Some(file_path) = input.strip_prefix("file://") {
        std::fs::read(file_path)
            .with_context(|| format!("failed to read payload file '{file_path}'"))
    } else if let Some(file_path) = input.strip_prefix("fileb://") {
        std::fs::read(file_path)
            .with_context(|| format!("failed to read binary payload file '{file_path}'"))
    } else {
        Ok(input.as_bytes().to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_should_resolve_inline_payload() {
        let payload = resolve_payload(r#"{"key": "value"}"#).unwrap();
        assert_eq!(payload, br#"{"key": "value"}"#);
    }

    #[test]
    fn test_should_resolve_file_payload() {
        let dir = tempfile::tempdir().unwrap();
        let file_path = dir.path().join("payload.json");
        std::fs::write(&file_path, r#"{"test": true}"#).unwrap();

        let input = format!("file://{}", file_path.display());
        let payload = resolve_payload(&input).unwrap();
        assert_eq!(payload, br#"{"test": true}"#);
    }

    #[test]
    fn test_should_resolve_fileb_payload() {
        let dir = tempfile::tempdir().unwrap();
        let file_path = dir.path().join("binary.dat");
        std::fs::write(&file_path, &[0x00, 0x01, 0x02]).unwrap();

        let input = format!("fileb://{}", file_path.display());
        let payload = resolve_payload(&input).unwrap();
        assert_eq!(payload, &[0x00, 0x01, 0x02]);
    }

    #[test]
    fn test_should_return_error_for_missing_file() {
        let result = resolve_payload("file:///nonexistent/path/payload.json");
        assert!(result.is_err());
    }

    #[test]
    fn test_should_handle_empty_inline_payload() {
        let payload = resolve_payload("").unwrap();
        assert!(payload.is_empty());
    }
}
