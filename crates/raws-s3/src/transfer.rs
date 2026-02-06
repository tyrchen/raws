//! S3 transfer manager for high-level file transfer operations.
//!
//! The transfer manager coordinates uploads, downloads, copies, and deletes
//! with configurable concurrency, multipart thresholds, and progress reporting.
//! It serves as the central orchestrator for `cp`, `mv`, and `sync` commands.

use std::path::{Path, PathBuf};

use anyhow::Context;
use aws_sdk_s3::Client;
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tracing::{debug, instrument};

use crate::comparator::{CompareStrategy, compute_sync_plan};
use crate::config::TransferConfig;
use crate::download::download_file;
use crate::file_generator::{head_s3_object, list_s3_prefix, walk_local_dir};
use crate::file_info::{FileInfo, TransferDestination, TransferJob, TransferSource};
use crate::filters::FilterChain;
use crate::progress::{ProgressEvent, ProgressSender, create_progress_channel};
use crate::upload::upload_file;
use crate::uri::S3Uri;

/// Options for a cp or mv operation.
#[derive(Debug)]
pub struct CopyOptions<'a> {
    /// Source path (local path or S3 URI).
    pub source: &'a str,
    /// Destination path (local path or S3 URI).
    pub destination: &'a str,
    /// Whether to operate recursively on directories/prefixes.
    pub recursive: bool,
    /// Only print what would be done, do not actually transfer.
    pub dryrun: bool,
    /// Suppress output.
    pub quiet: bool,
    /// Include patterns.
    pub include: &'a [String],
    /// Exclude patterns.
    pub exclude: &'a [String],
    /// Storage class for destination objects.
    pub storage_class: Option<&'a str>,
    /// Server-side encryption type.
    pub sse: Option<&'a str>,
    /// ACL for destination objects.
    pub acl: Option<&'a str>,
}

/// Options for a sync operation.
#[derive(Debug)]
#[allow(clippy::struct_excessive_bools)]
pub struct SyncOptions<'a> {
    /// Source path (local path or S3 URI).
    pub source: &'a str,
    /// Destination path (local path or S3 URI).
    pub destination: &'a str,
    /// Delete destination files not present in source.
    pub delete: bool,
    /// Only compare sizes (skip timestamp check).
    pub size_only: bool,
    /// Compare exact timestamps.
    pub exact_timestamps: bool,
    /// Only print what would be done.
    pub dryrun: bool,
    /// Suppress output.
    pub quiet: bool,
    /// Include patterns.
    pub include: &'a [String],
    /// Exclude patterns.
    pub exclude: &'a [String],
    /// Storage class for destination objects.
    pub storage_class: Option<&'a str>,
    /// Server-side encryption type.
    pub sse: Option<&'a str>,
    /// ACL for destination objects.
    pub acl: Option<&'a str>,
}

/// The S3 transfer manager.
///
/// Coordinates file transfers between local filesystem and S3 with
/// configurable concurrency, multipart support, and progress reporting.
#[derive(Debug)]
pub struct TransferManager {
    client: Client,
    config: TransferConfig,
}

impl TransferManager {
    /// Create a new transfer manager with the given S3 client and configuration.
    pub fn new(client: Client, config: TransferConfig) -> Self {
        Self { client, config }
    }

    /// Execute a copy operation (local->S3, S3->local, or S3->S3).
    ///
    /// # Errors
    ///
    /// Returns an error if the transfer fails.
    #[instrument(skip(self, opts))]
    pub async fn copy(&self, opts: &CopyOptions<'_>) -> anyhow::Result<()> {
        let filters =
            FilterChain::new(opts.include, opts.exclude).map_err(|e| anyhow::anyhow!("{e}"))?;

        let jobs = self
            .plan_copy(opts.source, opts.destination, opts.recursive, &filters)
            .await?;

        if jobs.is_empty() {
            debug!("no files to copy");
            return Ok(());
        }

        if opts.dryrun {
            for job in &jobs {
                println!("(dryrun) copy: {}", describe_job(job));
            }
            return Ok(());
        }

        let (progress_sender, progress_reporter) = create_progress_channel(opts.quiet);
        let reporter_handle = tokio::spawn(progress_reporter.run());

        self.execute_jobs(
            &jobs,
            opts.storage_class,
            opts.sse,
            opts.acl,
            opts.quiet,
            &progress_sender,
        )
        .await?;

        drop(progress_sender);
        let _ = reporter_handle.await;

        Ok(())
    }

