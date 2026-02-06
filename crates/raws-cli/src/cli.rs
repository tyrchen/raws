//! CLI argument definitions using clap.
//!
//! Uses a hybrid approach: global args are parsed with derive macros,
//! while service/operation subcommands are built dynamically from both
//! hand-written and code-generated service definitions.

use clap::{Command, CommandFactory, Parser, Subcommand};
use raws_core::types::OutputFormat;

/// raws - A Rust-native replacement for the AWS CLI.
#[derive(Debug, Parser)]
#[command(
    name = "raws",
    version,
    about = "A fast, Rust-native AWS CLI replacement",
    long_about = "raws is a drop-in replacement for the AWS CLI, written in Rust \
                  for maximum performance. It provides the same command interface \
                  as `aws` with significantly faster startup and execution times."
)]
#[allow(clippy::struct_field_names, clippy::struct_excessive_bools)]
pub struct Cli {
    /// The AWS region to use.
    #[arg(long, global = true, env = "AWS_DEFAULT_REGION")]
    pub region: Option<String>,

    /// The AWS profile to use from your config file.
    #[arg(long, global = true, env = "AWS_PROFILE")]
    pub profile: Option<String>,

    /// The output format: json, text, table, or yaml.
    #[arg(long, global = true, value_parser = parse_output_format)]
    pub output: Option<OutputFormat>,

    /// A `JMESPath` query to filter the output.
    #[arg(long, global = true)]
    pub query: Option<String>,

    /// Override the default endpoint URL for AWS service calls.
    #[arg(long, global = true)]
    pub endpoint_url: Option<String>,

    /// Disable automatic pagination.
    #[arg(long, global = true)]
    pub no_paginate: bool,

    /// Do not sign requests. Credentials will not be loaded.
    #[arg(long, global = true)]
    pub no_sign_request: bool,

    /// Do not verify SSL certificates.
    #[arg(long, global = true)]
    pub no_verify_ssl: bool,

    /// Turn on debug logging.
    #[arg(long, global = true)]
    pub debug: bool,

    /// Disable the CLI output pager.
    #[arg(long, global = true)]
    pub no_cli_pager: bool,

    /// The CA certificate bundle to use for SSL verification.
    #[arg(long, global = true)]
    pub ca_bundle: Option<String>,

    /// Read timeout on the client socket (seconds).
    #[arg(long, global = true)]
    pub cli_read_timeout: Option<u64>,

    /// Connection timeout (seconds).
    #[arg(long, global = true)]
    pub cli_connect_timeout: Option<u64>,

    /// The AWS service command to execute.
    #[command(subcommand)]
    pub command: ServiceCommand,
}

/// Top-level service commands.
///
/// This enum includes hand-written commands (s3, configure, ecr, eks, logs,
/// lambda, cloudformation, ssm, completions) and a catch-all variant for
/// generated services dispatched at runtime.
#[derive(Debug, Subcommand)]
pub enum ServiceCommand {
    /// Amazon S3 high-level commands (cp, sync, mv, ls, rm, etc.).
    S3 {
        #[command(subcommand)]
        command: S3Command,
    },
    /// Amazon Elastic Container Registry commands.
    Ecr {
        #[command(subcommand)]
        command: EcrCommand,
    },
    /// Amazon Elastic Kubernetes Service commands.
    Eks {
        #[command(subcommand)]
        command: EksCommand,
    },
    /// Amazon `CloudWatch` Logs commands.
    Logs {
        #[command(subcommand)]
        command: LogsCommand,
    },
    /// AWS Lambda commands.
    Lambda {
        #[command(subcommand)]
        command: LambdaCommand,
    },
    /// AWS `CloudFormation` commands.
    Cloudformation {
        #[command(subcommand)]
        command: CloudFormationCommand,
    },
    /// AWS Systems Manager commands.
    Ssm {
        #[command(subcommand)]
        command: SsmCommand,
    },
    /// Shell completion generation.
    Completions {
        /// Shell to generate completions for.
        #[arg(value_enum)]
        shell: clap_complete::Shell,
    },
    /// Manage AWS CLI configuration.
    Configure {
        #[command(subcommand)]
        command: Option<ConfigureCommand>,
    },
}

