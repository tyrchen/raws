//! raws - A Rust-native replacement for the AWS CLI.

use std::process::ExitCode;

use anyhow::Result;
use clap::FromArgMatches;
use tracing::error;

mod cli;
#[allow(
    clippy::all,
    clippy::pedantic,
    unused_imports,
    unused_variables,
    unused_mut,
    dead_code
)]
mod generated;
mod services;

use cli::ServiceCommand;

/// Main thread stack size (16 MiB).
///
/// The generated EC2 service module contains 749+ operations, each with many arguments.
/// Building the full clap command tree requires more stack space than the default 8 MiB.
const MAIN_STACK_SIZE: usize = 16 * 1024 * 1024;

fn main() -> ExitCode {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_stack_size(MAIN_STACK_SIZE)
        .build()
        .expect("failed to create tokio runtime");

    // Spawn the async entry point on a thread with a larger stack.
    let handle = std::thread::Builder::new()
        .stack_size(MAIN_STACK_SIZE)
        .spawn(move || {
            rt.block_on(async {
                match Box::pin(run()).await {
                    Ok(()) => ExitCode::SUCCESS,
                    Err(e) => {
                        if let Some(raws_err) = e.downcast_ref::<raws_core::RawsError>() {
                            error!("{raws_err}");
                            raws_err.exit_code()
                        } else {
                            error!("{e:#}");
                            ExitCode::from(255)
                        }
                    }
                }
            })
        })
        .expect("failed to spawn main thread");

    handle.join().expect("main thread panicked")
}

async fn run() -> Result<()> {
    // Build the full command tree (hand-written + generated services).
    let cmd = cli::build_cli();
    let matches = cmd.get_matches();

    // Extract global args from the matches using Cli's derive logic.
    // We use try_from_arg_matches to extract the parts that are derive-parseable.
    // For generated subcommands, FromArgMatches will fail, which is expected.
    let debug = matches.get_flag("debug");

    // Initialize tracing.
    let env_filter = if debug { "debug" } else { "raws=info,warn" };
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(env_filter)),
        )
        .with_target(false)
        .init();

    // Build global options from the matches.
    let global_options = raws_core::config::GlobalOptions {
        region: matches.get_one::<String>("region").cloned(),
        profile: matches.get_one::<String>("profile").cloned(),
        output: matches
            .get_one::<raws_core::types::OutputFormat>("output")
            .copied(),
        query: matches.get_one::<String>("query").cloned(),
        endpoint_url: matches.get_one::<String>("endpoint_url").cloned(),
        no_paginate: matches.get_flag("no_paginate"),
        no_sign_request: matches.get_flag("no_sign_request"),
        no_verify_ssl: matches.get_flag("no_verify_ssl"),
        debug,
        no_cli_pager: matches.get_flag("no_cli_pager"),
        ca_bundle: matches.get_one::<String>("ca_bundle").cloned(),
        cli_read_timeout: matches.get_one::<u64>("cli_read_timeout").copied(),
        cli_connect_timeout: matches.get_one::<u64>("cli_connect_timeout").copied(),
    };

    let ctx = raws_core::AwsContext::from_options(global_options).await?;

    // Determine which subcommand was matched.
    let (subcommand_name, sub_matches) = matches.subcommand().ok_or_else(|| {
        anyhow::anyhow!("no service command specified. Use --help to see available services.")
    })?;

    // Try hand-written services first.
    match subcommand_name {
        "s3" => {
            let sc = ServiceCommand::from_arg_matches_mut(&mut matches.clone())?;
            if let ServiceCommand::S3 { command } = sc {
                return services::s3::handle(&ctx, &command).await;
            }
        }
        "ecr" => {
            let sc = ServiceCommand::from_arg_matches_mut(&mut matches.clone())?;
            if let ServiceCommand::Ecr { command } = sc {
                return dispatch_ecr(&ctx, &command).await;
            }
        }
        "eks" => {
            let sc = ServiceCommand::from_arg_matches_mut(&mut matches.clone())?;
            if let ServiceCommand::Eks { command } = sc {
                return dispatch_eks(&ctx, &command).await;
            }
        }
        "logs" => {
            let sc = ServiceCommand::from_arg_matches_mut(&mut matches.clone())?;
            if let ServiceCommand::Logs { command } = sc {
                return dispatch_logs(&ctx, &command).await;
            }
        }
        "lambda" => {
            let sc = ServiceCommand::from_arg_matches_mut(&mut matches.clone())?;
            if let ServiceCommand::Lambda { command } = sc {
                return dispatch_lambda(&ctx, &command).await;
            }
        }
        "cloudformation" => {
            let sc = ServiceCommand::from_arg_matches_mut(&mut matches.clone())?;
            if let ServiceCommand::Cloudformation { command } = sc {
                return dispatch_cloudformation(&ctx, &command).await;
            }
        }
        "ssm" => {
            let sc = ServiceCommand::from_arg_matches_mut(&mut matches.clone())?;
            if let ServiceCommand::Ssm { command } = sc {
                return dispatch_ssm(&ctx, &command).await;
            }
        }
        "configure" => {
            let sc = ServiceCommand::from_arg_matches_mut(&mut matches.clone())?;
            if let ServiceCommand::Configure { command } = sc {
                return services::configure::handle(&ctx, command.as_ref()).await;
            }
        }
        "completions" => {
            let sc = ServiceCommand::from_arg_matches_mut(&mut matches.clone())?;
            if let ServiceCommand::Completions { shell } = sc {
                let mut cmd = cli::build_cli();
                clap_complete::generate(shell, &mut cmd, "raws", &mut std::io::stdout());
                return Ok(());
            }
        }
        _ => {}
    }

    // Try generated services.
    if Box::pin(generated::dispatch(&ctx, subcommand_name, sub_matches)).await? {
        return Ok(());
    }

    anyhow::bail!("unknown service '{subcommand_name}'. Use --help to see available services.");
}