    /// Execute a move operation (copy + delete source).
    ///
    /// # Errors
    ///
    /// Returns an error if any transfer or delete operation fails.
    #[instrument(skip(self, opts))]
    pub async fn move_files(&self, opts: &CopyOptions<'_>) -> anyhow::Result<()> {
        let filters =
            FilterChain::new(opts.include, opts.exclude).map_err(|e| anyhow::anyhow!("{e}"))?;

        let jobs = self
            .plan_copy(opts.source, opts.destination, opts.recursive, &filters)
            .await?;

        if jobs.is_empty() {
            debug!("no files to move");
            return Ok(());
        }

        if opts.dryrun {
            for job in &jobs {
                println!("(dryrun) move: {}", describe_job(job));
            }
            return Ok(());
        }

        let (progress_sender, progress_reporter) = create_progress_channel(opts.quiet);
        let reporter_handle = tokio::spawn(progress_reporter.run());

        // First copy all files
        self.execute_jobs(
            &jobs,
            opts.storage_class,
            opts.sse,
            opts.acl,
            opts.quiet,
            &progress_sender,
        )
        .await?;

        // Then delete the sources
        for job in &jobs {
            self.delete_source(&job.source, opts.quiet, &progress_sender)
                .await?;
        }

        drop(progress_sender);
        let _ = reporter_handle.await;

        Ok(())
    }

    /// Execute a sync operation.
    ///
    /// # Errors
    ///
    /// Returns an error if listing, comparison, or transfer fails.
    #[instrument(skip(self, opts))]
    pub async fn sync(&self, opts: &SyncOptions<'_>) -> anyhow::Result<()> {
        let filters =
            FilterChain::new(opts.include, opts.exclude).map_err(|e| anyhow::anyhow!("{e}"))?;

        let strategy = if opts.size_only {
            CompareStrategy::SizeOnly
        } else if opts.exact_timestamps {
            CompareStrategy::ExactTimestamps
        } else {
            CompareStrategy::SizeAndTime
        };

        let src_is_s3 = opts.source.starts_with("s3://");
        let dst_is_s3 = opts.destination.starts_with("s3://");

        // Collect source files
        let source_files = self
            .collect_files(opts.source, &filters)
            .await
            .context("failed to list source files")?;

        // Collect destination files
        let dest_files = self
            .collect_files(opts.destination, &filters)
            .await
            .context("failed to list destination files")?;

        // Compute the sync plan
        let plan = compute_sync_plan(&source_files, &dest_files, strategy, opts.delete);

        if plan.to_transfer.is_empty() && plan.to_delete.is_empty() {
            debug!("nothing to sync");
            return Ok(());
        }

        // Convert sync plan to transfer jobs
        let jobs: Vec<TransferJob> = plan
            .to_transfer
            .iter()
            .map(|f| build_sync_job(f, opts.source, opts.destination, src_is_s3, dst_is_s3))
            .collect::<anyhow::Result<Vec<_>>>()?;

        if opts.dryrun {
            for job in &jobs {
                println!("(dryrun) copy: {}", describe_job(job));
            }
            for key in &plan.to_delete {
                println!("(dryrun) delete: {key}");
            }
            return Ok(());
        }

        let (progress_sender, progress_reporter) = create_progress_channel(opts.quiet);
        let reporter_handle = tokio::spawn(progress_reporter.run());

        // Execute transfers
        self.execute_jobs(
            &jobs,
            opts.storage_class,
            opts.sse,
            opts.acl,
            opts.quiet,
            &progress_sender,
        )
        .await?;

        // Execute deletions
        for key in &plan.to_delete {
            if dst_is_s3 {
                let uri = S3Uri::parse(opts.destination).map_err(|e| anyhow::anyhow!("{e}"))?;
                let full_key = format!("{}{key}", uri.key);
                self.client
                    .delete_object()
                    .bucket(&uri.bucket)
                    .key(&full_key)
                    .send()
                    .await
                    .with_context(|| format!("failed to delete s3://{}/{full_key}", uri.bucket))?;
                if !opts.quiet {
                    println!("delete: s3://{}/{full_key}", uri.bucket);
                }
            } else {
                let path = Path::new(opts.destination).join(key);
                tokio::fs::remove_file(&path)
                    .await
                    .with_context(|| format!("failed to delete {}", path.display()))?;
                if !opts.quiet {
                    println!("delete: {}", path.display());
                }
            }
        }

        drop(progress_sender);
        let _ = reporter_handle.await;

        Ok(())
    }

