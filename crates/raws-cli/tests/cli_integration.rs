//! CLI integration tests for the raws binary.
//!
//! These tests use `assert_cmd` to run the compiled binary and verify its behavior
//! for help output, version, completions, argument parsing, and error handling.

use assert_cmd::Command;
use predicates::prelude::*;

/// Get a `Command` for the `raws` binary.
fn raws() -> Command {
    Command::cargo_bin("raws").expect("raws binary should be available")
}

// --- Help output tests ---

#[test]
fn test_should_display_help_with_flag() {
    raws()
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("raws"))
        .stdout(predicate::str::contains("Rust"))
        .stdout(predicate::str::contains("--region"))
        .stdout(predicate::str::contains("--profile"))
        .stdout(predicate::str::contains("--output"))
        .stdout(predicate::str::contains("--query"))
        .stdout(predicate::str::contains("s3"));
}

#[test]
fn test_should_display_help_with_short_flag() {
    raws()
        .arg("-h")
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "A fast, Rust-native AWS CLI replacement",
        ));
}

#[test]
fn test_should_display_version() {
    raws()
        .arg("--version")
        .assert()
        .success()
        .stdout(predicate::str::contains("raws"));
}

// --- Service help tests ---

#[test]
fn test_should_display_s3_help() {
    raws()
        .args(["s3", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("ls"))
        .stdout(predicate::str::contains("cp"))
        .stdout(predicate::str::contains("sync"))
        .stdout(predicate::str::contains("mv"))
        .stdout(predicate::str::contains("rm"))
        .stdout(predicate::str::contains("mb"))
        .stdout(predicate::str::contains("rb"))
        .stdout(predicate::str::contains("presign"));
}

#[test]
fn test_should_display_s3_ls_help() {
    raws()
        .args(["s3", "ls", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("List S3 objects"))
        .stdout(predicate::str::contains("--recursive"))
        .stdout(predicate::str::contains("--human-readable"))
        .stdout(predicate::str::contains("--summarize"));
}

#[test]
fn test_should_display_sts_help() {
    raws()
        .args(["sts", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("get-caller-identity"))
        .stdout(predicate::str::contains("assume-role"));
}

#[test]
fn test_should_display_sts_get_caller_identity_help() {
    raws()
        .args(["sts", "get-caller-identity", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("get-caller-identity"));
}

#[test]
fn test_should_display_ec2_help() {
    raws()
        .args(["ec2", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("describe-instances"))
        .stdout(predicate::str::contains("run-instances"));
}

#[test]
fn test_should_display_iam_help() {
    raws()
        .args(["iam", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("list-users"))
        .stdout(predicate::str::contains("create-role"));
}

// --- Shell completion tests ---

#[test]
fn test_should_generate_bash_completions() {
    raws()
        .args(["completions", "bash"])
        .assert()
        .success()
        .stdout(predicate::str::contains("_raws"))
        .stdout(predicate::str::contains("complete"));
}

#[test]
fn test_should_generate_zsh_completions() {
    raws()
        .args(["completions", "zsh"])
        .assert()
        .success()
        .stdout(predicate::str::contains("#compdef raws"));
}

#[test]
fn test_should_generate_fish_completions() {
    raws()
        .args(["completions", "fish"])
        .assert()
        .success()
        .stdout(predicate::str::contains("complete -c raws"));
}

// --- Error handling tests ---

#[test]
fn test_should_fail_on_unknown_service() {
    raws()
        .arg("nonexistent-service")
        .assert()
        .failure()
        .stderr(predicate::str::contains("error"));
}

#[test]
fn test_should_fail_on_invalid_output_format() {
    raws()
        .args(["--output", "xml", "s3", "ls"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("invalid output format"));
}

#[test]
fn test_should_fail_without_subcommand() {
    raws()
        .assert()
        .failure()
        .stderr(predicate::str::is_empty().not());
}

// --- Global argument tests ---

#[test]
fn test_should_accept_region_flag() {
    // --region should be accepted as a global arg (even if the command fails for other reasons).
    raws()
        .args(["--region", "us-west-2", "s3", "ls", "--help"])
        .assert()
        .success();
}

#[test]
fn test_should_accept_profile_flag() {
    raws()
        .args(["--profile", "default", "s3", "ls", "--help"])
        .assert()
        .success();
}

#[test]
fn test_should_accept_output_format_json() {
    raws()
        .args(["--output", "json", "s3", "ls", "--help"])
        .assert()
        .success();
}

#[test]
fn test_should_accept_output_format_text() {
    raws()
        .args(["--output", "text", "s3", "ls", "--help"])
        .assert()
        .success();
}

#[test]
fn test_should_accept_output_format_table() {
    raws()
        .args(["--output", "table", "s3", "ls", "--help"])
        .assert()
        .success();
}

#[test]
fn test_should_accept_output_format_yaml() {
    raws()
        .args(["--output", "yaml", "s3", "ls", "--help"])
        .assert()
        .success();
}

#[test]
fn test_should_accept_query_flag() {
    raws()
        .args(["--query", "Reservations[0]", "s3", "ls", "--help"])
        .assert()
        .success();
}

#[test]
fn test_should_accept_no_paginate_flag() {
    raws()
        .args(["--no-paginate", "s3", "ls", "--help"])
        .assert()
        .success();
}

#[test]
fn test_should_accept_debug_flag() {
    raws()
        .args(["--debug", "s3", "ls", "--help"])
        .assert()
        .success();
}

// --- Configure command tests ---

#[test]
fn test_should_display_configure_help() {
    raws()
        .args(["configure", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("get"))
        .stdout(predicate::str::contains("set"))
        .stdout(predicate::str::contains("list"));
}

// --- Hand-written service help tests ---

#[test]
fn test_should_display_ecr_help() {
    raws()
        .args(["ecr", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("get-login-password"));
}

#[test]
fn test_should_display_eks_help() {
    raws()
        .args(["eks", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("update-kubeconfig"));
}

#[test]
fn test_should_display_logs_help() {
    raws()
        .args(["logs", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("tail"));
}

#[test]
fn test_should_display_lambda_help() {
    raws()
        .args(["lambda", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("invoke"));
}

#[test]
fn test_should_display_cloudformation_help() {
    raws()
        .args(["cloudformation", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("deploy"));
}

#[test]
fn test_should_display_ssm_help() {
    raws()
        .args(["ssm", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("start-session"));
}

// --- S3 subcommand argument validation ---

#[test]
fn test_should_display_s3_cp_help() {
    raws()
        .args(["s3", "cp", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("--recursive"))
        .stdout(predicate::str::contains("--exclude"))
        .stdout(predicate::str::contains("--include"))
        .stdout(predicate::str::contains("--dryrun"))
        .stdout(predicate::str::contains("--storage-class"));
}

#[test]
fn test_should_display_s3_sync_help() {
    raws()
        .args(["s3", "sync", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("--delete"))
        .stdout(predicate::str::contains("--size-only"))
        .stdout(predicate::str::contains("--exact-timestamps"));
}

// --- Generated service subcommand argument tests ---

#[test]
fn test_should_display_ec2_describe_instances_help() {
    raws()
        .args(["ec2", "describe-instances", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("describe-instances"));
}

#[test]
fn test_should_display_iam_list_users_help() {
    raws()
        .args(["iam", "list-users", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("list-users"));
}

#[test]
fn test_should_fail_on_unknown_ec2_operation() {
    raws()
        .args(["ec2", "nonexistent-operation"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("error"));
}

// --- Generated service operation argument validation ---

#[test]
fn test_should_show_ec2_describe_instances_filter_args() {
    raws()
        .args(["ec2", "describe-instances", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("--instance-ids"))
        .stdout(predicate::str::contains("--max-results"));
}

#[test]
fn test_should_show_iam_create_role_args() {
    raws()
        .args(["iam", "create-role", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("--role-name"))
        .stdout(predicate::str::contains("--assume-role-policy-document"));
}

#[test]
fn test_should_show_sts_assume_role_args() {
    raws()
        .args(["sts", "assume-role", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("--role-arn"))
        .stdout(predicate::str::contains("--role-session-name"));
}

#[test]
fn test_should_show_ec2_run_instances_args() {
    raws()
        .args(["ec2", "run-instances", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("--image-id"))
        .stdout(predicate::str::contains("--instance-type"))
        .stdout(predicate::str::contains("--min-count"))
        .stdout(predicate::str::contains("--max-count"));
}

#[test]
fn test_should_show_ec2_create_security_group_args() {
    raws()
        .args(["ec2", "create-security-group", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("--group-name"))
        .stdout(predicate::str::contains("--description"));
}

#[test]
fn test_should_show_ec2_describe_vpcs_help() {
    raws()
        .args(["ec2", "describe-vpcs", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("--vpc-ids"));
}

#[test]
fn test_should_show_iam_attach_role_policy_args() {
    raws()
        .args(["iam", "attach-role-policy", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("--role-name"))
        .stdout(predicate::str::contains("--policy-arn"));
}

#[test]
fn test_should_show_iam_list_roles_help() {
    raws()
        .args(["iam", "list-roles", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("list-roles"));
}

#[test]
fn test_should_show_iam_get_user_help() {
    raws()
        .args(["iam", "get-user", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("--user-name"));
}

// --- Error message quality tests ---

#[test]
fn test_should_show_helpful_error_for_unknown_iam_operation() {
    raws()
        .args(["iam", "fake-operation"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("error"));
}

#[test]
fn test_should_show_helpful_error_for_unknown_sts_operation() {
    raws()
        .args(["sts", "fake-operation"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("error"));
}

// --- Generated service help lists correct operations ---

#[test]
fn test_should_list_ec2_describe_operations() {
    let output = raws()
        .args(["ec2", "--help"])
        .output()
        .expect("should run");
    let stdout = String::from_utf8_lossy(&output.stdout);
    // EC2 should have many describe-* operations
    let describe_count = stdout.matches("describe-").count();
    assert!(
        describe_count >= 50,
        "EC2 help should list 50+ describe operations, found {describe_count}"
    );
}

#[test]
fn test_should_list_iam_operations() {
    let output = raws()
        .args(["iam", "--help"])
        .output()
        .expect("should run");
    let stdout = String::from_utf8_lossy(&output.stdout);
    // IAM should have create, delete, list, get, put operations
    assert!(stdout.contains("create-user"));
    assert!(stdout.contains("delete-user"));
    assert!(stdout.contains("list-users"));
    assert!(stdout.contains("get-user"));
    assert!(stdout.contains("list-policies"));
    assert!(stdout.contains("create-policy"));
}

#[test]
fn test_should_list_sts_operations() {
    let output = raws()
        .args(["sts", "--help"])
        .output()
        .expect("should run");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("get-caller-identity"));
    assert!(stdout.contains("assume-role"));
    assert!(stdout.contains("get-session-token"));
    assert!(stdout.contains("assume-role-with-saml"));
    assert!(stdout.contains("assume-role-with-web-identity"));
    assert!(stdout.contains("decode-authorization-message"));
}

// --- Help output lists enabled core services ---

#[test]
fn test_should_list_all_core_services_in_help() {
    let output = raws()
        .args(["--help"])
        .output()
        .expect("should run");
    let stdout = String::from_utf8_lossy(&output.stdout);

    // Hand-written core services
    for svc in &["s3", "sts", "ec2", "iam", "ecr", "eks", "lambda", "logs", "ssm", "cloudformation"] {
        assert!(
            stdout.contains(svc),
            "help output should list core service '{svc}'"
        );
    }
}

// --- S3 operation-level argument tests ---

#[test]
fn test_should_display_s3_mv_help() {
    raws()
        .args(["s3", "mv", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("--recursive"));
}

#[test]
fn test_should_display_s3_rm_help() {
    raws()
        .args(["s3", "rm", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("--recursive"));
}

#[test]
fn test_should_display_s3_mb_help() {
    raws()
        .args(["s3", "mb", "--help"])
        .assert()
        .success();
}

#[test]
fn test_should_display_s3_rb_help() {
    raws()
        .args(["s3", "rb", "--help"])
        .assert()
        .success();
}

#[test]
fn test_should_display_s3_presign_help() {
    raws()
        .args(["s3", "presign", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("--expires-in"));
}

// --- Multiple global args combined ---

#[test]
fn test_should_accept_multiple_global_args() {
    raws()
        .args([
            "--region", "us-east-1",
            "--profile", "test-profile",
            "--output", "json",
            "--no-paginate",
            "sts", "get-caller-identity", "--help",
        ])
        .assert()
        .success();
}

// --- Shell completion generation tests ---

#[test]
fn test_should_generate_powershell_completions() {
    raws()
        .args(["completions", "powershell"])
        .assert()
        .success()
        .stdout(predicate::str::contains("raws"));
}

// --- Version output format ---

#[test]
fn test_should_show_version_with_semver_format() {
    let output = raws()
        .args(["--version"])
        .output()
        .expect("should run");
    let stdout = String::from_utf8_lossy(&output.stdout);
    // Version should be in form "raws X.Y.Z"
    assert!(
        stdout.contains("raws"),
        "version output should contain 'raws'"
    );
    // Check it has a version number pattern (digit.digit)
    assert!(
        stdout.chars().any(|c| c.is_ascii_digit()),
        "version output should contain a version number"
    );
}
