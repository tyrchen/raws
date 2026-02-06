//! ECR service-specific command handlers.
//!
//! Implements custom commands for Amazon Elastic Container Registry that
//! go beyond simple API proxying, such as `get-login-password`.

use std::io::Write;

use anyhow::{Context, Result};
use base64::Engine;
use raws_core::AwsContext;
use tracing::debug;

/// Handle `ecr get-login-password`.
///
/// Calls `ecr:GetAuthorizationToken`, base64-decodes the token, and
/// extracts the password portion (the part after `AWS:`).
pub async fn get_login_password(ctx: &AwsContext) -> Result<()> {
    debug!("executing ecr get-login-password");

    let client = aws_sdk_ecr::Client::new(ctx.sdk_config());

    let resp = client
        .get_authorization_token()
        .send()
        .await
        .context("failed to call ecr:GetAuthorizationToken")?;

    let auth_data = resp
        .authorization_data()
        .first()
        .ok_or_else(|| anyhow::anyhow!("no authorization data returned from ECR"))?;

    let token = auth_data
        .authorization_token()
        .ok_or_else(|| anyhow::anyhow!("authorization token is missing from ECR response"))?;

    let decoded = base64::engine::general_purpose::STANDARD
        .decode(token)
        .context("failed to base64-decode ECR authorization token")?;

    let decoded_str =
        String::from_utf8(decoded).context("ECR authorization token is not valid UTF-8")?;

    // The token format is "AWS:<password>"
    let password = decoded_str
        .strip_prefix("AWS:")
        .ok_or_else(|| anyhow::anyhow!("unexpected ECR token format: missing 'AWS:' prefix"))?;

    let mut stdout = std::io::stdout().lock();
    writeln!(stdout, "{password}")?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use base64::Engine;

    #[test]
    fn test_should_decode_ecr_token_format() {
        let password = "my-secret-password-12345";
        let token = format!("AWS:{password}");
        let encoded = base64::engine::general_purpose::STANDARD.encode(token.as_bytes());

        let decoded = base64::engine::general_purpose::STANDARD
            .decode(&encoded)
            .unwrap();
        let decoded_str = String::from_utf8(decoded).unwrap();
        let extracted = decoded_str.strip_prefix("AWS:").unwrap();

        assert_eq!(extracted, password);
    }

    #[test]
    fn test_should_reject_token_without_aws_prefix() {
        let token = "NoPrefix:password";
        let encoded = base64::engine::general_purpose::STANDARD.encode(token.as_bytes());

        let decoded = base64::engine::general_purpose::STANDARD
            .decode(&encoded)
            .unwrap();
        let decoded_str = String::from_utf8(decoded).unwrap();
        let result = decoded_str.strip_prefix("AWS:");

        assert!(result.is_none());
    }

    #[test]
    fn test_should_handle_empty_password() {
        let token = "AWS:";
        let encoded = base64::engine::general_purpose::STANDARD.encode(token.as_bytes());

        let decoded = base64::engine::general_purpose::STANDARD
            .decode(&encoded)
            .unwrap();
        let decoded_str = String::from_utf8(decoded).unwrap();
        let extracted = decoded_str.strip_prefix("AWS:").unwrap();

        assert_eq!(extracted, "");
    }

    #[test]
    fn test_should_handle_password_with_special_chars() {
        let password = "p@$$w0rd!#%^&*()=+/\\";
        let token = format!("AWS:{password}");
        let encoded = base64::engine::general_purpose::STANDARD.encode(token.as_bytes());

        let decoded = base64::engine::general_purpose::STANDARD
            .decode(&encoded)
            .unwrap();
        let decoded_str = String::from_utf8(decoded).unwrap();
        let extracted = decoded_str.strip_prefix("AWS:").unwrap();

        assert_eq!(extracted, password);
    }
}
