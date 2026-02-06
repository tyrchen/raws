//! Single-part and multipart upload support for S3.
//!
//! Files smaller than the multipart threshold are uploaded with a single
//! `PutObject` request. Larger files are split into chunks and uploaded
//! using the S3 multipart upload API with configurable concurrency.

use std::path::Path;

use anyhow::Context;
use aws_sdk_s3::Client;
use aws_sdk_s3::primitives::ByteStream;
use aws_sdk_s3::types::{CompletedMultipartUpload, CompletedPart};
use tokio::task::JoinSet;
use tracing::{debug, instrument, warn};

use crate::config::TransferConfig;
use crate::progress::{ProgressEvent, ProgressSender};

/// Upload a local file to S3, choosing single-part or multipart based on size.
///
/// # Errors
///
/// Returns an error if the file cannot be read, or if any S3 API call fails.
#[allow(clippy::too_many_arguments)]
#[instrument(skip(client, config, progress), fields(%bucket, %key))]
pub async fn upload_file(
    client: &Client,
    config: &TransferConfig,
    local_path: &Path,
    bucket: &str,
    key: &str,
    storage_class: Option<&str>,
    sse: Option<&str>,
    acl: Option<&str>,
    progress: &ProgressSender,
) -> anyhow::Result<()> {
    let metadata = tokio::fs::metadata(local_path)
        .await
        .with_context(|| format!("failed to read file metadata: {}", local_path.display()))?;
    let file_size = metadata.len();

    if file_size < config.multipart_threshold {
        upload_single(
            client,
            local_path,
            bucket,
            key,
            file_size,
            storage_class,
            sse,
            acl,
            progress,
        )
        .await
    } else {
        upload_multipart(
            client,
            config,
            local_path,
            bucket,
            key,
            file_size,
            storage_class,
            sse,
            acl,
            progress,
        )
        .await
    }
}

/// Upload a file using a single `PutObject` request.
#[allow(clippy::too_many_arguments)]
async fn upload_single(
    client: &Client,
    local_path: &Path,
    bucket: &str,
    key: &str,
    file_size: u64,
    storage_class: Option<&str>,
    sse: Option<&str>,
    acl: Option<&str>,
    progress: &ProgressSender,
) -> anyhow::Result<()> {
    debug!(path = %local_path.display(), file_size, "uploading single-part");

    let id = progress.next_id();
    progress.send(ProgressEvent::Started {
        id,
        description: format!("upload: {}", local_path.display()),
        total_bytes: file_size,
    });

    let body = ByteStream::from_path(local_path)
        .await
        .with_context(|| format!("failed to read file: {}", local_path.display()))?;

    let content_type = mime_from_path(local_path);

    let mut req = client
        .put_object()
        .bucket(bucket)
        .key(key)
        .body(body)
        .content_type(content_type);

    if let Some(sc) = storage_class {
        req = req.storage_class(
            sc.parse()
                .map_err(|_| anyhow::anyhow!("invalid storage class: {sc}"))?,
        );
    }
    if let Some(sse_val) = sse {
        req = req.server_side_encryption(
            sse_val
                .parse()
                .map_err(|_| anyhow::anyhow!("invalid SSE type: {sse_val}"))?,
        );
    }
    if let Some(acl_val) = acl {
        req = req.acl(
            acl_val
                .parse()
                .map_err(|_| anyhow::anyhow!("invalid ACL: {acl_val}"))?,
        );
    }

    req.send()
        .await
        .with_context(|| format!("PutObject failed for s3://{bucket}/{key}"))?;

    progress.send(ProgressEvent::BytesTransferred {
        id,
        bytes: file_size,
    });
    progress.send(ProgressEvent::Completed { id });

    Ok(())
}