    /// Plan which files need to be copied for a cp operation.
    async fn plan_copy(
        &self,
        source: &str,
        destination: &str,
        recursive: bool,
        filters: &FilterChain,
    ) -> anyhow::Result<Vec<TransferJob>> {
        let src_is_s3 = source.starts_with("s3://");
        let dst_is_s3 = destination.starts_with("s3://");

        match (src_is_s3, dst_is_s3) {
            // Local -> S3
            (false, true) => {
                let dst_uri = S3Uri::parse(destination).map_err(|e| anyhow::anyhow!("{e}"))?;
                self.plan_local_to_s3(source, &dst_uri, recursive, filters)
                    .await
            }
            // S3 -> Local
            (true, false) => {
                let src_uri = S3Uri::parse(source).map_err(|e| anyhow::anyhow!("{e}"))?;
                self.plan_s3_to_local(&src_uri, destination, recursive, filters)
                    .await
            }
            // S3 -> S3
            (true, true) => {
                let src_uri = S3Uri::parse(source).map_err(|e| anyhow::anyhow!("{e}"))?;
                let dst_uri = S3Uri::parse(destination).map_err(|e| anyhow::anyhow!("{e}"))?;
                self.plan_s3_to_s3(&src_uri, &dst_uri, recursive, filters)
                    .await
            }
            // Local -> Local (not supported by s3 cp)
            (false, false) => {
                anyhow::bail!("at least one of source or destination must be an S3 URI")
            }
        }
    }

    /// Plan a local -> S3 copy.
    async fn plan_local_to_s3(
        &self,
        local_path: &str,
        dst_uri: &S3Uri,
        recursive: bool,
        filters: &FilterChain,
    ) -> anyhow::Result<Vec<TransferJob>> {
        let path = Path::new(local_path);

        if path.is_file() {
            // Single file upload
            let metadata = tokio::fs::metadata(path)
                .await
                .with_context(|| format!("failed to read file: {}", path.display()))?;

            let key = if dst_uri.key.is_empty() || dst_uri.key.ends_with('/') {
                let filename = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
                format!("{}{filename}", dst_uri.key)
            } else {
                dst_uri.key.clone()
            };

            Ok(vec![TransferJob {
                source: TransferSource::Local(path.to_path_buf()),
                destination: TransferDestination::S3 {
                    bucket: dst_uri.bucket.clone(),
                    key,
                },
                size: metadata.len(),
            }])
        } else if path.is_dir() {
            if !recursive {
                anyhow::bail!("source is a directory; use --recursive to copy directory contents");
            }

            let base = path.to_path_buf();
            let (tx, mut rx) = mpsc::channel::<FileInfo>(1000);

            walk_local_dir(&base, &tx, filters).await?;
            drop(tx);

            let mut files = Vec::new();
            while let Some(info) = rx.recv().await {
                files.push(info);
            }

            let prefix = &dst_uri.key;
            let jobs = files
                .into_iter()
                .map(|info| {
                    let key = if prefix.is_empty() {
                        info.relative_key.clone()
                    } else if prefix.ends_with('/') {
                        format!("{prefix}{}", info.relative_key)
                    } else {
                        format!("{prefix}/{}", info.relative_key)
                    };

                    TransferJob {
                        source: TransferSource::Local(base.join(&info.relative_key)),
                        destination: TransferDestination::S3 {
                            bucket: dst_uri.bucket.clone(),
                            key,
                        },
                        size: info.size,
                    }
                })
                .collect();

            Ok(jobs)
        } else {
            anyhow::bail!("source path does not exist: {local_path}");
        }
    }

    /// Plan an S3 -> local copy.
    async fn plan_s3_to_local(
        &self,
        src_uri: &S3Uri,
        local_path: &str,
        recursive: bool,
        filters: &FilterChain,
    ) -> anyhow::Result<Vec<TransferJob>> {
        let dest = Path::new(local_path);

        if !recursive && !src_uri.is_prefix() && !src_uri.key.is_empty() {
            // Single object download
            let info = head_s3_object(&self.client, &src_uri.bucket, &src_uri.key).await?;

            let local_file = if dest.is_dir() || local_path.ends_with('/') {
                let filename = src_uri.key.rsplit('/').next().unwrap_or(&src_uri.key);
                dest.join(filename)
            } else {
                dest.to_path_buf()
            };

            Ok(vec![TransferJob {
                source: TransferSource::S3 {
                    bucket: src_uri.bucket.clone(),
                    key: src_uri.key.clone(),
                },
                destination: TransferDestination::Local(local_file),
                size: info.size,
            }])
        } else {
            if !recursive {
                anyhow::bail!(
                    "source is a prefix; use --recursive to copy all objects under the prefix"
                );
            }

            // List all objects under the prefix
            let (tx, mut rx) = mpsc::channel(1000);
            let client = self.client.clone();
            let bucket = src_uri.bucket.clone();
            let prefix = src_uri.key.clone();

            list_s3_prefix(&client, &bucket, &prefix, &tx, filters).await?;
            drop(tx);

            let mut jobs = Vec::new();
            while let Some(info) = rx.recv().await {
                let local_file = PathBuf::from(local_path).join(&info.relative_key);
                jobs.push(TransferJob {
                    source: TransferSource::S3 {
                        bucket: bucket.clone(),
                        key: format!("{prefix}{}", info.relative_key),
                    },
                    destination: TransferDestination::Local(local_file),
                    size: info.size,
                });
            }

            Ok(jobs)
        }
    }

