//! Common file info types shared across transfer modules.
//!
//! Provides a unified representation for both local files and S3 objects,
//! used by the file generator, comparator, and sync engine.

use std::time::SystemTime;

/// Information about a file (local) or S3 object.
#[derive(Debug, Clone)]
pub struct FileInfo {
    /// Relative path or key (e.g., "subdir/file.txt").
    pub relative_key: String,
    /// File size in bytes.
    pub size: u64,
    /// Last modified timestamp.
    pub last_modified: Option<SystemTime>,
    /// S3 `ETag` (only populated for S3 objects).
    pub etag: Option<String>,
}

/// The source of a transfer operation.
#[derive(Debug, Clone)]
pub enum TransferSource {
    /// A local file path.
    Local(std::path::PathBuf),
    /// An S3 object.
    S3 {
        /// Bucket name.
        bucket: String,
        /// Object key.
        key: String,
    },
}

/// The destination of a transfer operation.
#[derive(Debug, Clone)]
pub enum TransferDestination {
    /// A local file path.
    Local(std::path::PathBuf),
    /// An S3 location.
    S3 {
        /// Bucket name.
        bucket: String,
        /// Object key.
        key: String,
    },
}

/// A single transfer job pairing a source with a destination.
#[derive(Debug, Clone)]
pub struct TransferJob {
    /// Where to read the data from.
    pub source: TransferSource,
    /// Where to write the data to.
    pub destination: TransferDestination,
    /// Size of the object/file in bytes.
    pub size: u64,
}
