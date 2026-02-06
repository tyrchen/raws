//! EKS service-specific command handlers.
//!
//! Implements `raws eks update-kubeconfig` which writes/updates the
//! `~/.kube/config` file with cluster CA, endpoint, and exec-based auth.

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::{Context, Result};
use raws_core::AwsContext;
use tracing::{debug, info};

/// Options for the `update-kubeconfig` command.
#[derive(Debug)]
pub struct UpdateKubeconfigOptions {
    /// Cluster name (required).
    pub name: String,
    /// Override the kubeconfig file path.
    pub kubeconfig: Option<String>,
    /// Override the context name in kubeconfig.
    pub alias: Option<String>,
    /// ARN of the IAM role to assume for cluster access.
    pub role_arn: Option<String>,
    /// Write the config as a dry-run without modifying the file.
    pub dry_run: bool,
}

/// Handle `eks update-kubeconfig`.
///
/// Fetches cluster details from EKS and writes/merges the kubeconfig entry.
pub async fn update_kubeconfig(ctx: &AwsContext, opts: &UpdateKubeconfigOptions) -> Result<()> {
    debug!(name = %opts.name, "executing eks update-kubeconfig");

    let client = aws_sdk_eks::Client::new(ctx.sdk_config());

    let resp = client
        .describe_cluster()
        .name(&opts.name)
        .send()
        .await
        .context("failed to describe EKS cluster")?;

    let cluster = resp
        .cluster()
        .ok_or_else(|| anyhow::anyhow!("cluster '{}' not found", opts.name))?;

    let endpoint = cluster
        .endpoint()
        .ok_or_else(|| anyhow::anyhow!("cluster endpoint not available"))?;

    let ca_data = cluster
        .certificate_authority()
        .and_then(|ca| ca.data())
        .ok_or_else(|| anyhow::anyhow!("cluster certificate authority data not available"))?;

    let cluster_arn = cluster
        .arn()
        .ok_or_else(|| anyhow::anyhow!("cluster ARN not available"))?;

    // Determine the context name and cluster name in kubeconfig.
    let context_name = opts.alias.as_deref().unwrap_or(cluster_arn);

    // Build the kubeconfig entry.
    let kubeconfig_entry = build_kubeconfig_entry(
        context_name,
        cluster_arn,
        endpoint,
        ca_data,
        opts.role_arn.as_deref(),
    );

    if opts.dry_run {
        let yaml =
            serde_yaml_ng::to_string(&kubeconfig_entry).context("failed to serialize YAML")?;
        println!("{yaml}");
        return Ok(());
    }

    // Determine kubeconfig path.
    let kubeconfig_path = resolve_kubeconfig_path(opts.kubeconfig.as_deref())?;

    // Ensure parent directory exists.
    if let Some(parent) = kubeconfig_path.parent() {
        std::fs::create_dir_all(parent).context("failed to create kubeconfig directory")?;
    }

    // Read existing kubeconfig or start fresh.
    let mut existing: serde_yaml_ng::Value = if kubeconfig_path.exists() {
        let content =
            std::fs::read_to_string(&kubeconfig_path).context("failed to read kubeconfig file")?;
        serde_yaml_ng::from_str(&content).context("failed to parse existing kubeconfig")?
    } else {
        serde_yaml_ng::to_value(&kubeconfig_entry).context("failed to build kubeconfig")?
    };

    // Merge the new entry into existing kubeconfig.
    if kubeconfig_path.exists() {
        merge_kubeconfig(&mut existing, &kubeconfig_entry)?;
    }

    let yaml = serde_yaml_ng::to_string(&existing).context("failed to serialize kubeconfig")?;
    std::fs::write(&kubeconfig_path, &yaml).context("failed to write kubeconfig file")?;

    info!(
        path = %kubeconfig_path.display(),
        context = context_name,
        "updated kubeconfig"
    );
    println!(
        "Updated context {context_name} in {}",
        kubeconfig_path.display()
    );

    Ok(())
}