    /// Plan an S3 -> S3 copy.
    async fn plan_s3_to_s3(
        &self,
        src_uri: &S3Uri,
        dst_uri: &S3Uri,
        recursive: bool,
        filters: &FilterChain,
    ) -> anyhow::Result<Vec<TransferJob>> {
        if !recursive && !src_uri.is_prefix() && !src_uri.key.is_empty() {
            // Single object copy
            let info = head_s3_object(&self.client, &src_uri.bucket, &src_uri.key).await?;

            let key = if dst_uri.key.is_empty() || dst_uri.key.ends_with('/') {
                let filename = src_uri.key.rsplit('/').next().unwrap_or(&src_uri.key);
                format!("{}{filename}", dst_uri.key)
            } else {
                dst_uri.key.clone()
            };

            Ok(vec![TransferJob {
                source: TransferSource::S3 {
                    bucket: src_uri.bucket.clone(),
                    key: src_uri.key.clone(),
                },
                destination: TransferDestination::S3 {
                    bucket: dst_uri.bucket.clone(),
                    key,
                },
                size: info.size,
            }])
        } else {
            if !recursive {
                anyhow::bail!(
                    "source is a prefix; use --recursive to copy all objects under the prefix"
                );
            }

            let (tx, mut rx) = mpsc::channel(1000);
            list_s3_prefix(&self.client, &src_uri.bucket, &src_uri.key, &tx, filters).await?;
            drop(tx);

            let prefix = &dst_uri.key;
            let mut jobs = Vec::new();
            while let Some(info) = rx.recv().await {
                let dst_key = if prefix.is_empty() {
                    info.relative_key.clone()
                } else if prefix.ends_with('/') {
                    format!("{prefix}{}", info.relative_key)
                } else {
                    format!("{prefix}/{}", info.relative_key)
                };

                jobs.push(TransferJob {
                    source: TransferSource::S3 {
                        bucket: src_uri.bucket.clone(),
                        key: format!("{}{}", src_uri.key, info.relative_key),
                    },
                    destination: TransferDestination::S3 {
                        bucket: dst_uri.bucket.clone(),
                        key: dst_key,
                    },
                    size: info.size,
                });
            }

            Ok(jobs)
        }
    }

    /// Execute a batch of transfer jobs with concurrency control.
    async fn execute_jobs(
        &self,
        jobs: &[TransferJob],
        storage_class: Option<&str>,
        sse: Option<&str>,
        acl: Option<&str>,
        quiet: bool,
        progress: &ProgressSender,
    ) -> anyhow::Result<()> {
        let mut task_set = JoinSet::new();
        let mut next_job = 0;

        while next_job < jobs.len() || !task_set.is_empty() {
            while next_job < jobs.len() && task_set.len() < self.config.max_concurrency {
                let job = jobs[next_job].clone();
                let client = self.client.clone();
                let config = self.config.clone();
                let progress = progress.clone();
                let storage_class = storage_class.map(String::from);
                let sse = sse.map(String::from);
                let acl = acl.map(String::from);

                task_set.spawn(async move {
                    let result = execute_single_job(
                        &client,
                        &config,
                        &job,
                        storage_class.as_deref(),
                        sse.as_deref(),
                        acl.as_deref(),
                        &progress,
                    )
                    .await;

                    if !quiet && result.is_ok() {
                        println!("copy: {}", describe_job(&job));
                    }

                    result
                });

                next_job += 1;
            }

            if let Some(result) = task_set.join_next().await {
                result.context("transfer task panicked")??;
            }
        }

        Ok(())
    }

    /// Delete the source of a transfer (for move operations).
    async fn delete_source(
        &self,
        source: &TransferSource,
        quiet: bool,
        _progress: &ProgressSender,
    ) -> anyhow::Result<()> {
        match source {
            TransferSource::Local(path) => {
                tokio::fs::remove_file(path)
                    .await
                    .with_context(|| format!("failed to delete source: {}", path.display()))?;
                if !quiet {
                    println!("delete: {}", path.display());
                }
            }
            TransferSource::S3 { bucket, key } => {
                self.client
                    .delete_object()
                    .bucket(bucket)
                    .key(key)
                    .send()
                    .await
                    .with_context(|| format!("failed to delete source: s3://{bucket}/{key}"))?;
                if !quiet {
                    println!("delete: s3://{bucket}/{key}");
                }
            }
        }
        Ok(())
    }