/// S3 high-level subcommands.
#[derive(Debug, Subcommand)]
pub enum S3Command {
    /// List S3 objects and common prefixes, or list all S3 buckets.
    Ls {
        /// S3 URI to list. If omitted, lists all buckets.
        s3_uri: Option<String>,
        /// Displays results recursively (no directory grouping).
        #[arg(long)]
        recursive: bool,
        /// Displays results in human-readable format.
        #[arg(long)]
        human_readable: bool,
        /// Displays file sizes in total.
        #[arg(long)]
        summarize: bool,
    },
    /// Copy files to/from S3.
    Cp {
        /// Source path (local path or `s3://bucket/key`).
        source: String,
        /// Destination path (local path or `s3://bucket/key`).
        destination: String,
        /// Recursively copy directories/prefixes.
        #[arg(long)]
        recursive: bool,
        /// Do not include files matching this pattern.
        #[arg(long)]
        exclude: Vec<String>,
        /// Include only files matching this pattern.
        #[arg(long)]
        include: Vec<String>,
        /// Do not display progress.
        #[arg(long)]
        quiet: bool,
        /// Specify the storage class for the destination object.
        #[arg(long)]
        storage_class: Option<String>,
        /// Specify server-side encryption for the destination object.
        #[arg(long)]
        sse: Option<String>,
        /// Specify the ACL for the destination object.
        #[arg(long)]
        acl: Option<String>,
        /// Show what would be copied without actually copying.
        #[arg(long)]
        dryrun: bool,
    },
    /// Synchronize directories and S3 prefixes.
    Sync {
        /// Source path (local path or `s3://bucket/prefix`).
        source: String,
        /// Destination path (local path or `s3://bucket/prefix`).
        destination: String,
        /// Delete files in destination that don't exist in source.
        #[arg(long)]
        delete: bool,
        /// Do not include files matching this pattern.
        #[arg(long)]
        exclude: Vec<String>,
        /// Include only files matching this pattern.
        #[arg(long)]
        include: Vec<String>,
        /// Do not display progress.
        #[arg(long)]
        quiet: bool,
        /// Compare sizes only (skip timestamp check).
        #[arg(long)]
        size_only: bool,
        /// Compare timestamps only.
        #[arg(long)]
        exact_timestamps: bool,
        /// Show what would be synced without actually syncing.
        #[arg(long)]
        dryrun: bool,
        /// Specify the storage class for destination objects.
        #[arg(long)]
        storage_class: Option<String>,
        /// Specify server-side encryption.
        #[arg(long)]
        sse: Option<String>,
        /// Specify the ACL for destination objects.
        #[arg(long)]
        acl: Option<String>,
    },
    /// Move files between local filesystem and S3, or between S3 locations.
    Mv {
        /// Source path (local path or `s3://bucket/key`).
        source: String,
        /// Destination path (local path or `s3://bucket/key`).
        destination: String,
        /// Recursively move directories/prefixes.
        #[arg(long)]
        recursive: bool,
        /// Do not include files matching this pattern.
        #[arg(long)]
        exclude: Vec<String>,
        /// Include only files matching this pattern.
        #[arg(long)]
        include: Vec<String>,
        /// Do not display progress.
        #[arg(long)]
        quiet: bool,
        /// Show what would be moved without actually moving.
        #[arg(long)]
        dryrun: bool,
    },
    /// Delete S3 objects.
    Rm {
        /// S3 URI to delete (`s3://bucket/key`).
        s3_uri: String,
        /// Recursively delete all objects under the prefix.
        #[arg(long)]
        recursive: bool,
        /// Do not include files matching this pattern.
        #[arg(long)]
        exclude: Vec<String>,
        /// Include only files matching this pattern.
        #[arg(long)]
        include: Vec<String>,
        /// Do not display progress.
        #[arg(long)]
        quiet: bool,
        /// Show what would be deleted without actually deleting.
        #[arg(long)]
        dryrun: bool,
    },
    /// Create an S3 bucket.
    Mb {
        /// S3 URI for the new bucket (`s3://bucket-name`).
        s3_uri: String,
    },
    /// Remove an S3 bucket.
    Rb {
        /// S3 URI of the bucket to remove (`s3://bucket-name`).
        s3_uri: String,
        /// Remove the bucket and all its contents.
        #[arg(long)]
        force: bool,
    },
    /// Generate a presigned URL for an S3 object.
    Presign {
        /// S3 URI of the object (`s3://bucket/key`).
        s3_uri: String,
        /// Number of seconds until the presigned URL expires (default 3600).
        #[arg(long, default_value = "3600")]
        expires_in: u64,
    },
}

/// Configure subcommands.
#[derive(Debug, Subcommand)]
pub enum ConfigureCommand {
    /// Get a configuration value.
    Get {
        /// The configuration variable name (e.g., "region", "output").
        varname: String,
    },
    /// Set a configuration value.
    Set {
        /// The configuration variable name.
        varname: String,
        /// The value to set.
        value: String,
    },
    /// List all configuration variables.
    List,
}

