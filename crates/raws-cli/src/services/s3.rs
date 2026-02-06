//! S3 high-level command handlers.
//!
//! Implements the `raws s3` subcommands (ls, cp, sync, mv, rm, mb, rb, presign).

use std::io::Write;

use anyhow::{Context, Result};
use raws_core::AwsContext;
use raws_s3::transfer::{CopyOptions, SyncOptions};
use raws_s3::{TransferConfig, TransferManager};
use tracing::debug;

use crate::cli::S3Command;

/// Handle S3 high-level subcommands.
#[allow(clippy::too_many_lines)] // Dispatch table matches all S3 subcommand variants.
pub async fn handle(ctx: &AwsContext, command: &S3Command) -> Result<()> {
    match command {
        S3Command::Ls {
            s3_uri,
            recursive,
            human_readable,
            summarize,
        } => {
            ls(
                ctx,
                s3_uri.as_deref(),
                *recursive,
                *human_readable,
                *summarize,
            )
            .await
        }
        S3Command::Mb { s3_uri } => mb(ctx, s3_uri).await,
        S3Command::Rb { s3_uri, force } => rb(ctx, s3_uri, *force).await,
        S3Command::Presign { s3_uri, expires_in } => presign(ctx, s3_uri, *expires_in).await,
        S3Command::Cp {
            source,
            destination,
            recursive,
            exclude,
            include,
            quiet,
            storage_class,
            sse,
            acl,
            dryrun,
        } => {
            cp(
                ctx,
                source,
                destination,
                *recursive,
                *dryrun,
                *quiet,
                include,
                exclude,
                storage_class.as_deref(),
                sse.as_deref(),
                acl.as_deref(),
            )
            .await
        }
        S3Command::Mv {
            source,
            destination,
            recursive,
            exclude,
            include,
            quiet,
            dryrun,
        } => {
            mv(
                ctx,
                source,
                destination,
                *recursive,
                *dryrun,
                *quiet,
                include,
                exclude,
            )
            .await
        }
        S3Command::Rm {
            s3_uri,
            recursive,
            dryrun,
            quiet,
            ..
        } => rm(ctx, s3_uri, *recursive, *dryrun, *quiet).await,
        S3Command::Sync {
            source,
            destination,
            delete,
            exclude,
            include,
            quiet,
            size_only,
            exact_timestamps,
            dryrun,
            storage_class,
            sse,
            acl,
        } => {
            sync(
                ctx,
                source,
                destination,
                *delete,
                *size_only,
                *exact_timestamps,
                *dryrun,
                *quiet,
                include,
                exclude,
                storage_class.as_deref(),
                sse.as_deref(),
                acl.as_deref(),
            )
            .await
        }
    }
}

async fn ls(
    ctx: &AwsContext,
    s3_uri: Option<&str>,
    recursive: bool,
    human_readable: bool,
    summarize: bool,
) -> Result<()> {
    debug!(?s3_uri, recursive, "executing s3 ls");

    let s3_client = aws_sdk_s3::Client::new(ctx.sdk_config());

    match s3_uri {
        None => {
            // List all buckets
            let resp = s3_client
                .list_buckets()
                .send()
                .await
                .context("failed to list buckets")?;

            let mut stdout = std::io::stdout().lock();
            for bucket in resp.buckets() {
                let name = bucket.name().unwrap_or_default();
                let date = bucket
                    .creation_date()
                    .map(std::string::ToString::to_string)
                    .unwrap_or_default();
                writeln!(stdout, "{date} {name}")?;
            }
            if summarize {
                writeln!(stdout, "\nTotal Buckets: {}", resp.buckets().len())?;
            }
        }
        Some(uri) => {
            let parsed = raws_s3::uri::S3Uri::parse(uri).map_err(|e| anyhow::anyhow!("{e}"))?;

            list_objects(&s3_client, &parsed, recursive, human_readable, summarize).await?;
        }
    }

    Ok(())
}

