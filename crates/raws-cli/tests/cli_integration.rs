//! CLI integration tests for the raws binary.
//!
//! These are the most valuable tests in the project: they exercise the fully
//! compiled binary end-to-end, catching issues that unit tests cannot (broken
//! codegen output, missing feature flags, clap wiring errors, etc.).

use assert_cmd::Command;
use predicates::prelude::*;

fn raws() -> Command {
    Command::cargo_bin("raws").expect("raws binary should be available")
}

/// Verifies the binary boots, all services register, and global arg parsing
/// works. If any generated module has a clap conflict or a registration
/// error, this test catches it.
#[test]
fn test_should_boot_with_all_services_and_global_args() {
    // Combine every global arg to catch conflicts between them
    raws()
        .args([
            "--region",
            "us-east-1",
            "--profile",
            "test",
            "--output",
            "json",
            "--no-paginate",
            "--debug",
            "--query",
            "foo",
            "sts",
            "get-caller-identity",
            "--help",
        ])
        .assert()
        .success();
}

/// Verifies that generated EC2 operations expose the correct CLI arguments.
/// EC2 is the largest generated service (500+ operations). If codegen
/// produces wrong arg names, this catches it before users hit it.
#[test]
fn test_should_expose_correct_args_for_generated_operations() {
    // EC2 describe-instances: --instance-ids is a list, --max-results is an int
    raws()
        .args(["ec2", "describe-instances", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("--instance-ids"))
        .stdout(predicate::str::contains("--max-results"));

    // STS assume-role: --role-arn and --role-session-name are required
    raws()
        .args(["sts", "assume-role", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("--role-arn"))
        .stdout(predicate::str::contains("--role-session-name"));

    // IAM create-role: verifies kebab-case conversion of long names
    raws()
        .args(["iam", "create-role", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("--assume-role-policy-document"));
}

/// Verifies that hand-written services expose their custom subcommands.
/// These aren't generated -- they're manually coded, so we need to ensure
/// they didn't get broken by codegen changes.
#[test]
fn test_should_expose_hand_written_service_commands() {
    let cases = [
        ("s3", vec!["ls", "cp", "sync", "mv", "rm", "presign"]),
        ("ecr", vec!["get-login-password"]),
        ("eks", vec!["update-kubeconfig"]),
        ("logs", vec!["tail"]),
        ("lambda", vec!["invoke"]),
        ("cloudformation", vec!["deploy"]),
        ("ssm", vec!["start-session"]),
    ];
    for (svc, subcmds) in &cases {
        let output = raws().args([*svc, "--help"]).output().expect("should run");
        let stdout = String::from_utf8_lossy(&output.stdout);
        for cmd in subcmds {
            assert!(stdout.contains(cmd), "{svc} --help should list '{cmd}'");
        }
    }
}

/// Verifies error handling for invalid input. The binary should produce
/// useful error messages, not panics or empty output.
#[test]
fn test_should_produce_errors_for_invalid_input() {
    // No subcommand
    raws()
        .assert()
        .failure()
        .stderr(predicate::str::is_empty().not());

    // Unknown service
    raws().arg("nonexistent-service").assert().failure();

    // Unknown operation on a generated service
    raws()
        .args(["ec2", "nonexistent-operation"])
        .assert()
        .failure();

    // Invalid output format
    raws()
        .args(["--output", "xml", "s3", "ls"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("invalid output format"));
}

/// Verifies shell completion generation produces syntactically valid output.
/// Broken completions are hard to debug so this catches regressions early.
#[test]
fn test_should_generate_valid_shell_completions() {
    raws()
        .args(["completions", "bash"])
        .assert()
        .success()
        .stdout(predicate::str::contains("complete"));

    raws()
        .args(["completions", "zsh"])
        .assert()
        .success()
        .stdout(predicate::str::contains("#compdef raws"));

    raws()
        .args(["completions", "fish"])
        .assert()
        .success()
        .stdout(predicate::str::contains("complete -c raws"));
}