async fn dispatch_ecr(
    ctx: &raws_core::AwsContext,
    command: &cli::EcrCommand,
) -> anyhow::Result<()> {
    match command {
        cli::EcrCommand::GetLoginPassword => services::ecr::get_login_password(ctx).await,
    }
}

async fn dispatch_eks(
    ctx: &raws_core::AwsContext,
    command: &cli::EksCommand,
) -> anyhow::Result<()> {
    match command {
        cli::EksCommand::UpdateKubeconfig {
            name,
            kubeconfig,
            alias,
            role_arn,
            dry_run,
        } => {
            let opts = services::eks::UpdateKubeconfigOptions {
                name: name.clone(),
                kubeconfig: kubeconfig.clone(),
                alias: alias.clone(),
                role_arn: role_arn.clone(),
                dry_run: *dry_run,
            };
            services::eks::update_kubeconfig(ctx, &opts).await
        }
    }
}

async fn dispatch_logs(
    ctx: &raws_core::AwsContext,
    command: &cli::LogsCommand,
) -> anyhow::Result<()> {
    match command {
        cli::LogsCommand::Tail {
            log_group,
            follow,
            since,
            filter_pattern,
            format,
        } => {
            let output_format = match format.as_str() {
                "detailed" => services::logs::LogsOutputFormat::Detailed,
                _ => services::logs::LogsOutputFormat::Short,
            };
            let opts = services::logs::LogsTailOptions {
                log_group: log_group.clone(),
                filter_pattern: filter_pattern.clone(),
                follow: *follow,
                since: since.clone(),
                format: output_format,
            };
            services::logs::tail(ctx, &opts).await
        }
    }
}

async fn dispatch_lambda(
    ctx: &raws_core::AwsContext,
    command: &cli::LambdaCommand,
) -> anyhow::Result<()> {
    match command {
        cli::LambdaCommand::Invoke {
            function_name,
            payload,
            outfile,
            invocation_type,
            log_type,
            qualifier,
        } => {
            let opts = services::lambda::InvokeOptions {
                function_name: function_name.clone(),
                payload: payload.clone(),
                outfile: outfile.clone(),
                invocation_type: invocation_type.clone(),
                log_type: log_type.clone(),
                qualifier: qualifier.clone(),
            };
            services::lambda::invoke(ctx, &opts).await
        }
    }
}

async fn dispatch_cloudformation(
    ctx: &raws_core::AwsContext,
    command: &cli::CloudFormationCommand,
) -> anyhow::Result<()> {
    match command {
        cli::CloudFormationCommand::Deploy {
            template_file,
            stack_name,
            parameter_overrides,
            capabilities,
            tags,
            role_arn,
            no_execute_changeset,
            fail_on_empty_changeset,
        } => {
            let opts = services::cloudformation::DeployOptions {
                template_file: template_file.clone(),
                stack_name: stack_name.clone(),
                parameter_overrides: parameter_overrides.clone(),
                capabilities: capabilities.clone(),
                tags: tags.clone(),
                role_arn: role_arn.clone(),
                no_execute_changeset: *no_execute_changeset,
                fail_on_empty_changeset: *fail_on_empty_changeset,
            };
            services::cloudformation::deploy(ctx, &opts).await
        }
    }
}

async fn dispatch_ssm(
    ctx: &raws_core::AwsContext,
    command: &cli::SsmCommand,
) -> anyhow::Result<()> {
    match command {
        cli::SsmCommand::StartSession {
            target,
            document_name,
            reason,
        } => {
            let opts = services::ssm::StartSessionOptions {
                target: target.clone(),
                document_name: document_name.clone(),
                reason: reason.clone(),
            };
            services::ssm::start_session(ctx, &opts).await
        }
    }
}
