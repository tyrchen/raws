//! Single-part and parallel byte-range download support for S3.
//!
//! Small objects are downloaded with a single `GetObject` request.
//! Large objects are downloaded using parallel byte-range GET requests
//! with configurable concurrency, then assembled into the target file.

use std::path::Path;

use anyhow::Context;
use aws_sdk_s3::Client;
use tokio::io::AsyncWriteExt;
use tokio::task::JoinSet;
use tracing::{debug, instrument};

use crate::config::TransferConfig;
use crate::progress::{ProgressEvent, ProgressSender};

/// Download an S3 object to a local file, choosing single-part or parallel
/// byte-range downloads based on size.
///
/// # Errors
///
/// Returns an error if the S3 API call fails or the file cannot be written.
#[instrument(skip(client, config, progress), fields(%bucket, %key))]
pub async fn download_file(
    client: &Client,
    config: &TransferConfig,
    bucket: &str,
    key: &str,
    local_path: &Path,
    progress: &ProgressSender,
) -> anyhow::Result<()> {
    // First, get the object size with a HeadObject call
    let head = client
        .head_object()
        .bucket(bucket)
        .key(key)
        .send()
        .await
        .with_context(|| format!("HeadObject failed for s3://{bucket}/{key}"))?;

    #[allow(clippy::cast_sign_loss)]
    let object_size = head.content_length().unwrap_or(0).unsigned_abs();

    // Ensure parent directory exists
    if let Some(parent) = local_path.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .with_context(|| format!("failed to create directory: {}", parent.display()))?;
    }

    if object_size < config.multipart_threshold {
        download_single(client, bucket, key, local_path, object_size, progress).await
    } else {
        download_ranged(
            client,
            config,
            bucket,
            key,
            local_path,
            object_size,
            progress,
        )
        .await
    }
}

/// Download an object using a single `GetObject` request.
async fn download_single(
    client: &Client,
    bucket: &str,
    key: &str,
    local_path: &Path,
    object_size: u64,
    progress: &ProgressSender,
) -> anyhow::Result<()> {
    debug!(
        %bucket,
        %key,
        path = %local_path.display(),
        object_size,
        "downloading single-part"
    );

    let id = progress.next_id();
    progress.send(ProgressEvent::Started {
        id,
        description: format!("download: s3://{bucket}/{key}"),
        total_bytes: object_size,
    });

    let resp = client
        .get_object()
        .bucket(bucket)
        .key(key)
        .send()
        .await
        .with_context(|| format!("GetObject failed for s3://{bucket}/{key}"))?;

    let body = resp
        .body
        .collect()
        .await
        .context("failed to read response body")?;

    tokio::fs::write(local_path, body.into_bytes())
        .await
        .with_context(|| format!("failed to write file: {}", local_path.display()))?;

    progress.send(ProgressEvent::BytesTransferred {
        id,
        bytes: object_size,
    });
    progress.send(ProgressEvent::Completed { id });

    Ok(())
}

/// Download an object using parallel byte-range GET requests.
async fn download_ranged(
    client: &Client,
    config: &TransferConfig,
    bucket: &str,
    key: &str,
    local_path: &Path,
    object_size: u64,
    progress: &ProgressSender,
) -> anyhow::Result<()> {
    let chunk_size = config.multipart_chunksize;
    let num_parts = object_size.div_ceil(chunk_size);

    debug!(
        %bucket,
        %key,
        path = %local_path.display(),
        object_size,
        num_parts,
        chunk_size,
        "downloading with byte-range requests"
    );

    let id = progress.next_id();
    progress.send(ProgressEvent::Started {
        id,
        description: format!("download: s3://{bucket}/{key}"),
        total_bytes: object_size,
    });

    // Pre-allocate the output file
    let file = tokio::fs::File::create(local_path)
        .await
        .with_context(|| format!("failed to create file: {}", local_path.display()))?;
    file.set_len(object_size)
        .await
        .with_context(|| format!("failed to pre-allocate file: {}", local_path.display()))?;
    drop(file);

    let mut tasks = JoinSet::new();
    let mut next_part: u64 = 0;
    let mut completed: u64 = 0;

    while next_part < num_parts || !tasks.is_empty() {
        // Spawn new tasks up to concurrency limit
        while next_part < num_parts && tasks.len() < config.max_concurrency {
            let offset = next_part * chunk_size;
            let end = std::cmp::min(offset + chunk_size - 1, object_size - 1);
            let range = format!("bytes={offset}-{end}");
            let expected_len = end - offset + 1;

            let client = client.clone();
            let bucket = bucket.to_string();
            let key = key.to_string();
            let path = local_path.to_path_buf();
            let progress = progress.clone();

            tasks.spawn(async move {
                let resp = client
                    .get_object()
                    .bucket(&bucket)
                    .key(&key)
                    .range(range)
                    .send()
                    .await
                    .with_context(|| {
                        format!("GetObject range failed for s3://{bucket}/{key} at offset {offset}")
                    })?;

                let data = resp
                    .body
                    .collect()
                    .await
                    .context("failed to read range response body")?;

                let bytes = data.into_bytes();

                // Write data at the correct offset
                write_at_offset(&path, offset, &bytes).await?;

                progress.send(ProgressEvent::BytesTransferred {
                    id,
                    bytes: expected_len,
                });

                Ok::<_, anyhow::Error>(())
            });

            next_part += 1;
        }

        // Wait for at least one task to complete
        if let Some(result) = tasks.join_next().await {
            result.context("download part task panicked")??;
            completed += 1;
        }
    }

    debug_assert_eq!(completed, num_parts, "all parts should be completed");

    progress.send(ProgressEvent::Completed { id });
    Ok(())
}

/// Write data to a file at a specific offset.
async fn write_at_offset(path: &Path, offset: u64, data: &[u8]) -> anyhow::Result<()> {
    use tokio::io::AsyncSeekExt;

    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .open(path)
        .await
        .with_context(|| format!("failed to open file for writing: {}", path.display()))?;

    file.seek(std::io::SeekFrom::Start(offset)).await?;
    file.write_all(data).await?;
    file.flush().await?;

    Ok(())
}