async fn list_objects(
    client: &aws_sdk_s3::Client,
    uri: &raws_s3::uri::S3Uri,
    recursive: bool,
    human_readable: bool,
    summarize: bool,
) -> Result<()> {
    let prefix = if uri.key.is_empty() {
        None
    } else {
        Some(uri.key.as_str())
    };
    let delimiter = if recursive { None } else { Some("/") };

    let mut continuation_token: Option<String> = None;
    let mut total_size: u64 = 0;
    let mut total_objects: u64 = 0;
    let mut stdout = std::io::stdout().lock();

    loop {
        let mut builder = client.list_objects_v2().bucket(&uri.bucket);

        if let Some(p) = prefix {
            builder = builder.prefix(p);
        }
        if let Some(d) = delimiter {
            builder = builder.delimiter(d);
        }
        if let Some(ref token) = continuation_token {
            builder = builder.continuation_token(token);
        }

        let resp = builder.send().await.context("failed to list objects")?;

        // Print common prefixes (directories)
        for prefix in resp.common_prefixes() {
            let p = prefix.prefix().unwrap_or_default();
            writeln!(stdout, "                           PRE {p}")?;
        }

        // Print objects
        for object in resp.contents() {
            let key = object.key().unwrap_or_default();
            let size = object.size().unwrap_or_default();
            let last_modified = object
                .last_modified()
                .map(std::string::ToString::to_string)
                .unwrap_or_default();

            #[allow(clippy::cast_sign_loss)]
            let size_u64 = size as u64;
            let size_str = if human_readable {
                format_human_readable_size(size_u64)
            } else {
                format!("{size:>10}")
            };

            writeln!(stdout, "{last_modified} {size_str} {key}")?;

            total_size += size_u64;
            total_objects += 1;
        }

        if resp.is_truncated() == Some(true) {
            continuation_token = resp.next_continuation_token().map(String::from);
        } else {
            break;
        }
    }

    if summarize {
        let size_str = if human_readable {
            format_human_readable_size(total_size)
        } else {
            total_size.to_string()
        };
        writeln!(stdout, "\nTotal Objects: {total_objects}")?;
        writeln!(stdout, "   Total Size: {size_str}")?;
    }

    Ok(())
}

fn format_human_readable_size(bytes: u64) -> String {
    const UNITS: &[&str] = &["B", "KiB", "MiB", "GiB", "TiB", "PiB"];
    // Precision loss is acceptable for human-readable size display.
    #[allow(clippy::cast_precision_loss)]
    let mut size = bytes as f64;
    for unit in UNITS {
        if size < 1024.0 {
            return format!("{size:.1} {unit}");
        }
        size /= 1024.0;
    }
    format!("{size:.1} EiB")
}

async fn mb(ctx: &AwsContext, s3_uri: &str) -> Result<()> {
    debug!(s3_uri, "executing s3 mb");
    let parsed = raws_s3::uri::S3Uri::parse(s3_uri).map_err(|e| anyhow::anyhow!("{e}"))?;
    let client = aws_sdk_s3::Client::new(ctx.sdk_config());

    client
        .create_bucket()
        .bucket(&parsed.bucket)
        .send()
        .await
        .context("failed to create bucket")?;

    println!("make_bucket: {s3_uri}");
    Ok(())
}

async fn rb(ctx: &AwsContext, s3_uri: &str, force: bool) -> Result<()> {
    debug!(s3_uri, force, "executing s3 rb");
    let parsed = raws_s3::uri::S3Uri::parse(s3_uri).map_err(|e| anyhow::anyhow!("{e}"))?;
    let client = aws_sdk_s3::Client::new(ctx.sdk_config());

    if force {
        // Delete all objects first
        let mut continuation_token: Option<String> = None;
        loop {
            let mut builder = client.list_objects_v2().bucket(&parsed.bucket);
            if let Some(ref token) = continuation_token {
                builder = builder.continuation_token(token);
            }
            let resp = builder
                .send()
                .await
                .context("failed to list objects for force delete")?;

            for object in resp.contents() {
                if let Some(key) = object.key() {
                    client
                        .delete_object()
                        .bucket(&parsed.bucket)
                        .key(key)
                        .send()
                        .await
                        .context("failed to delete object")?;
                }
            }

            if resp.is_truncated() == Some(true) {
                continuation_token = resp.next_continuation_token().map(String::from);
            } else {
                break;
            }
        }
    }

    client
        .delete_bucket()
        .bucket(&parsed.bucket)
        .send()
        .await
        .context("failed to delete bucket")?;

    println!("remove_bucket: {s3_uri}");
    Ok(())
}