/// Upload a file using multipart upload with concurrent part uploads.
#[allow(clippy::too_many_arguments)]
async fn upload_multipart(
    client: &Client,
    config: &TransferConfig,
    local_path: &Path,
    bucket: &str,
    key: &str,
    file_size: u64,
    storage_class: Option<&str>,
    sse: Option<&str>,
    acl: Option<&str>,
    progress: &ProgressSender,
) -> anyhow::Result<()> {
    let num_parts = file_size.div_ceil(config.multipart_chunksize);
    debug!(
        path = %local_path.display(),
        file_size,
        num_parts,
        chunk_size = config.multipart_chunksize,
        "uploading multipart"
    );

    let id = progress.next_id();
    progress.send(ProgressEvent::Started {
        id,
        description: format!("upload: {}", local_path.display()),
        total_bytes: file_size,
    });

    let content_type = mime_from_path(local_path);

    // Initiate multipart upload
    let mut create_req = client
        .create_multipart_upload()
        .bucket(bucket)
        .key(key)
        .content_type(content_type);

    if let Some(sc) = storage_class {
        create_req = create_req.storage_class(
            sc.parse()
                .map_err(|_| anyhow::anyhow!("invalid storage class: {sc}"))?,
        );
    }
    if let Some(sse_val) = sse {
        create_req = create_req.server_side_encryption(
            sse_val
                .parse()
                .map_err(|_| anyhow::anyhow!("invalid SSE type: {sse_val}"))?,
        );
    }
    if let Some(acl_val) = acl {
        create_req = create_req.acl(
            acl_val
                .parse()
                .map_err(|_| anyhow::anyhow!("invalid ACL: {acl_val}"))?,
        );
    }

    let create_resp = create_req
        .send()
        .await
        .context("CreateMultipartUpload failed")?;

    let upload_id = create_resp
        .upload_id()
        .ok_or_else(|| anyhow::anyhow!("missing upload_id in CreateMultipartUpload response"))?
        .to_string();

    // Upload parts with concurrency control
    let result = upload_parts(
        client, config, local_path, bucket, key, &upload_id, file_size, progress, id,
    )
    .await;

    match result {
        Ok(completed_parts) => {
            // Complete multipart upload
            let completed = CompletedMultipartUpload::builder()
                .set_parts(Some(completed_parts))
                .build();

            client
                .complete_multipart_upload()
                .bucket(bucket)
                .key(key)
                .upload_id(&upload_id)
                .multipart_upload(completed)
                .send()
                .await
                .context("CompleteMultipartUpload failed")?;

            progress.send(ProgressEvent::Completed { id });
            Ok(())
        }
        Err(e) => {
            // Abort multipart upload on failure
            warn!(
                %upload_id,
                error = %e,
                "aborting multipart upload due to error"
            );
            let _ = client
                .abort_multipart_upload()
                .bucket(bucket)
                .key(key)
                .upload_id(&upload_id)
                .send()
                .await;

            progress.send(ProgressEvent::Failed {
                id,
                error: e.to_string(),
            });
            Err(e)
        }
    }
}

