//! `CloudFormation` service-specific command handlers.
//!
//! Implements `raws cloudformation deploy` which creates or updates a stack
//! using change sets, waits for completion, and reports stack events.

use std::io::Write;
use std::time::Duration;

use anyhow::{Context, Result};
use aws_sdk_cloudformation::types::{
    Capability, ChangeSetStatus, ChangeSetType, Parameter, StackStatus, Tag,
};
use raws_core::AwsContext;
use tracing::{debug, info};

/// Options for the `cloudformation deploy` command.
#[derive(Debug)]
pub struct DeployOptions {
    /// Path to the `CloudFormation` template file (YAML or JSON).
    pub template_file: String,
    /// Stack name.
    pub stack_name: String,
    /// Parameter overrides as `Key=Value` pairs.
    pub parameter_overrides: Vec<String>,
    /// Capabilities to acknowledge (e.g., `CAPABILITY_IAM`).
    pub capabilities: Vec<String>,
    /// Tags to apply to the stack as `Key=Value` pairs.
    pub tags: Vec<String>,
    /// IAM role ARN for `CloudFormation` to assume.
    pub role_arn: Option<String>,
    /// Do not execute the change set (create only).
    pub no_execute_changeset: bool,
    /// Fail if the change set is empty (no changes).
    pub fail_on_empty_changeset: bool,
}

/// Handle `cloudformation deploy`.
pub async fn deploy(ctx: &AwsContext, opts: &DeployOptions) -> Result<()> {
    debug!(
        stack_name = %opts.stack_name,
        template = %opts.template_file,
        "executing cloudformation deploy"
    );

    let client = aws_sdk_cloudformation::Client::new(ctx.sdk_config());

    // Read template body.
    let template_body = std::fs::read_to_string(&opts.template_file)
        .with_context(|| format!("failed to read template file '{}'", opts.template_file))?;

    // Determine if this is a create or update.
    let change_set_type = if stack_exists(&client, &opts.stack_name).await? {
        ChangeSetType::Update
    } else {
        ChangeSetType::Create
    };

    let change_set_name = format!(
        "raws-deploy-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
    );

    create_change_set(
        &client,
        opts,
        &template_body,
        change_set_type,
        &change_set_name,
    )
    .await?;

    // Wait for change set creation to complete.
    let cs_status = wait_for_change_set(&client, &opts.stack_name, &change_set_name).await?;

    handle_change_set_status(&client, opts, &change_set_name, cs_status).await?;

    if opts.no_execute_changeset {
        println!(
            "Changeset created: {change_set_name}\n\
             Stack: {}\n\
             Use --no-execute-changeset was specified, skipping execution.",
            opts.stack_name
        );
        return Ok(());
    }

    execute_and_wait(&client, opts, &change_set_name).await
}

/// Create a change set for the given stack and template.
async fn create_change_set(
    client: &aws_sdk_cloudformation::Client,
    opts: &DeployOptions,
    template_body: &str,
    change_set_type: ChangeSetType,
    change_set_name: &str,
) -> Result<()> {
    let parameters = parse_parameters(&opts.parameter_overrides)?;
    let capabilities = parse_capabilities(&opts.capabilities)?;
    let tags = parse_tags(&opts.tags)?;

    info!(
        change_set = %change_set_name,
        change_type = ?change_set_type,
        "creating change set"
    );

    let mut builder = client
        .create_change_set()
        .stack_name(&opts.stack_name)
        .change_set_name(change_set_name)
        .template_body(template_body)
        .change_set_type(change_set_type);

    for param in &parameters {
        builder = builder.parameters(param.clone());
    }
    for cap in &capabilities {
        builder = builder.capabilities(cap.clone());
    }
    for tag in &tags {
        builder = builder.tags(tag.clone());
    }

    if let Some(ref role_arn) = opts.role_arn {
        builder = builder.role_arn(role_arn);
    }

    builder
        .send()
        .await
        .context("failed to create change set")?;

    Ok(())
}

/// Handle the change set status after creation, checking for failures and empty changesets.
async fn handle_change_set_status(
    client: &aws_sdk_cloudformation::Client,
    opts: &DeployOptions,
    change_set_name: &str,
    cs_status: ChangeSetStatus,
) -> Result<()> {
    match cs_status {
        ChangeSetStatus::Failed => {
            let cs_desc = client
                .describe_change_set()
                .stack_name(&opts.stack_name)
                .change_set_name(change_set_name)
                .send()
                .await
                .context("failed to describe change set")?;

            let status_reason = cs_desc.status_reason().unwrap_or_default();

            // Clean up the failed change set.
            let _ = client
                .delete_change_set()
                .stack_name(&opts.stack_name)
                .change_set_name(change_set_name)
                .send()
                .await;

            if status_reason.contains("didn't contain changes")
                || status_reason.contains("No updates")
            {
                if opts.fail_on_empty_changeset {
                    anyhow::bail!("no changes to deploy for stack '{}'", opts.stack_name);
                }
                println!(
                    "No changes to deploy. Stack {} is up to date.",
                    opts.stack_name
                );
                return Ok(());
            }

            anyhow::bail!("change set creation failed: {status_reason}");
        }
        ChangeSetStatus::CreateComplete => {
            info!("change set created successfully");
        }
        other => {
            anyhow::bail!("unexpected change set status: {other:?}");
        }
    }
    Ok(())
}

