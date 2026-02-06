//! SSM service-specific command handlers.
//!
//! Implements the API call portion of `raws ssm start-session`.
//! The actual session requires the AWS Session Manager Plugin to be installed
//! externally. This module initiates the session via the SSM API and then
//! hands off to the `session-manager-plugin` binary.

use anyhow::{Context, Result};
use raws_core::AwsContext;
use tracing::{debug, info};

/// Options for the `ssm start-session` command.
#[derive(Debug)]
pub struct StartSessionOptions {
    /// EC2 instance ID or managed node ID to connect to.
    pub target: String,
    /// Document name to use for the session (optional).
    pub document_name: Option<String>,
    /// Reason for the session (optional, for audit logging).
    pub reason: Option<String>,
}

/// Handle `ssm start-session`.
///
/// Starts a session via the SSM API, then delegates to the
/// `session-manager-plugin` binary for the interactive session.
///
/// **Note:** Requires the AWS Session Manager Plugin to be installed:
/// <https://docs.aws.amazon.com/systems-manager/latest/userguide/session-manager-working-with-install-plugin.html>
pub async fn start_session(ctx: &AwsContext, opts: &StartSessionOptions) -> Result<()> {
    debug!(target_id = %opts.target, "executing ssm start-session");

    // Check if session-manager-plugin is available.
    let plugin_path = find_session_manager_plugin()?;
    info!(plugin = %plugin_path, "found session-manager-plugin");

    let client = aws_sdk_ssm::Client::new(ctx.sdk_config());

    let mut builder = client.start_session().target(&opts.target);

    if let Some(ref doc) = opts.document_name {
        builder = builder.document_name(doc);
    }

    if let Some(ref reason) = opts.reason {
        builder = builder.reason(reason);
    }

    let resp = builder
        .send()
        .await
        .context("failed to start SSM session")?;

    let session_id = resp
        .session_id()
        .ok_or_else(|| anyhow::anyhow!("no session ID returned from SSM"))?;

    let stream_url = resp
        .stream_url()
        .ok_or_else(|| anyhow::anyhow!("no stream URL returned from SSM"))?;

    let token_value = resp
        .token_value()
        .ok_or_else(|| anyhow::anyhow!("no token value returned from SSM"))?;

    info!(session_id = %session_id, "SSM session started");

    // Build the JSON response to pass to session-manager-plugin.
    let response_json = serde_json::json!({
        "SessionId": session_id,
        "StreamUrl": stream_url,
        "TokenValue": token_value
    });

    let request_json = serde_json::json!({
        "Target": opts.target
    });

    // Determine the region and endpoint for the plugin.
    let region = ctx
        .sdk_config()
        .region()
        .map_or_else(|| "us-east-1".to_string(), ToString::to_string);

    let endpoint = ctx.endpoint_url().unwrap_or("https://ssm.amazonaws.com");

    // Launch session-manager-plugin.
    //
    // The plugin expects arguments in this order:
    //   session-manager-plugin <session-response-json> <region> "StartSession" <profile> <request-json> <endpoint>
    let status = std::process::Command::new(&plugin_path)
        .arg(response_json.to_string())
        .arg(&region)
        .arg("StartSession")
        .arg("") // profile (empty = default)
        .arg(request_json.to_string())
        .arg(endpoint)
        .status()
        .context("failed to launch session-manager-plugin")?;

    // Terminate the session after the plugin exits.
    let _ = client
        .terminate_session()
        .session_id(session_id)
        .send()
        .await;

    if !status.success() {
        anyhow::bail!(
            "session-manager-plugin exited with code: {}",
            status.code().unwrap_or(-1)
        );
    }

    Ok(())
}

/// Find the `session-manager-plugin` binary in PATH or common locations.
fn find_session_manager_plugin() -> Result<String> {
    // Check if it's in PATH.
    if let Ok(output) = std::process::Command::new("which")
        .arg("session-manager-plugin")
        .output()
        && output.status.success()
    {
        let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if !path.is_empty() {
            return Ok(path);
        }
    }

    // Check common installation paths.
    let common_paths = [
        "/usr/local/sessionmanagerplugin/bin/session-manager-plugin",
        "/usr/local/bin/session-manager-plugin",
    ];

    for path in &common_paths {
        if std::path::Path::new(path).exists() {
            return Ok((*path).to_string());
        }
    }

    anyhow::bail!(
        "session-manager-plugin not found. Please install it:\n\
         https://docs.aws.amazon.com/systems-manager/latest/userguide/session-manager-working-with-install-plugin.html"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_should_find_or_fail_session_manager_plugin() {
        // This test just verifies the function doesn't panic.
        // It will either find the plugin or return an error.
        let result = find_session_manager_plugin();
        // We can't assert success since the plugin may not be installed,
        // but we can verify the error message is helpful.
        if let Err(e) = result {
            assert!(e.to_string().contains("session-manager-plugin not found"));
        }
    }

    #[test]
    fn test_should_build_start_session_options() {
        let opts = StartSessionOptions {
            target: "i-0123456789abcdef0".to_string(),
            document_name: Some("AWS-StartSSHSession".to_string()),
            reason: Some("debugging issue #123".to_string()),
        };

        assert_eq!(opts.target, "i-0123456789abcdef0");
        assert_eq!(opts.document_name.as_deref(), Some("AWS-StartSSHSession"));
        assert_eq!(opts.reason.as_deref(), Some("debugging issue #123"));
    }
}