/// Upload all parts of a multipart upload with concurrency control.
#[allow(clippy::too_many_arguments)]
async fn upload_parts(
    client: &Client,
    config: &TransferConfig,
    local_path: &Path,
    bucket: &str,
    key: &str,
    upload_id: &str,
    file_size: u64,
    progress: &ProgressSender,
    progress_id: u64,
) -> anyhow::Result<Vec<CompletedPart>> {
    let chunk_size = config.multipart_chunksize;
    let num_parts = file_size.div_ceil(chunk_size);

    #[allow(clippy::cast_possible_truncation)]
    let mut completed_parts: Vec<CompletedPart> = Vec::with_capacity(num_parts as usize);
    let mut tasks = JoinSet::new();
    let mut next_part: u64 = 0;

    // Semaphore-style: keep up to max_concurrency tasks in flight
    while next_part < num_parts || !tasks.is_empty() {
        // Spawn new tasks up to the concurrency limit
        while next_part < num_parts && tasks.len() < config.max_concurrency {
            // S3 parts are 1-indexed, max 10_000 parts
            #[allow(clippy::cast_possible_truncation)]
            let part_number = (next_part + 1) as i32;
            let offset = next_part * chunk_size;
            let length = std::cmp::min(chunk_size, file_size - offset);

            let client = client.clone();
            let bucket = bucket.to_string();
            let key = key.to_string();
            let upload_id = upload_id.to_string();
            let path = local_path.to_path_buf();
            let progress = progress.clone();

            tasks.spawn(async move {
                let data = read_file_range(&path, offset, length).await?;
                let part_len = data.len() as u64;

                let resp = client
                    .upload_part()
                    .bucket(&bucket)
                    .key(&key)
                    .upload_id(&upload_id)
                    .part_number(part_number)
                    .body(ByteStream::from(data))
                    .send()
                    .await
                    .with_context(|| format!("UploadPart {part_number} failed"))?;

                let etag = resp
                    .e_tag()
                    .ok_or_else(|| anyhow::anyhow!("missing ETag in UploadPart response"))?
                    .to_string();

                progress.send(ProgressEvent::BytesTransferred {
                    id: progress_id,
                    bytes: part_len,
                });

                Ok::<_, anyhow::Error>((part_number, etag))
            });

            next_part += 1;
        }

        // Wait for at least one task to complete
        if let Some(result) = tasks.join_next().await {
            let (part_number, etag) = result.context("upload part task panicked")??;
            completed_parts.push(
                CompletedPart::builder()
                    .part_number(part_number)
                    .e_tag(etag)
                    .build(),
            );
        }
    }

    // Sort by part number (required for CompleteMultipartUpload)
    completed_parts.sort_by_key(CompletedPart::part_number);

    Ok(completed_parts)
}

/// Read a range of bytes from a file.
async fn read_file_range(path: &Path, offset: u64, length: u64) -> anyhow::Result<Vec<u8>> {
    use tokio::io::{AsyncReadExt, AsyncSeekExt};

    let mut file = tokio::fs::File::open(path)
        .await
        .with_context(|| format!("failed to open file: {}", path.display()))?;

    file.seek(std::io::SeekFrom::Start(offset)).await?;

    #[allow(clippy::cast_possible_truncation)]
    let mut buf = vec![0u8; length as usize];
    file.read_exact(&mut buf).await.with_context(|| {
        format!(
            "failed to read {} bytes at offset {} from {}",
            length,
            offset,
            path.display()
        )
    })?;

    Ok(buf)
}

/// Guess the MIME content type from a file path extension.
fn mime_from_path(path: &Path) -> String {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");

    match ext {
        "html" | "htm" => "text/html",
        "css" => "text/css",
        "js" | "mjs" => "application/javascript",
        "json" => "application/json",
        "xml" => "application/xml",
        "txt" | "text" | "log" => "text/plain",
        "csv" => "text/csv",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        "gz" | "gzip" => "application/gzip",
        "tar" => "application/x-tar",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "mp3" => "audio/mpeg",
        "mp4" => "video/mp4",
        "wasm" => "application/wasm",
        "yaml" | "yml" => "application/x-yaml",
        "toml" => "application/toml",
        "md" | "markdown" => "text/markdown",
        _ => "application/octet-stream",
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_should_detect_html_content_type() {
        assert_eq!(mime_from_path(Path::new("index.html")), "text/html");
        assert_eq!(mime_from_path(Path::new("page.htm")), "text/html");
    }

    #[test]
    fn test_should_detect_json_content_type() {
        assert_eq!(mime_from_path(Path::new("data.json")), "application/json");
    }

    #[test]
    fn test_should_default_to_octet_stream() {
        assert_eq!(
            mime_from_path(Path::new("data.xyz")),
            "application/octet-stream"
        );
        assert_eq!(
            mime_from_path(Path::new("no_extension")),
            "application/octet-stream"
        );
    }

    #[test]
    fn test_should_detect_image_types() {
        assert_eq!(mime_from_path(Path::new("photo.jpg")), "image/jpeg");
        assert_eq!(mime_from_path(Path::new("photo.jpeg")), "image/jpeg");
        assert_eq!(mime_from_path(Path::new("icon.png")), "image/png");
        assert_eq!(mime_from_path(Path::new("animation.gif")), "image/gif");
    }
}