/// Resolve the kubeconfig file path from the option, `KUBECONFIG` env, or default.
fn resolve_kubeconfig_path(override_path: Option<&str>) -> Result<PathBuf> {
    if let Some(path) = override_path {
        return Ok(PathBuf::from(path));
    }

    if let Ok(env_path) = std::env::var("KUBECONFIG") {
        // KUBECONFIG can contain multiple paths separated by `:`.
        // Use the first one for writing.
        if let Some(first) = env_path.split(':').next()
            && !first.is_empty()
        {
            return Ok(PathBuf::from(first));
        }
    }

    let home =
        dirs::home_dir().ok_or_else(|| anyhow::anyhow!("cannot determine home directory"))?;
    Ok(home.join(".kube").join("config"))
}

/// Helper to create a YAML mapping from string key-value pairs.
fn yaml_mapping(pairs: Vec<(&str, serde_yaml_ng::Value)>) -> serde_yaml_ng::Mapping {
    let mut mapping = serde_yaml_ng::Mapping::new();
    for (k, v) in pairs {
        mapping.insert(serde_yaml_ng::Value::String(k.to_string()), v);
    }
    mapping
}

/// Build a kubeconfig YAML structure for a single EKS cluster.
fn build_kubeconfig_entry(
    context_name: &str,
    cluster_arn: &str,
    endpoint: &str,
    ca_data: &str,
    role_arn: Option<&str>,
) -> BTreeMap<String, serde_yaml_ng::Value> {
    use serde_yaml_ng::{Mapping, Value};

    let mut exec_args = vec![
        Value::String("eks".to_string()),
        Value::String("get-token".to_string()),
        Value::String("--cluster-name".to_string()),
        Value::String(cluster_arn.to_string()),
        Value::String("--output".to_string()),
        Value::String("json".to_string()),
    ];

    if let Some(role) = role_arn {
        exec_args.push(Value::String("--role-arn".to_string()));
        exec_args.push(Value::String(role.to_string()));
    }

    let exec_config = yaml_mapping(vec![
        (
            "apiVersion",
            Value::String("client.authentication.k8s.io/v1beta1".to_string()),
        ),
        ("args", Value::Sequence(exec_args)),
        ("command", Value::String("aws".to_string())),
        ("env", Value::Null),
        ("interactiveMode", Value::String("Never".to_string())),
    ]);

    let cluster_data = yaml_mapping(vec![
        (
            "certificate-authority-data",
            Value::String(ca_data.to_string()),
        ),
        ("server", Value::String(endpoint.to_string())),
    ]);

    let cluster_entry = Value::Mapping(yaml_mapping(vec![
        ("cluster", Value::Mapping(cluster_data)),
        ("name", Value::String(cluster_arn.to_string())),
    ]));

    let context_data = yaml_mapping(vec![
        ("cluster", Value::String(cluster_arn.to_string())),
        ("user", Value::String(cluster_arn.to_string())),
    ]);

    let context_entry = Value::Mapping(yaml_mapping(vec![
        ("context", Value::Mapping(context_data)),
        ("name", Value::String(context_name.to_string())),
    ]));

    let user_data = yaml_mapping(vec![("exec", Value::Mapping(exec_config))]);

    let user_entry = Value::Mapping(yaml_mapping(vec![
        ("name", Value::String(cluster_arn.to_string())),
        ("user", Value::Mapping(user_data)),
    ]));

    let mut config = BTreeMap::new();
    config.insert("apiVersion".to_string(), Value::String("v1".to_string()));
    config.insert("clusters".to_string(), Value::Sequence(vec![cluster_entry]));
    config.insert("contexts".to_string(), Value::Sequence(vec![context_entry]));
    config.insert(
        "current-context".to_string(),
        Value::String(context_name.to_string()),
    );
    config.insert("kind".to_string(), Value::String("Config".to_string()));
    config.insert(
        "preferences".to_string(),
        Value::Mapping(Mapping::default()),
    );
    config.insert("users".to_string(), Value::Sequence(vec![user_entry]));

    config
}

