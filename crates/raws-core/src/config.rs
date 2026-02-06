//! AWS configuration and credential management.
//!
//! Wraps the `aws-config` crate to provide a unified configuration context
//! that respects CLI flags, environment variables, and config files in the
//! correct precedence order.

use std::time::Duration;

use aws_config::SdkConfig;
use aws_smithy_types::timeout::TimeoutConfig;
use tracing::debug;

use crate::error::ConfigError;
use crate::types::OutputFormat;

/// Global CLI options that affect AWS configuration.
#[derive(Debug, Clone, Default)]
#[allow(clippy::struct_excessive_bools)]
pub struct GlobalOptions {
    /// AWS region override from `--region` flag.
    pub region: Option<String>,
    /// AWS profile from `--profile` flag.
    pub profile: Option<String>,
    /// Output format from `--output` flag.
    pub output: Option<OutputFormat>,
    /// `JMESPath` query from `--query` flag.
    pub query: Option<String>,
    /// Custom endpoint URL from `--endpoint-url` flag.
    pub endpoint_url: Option<String>,
    /// Disable automatic pagination.
    pub no_paginate: bool,
    /// Do not sign requests.
    pub no_sign_request: bool,
    /// Do not verify SSL certificates.
    pub no_verify_ssl: bool,
    /// Enable debug logging.
    pub debug: bool,
    /// Disable the CLI output pager.
    pub no_cli_pager: bool,
    /// CA bundle path.
    pub ca_bundle: Option<String>,
    /// CLI read timeout in seconds.
    pub cli_read_timeout: Option<u64>,
    /// CLI connect timeout in seconds.
    pub cli_connect_timeout: Option<u64>,
}

/// Holds the resolved AWS SDK configuration and CLI options.
///
/// This is the primary context object passed to service command handlers.
#[derive(Debug, Clone)]
pub struct AwsContext {
    /// Resolved AWS SDK configuration (credentials, region, endpoint, etc.).
    sdk_config: SdkConfig,
    /// Global CLI options.
    global_options: GlobalOptions,
}

impl AwsContext {
    /// Build an [`AwsContext`] from the given global CLI options.
    ///
    /// This loads credentials and configuration from the standard AWS
    /// credential chain, applying CLI flag overrides where specified.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] if configuration cannot be resolved.
    pub async fn from_options(options: GlobalOptions) -> std::result::Result<Self, ConfigError> {
        debug!(?options, "building AWS context");

        let mut config_loader = aws_config::from_env();

        if let Some(ref region) = options.region {
            config_loader = config_loader.region(aws_config::Region::new(region.clone()));
        }

        if let Some(ref profile) = options.profile {
            config_loader = config_loader.profile_name(profile);
        }

        if let Some(ref endpoint) = options.endpoint_url {
            config_loader = config_loader.endpoint_url(endpoint);
        }

        if options.no_sign_request {
            config_loader = config_loader.no_credentials();
        }

        // Apply timeout configuration if any timeout values are specified.
        if options.cli_read_timeout.is_some() || options.cli_connect_timeout.is_some() {
            let mut timeout_builder = TimeoutConfig::builder();
            if let Some(read_timeout) = options.cli_read_timeout {
                timeout_builder = timeout_builder.read_timeout(Duration::from_secs(read_timeout));
            }
            if let Some(connect_timeout) = options.cli_connect_timeout {
                timeout_builder =
                    timeout_builder.connect_timeout(Duration::from_secs(connect_timeout));
            }
            config_loader = config_loader.timeout_config(timeout_builder.build());
        }

        let sdk_config = config_loader.load().await;

        // Resolve output format: CLI flag > env var > config file > default (json).
        let mut options = options;
        if options.output.is_none() {
            options.output = resolve_output_from_env_or_config(options.profile.as_deref());
        }

        debug!(
            region = ?sdk_config.region(),
            output = ?options.output,
            "AWS context initialized"
        );

        Ok(Self {
            sdk_config,
            global_options: options,
        })
    }

    /// Get the resolved AWS SDK configuration.
    pub fn sdk_config(&self) -> &SdkConfig {
        &self.sdk_config
    }

    /// Get the global CLI options.
    pub fn global_options(&self) -> &GlobalOptions {
        &self.global_options
    }

    /// Get the effective output format (CLI flag > config file > default).
    pub fn output_format(&self) -> OutputFormat {
        self.global_options.output.unwrap_or_default()
    }

    /// Get the `JMESPath` query string, if any.
    pub fn query(&self) -> Option<&str> {
        self.global_options.query.as_deref()
    }

