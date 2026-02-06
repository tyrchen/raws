//! Configure command handlers.
//!
//! Implements `raws configure` for managing AWS CLI configuration.

use anyhow::{Context, Result};
use raws_core::AwsContext;
use tracing::debug;

use crate::cli::ConfigureCommand;

/// Handle configure subcommands.
pub async fn handle(_ctx: &AwsContext, command: Option<&ConfigureCommand>) -> Result<()> {
    match command {
        None => interactive_configure().await,
        Some(ConfigureCommand::Get { varname }) => get_config_value(varname).await,
        Some(ConfigureCommand::Set { varname, value }) => set_config_value(varname, value),
        Some(ConfigureCommand::List) => list_config().await,
    }
}

async fn interactive_configure() -> Result<()> {
    debug!("executing configure (interactive)");

    let theme = dialoguer::theme::ColorfulTheme::default();

    let access_key: String = dialoguer::Input::with_theme(&theme)
        .with_prompt("AWS Access Key ID")
        .allow_empty(true)
        .interact_text()
        .context("failed to read access key")?;

    let secret_key: String = dialoguer::Input::with_theme(&theme)
        .with_prompt("AWS Secret Access Key")
        .allow_empty(true)
        .interact_text()
        .context("failed to read secret key")?;

    let region: String = dialoguer::Input::with_theme(&theme)
        .with_prompt("Default region name")
        .default("us-east-1".to_string())
        .interact_text()
        .context("failed to read region")?;

    let output_format: String = dialoguer::Input::with_theme(&theme)
        .with_prompt("Default output format")
        .default("json".to_string())
        .interact_text()
        .context("failed to read output format")?;

    // Write credentials file
    let aws_dir = dirs::home_dir()
        .ok_or_else(|| anyhow::anyhow!("cannot determine home directory"))?
        .join(".aws");
    tokio::fs::create_dir_all(&aws_dir)
        .await
        .context("failed to create ~/.aws directory")?;

    if !access_key.is_empty() && !secret_key.is_empty() {
        let credentials_path = aws_dir.join("credentials");
        let credentials_content = format!(
            "[default]\naws_access_key_id = {access_key}\naws_secret_access_key = {secret_key}\n"
        );
        tokio::fs::write(&credentials_path, &credentials_content)
            .await
            .context("failed to write credentials file")?;

        // Set permissions to 0600 on Unix
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let perms = std::fs::Permissions::from_mode(0o600);
            std::fs::set_permissions(&credentials_path, perms)
                .context("failed to set credentials file permissions")?;
        }
    }

    // Write config file
    let config_path = aws_dir.join("config");
    let config_content = format!("[default]\nregion = {region}\noutput = {output_format}\n");
    tokio::fs::write(&config_path, &config_content)
        .await
        .context("failed to write config file")?;

    Ok(())
}

async fn get_config_value(varname: &str) -> Result<()> {
    debug!(varname, "executing configure get");

    let aws_dir = dirs::home_dir()
        .ok_or_else(|| anyhow::anyhow!("cannot determine home directory"))?
        .join(".aws");

    let config_path = aws_dir.join("config");
    if config_path.exists() {
        let content = tokio::fs::read_to_string(&config_path)
            .await
            .context("failed to read config file")?;

        for line in content.lines() {
            let line = line.trim();
            if let Some((key, value)) = line.split_once('=')
                && key.trim() == varname
            {
                println!("{}", value.trim());
                return Ok(());
            }
        }
    }

    // Also check credentials file for access key / secret key
    let credentials_path = aws_dir.join("credentials");
    if credentials_path.exists() {
        let content = tokio::fs::read_to_string(&credentials_path)
            .await
            .context("failed to read credentials file")?;

        for line in content.lines() {
            let line = line.trim();
            if let Some((key, value)) = line.split_once('=')
                && key.trim() == varname
            {
                println!("{}", value.trim());
                return Ok(());
            }
        }
    }

    Ok(())
}

fn set_config_value(varname: &str, value: &str) -> Result<()> {
    debug!(varname, value, "executing configure set");

    let aws_dir = dirs::home_dir()
        .ok_or_else(|| anyhow::anyhow!("cannot determine home directory"))?
        .join(".aws");
    std::fs::create_dir_all(&aws_dir).context("failed to create ~/.aws directory")?;

    // Determine which file to write to and which section.
    let (filename, section) = if is_credential_key(varname) {
        ("credentials", "default")
    } else {
        ("config", "default")
    };

    let file_path = aws_dir.join(filename);

    // Read existing content if file exists.
    let existing = if file_path.exists() {
        std::fs::read_to_string(&file_path).context("failed to read config file")?
    } else {
        String::new()
    };

    // Perform INI read-modify-write preserving comments and structure.
    let updated = ini_set_value(&existing, section, varname, value);

    std::fs::write(&file_path, &updated).context("failed to write config file")?;

    // Set permissions to 0600 on Unix for credentials file.
    #[cfg(unix)]
    if filename == "credentials" {
        use std::os::unix::fs::PermissionsExt;
        let perms = std::fs::Permissions::from_mode(0o600);
        std::fs::set_permissions(&file_path, perms).context("failed to set file permissions")?;
    }

    Ok(())
}

/// Check if a variable name belongs in the credentials file.
fn is_credential_key(varname: &str) -> bool {
    matches!(
        varname,
        "aws_access_key_id" | "aws_secret_access_key" | "aws_session_token"
    )
}