/// Execute the change set and wait for the stack to reach a terminal state.
async fn execute_and_wait(
    client: &aws_sdk_cloudformation::Client,
    opts: &DeployOptions,
    change_set_name: &str,
) -> Result<()> {
    info!("executing change set");
    client
        .execute_change_set()
        .stack_name(&opts.stack_name)
        .change_set_name(change_set_name)
        .send()
        .await
        .context("failed to execute change set")?;

    let final_status = wait_for_stack(client, &opts.stack_name).await?;

    match final_status {
        StackStatus::CreateComplete | StackStatus::UpdateComplete => {
            let mut stdout = std::io::stdout().lock();
            writeln!(stdout, "Successfully deployed stack '{}'", opts.stack_name)?;
        }
        status => {
            print_recent_events(client, &opts.stack_name).await?;
            anyhow::bail!(
                "stack '{}' deployment failed with status: {status:?}",
                opts.stack_name
            );
        }
    }

    Ok(())
}

/// Check if a stack already exists (and is not in a DELETED state).
async fn stack_exists(client: &aws_sdk_cloudformation::Client, stack_name: &str) -> Result<bool> {
    match client.describe_stacks().stack_name(stack_name).send().await {
        Ok(resp) => {
            let exists = resp.stacks().iter().any(|s| {
                s.stack_status().is_some_and(|status| {
                    !matches!(
                        status,
                        StackStatus::DeleteComplete | StackStatus::DeleteInProgress
                    )
                })
            });
            Ok(exists)
        }
        Err(err) => {
            let err_str = err.to_string();
            if err_str.contains("does not exist") {
                Ok(false)
            } else {
                Err(anyhow::anyhow!("failed to describe stack: {err}"))
            }
        }
    }
}

/// Wait for a change set to reach a terminal state.
async fn wait_for_change_set(
    client: &aws_sdk_cloudformation::Client,
    stack_name: &str,
    change_set_name: &str,
) -> Result<ChangeSetStatus> {
    let max_attempts = 120;
    let poll_interval = Duration::from_secs(2);

    for _ in 0..max_attempts {
        let resp = client
            .describe_change_set()
            .stack_name(stack_name)
            .change_set_name(change_set_name)
            .send()
            .await
            .context("failed to describe change set")?;

        let status = resp.status().cloned().unwrap_or(ChangeSetStatus::Failed);

        match status {
            ChangeSetStatus::CreateComplete | ChangeSetStatus::Failed => {
                return Ok(status);
            }
            ChangeSetStatus::CreatePending | ChangeSetStatus::CreateInProgress => {
                debug!(?status, "waiting for change set creation...");
                tokio::time::sleep(poll_interval).await;
            }
            other => {
                return Ok(other);
            }
        }
    }

    anyhow::bail!("timed out waiting for change set '{change_set_name}' to complete")
}

/// Wait for a stack to reach a terminal state after change set execution.
async fn wait_for_stack(
    client: &aws_sdk_cloudformation::Client,
    stack_name: &str,
) -> Result<StackStatus> {
    let max_attempts = 600;
    let poll_interval = Duration::from_secs(5);

    for _ in 0..max_attempts {
        let resp = client
            .describe_stacks()
            .stack_name(stack_name)
            .send()
            .await
            .context("failed to describe stack")?;

        let stack = resp
            .stacks()
            .first()
            .ok_or_else(|| anyhow::anyhow!("stack '{stack_name}' not found"))?;

        let status = stack
            .stack_status()
            .cloned()
            .unwrap_or(StackStatus::UpdateRollbackComplete);

        let is_terminal = !matches!(
            status,
            StackStatus::CreateInProgress
                | StackStatus::UpdateInProgress
                | StackStatus::UpdateCompleteCleanupInProgress
                | StackStatus::ReviewInProgress
                | StackStatus::DeleteInProgress
                | StackStatus::RollbackInProgress
                | StackStatus::UpdateRollbackInProgress
                | StackStatus::UpdateRollbackCompleteCleanupInProgress
        );

        if is_terminal {
            return Ok(status);
        }

        debug!(?status, "waiting for stack operation...");
        tokio::time::sleep(poll_interval).await;
    }

    anyhow::bail!("timed out waiting for stack '{stack_name}' to complete")
}

