//! Transfer configuration for S3 operations.
//!
//! Provides configurable thresholds for multipart uploads/downloads,
//! concurrency limits, and other transfer parameters.

/// Default multipart threshold in bytes (8 MiB).
const DEFAULT_MULTIPART_THRESHOLD: u64 = 8 * 1024 * 1024;

/// Default multipart chunk size in bytes (8 MiB).
const DEFAULT_MULTIPART_CHUNKSIZE: u64 = 8 * 1024 * 1024;

/// Default maximum number of concurrent transfer requests.
const DEFAULT_MAX_CONCURRENCY: usize = 10;

/// Configuration for S3 transfer operations.
///
/// Controls multipart thresholds, chunk sizes, and concurrency limits.
///
/// # Examples
///
/// ```
/// use raws_s3::config::TransferConfig;
///
/// let config = TransferConfig::default();
/// assert_eq!(config.multipart_threshold, 8 * 1024 * 1024);
/// assert_eq!(config.max_concurrency, 10);
/// ```
#[derive(Debug, Clone)]
pub struct TransferConfig {
    /// Files larger than this threshold are uploaded using multipart upload.
    pub multipart_threshold: u64,
    /// Size of each part in a multipart upload/download.
    pub multipart_chunksize: u64,
    /// Maximum number of concurrent transfer requests.
    pub max_concurrency: usize,
}

impl Default for TransferConfig {
    fn default() -> Self {
        Self {
            multipart_threshold: DEFAULT_MULTIPART_THRESHOLD,
            multipart_chunksize: DEFAULT_MULTIPART_CHUNKSIZE,
            max_concurrency: DEFAULT_MAX_CONCURRENCY,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_should_have_sensible_defaults() {
        let config = TransferConfig::default();
        assert_eq!(config.multipart_threshold, 8 * 1024 * 1024);
        assert_eq!(config.multipart_chunksize, 8 * 1024 * 1024);
        assert_eq!(config.max_concurrency, 10);
    }
}
