//! Error types for the raws CLI.
//!
//! Uses `thiserror` for library error types with domain-specific enums.
//! The application boundary uses `anyhow` for error context propagation.

use std::process::ExitCode;

/// Result type alias using [`RawsError`].
pub type Result<T> = std::result::Result<T, RawsError>;

/// Top-level error type for the raws CLI.
#[derive(Debug, thiserror::Error)]
pub enum RawsError {
    /// Configuration error (invalid profile, missing config file, etc.)
    #[error("configuration error: {0}")]
    Config(#[from] ConfigError),

    /// AWS API error from the SDK
    #[error("AWS API error: {0}")]
    AwsApi(String),

    /// Output formatting error
    #[error("output error: {0}")]
    Output(#[from] OutputError),

    /// Invalid CLI arguments
    #[error("invalid argument: {0}")]
    InvalidArgument(String),

    /// Service or operation not found
    #[error("unknown service or operation: {0}")]
    UnknownCommand(String),

    /// I/O error
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// Generic error with context
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

/// Configuration-specific errors.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    /// Profile not found in config files
    #[error("profile '{0}' not found")]
    ProfileNotFound(String),

    /// Missing required configuration value
    #[error("missing configuration: {0}")]
    MissingValue(String),

    /// Invalid configuration file format
    #[error("invalid config file: {0}")]
    InvalidFormat(String),

    /// Config file I/O error
    #[error("config file error: {0}")]
    Io(#[from] std::io::Error),
}

/// Output formatting errors.
#[derive(Debug, thiserror::Error)]
pub enum OutputError {
    /// JSON serialization error
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    /// `JMESPath` query error
    #[error("query error: {0}")]
    Query(String),

    /// I/O error writing output
    #[error("output I/O error: {0}")]
    Io(#[from] std::io::Error),
}

impl RawsError {
    /// Map error to an exit code matching awscli conventions.
    ///
    /// Exit codes:
    /// - 0: success
    /// - 1: general client error
    /// - 2: usage/argument error
    /// - 130: SIGINT
    /// - 252: command not found
    /// - 253: invalid parameter
    /// - 254: tool/service error
    /// - 255: general error
    pub fn exit_code(&self) -> ExitCode {
        match self {
            Self::InvalidArgument(_) => ExitCode::from(2),
            Self::UnknownCommand(_) => ExitCode::from(252),
            Self::Config(_) => ExitCode::from(253),
            Self::AwsApi(_) => ExitCode::from(254),
            Self::Output(_) | Self::Io(_) | Self::Other(_) => ExitCode::from(255),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_should_return_exit_code_2_for_invalid_argument() {
        let err = RawsError::InvalidArgument("bad flag".to_string());
        assert_eq!(err.exit_code(), ExitCode::from(2));
    }

    #[test]
    fn test_should_return_exit_code_252_for_unknown_command() {
        let err = RawsError::UnknownCommand("foo bar".to_string());
        assert_eq!(err.exit_code(), ExitCode::from(252));
    }

    #[test]
    fn test_should_return_exit_code_253_for_config_error() {
        let config_err = ConfigError::ProfileNotFound("staging".to_string());
        let err = RawsError::Config(config_err);
        assert_eq!(err.exit_code(), ExitCode::from(253));
    }

    #[test]
    fn test_should_return_exit_code_254_for_aws_api_error() {
        let err = RawsError::AwsApi("AccessDenied".to_string());
        assert_eq!(err.exit_code(), ExitCode::from(254));
    }

    #[test]
    fn test_should_return_exit_code_255_for_output_error() {
        let output_err = OutputError::Query("bad expression".to_string());
        let err = RawsError::Output(output_err);
        assert_eq!(err.exit_code(), ExitCode::from(255));
    }

    #[test]
    fn test_should_return_exit_code_255_for_io_error() {
        let io_err = std::io::Error::new(std::io::ErrorKind::NotFound, "file not found");
        let err = RawsError::Io(io_err);
        assert_eq!(err.exit_code(), ExitCode::from(255));
    }

    #[test]
    fn test_should_display_raws_error_messages() {
        let err = RawsError::InvalidArgument("--bad-flag".to_string());
        assert_eq!(err.to_string(), "invalid argument: --bad-flag");

        let err = RawsError::UnknownCommand("s99".to_string());
        assert_eq!(err.to_string(), "unknown service or operation: s99");

        let err = RawsError::AwsApi("ThrottlingException".to_string());
        assert_eq!(err.to_string(), "AWS API error: ThrottlingException");
    }

    #[test]
    fn test_should_display_config_error_messages() {
        let err = ConfigError::ProfileNotFound("nonexistent".to_string());
        assert_eq!(err.to_string(), "profile 'nonexistent' not found");

        let err = ConfigError::MissingValue("region".to_string());
        assert_eq!(err.to_string(), "missing configuration: region");

        let err = ConfigError::InvalidFormat("bad ini syntax".to_string());
        assert_eq!(err.to_string(), "invalid config file: bad ini syntax");
    }

    #[test]
    fn test_should_display_output_error_messages() {
        let err = OutputError::Query("unexpected token".to_string());
        assert_eq!(err.to_string(), "query error: unexpected token");
    }

    #[test]
    fn test_should_convert_config_error_to_raws_error() {
        let config_err = ConfigError::MissingValue("region".to_string());
        let raws_err: RawsError = config_err.into();
        assert!(matches!(raws_err, RawsError::Config(_)));
    }

    #[test]
    fn test_should_convert_output_error_to_raws_error() {
        let output_err = OutputError::Query("invalid".to_string());
        let raws_err: RawsError = output_err.into();
        assert!(matches!(raws_err, RawsError::Output(_)));
    }

    #[test]
    fn test_should_convert_io_error_to_config_error() {
        let io_err = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied");
        let config_err: ConfigError = io_err.into();
        assert!(matches!(config_err, ConfigError::Io(_)));
        assert!(config_err.to_string().contains("denied"));
    }

    #[test]
    fn test_should_convert_io_error_to_output_error() {
        let io_err = std::io::Error::new(std::io::ErrorKind::BrokenPipe, "pipe broken");
        let output_err: OutputError = io_err.into();
        assert!(matches!(output_err, OutputError::Io(_)));
    }
}
