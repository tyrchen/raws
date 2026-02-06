//! AWS configuration and credential management.
//!
//! Wraps the `aws-config` crate to provide a unified configuration context
//! that respects CLI flags, environment variables, and config files in the
//! correct precedence order.

use aws_config::SdkConfig;
use tracing::debug;

use crate::error::ConfigError;
use crate::types::OutputFormat;

/// Global CLI options that affect AWS configuration.
#[derive(Debug, Clone, Default)]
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
    /// Enable debug logging.
    pub debug: bool,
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

        let sdk_config = config_loader.load().await;

        debug!(
            region = ?sdk_config.region(),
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

    /// Get the custom endpoint URL, if any.
    pub fn endpoint_url(&self) -> Option<&str> {
        self.global_options.endpoint_url.as_deref()
    }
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
        assert!(!options.debug);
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
}
