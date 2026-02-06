//! S3 high-level commands for the raws CLI.
//!
//! Provides `raws s3 cp`, `raws s3 sync`, `raws s3 mv`, `raws s3 ls`,
//! `raws s3 rm`, `raws s3 mb`, `raws s3 rb`, `raws s3 presign`, and
//! `raws s3 website` commands.
//!
//! The transfer engine is built on channels and `JoinSet` for structured
//! concurrency. Files are enumerated by the [`file_generator`] module,
//! compared by the [`comparator`] for sync operations, filtered by
//! [`filters`], and transferred by the [`transfer`] manager with
//! [`progress`] reporting.

pub mod comparator;
pub mod config;
pub mod download;
pub mod error;
pub mod file_generator;
pub mod file_info;
pub mod filters;
pub mod progress;
pub mod transfer;
pub mod upload;
pub mod uri;

pub use config::TransferConfig;
pub use error::S3Error;
pub use transfer::TransferManager;
