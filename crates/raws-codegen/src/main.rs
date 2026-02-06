//! Code generator for raws CLI service bindings.
//!
//! Reads botocore service model JSON files and generates Rust modules
//! with clap argument definitions and SDK dispatch code.
//!
//! # Usage
//!
//! ```sh
//! raws-codegen --models-dir codegen/models --output-dir crates/raws-cli/src/generated
//! ```

mod emitter;
mod model;
mod service;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::Parser;
use tracing::{error, info, warn};

use emitter::CodeEmitter;

/// Code generator for raws CLI service bindings.
#[derive(Debug, Parser)]
#[command(name = "raws-codegen", version, about)]
struct Cli {
    /// Path to the botocore models directory.
    #[arg(long, default_value = "codegen/models")]
    models_dir: PathBuf,

    /// Output directory for generated Rust files.
    #[arg(long, default_value = "crates/raws-cli/src/generated")]
    output_dir: PathBuf,

    /// Generate only specific services (comma-separated). If omitted, generates all.
    #[arg(long, value_delimiter = ',')]
    services: Vec<String>,

    /// Enable verbose output.
    #[arg(long, short)]
    verbose: bool,
}

/// Services that have hand-written implementations in `raws-cli/src/services/`.
///
/// These are skipped during code generation because the hand-written modules
/// provide richer functionality (e.g., S3 high-level cp/sync/mv, EKS
/// `update-kubeconfig`, Lambda file-based invoke, SSM start-session).
const HAND_WRITTEN_SERVICES: &[&str] = &[
    "cloudformation",
    "ecr",
    "eks",
    "lambda",
    "logs",
    "s3",
    "ssm",
];

fn main() -> Result<()> {
    let cli = Cli::parse();

    let log_level = if cli.verbose { "debug" } else { "info" };
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(log_level)),
        )
        .with_target(false)
        .init();

    info!("raws-codegen: starting code generation");
    info!("models dir: {}", cli.models_dir.display());
    info!("output dir: {}", cli.output_dir.display());

    // Discover available services.
    let all_services = model::discover_services(&cli.models_dir)?;
    info!("discovered {} services", all_services.len());

    // Determine which services to generate.
    let target_services: Vec<String> = if cli.services.is_empty() {
        all_services
    } else {
        let requested: BTreeSet<String> = cli.services.into_iter().collect();
        let available: BTreeSet<String> = all_services.into_iter().collect();
        for svc in &requested {
            if !available.contains(svc) {
                warn!("requested service '{svc}' not found in models directory");
            }
        }
        requested.intersection(&available).cloned().collect()
    };

    // Filter out hand-written services that have custom implementations.
    let target_services: Vec<String> = target_services
        .into_iter()
        .filter(|svc| {
            if HAND_WRITTEN_SERVICES.contains(&svc.as_str()) {
                info!("skipping '{svc}' (hand-written implementation exists)");
                false
            } else {
                true
            }
        })
        .collect();

    info!("generating {} services", target_services.len());

    // Create output directory.
    std::fs::create_dir_all(&cli.output_dir)
        .with_context(|| format!("failed to create output dir: {}", cli.output_dir.display()))?;

    let mut generated_services: Vec<GeneratedService> = Vec::new();
    let mut failed_count = 0;

    for svc_name in &target_services {
        match generate_one_service(&cli.models_dir, &cli.output_dir, svc_name) {
            Ok(result) => {
                generated_services.push(result);
            }
            Err(e) => {
                error!("failed to generate service '{svc_name}': {e:#}");
                failed_count += 1;
            }
        }
    }

    // Generate mod.rs (service registry) and features.toml.
    generate_mod_rs(&cli.output_dir, &generated_services)?;
    generate_features_toml(&cli.output_dir, &generated_services)?;

    info!(
        "code generation complete: {} services generated, {} failed",
        generated_services.len(),
        failed_count
    );

    Ok(())
}

/// Information about a successfully generated service.
struct GeneratedService {
    /// CLI name (e.g., "ec2", "sts").
    cli_name: String,
    /// Rust module name (e.g., "ec2", "sts", "s3api").
    module_name: String,
    /// SDK crate ID derived from `serviceId` (e.g., "cloudwatchlogs", "ec2").
    sdk_crate_id: String,
}

/// Generate a single service module.
fn generate_one_service(
    models_dir: &Path,
    output_dir: &Path,
    svc_name: &str,
) -> Result<GeneratedService> {
    info!("generating service: {svc_name}");

    let parsed = model::load_service(models_dir, svc_name)?;
    let operation_count = parsed
        .model
        .operations
        .values()
        .filter(|op| !op.deprecated)
        .count();

    // Generate the service module code.
    let mut code = service::generate_service_module(&parsed);

    // If any operations use pagination, include the merge_pages helper.
    let has_any_pagination = parsed
        .model
        .operations
        .keys()
        .any(|op_name| parsed.paginators.pagination.contains_key(op_name));

    if has_any_pagination {
        code.push('\n');
        code.push_str(&service::generate_merge_pages_fn());
    }

    // Write the module file.
    let module_name = svc_name.replace('-', "_");
    let output_path = output_dir.join(format!("{module_name}.rs"));
    std::fs::write(&output_path, &code)
        .with_context(|| format!("failed to write {}", output_path.display()))?;

    info!(
        "  -> {} ({} operations)",
        output_path.display(),
        operation_count
    );

    Ok(GeneratedService {
        cli_name: svc_name.to_string(),
        module_name,
        sdk_crate_id: parsed.sdk_crate_id.clone(),
    })
}