async fn presign(ctx: &AwsContext, s3_uri: &str, expires_in: u64) -> Result<()> {
    debug!(s3_uri, expires_in, "executing s3 presign");
    let parsed = raws_s3::uri::S3Uri::parse(s3_uri).map_err(|e| anyhow::anyhow!("{e}"))?;
    let client = aws_sdk_s3::Client::new(ctx.sdk_config());

    let presigning_config = aws_sdk_s3::presigning::PresigningConfig::builder()
        .expires_in(std::time::Duration::from_secs(expires_in))
        .build()
        .context("failed to build presigning config")?;

    let presigned = client
        .get_object()
        .bucket(&parsed.bucket)
        .key(&parsed.key)
        .presigned(presigning_config)
        .await
        .context("failed to generate presigned URL")?;

    println!("{}", presigned.uri());
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn cp(
    ctx: &AwsContext,
    source: &str,
    destination: &str,
    recursive: bool,
    dryrun: bool,
    quiet: bool,
    include: &[String],
    exclude: &[String],
    storage_class: Option<&str>,
    sse: Option<&str>,
    acl: Option<&str>,
) -> Result<()> {
    debug!(source, destination, recursive, dryrun, "executing s3 cp");

    let s3_client = aws_sdk_s3::Client::new(ctx.sdk_config());
    let manager = TransferManager::new(s3_client, TransferConfig::default());

    let opts = CopyOptions {
        source,
        destination,
        recursive,
        dryrun,
        quiet,
        include,
        exclude,
        storage_class,
        sse,
        acl,
    };

    manager.copy(&opts).await
}

#[allow(clippy::too_many_arguments)]
async fn mv(
    ctx: &AwsContext,
    source: &str,
    destination: &str,
    recursive: bool,
    dryrun: bool,
    quiet: bool,
    include: &[String],
    exclude: &[String],
) -> Result<()> {
    debug!(source, destination, recursive, dryrun, "executing s3 mv");

    let s3_client = aws_sdk_s3::Client::new(ctx.sdk_config());
    let manager = TransferManager::new(s3_client, TransferConfig::default());

    let opts = CopyOptions {
        source,
        destination,
        recursive,
        dryrun,
        quiet,
        include,
        exclude,
        storage_class: None,
        sse: None,
        acl: None,
    };

    manager.move_files(&opts).await
}

async fn rm(
    ctx: &AwsContext,
    s3_uri: &str,
    recursive: bool,
    dryrun: bool,
    quiet: bool,
) -> Result<()> {
    debug!(s3_uri, recursive, dryrun, "executing s3 rm");
    let parsed = raws_s3::uri::S3Uri::parse(s3_uri).map_err(|e| anyhow::anyhow!("{e}"))?;
    let client = aws_sdk_s3::Client::new(ctx.sdk_config());

    if recursive {
        let mut continuation_token: Option<String> = None;
        loop {
            let mut builder = client.list_objects_v2().bucket(&parsed.bucket);
            if !parsed.key.is_empty() {
                builder = builder.prefix(&parsed.key);
            }
            if let Some(ref token) = continuation_token {
                builder = builder.continuation_token(token);
            }

            let resp = builder.send().await.context("failed to list objects")?;

            for object in resp.contents() {
                if let Some(key) = object.key() {
                    if dryrun {
                        println!("(dryrun) delete: s3://{}/{key}", parsed.bucket);
                    } else {
                        client
                            .delete_object()
                            .bucket(&parsed.bucket)
                            .key(key)
                            .send()
                            .await
                            .context("failed to delete object")?;
                        if !quiet {
                            println!("delete: s3://{}/{key}", parsed.bucket);
                        }
                    }
                }
            }

            if resp.is_truncated() == Some(true) {
                continuation_token = resp.next_continuation_token().map(String::from);
            } else {
                break;
            }
        }
    } else if dryrun {
        println!("(dryrun) delete: {s3_uri}");
    } else {
        client
            .delete_object()
            .bucket(&parsed.bucket)
            .key(&parsed.key)
            .send()
            .await
            .context("failed to delete object")?;
        if !quiet {
            println!("delete: {s3_uri}");
        }
    }

    Ok(())
}

#[allow(clippy::too_many_arguments, clippy::fn_params_excessive_bools)]
async fn sync(
    ctx: &AwsContext,
    source: &str,
    destination: &str,
    delete: bool,
    size_only: bool,
    exact_timestamps: bool,
    dryrun: bool,
    quiet: bool,
    include: &[String],
    exclude: &[String],
    storage_class: Option<&str>,
    sse: Option<&str>,
    acl: Option<&str>,
) -> Result<()> {
    debug!(
        source,
        destination, delete, size_only, dryrun, "executing s3 sync"
    );

    let s3_client = aws_sdk_s3::Client::new(ctx.sdk_config());
    let manager = TransferManager::new(s3_client, TransferConfig::default());

    let opts = SyncOptions {
        source,
        destination,
        delete,
        size_only,
        exact_timestamps,
        dryrun,
        quiet,
        include,
        exclude,
        storage_class,
        sse,
        acl,
    };

    manager.sync(&opts).await
}