    /// Collect all files from a source path (local or S3).
    async fn collect_files(
        &self,
        path: &str,
        filters: &FilterChain,
    ) -> anyhow::Result<Vec<FileInfo>> {
        let (tx, mut rx) = mpsc::channel(1000);

        if path.starts_with("s3://") {
            let uri = S3Uri::parse(path).map_err(|e| anyhow::anyhow!("{e}"))?;
            list_s3_prefix(&self.client, &uri.bucket, &uri.key, &tx, filters).await?;
        } else {
            walk_local_dir(Path::new(path), &tx, filters).await?;
        }
        drop(tx);

        let mut files = Vec::new();
        while let Some(info) = rx.recv().await {
            files.push(info);
        }
        Ok(files)
    }
}

/// Execute a single transfer job.
async fn execute_single_job(
    client: &Client,
    config: &TransferConfig,
    job: &TransferJob,
    storage_class: Option<&str>,
    sse: Option<&str>,
    acl: Option<&str>,
    progress: &ProgressSender,
) -> anyhow::Result<()> {
    match (&job.source, &job.destination) {
        // Local -> S3 (upload)
        (TransferSource::Local(local_path), TransferDestination::S3 { bucket, key }) => {
            upload_file(
                client,
                config,
                local_path,
                bucket,
                key,
                storage_class,
                sse,
                acl,
                progress,
            )
            .await
        }
        // S3 -> Local (download)
        (TransferSource::S3 { bucket, key }, TransferDestination::Local(local_path)) => {
            download_file(client, config, bucket, key, local_path, progress).await
        }
        // S3 -> S3 (server-side copy)
        (
            TransferSource::S3 {
                bucket: src_bucket,
                key: src_key,
            },
            TransferDestination::S3 {
                bucket: dst_bucket,
                key: dst_key,
            },
        ) => {
            let copy_source = format!("{src_bucket}/{src_key}");
            let id = progress.next_id();
            progress.send(ProgressEvent::Started {
                id,
                description: format!(
                    "copy: s3://{src_bucket}/{src_key} to s3://{dst_bucket}/{dst_key}"
                ),
                total_bytes: 0,
            });

            let mut req = client
                .copy_object()
                .bucket(dst_bucket)
                .key(dst_key)
                .copy_source(&copy_source);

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
                .with_context(|| format!("CopyObject failed for {copy_source}"))?;

            progress.send(ProgressEvent::Completed { id });
            Ok(())
        }
        // Local -> Local (shouldn't happen)
        (TransferSource::Local(_), TransferDestination::Local(_)) => {
            anyhow::bail!("local to local copy is not supported")
        }
    }
}

/// Build a transfer job from a sync plan file info entry.
fn build_sync_job(
    file: &FileInfo,
    source: &str,
    destination: &str,
    src_is_s3: bool,
    dst_is_s3: bool,
) -> anyhow::Result<TransferJob> {
    let src = if src_is_s3 {
        let uri = S3Uri::parse(source).map_err(|e| anyhow::anyhow!("{e}"))?;
        TransferSource::S3 {
            bucket: uri.bucket,
            key: format!("{}{}", uri.key, file.relative_key),
        }
    } else {
        TransferSource::Local(PathBuf::from(source).join(&file.relative_key))
    };

    let dst = if dst_is_s3 {
        let uri = S3Uri::parse(destination).map_err(|e| anyhow::anyhow!("{e}"))?;
        TransferDestination::S3 {
            bucket: uri.bucket,
            key: format!("{}{}", uri.key, file.relative_key),
        }
    } else {
        TransferDestination::Local(PathBuf::from(destination).join(&file.relative_key))
    };

    Ok(TransferJob {
        source: src,
        destination: dst,
        size: file.size,
    })
}

/// Produce a human-readable description of a transfer job.
fn describe_job(job: &TransferJob) -> String {
    let src = match &job.source {
        TransferSource::Local(p) => p.display().to_string(),
        TransferSource::S3 { bucket, key } => format!("s3://{bucket}/{key}"),
    };
    let dst = match &job.destination {
        TransferDestination::Local(p) => p.display().to_string(),
        TransferDestination::S3 { bucket, key } => format!("s3://{bucket}/{key}"),
    };
    format!("{src} to {dst}")
}