/// Generate the `mod.rs` file that re-exports all generated service modules
/// and provides the service registry.
///
/// Each service module is gated behind a `svc-{cli_name}` feature flag.
fn generate_mod_rs(output_dir: &Path, services: &[GeneratedService]) -> Result<()> {
    let mut e = CodeEmitter::new();

    e.line("//! Generated service module registry.");
    e.line("//!");
    e.line("//! **This file is auto-generated by raws-codegen. Do not edit.**");
    e.line("//!");
    e.line("//! Each service module is gated behind a `svc-{name}` feature flag.");
    e.blank();

    e.line("use anyhow::Result;");
    e.line("use clap::{Command, ArgMatches};");
    e.line("use raws_core::AwsContext;");
    e.blank();

    // Module declarations, each gated by feature.
    for svc in services {
        let feature_name = feature_name_for_service(&svc.cli_name);
        e.line(&format!("#[cfg(feature = \"{feature_name}\")]"));
        e.line("#[allow(clippy::all, clippy::pedantic)]");
        e.line(&format!("pub mod {};", svc.module_name));
    }
    e.blank();

    // Generate `all_service_commands()` that returns all clap Commands.
    e.doc("Get clap `Command` definitions for all enabled generated services.");
    e.block("pub fn all_service_commands() -> Vec<Command>", |e| {
        e.line("let mut cmds = Vec::new();");
        for svc in services {
            let feature_name = feature_name_for_service(&svc.cli_name);
            e.line(&format!("#[cfg(feature = \"{feature_name}\")]"));
            e.line(&format!("cmds.push({}::build_command());", svc.module_name));
        }
        e.line("cmds");
    });
    e.blank();

    // Generate the dispatch function.
    e.doc("Dispatch a service subcommand to the appropriate handler.");
    e.doc("");
    e.doc("Returns `Ok(true)` if the service was found and handled,");
    e.doc("`Ok(false)` if the service name is not a generated service.");
    e.block(
        "pub async fn dispatch(ctx: &AwsContext, service_name: &str, matches: &ArgMatches) -> Result<bool>",
        |e| {
            e.block("match service_name", |e| {
                for svc in services {
                    let feature_name = feature_name_for_service(&svc.cli_name);
                    e.line(&format!("#[cfg(feature = \"{feature_name}\")]"));
                    e.line(&format!(
                        "\"{}\" => {{ {}::dispatch(ctx, matches).await?; Ok(true) }}",
                        svc.cli_name, svc.module_name
                    ));
                }
                e.line("_ => Ok(false),");
            });
        },
    );

    let code = e.finish();
    let mod_path = output_dir.join("mod.rs");
    std::fs::write(&mod_path, &code)
        .with_context(|| format!("failed to write {}", mod_path.display()))?;

    info!("generated mod.rs with {} services", services.len());
    Ok(())
}

/// Generate a features TOML fragment listing all service features and groups.
fn generate_features_toml(output_dir: &Path, services: &[GeneratedService]) -> Result<()> {
    let mut lines = Vec::new();
    lines.push("# Auto-generated feature definitions for raws-cli services.".to_string());
    lines.push("# Include this in the [features] section of Cargo.toml.".to_string());
    lines.push(String::new());

    // Core services: frequently used generated AWS services enabled by default.
    // Hand-written services (cloudformation, ecr, eks, lambda, logs, s3, ssm)
    // are always compiled and don't need feature flags.
    let core_services = [
        "cloudwatch",
        "dynamodb",
        "ec2",
        "ecs",
        "elasticache",
        "iam",
        "kinesis",
        "kms",
        "rds",
        "route53",
        "s3api",
        "secretsmanager",
        "sns",
        "sqs",
        "sts",
    ];

    // Build feature entries for each service.
    let mut all_features: Vec<String> = Vec::new();
    let mut core_features: Vec<String> = Vec::new();

    for svc in services {
        let feature_name = feature_name_for_service(&svc.cli_name);
        // SDK crate name on crates.io: aws-sdk-{sdk_crate_id}
        let dep_name = format!("aws-sdk-{}", svc.sdk_crate_id);
        lines.push(format!("{feature_name} = [\"dep:{dep_name}\"]"));
        all_features.push(format!("\"{feature_name}\""));
        if core_services.contains(&svc.cli_name.as_str()) {
            core_features.push(format!("\"{feature_name}\""));
        }
    }

    lines.push(String::new());
    lines.push(format!("core-services = [{}]", core_features.join(", ")));
    lines.push(format!("all-services = [{}]", all_features.join(", ")));
    lines.push("default = [\"core-services\"]".to_string());

    let features_path = output_dir.join("features.toml");
    std::fs::write(&features_path, lines.join("\n"))
        .with_context(|| format!("failed to write {}", features_path.display()))?;

    info!(
        "generated features.toml with {} service features ({} core)",
        all_features.len(),
        core_features.len()
    );

    Ok(())
}

/// Convert a CLI service name to a Cargo feature name.
fn feature_name_for_service(cli_name: &str) -> String {
    format!("svc-{cli_name}")
}
