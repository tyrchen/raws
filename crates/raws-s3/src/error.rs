//! S3-specific error types.

/// Errors specific to S3 high-level operations.
#[derive(Debug, thiserror::Error)]
pub enum S3Error {
    /// Invalid S3 URI format.
    #[error("invalid S3 URI: {0}")]
    InvalidUri(String),

    /// File not found on local filesystem.
    #[error("file not found: {0}")]
    FileNotFound(String),

    /// S3 API error.
    #[error("S3 API error: {0}")]
    Api(String),

    /// Transfer error.
    #[error("transfer error: {0}")]
    Transfer(String),

    /// I/O error.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}