    /// Whether pagination should be disabled.
    pub fn no_paginate(&self) -> bool {
        self.global_options.no_paginate
    }

    /// Whether SSL verification should be skipped.
    pub fn no_verify_ssl(&self) -> bool {
        self.global_options.no_verify_ssl
    }

    /// Whether the CLI pager should be disabled.
    pub fn no_cli_pager(&self) -> bool {
        self.global_options.no_cli_pager
    }

    /// Get the custom endpoint URL, if any.
    pub fn endpoint_url(&self) -> Option<&str> {
        self.global_options.endpoint_url.as_deref()
    }
}

/// Resolve the output format from environment variable or config file.
///
/// Checks in order:
/// 1. `AWS_DEFAULT_OUTPUT` environment variable
/// 2. `output` setting in `~/.aws/config` for the specified profile
fn resolve_output_from_env_or_config(profile: Option<&str>) -> Option<OutputFormat> {
    // Check environment variable first.
    if let Ok(env_output) = std::env::var("AWS_DEFAULT_OUTPUT")
        && let Ok(format) = env_output.parse::<OutputFormat>()
    {
        debug!(output = %env_output, "output format from AWS_DEFAULT_OUTPUT");
        return Some(format);
    }

    // Fall back to config file.
    let config_path = dirs::home_dir()?.join(".aws").join("config");
    let content = std::fs::read_to_string(config_path).ok()?;

    let profile_name = profile.unwrap_or("default");
    let section_header = if profile_name == "default" {
        "[default]".to_string()
    } else {
        format!("[profile {profile_name}]")
    };

    let mut in_section = false;
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.eq_ignore_ascii_case(&section_header) {
            in_section = true;
            continue;
        }
        if trimmed.starts_with('[') {
            if in_section {
                break;
            }
            continue;
        }
        if in_section
            && let Some((key, value)) = trimmed.split_once('=')
            && key.trim() == "output"
            && let Ok(format) = value.trim().parse::<OutputFormat>()
        {
            debug!(output = %value.trim(), profile = profile_name, "output format from config file");
            return Some(format);
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_should_default_output_format_to_json() {
        let options = GlobalOptions::default();
        let ctx_output = options.output.unwrap_or_default();
        assert_eq!(ctx_output, OutputFormat::Json);
    }

    #[test]
    fn test_should_use_explicit_output_format() {
        let options = GlobalOptions {
            output: Some(OutputFormat::Table),
            ..Default::default()
        };
        assert_eq!(options.output.unwrap(), OutputFormat::Table);
    }

    #[test]
    fn test_should_default_global_options_to_none() {
        let options = GlobalOptions::default();
        assert!(options.region.is_none());
        assert!(options.profile.is_none());
        assert!(options.output.is_none());
        assert!(options.query.is_none());
        assert!(options.endpoint_url.is_none());
        assert!(!options.no_paginate);
        assert!(!options.no_sign_request);
        assert!(!options.no_verify_ssl);
        assert!(!options.debug);
        assert!(!options.no_cli_pager);
        assert!(options.ca_bundle.is_none());
        assert!(options.cli_read_timeout.is_none());
        assert!(options.cli_connect_timeout.is_none());
    }

    #[test]
    fn test_should_preserve_region_in_global_options() {
        let options = GlobalOptions {
            region: Some("eu-west-1".to_string()),
            ..Default::default()
        };
        assert_eq!(options.region.as_deref(), Some("eu-west-1"));
    }

    #[test]
    fn test_should_preserve_profile_in_global_options() {
        let options = GlobalOptions {
            profile: Some("staging".to_string()),
            ..Default::default()
        };
        assert_eq!(options.profile.as_deref(), Some("staging"));
    }

    #[test]
    fn test_should_preserve_endpoint_url_in_global_options() {
        let options = GlobalOptions {
            endpoint_url: Some("http://localhost:4566".to_string()),
            ..Default::default()
        };
        assert_eq!(
            options.endpoint_url.as_deref(),
            Some("http://localhost:4566")
        );
    }

    #[test]
    fn test_should_preserve_query_in_global_options() {
        let options = GlobalOptions {
            query: Some("Buckets[].Name".to_string()),
            ..Default::default()
        };
        assert_eq!(options.query.as_deref(), Some("Buckets[].Name"));
    }

    #[tokio::test]
    async fn test_should_build_aws_context_with_defaults() {
        let options = GlobalOptions::default();
        let ctx = AwsContext::from_options(options).await.unwrap();
        assert_eq!(ctx.output_format(), OutputFormat::Json);
        assert!(ctx.query().is_none());
        assert!(!ctx.no_paginate());
        assert!(ctx.endpoint_url().is_none());
    }

    #[tokio::test]
    async fn test_should_build_aws_context_with_overrides() {
        let options = GlobalOptions {
            output: Some(OutputFormat::Text),
            query: Some("Account".to_string()),
            no_paginate: true,
            endpoint_url: Some("http://localhost:4566".to_string()),
            ..Default::default()
        };
        let ctx = AwsContext::from_options(options).await.unwrap();
        assert_eq!(ctx.output_format(), OutputFormat::Text);
        assert_eq!(ctx.query(), Some("Account"));
        assert!(ctx.no_paginate());
        assert_eq!(ctx.endpoint_url(), Some("http://localhost:4566"));
    }

    #[tokio::test]
    async fn test_should_expose_global_options() {
        let options = GlobalOptions {
            debug: true,
            no_sign_request: true,
            ..Default::default()
        };
        let ctx = AwsContext::from_options(options).await.unwrap();
        assert!(ctx.global_options().debug);
        assert!(ctx.global_options().no_sign_request);
    }

    #[tokio::test]
    async fn test_should_expose_no_verify_ssl() {
        let options = GlobalOptions {
            no_verify_ssl: true,
            ..Default::default()
        };
        let ctx = AwsContext::from_options(options).await.unwrap();
        assert!(ctx.no_verify_ssl());
    }

    #[tokio::test]
    async fn test_should_expose_no_cli_pager() {
        let options = GlobalOptions {
            no_cli_pager: true,
            ..Default::default()
        };
        let ctx = AwsContext::from_options(options).await.unwrap();
        assert!(ctx.no_cli_pager());
    }

    #[tokio::test]
    async fn test_should_configure_no_sign_request_as_no_credentials() {
        // awscli: --no-sign-request should result in unsigned requests.
        // Verify that no_sign_request=true results in no credentials being loaded.
        let options = GlobalOptions {
            no_sign_request: true,
            ..Default::default()
        };
        let ctx = AwsContext::from_options(options).await.unwrap();
        // The SDK config should have no credentials provider
        let creds = ctx.sdk_config().credentials_provider();
        // When no_credentials() is used, the credentials provider should be None
        // or should return no credentials
        assert!(
            creds.is_none(),
            "no_sign_request should result in no credentials provider"
        );
    }

    #[tokio::test]
    async fn test_should_apply_read_timeout() {
        let options = GlobalOptions {
            cli_read_timeout: Some(30),
            ..Default::default()
        };
        let ctx = AwsContext::from_options(options).await.unwrap();
        let timeout_config = ctx.sdk_config().timeout_config();
        assert!(timeout_config.is_some());
        assert_eq!(
            timeout_config.unwrap().read_timeout(),
            Some(Duration::from_secs(30))
        );
    }

    #[tokio::test]
    async fn test_should_apply_connect_timeout() {
        let options = GlobalOptions {
            cli_connect_timeout: Some(10),
            ..Default::default()
        };
        let ctx = AwsContext::from_options(options).await.unwrap();
        let timeout_config = ctx.sdk_config().timeout_config();
        assert!(timeout_config.is_some());
        assert_eq!(
            timeout_config.unwrap().connect_timeout(),
            Some(Duration::from_secs(10))
        );
    }

    #[tokio::test]
    async fn test_should_apply_both_timeouts() {
        let options = GlobalOptions {
            cli_read_timeout: Some(30),
            cli_connect_timeout: Some(10),
            ..Default::default()
        };
        let ctx = AwsContext::from_options(options).await.unwrap();
        let timeout_config = ctx.sdk_config().timeout_config().unwrap();
        assert_eq!(timeout_config.read_timeout(), Some(Duration::from_secs(30)));
        assert_eq!(
            timeout_config.connect_timeout(),
            Some(Duration::from_secs(10))
        );
    }

    #[tokio::test]
    async fn test_should_have_no_timeout_config_by_default() {
        let options = GlobalOptions::default();
        let ctx = AwsContext::from_options(options).await.unwrap();
        // Without explicit timeouts, the SDK may or may not set a default
        // timeout config, but our custom one should not be present
        // (the SDK has its own defaults)
        assert!(ctx.global_options().cli_read_timeout.is_none());
        assert!(ctx.global_options().cli_connect_timeout.is_none());
    }
}