/// Print recent stack events for debugging failed deployments.
async fn print_recent_events(
    client: &aws_sdk_cloudformation::Client,
    stack_name: &str,
) -> Result<()> {
    let resp = client
        .describe_stack_events()
        .stack_name(stack_name)
        .send()
        .await
        .context("failed to describe stack events")?;

    let mut stderr = std::io::stderr().lock();
    writeln!(stderr, "\nRecent stack events:")?;

    for event in resp.stack_events().iter().take(20) {
        let status = event
            .resource_status()
            .map(|s| format!("{s:?}"))
            .unwrap_or_default();
        let reason = event.resource_status_reason().unwrap_or_default();
        let logical_id = event.logical_resource_id().unwrap_or_default();
        let resource_type = event.resource_type().unwrap_or_default();

        if reason.is_empty() {
            writeln!(stderr, "  {logical_id} ({resource_type}): {status}")?;
        } else {
            writeln!(
                stderr,
                "  {logical_id} ({resource_type}): {status} - {reason}"
            )?;
        }
    }

    Ok(())
}

/// Parse `Key=Value` strings into `CloudFormation` `Parameter` objects.
fn parse_parameters(overrides: &[String]) -> Result<Vec<Parameter>> {
    overrides
        .iter()
        .map(|s| {
            let (key, value) = s.split_once('=').ok_or_else(|| {
                anyhow::anyhow!("invalid parameter override '{s}': expected Key=Value format")
            })?;
            Ok(Parameter::builder()
                .parameter_key(key.trim())
                .parameter_value(value.trim())
                .build())
        })
        .collect()
}

/// Parse capability strings into SDK `Capability` enum values.
fn parse_capabilities(caps: &[String]) -> Result<Vec<Capability>> {
    caps.iter()
        .map(|s| {
            let cap: Capability = s.as_str().into();
            Ok(cap)
        })
        .collect()
}

/// Parse `Key=Value` strings into `CloudFormation` `Tag` objects.
fn parse_tags(tag_strs: &[String]) -> Result<Vec<Tag>> {
    tag_strs
        .iter()
        .map(|s| {
            let (key, value) = s
                .split_once('=')
                .ok_or_else(|| anyhow::anyhow!("invalid tag '{s}': expected Key=Value format"))?;
            Ok(Tag::builder().key(key.trim()).value(value.trim()).build())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_should_parse_parameters() {
        let params =
            parse_parameters(&["Env=prod".to_string(), "InstanceType=t3.micro".to_string()])
                .unwrap();

        assert_eq!(params.len(), 2);
        assert_eq!(params[0].parameter_key(), Some("Env"));
        assert_eq!(params[0].parameter_value(), Some("prod"));
        assert_eq!(params[1].parameter_key(), Some("InstanceType"));
        assert_eq!(params[1].parameter_value(), Some("t3.micro"));
    }

    #[test]
    fn test_should_reject_invalid_parameter_format() {
        let result = parse_parameters(&["invalid-param".to_string()]);
        assert!(result.is_err());
    }

    #[test]
    fn test_should_parse_capabilities() {
        let caps = parse_capabilities(&[
            "CAPABILITY_IAM".to_string(),
            "CAPABILITY_NAMED_IAM".to_string(),
        ])
        .unwrap();

        assert_eq!(caps.len(), 2);
    }

    #[test]
    fn test_should_parse_tags() {
        let tags = parse_tags(&[
            "Environment=production".to_string(),
            "Team=platform".to_string(),
        ])
        .unwrap();

        assert_eq!(tags.len(), 2);
        assert_eq!(tags[0].key(), Some("Environment"));
        assert_eq!(tags[0].value(), Some("production"));
    }

    #[test]
    fn test_should_reject_invalid_tag_format() {
        let result = parse_tags(&["no-equals-sign".to_string()]);
        assert!(result.is_err());
    }

    #[test]
    fn test_should_handle_parameter_with_equals_in_value() {
        let params =
            parse_parameters(&["ConnectionString=host=localhost;db=mydb".to_string()]).unwrap();

        assert_eq!(params.len(), 1);
        assert_eq!(params[0].parameter_key(), Some("ConnectionString"));
        assert_eq!(params[0].parameter_value(), Some("host=localhost;db=mydb"));
    }

    #[test]
    fn test_should_parse_empty_parameters() {
        let params = parse_parameters(&[]).unwrap();
        assert!(params.is_empty());
    }

    #[test]
    fn test_should_parse_empty_tags() {
        let tags = parse_tags(&[]).unwrap();
        assert!(tags.is_empty());
    }

    #[test]
    fn test_should_parse_empty_capabilities() {
        let caps = parse_capabilities(&[]).unwrap();
        assert!(caps.is_empty());
    }
}
