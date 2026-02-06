//! File/object enumeration for local directories and S3 prefixes.
//!
//! The file generator walks local directories or lists S3 objects under a
//! prefix, producing [`FileInfo`] entries that feed into the comparator
//! and transfer pipeline.

use std::path::Path;
use std::time::SystemTime;

use anyhow::Context;
use aws_sdk_s3::Client;
use tokio::sync::mpsc;
use tracing::{debug, instrument};

use crate::file_info::FileInfo;
use crate::filters::FilterChain;

/// Walk a local directory recursively and send [`FileInfo`] entries to the channel.
///
/// The `base_path` is the root directory to walk. Relative keys are computed
/// relative to this base path.
///
/// # Errors
///
/// Returns an error if the directory cannot be read.
#[instrument(skip(tx, filters))]
pub async fn walk_local_dir(
    base_path: &Path,
    tx: &mpsc::Sender<FileInfo>,
    filters: &FilterChain,
) -> anyhow::Result<()> {
    let base = base_path.to_path_buf();
    walk_local_dir_inner(&base, &base, tx, filters).await
}

async fn walk_local_dir_inner(
    base: &Path,
    current: &Path,
    tx: &mpsc::Sender<FileInfo>,
    filters: &FilterChain,
) -> anyhow::Result<()> {
    let mut entries = tokio::fs::read_dir(current)
        .await
        .with_context(|| format!("failed to read directory: {}", current.display()))?;

    while let Some(entry) = entries
        .next_entry()
        .await
        .with_context(|| format!("failed to read entry in: {}", current.display()))?
    {
        let path = entry.path();
        let file_type = entry
            .file_type()
            .await
            .with_context(|| format!("failed to get file type: {}", path.display()))?;

        if file_type.is_dir() {
            Box::pin(walk_local_dir_inner(base, &path, tx, filters)).await?;
        } else if file_type.is_file() {
            let relative = path
                .strip_prefix(base)
                .with_context(|| {
                    format!(
                        "failed to strip prefix {} from {}",
                        base.display(),
                        path.display()
                    )
                })?
                .to_string_lossy()
                // S3 always uses forward slashes
                .replace('\\', "/");

            if !filters.should_include(&relative) {
                debug!(path = %relative, "filtered out");
                continue;
            }

            let metadata = entry
                .metadata()
                .await
                .with_context(|| format!("failed to read metadata: {}", path.display()))?;

            let last_modified = metadata.modified().ok();

            let info = FileInfo {
                relative_key: relative,
                size: metadata.len(),
                last_modified,
                etag: None,
            };

            if tx.send(info).await.is_err() {
                // Receiver dropped, stop walking
                break;
            }
        }
    }

    Ok(())
}

/// List all objects under an S3 prefix and send [`FileInfo`] entries to the channel.
///
/// The `prefix` is stripped from the object key to produce relative keys.
///
/// # Errors
///
/// Returns an error if the S3 API call fails.
#[instrument(skip(client, tx, filters), fields(%bucket))]
pub async fn list_s3_prefix(
    client: &Client,
    bucket: &str,
    prefix: &str,
    tx: &mpsc::Sender<FileInfo>,
    filters: &FilterChain,
) -> anyhow::Result<()> {
    let mut continuation_token: Option<String> = None;

    loop {
        let mut req = client.list_objects_v2().bucket(bucket);

        if !prefix.is_empty() {
            req = req.prefix(prefix);
        }
        if let Some(ref token) = continuation_token {
            req = req.continuation_token(token);
        }

        let resp = req.send().await.context("ListObjectsV2 failed")?;

        for object in resp.contents() {
            let full_key = object.key().unwrap_or_default();

            // Strip the prefix to get the relative key
            let relative_key = full_key.strip_prefix(prefix).unwrap_or(full_key);

            if relative_key.is_empty() {
                continue;
            }

            if !filters.should_include(relative_key) {
                debug!(key = %relative_key, "filtered out");
                continue;
            }

            let last_modified = object.last_modified().and_then(|dt| {
                let secs = dt.secs();
                let nanos = dt.subsec_nanos();
                SystemTime::UNIX_EPOCH.checked_add(std::time::Duration::new(
                    secs.try_into().unwrap_or(0),
                    nanos,
                ))
            });

            let info = FileInfo {
                relative_key: relative_key.to_string(),
                size: object.size().unwrap_or(0).unsigned_abs(),
                last_modified,
                etag: object.e_tag().map(|s| s.trim_matches('"').to_string()),
            };

            if tx.send(info).await.is_err() {
                return Ok(());
            }
        }

        if resp.is_truncated() == Some(true) {
            continuation_token = resp.next_continuation_token().map(String::from);
        } else {
            break;
        }
    }

    Ok(())
}