/// Set a value in an INI-format string, preserving comments, blank lines,
/// and other sections. If the section does not exist, it is created at the end.
/// If the key does not exist in the section, it is appended at the end of the
/// section. If the key already exists, its value is updated in place.
fn ini_set_value(content: &str, section: &str, key: &str, value: &str) -> String {
    let section_header = if section == "default" {
        "[default]".to_string()
    } else {
        format!("[profile {section}]")
    };

    let mut lines: Vec<String> = content.lines().map(String::from).collect();
    // Ensure trailing newline is preserved.
    let had_trailing_newline = content.ends_with('\n');

    // Find the section.
    let section_start = lines.iter().position(|line| {
        let trimmed = line.trim();
        trimmed.eq_ignore_ascii_case(&section_header)
    });

    if let Some(start) = section_start {
        // Find the end of this section (next section header or end of file).
        let section_end = lines
            .iter()
            .enumerate()
            .skip(start + 1)
            .find_map(|(i, line)| {
                let trimmed = line.trim();
                if trimmed.starts_with('[') && trimmed.ends_with(']') {
                    Some(i)
                } else {
                    None
                }
            })
            .unwrap_or(lines.len());

        // Search for the key within the section.
        let key_line =
            lines[start + 1..section_end]
                .iter()
                .enumerate()
                .find_map(|(offset, line)| {
                    let trimmed = line.trim();
                    // Skip comments and blank lines.
                    if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
                        return None;
                    }
                    if let Some((k, _)) = trimmed.split_once('=')
                        && k.trim() == key
                    {
                        return Some(start + 1 + offset);
                    }
                    None
                });

        match key_line {
            Some(line_idx) => {
                // Update the existing line in place.
                lines[line_idx] = format!("{key} = {value}");
            }
            None => {
                // Key not found in section: insert before section end.
                lines.insert(section_end, format!("{key} = {value}"));
            }
        }
    } else {
        // Section does not exist: append it.
        if !lines.is_empty() && !lines.last().is_some_and(|l| l.trim().is_empty()) {
            lines.push(String::new());
        }
        lines.push(section_header);
        lines.push(format!("{key} = {value}"));
    }

    let mut result = lines.join("\n");
    if (had_trailing_newline || !content.ends_with('\n')) && !result.ends_with('\n') {
        result.push('\n');
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_should_set_value_in_empty_file() {
        let result = ini_set_value("", "default", "region", "us-west-2");
        assert!(result.contains("[default]"));
        assert!(result.contains("region = us-west-2"));
    }

    #[test]
    fn test_should_update_existing_value() {
        let content = "[default]\nregion = us-east-1\noutput = json\n";
        let result = ini_set_value(content, "default", "region", "eu-west-1");
        assert!(result.contains("region = eu-west-1"));
        assert!(result.contains("output = json"));
        // Should not contain the old value.
        assert!(!result.contains("us-east-1"));
    }

    #[test]
    fn test_should_add_key_to_existing_section() {
        let content = "[default]\nregion = us-east-1\n";
        let result = ini_set_value(content, "default", "output", "yaml");
        assert!(result.contains("region = us-east-1"));
        assert!(result.contains("output = yaml"));
    }

    #[test]
    fn test_should_preserve_comments() {
        let content = "[default]\n# This is a comment\nregion = us-east-1\n";
        let result = ini_set_value(content, "default", "output", "json");
        assert!(result.contains("# This is a comment"));
        assert!(result.contains("region = us-east-1"));
        assert!(result.contains("output = json"));
    }

    #[test]
    fn test_should_preserve_other_sections() {
        let content = "[default]\nregion = us-east-1\n\n[profile staging]\nregion = eu-west-1\n";
        let result = ini_set_value(content, "default", "output", "json");
        assert!(result.contains("[default]"));
        assert!(result.contains("[profile staging]"));
        assert!(result.contains("region = eu-west-1")); // staging region preserved
        assert!(result.contains("output = json")); // added to default
    }

    #[test]
    fn test_should_create_new_section_if_missing() {
        let content = "[default]\nregion = us-east-1\n";
        let result = ini_set_value(content, "staging", "region", "eu-west-1");
        assert!(result.contains("[default]"));
        assert!(result.contains("[profile staging]"));
        assert!(result.contains("region = eu-west-1"));
    }

    #[test]
    fn test_should_identify_credential_keys() {
        assert!(is_credential_key("aws_access_key_id"));
        assert!(is_credential_key("aws_secret_access_key"));
        assert!(is_credential_key("aws_session_token"));
        assert!(!is_credential_key("region"));
        assert!(!is_credential_key("output"));
    }
}

async fn list_config() -> Result<()> {
    debug!("executing configure list");

    let aws_dir = dirs::home_dir()
        .ok_or_else(|| anyhow::anyhow!("cannot determine home directory"))?
        .join(".aws");

    let config_path = aws_dir.join("config");
    if config_path.exists() {
        let content = tokio::fs::read_to_string(&config_path)
            .await
            .context("failed to read config file")?;
        println!("      Name                    Value             Type    Location");
        println!("      ----                    -----             ----    --------");
        for line in content.lines() {
            let line = line.trim();
            if line.starts_with('[') || line.is_empty() {
                continue;
            }
            if let Some((key, value)) = line.split_once('=') {
                println!(
                    "    {:25} {:17} config-file    ~/.aws/config",
                    key.trim(),
                    value.trim()
                );
            }
        }
    }

    Ok(())
}