/// Merge a new kubeconfig entry into an existing kubeconfig YAML value.
///
/// Updates or appends clusters, contexts, and users entries by name,
/// and sets `current-context` to the new context.
fn merge_kubeconfig(
    existing: &mut serde_yaml_ng::Value,
    new_entry: &BTreeMap<String, serde_yaml_ng::Value>,
) -> Result<()> {
    use serde_yaml_ng::Value;

    let mapping = existing
        .as_mapping_mut()
        .ok_or_else(|| anyhow::anyhow!("kubeconfig is not a YAML mapping"))?;

    for section in &["clusters", "contexts", "users"] {
        if let Some(new_items) = new_entry.get(*section) {
            let new_items = new_items
                .as_sequence()
                .ok_or_else(|| anyhow::anyhow!("'{section}' in new entry is not a sequence"))?;

            let existing_items = mapping
                .entry(Value::String(section.to_string()))
                .or_insert_with(|| Value::Sequence(Vec::new()));

            let existing_seq = existing_items
                .as_sequence_mut()
                .ok_or_else(|| anyhow::anyhow!("'{section}' in kubeconfig is not a sequence"))?;

            for new_item in new_items {
                let new_name = new_item
                    .as_mapping()
                    .and_then(|m| m.get(Value::String("name".to_string())))
                    .and_then(|v| v.as_str());

                if let Some(name) = new_name {
                    // Find and replace existing entry with same name, or append.
                    let pos = existing_seq.iter().position(|item| {
                        item.as_mapping()
                            .and_then(|m| m.get(Value::String("name".to_string())))
                            .and_then(|v| v.as_str())
                            == Some(name)
                    });

                    if let Some(idx) = pos {
                        existing_seq[idx] = new_item.clone();
                    } else {
                        existing_seq.push(new_item.clone());
                    }
                }
            }
        }
    }

    // Update current-context.
    if let Some(new_ctx) = new_entry.get("current-context") {
        mapping.insert(
            Value::String("current-context".to_string()),
            new_ctx.clone(),
        );
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_should_resolve_default_kubeconfig_path() {
        // When no override or env is set, should use ~/.kube/config.
        // If KUBECONFIG env var is set, the function returns that instead.
        let path = resolve_kubeconfig_path(None);
        assert!(path.is_ok());
        let path = path.unwrap();
        if std::env::var("KUBECONFIG").is_ok() {
            // KUBECONFIG env overrides default
            assert!(!path.as_os_str().is_empty());
        } else {
            assert!(path.ends_with(".kube/config") || path.ends_with(".kube\\config"));
        }
    }

    #[test]
    fn test_should_resolve_override_kubeconfig_path() {
        let path = resolve_kubeconfig_path(Some("/tmp/test-kubeconfig")).unwrap();
        assert_eq!(path, PathBuf::from("/tmp/test-kubeconfig"));
    }

    #[test]
    fn test_should_build_kubeconfig_entry_structure() {
        let entry = build_kubeconfig_entry(
            "my-context",
            "arn:aws:eks:us-east-1:123456789012:cluster/test",
            "https://ABCDEF.gr7.us-east-1.eks.amazonaws.com",
            "LS0tLS1CRUdJTi...",
            None,
        );

        assert_eq!(entry.get("apiVersion").and_then(|v| v.as_str()), Some("v1"));
        assert_eq!(entry.get("kind").and_then(|v| v.as_str()), Some("Config"));
        assert_eq!(
            entry.get("current-context").and_then(|v| v.as_str()),
            Some("my-context")
        );

        let clusters = entry.get("clusters").and_then(|v| v.as_sequence());
        assert!(clusters.is_some());
        assert_eq!(clusters.unwrap().len(), 1);

        let contexts = entry.get("contexts").and_then(|v| v.as_sequence());
        assert!(contexts.is_some());
        assert_eq!(contexts.unwrap().len(), 1);

        let users = entry.get("users").and_then(|v| v.as_sequence());
        assert!(users.is_some());
        assert_eq!(users.unwrap().len(), 1);
    }

    #[test]
    fn test_should_include_role_arn_in_exec_args() {
        let entry = build_kubeconfig_entry(
            "my-context",
            "arn:aws:eks:us-east-1:123456789012:cluster/test",
            "https://endpoint.eks.amazonaws.com",
            "ca-data",
            Some("arn:aws:iam::123456789012:role/MyRole"),
        );

        let users = entry.get("users").and_then(|v| v.as_sequence()).unwrap();
        let user = users[0].as_mapping().unwrap();
        let user_data = user
            .get(&serde_yaml_ng::Value::String("user".to_string()))
            .and_then(|v| v.as_mapping())
            .unwrap();
        let exec = user_data
            .get(&serde_yaml_ng::Value::String("exec".to_string()))
            .and_then(|v| v.as_mapping())
            .unwrap();
        let args = exec
            .get(&serde_yaml_ng::Value::String("args".to_string()))
            .and_then(|v| v.as_sequence())
            .unwrap();

        // Should contain --role-arn and the ARN value
        let args_strs: Vec<&str> = args.iter().filter_map(|v| v.as_str()).collect();
        assert!(args_strs.contains(&"--role-arn"));
        assert!(args_strs.contains(&"arn:aws:iam::123456789012:role/MyRole"));
    }

    #[test]
    fn test_should_merge_new_cluster_into_existing_kubeconfig() {
        use serde_yaml_ng::Value;

        let existing_yaml = r#"
apiVersion: v1
kind: Config
clusters:
  - cluster:
      server: https://old-cluster.example.com
    name: old-cluster
contexts:
  - context:
      cluster: old-cluster
      user: old-cluster
    name: old-context
current-context: old-context
users:
  - name: old-cluster
    user:
      exec:
        command: aws
"#;

        let mut existing: Value = serde_yaml_ng::from_str(existing_yaml).unwrap();

        let new_entry = build_kubeconfig_entry(
            "new-context",
            "new-cluster-arn",
            "https://new-cluster.example.com",
            "new-ca-data",
            None,
        );

        merge_kubeconfig(&mut existing, &new_entry).unwrap();

        let clusters = existing
            .as_mapping()
            .unwrap()
            .get(&Value::String("clusters".to_string()))
            .and_then(|v| v.as_sequence())
            .unwrap();
        assert_eq!(clusters.len(), 2);

        let current_ctx = existing
            .as_mapping()
            .unwrap()
            .get(&Value::String("current-context".to_string()))
            .and_then(|v| v.as_str())
            .unwrap();
        assert_eq!(current_ctx, "new-context");
    }

    #[test]
    fn test_should_replace_existing_cluster_on_merge() {
        use serde_yaml_ng::Value;

        let new_entry = build_kubeconfig_entry(
            "my-context",
            "cluster-arn",
            "https://original.example.com",
            "original-ca",
            None,
        );

        let mut existing = serde_yaml_ng::to_value(&new_entry).unwrap();

        let updated_entry = build_kubeconfig_entry(
            "my-context",
            "cluster-arn",
            "https://updated.example.com",
            "updated-ca",
            None,
        );

        merge_kubeconfig(&mut existing, &updated_entry).unwrap();

        let clusters = existing
            .as_mapping()
            .unwrap()
            .get(&Value::String("clusters".to_string()))
            .and_then(|v| v.as_sequence())
            .unwrap();
        // Should still be 1 cluster, not 2
        assert_eq!(clusters.len(), 1);
    }
}