/// ECR subcommands.
#[derive(Debug, Subcommand)]
pub enum EcrCommand {
    /// Get an authorization token to authenticate to an ECR registry.
    ///
    /// Outputs a password that can be used with `docker login`.
    GetLoginPassword,
}

/// EKS subcommands.
#[derive(Debug, Subcommand)]
pub enum EksCommand {
    /// Update the kubeconfig file to access an EKS cluster.
    UpdateKubeconfig {
        /// The name of the EKS cluster.
        #[arg(long)]
        name: String,
        /// Override the kubeconfig file path.
        #[arg(long)]
        kubeconfig: Option<String>,
        /// Override the context name.
        #[arg(long)]
        alias: Option<String>,
        /// IAM role ARN to assume for cluster access.
        #[arg(long)]
        role_arn: Option<String>,
        /// Print the kubeconfig without writing it.
        #[arg(long)]
        dry_run: bool,
    },
}

/// `CloudWatch` Logs subcommands.
#[derive(Debug, Subcommand)]
pub enum LogsCommand {
    /// Tail log events from a `CloudWatch` Logs log group.
    Tail {
        /// The log group name or ARN.
        log_group: String,
        /// Follow mode: continuously poll for new events.
        #[arg(long)]
        follow: bool,
        /// How far back to start (e.g., "10m", "1h", "1d").
        #[arg(long, default_value = "10m")]
        since: String,
        /// Filter pattern for log events.
        #[arg(long)]
        filter_pattern: Option<String>,
        /// Output format: "short" or "detailed".
        #[arg(long, default_value = "short")]
        format: String,
    },
}

/// Lambda subcommands.
#[derive(Debug, Subcommand)]
pub enum LambdaCommand {
    /// Invoke a Lambda function.
    Invoke {
        /// The function name, ARN, or partial ARN.
        #[arg(long)]
        function_name: String,
        /// JSON payload (inline or `file://path`).
        #[arg(long)]
        payload: Option<String>,
        /// Output file path for the function response.
        outfile: String,
        /// Invocation type: `RequestResponse`, Event, or `DryRun`.
        #[arg(long)]
        invocation_type: Option<String>,
        /// Log type: None or Tail.
        #[arg(long)]
        log_type: Option<String>,
        /// Function version or alias.
        #[arg(long)]
        qualifier: Option<String>,
    },
}

/// `CloudFormation` subcommands.
#[derive(Debug, Subcommand)]
pub enum CloudFormationCommand {
    /// Deploy a `CloudFormation` stack using change sets.
    Deploy {
        /// Path to the `CloudFormation` template file.
        #[arg(long)]
        template_file: String,
        /// Stack name.
        #[arg(long)]
        stack_name: String,
        /// Parameter overrides as Key=Value pairs.
        #[arg(long, num_args = 0..)]
        parameter_overrides: Vec<String>,
        /// Capabilities to acknowledge (e.g., `CAPABILITY_IAM`).
        #[arg(long, num_args = 0..)]
        capabilities: Vec<String>,
        /// Tags as Key=Value pairs.
        #[arg(long, num_args = 0..)]
        tags: Vec<String>,
        /// IAM role ARN for `CloudFormation` to assume.
        #[arg(long)]
        role_arn: Option<String>,
        /// Do not execute the change set.
        #[arg(long)]
        no_execute_changeset: bool,
        /// Fail if no changes are detected.
        #[arg(long)]
        fail_on_empty_changeset: bool,
    },
}

/// SSM subcommands.
#[derive(Debug, Subcommand)]
pub enum SsmCommand {
    /// Start an interactive session with a managed node.
    ///
    /// Requires the Session Manager Plugin to be installed.
    StartSession {
        /// EC2 instance ID or managed node ID.
        #[arg(long)]
        target: String,
        /// Session document to use.
        #[arg(long)]
        document_name: Option<String>,
        /// Reason for the session (for audit logging).
        #[arg(long)]
        reason: Option<String>,
    },
}

/// Build the full clap `Command` with all hand-written and generated subcommands.
///
/// This is used instead of `Cli::parse()` to combine derive-based parsing
/// with dynamically-generated service subcommands.
pub fn build_cli() -> Command {
    let base = Cli::command();

    // Add all generated service commands.
    let mut cmd = base;
    for svc_cmd in crate::generated::all_service_commands() {
        cmd = cmd.subcommand(svc_cmd);
    }

    cmd
}

/// Parse output format from string.
fn parse_output_format(s: &str) -> Result<OutputFormat, String> {
    s.parse()
}