/// List a single S3 object's info.
///
/// # Errors
///
/// Returns an error if the S3 `HeadObject` call fails.
pub async fn head_s3_object(client: &Client, bucket: &str, key: &str) -> anyhow::Result<FileInfo> {
    let resp = client
        .head_object()
        .bucket(bucket)
        .key(key)
        .send()
        .await
        .with_context(|| format!("HeadObject failed for s3://{bucket}/{key}"))?;

    let last_modified = resp.last_modified().and_then(|dt| {
        let secs = dt.secs();
        let nanos = dt.subsec_nanos();
        SystemTime::UNIX_EPOCH.checked_add(std::time::Duration::new(
            secs.try_into().unwrap_or(0),
            nanos,
        ))
    });

    Ok(FileInfo {
        relative_key: key.to_string(),
        size: resp.content_length().unwrap_or(0).unsigned_abs(),
        last_modified,
        etag: resp.e_tag().map(|s| s.trim_matches('"').to_string()),
    })
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    #[tokio::test]
    async fn test_should_walk_local_dir_recursively() {
        let dir = TempDir::new().unwrap();
        let base = dir.path();

        // Create test files
        tokio::fs::write(base.join("file1.txt"), "hello")
            .await
            .unwrap();
        tokio::fs::create_dir(base.join("subdir")).await.unwrap();
        tokio::fs::write(base.join("subdir/file2.txt"), "world")
            .await
            .unwrap();

        let (tx, mut rx) = mpsc::channel(100);
        let filters = FilterChain::new(&[], &[]).unwrap();

        walk_local_dir(base, &tx, &filters).await.unwrap();
        drop(tx);

        let mut files = Vec::new();
        while let Some(info) = rx.recv().await {
            files.push(info);
        }

        files.sort_by(|a, b| a.relative_key.cmp(&b.relative_key));

        assert_eq!(files.len(), 2);
        assert_eq!(files[0].relative_key, "file1.txt");
        assert_eq!(files[0].size, 5);
        assert_eq!(files[1].relative_key, "subdir/file2.txt");
        assert_eq!(files[1].size, 5);
    }

    #[tokio::test]
    async fn test_should_filter_files_during_walk() {
        let dir = TempDir::new().unwrap();
        let base = dir.path();

        tokio::fs::write(base.join("keep.txt"), "keep")
            .await
            .unwrap();
        tokio::fs::write(base.join("skip.log"), "skip")
            .await
            .unwrap();

        let (tx, mut rx) = mpsc::channel(100);
        let filters = FilterChain::new(&["*.txt".to_string()], &[]).unwrap();

        walk_local_dir(base, &tx, &filters).await.unwrap();
        drop(tx);

        let mut files = Vec::new();
        while let Some(info) = rx.recv().await {
            files.push(info);
        }

        assert_eq!(files.len(), 1);
        assert_eq!(files[0].relative_key, "keep.txt");
    }

    #[tokio::test]
    async fn test_should_handle_empty_directory() {
        let dir = TempDir::new().unwrap();

        let (tx, mut rx) = mpsc::channel(100);
        let filters = FilterChain::new(&[], &[]).unwrap();

        walk_local_dir(dir.path(), &tx, &filters).await.unwrap();
        drop(tx);

        assert!(rx.recv().await.is_none());
    }
}
