# raws - Test and Verification Strategy

## 1. Overview

This document defines the comprehensive test and verification strategy for `raws`, a Rust replacement for the AWS CLI. The strategy is designed to ensure functional correctness, behavioral compatibility with `awscli`, performance superiority, and long-term maintainability.

### Goals

- Verify that `raws` produces identical output to `awscli` for all supported commands
- Ensure all AWS API interactions are correct and complete
- Validate performance meets or exceeds `awscli` benchmarks (startup time, throughput)
- Maintain high code quality with comprehensive automated testing at every layer
- Catch regressions before they reach users

### Scope

Testing covers the entire `raws` binary: argument parsing, configuration resolution, credential management, AWS API communication, output formatting, S3 transfer operations, and error handling.

---

## 2. Analysis of the Vendored awscli Test Suite

The vendored `awscli` repository at `./vendors/aws-cli/tests/` contains approximately 386 test files with 68,484 lines of test code organized into three tiers:

### 2.1 Unit Tests (`tests/unit/`)

- **22 top-level test files** covering argument parsing, CLI driver, shorthand syntax, completions, error handling, schema validation, and output formatting
- **`customizations/`** subdirectory with per-service unit tests (S3, EC2, ECS, EKS, EMR, etc.)
- **`output/`** subdirectory with JSON, table, and text output formatter tests
- Key patterns:
  - Tests use `BaseAWSCommandParamsTest` base class that patches `os.environ` and intercepts `botocore.endpoint.Endpoint.make_request` to capture API call parameters without making real HTTP requests
  - Response fixtures are set via `self.parsed_response` / `self.parsed_responses` before running commands
  - Tests verify both the parameters sent to AWS APIs and the stdout/stderr output

### 2.2 Functional Tests (`tests/functional/`)

- **71 subdirectories** covering individual AWS services plus cross-cutting concerns
- Each service directory contains tests that exercise the CLI command end-to-end with mocked HTTP responses
- Cross-cutting test files cover:
  - `test_args.py` - Profile resolution, argument precedence
  - `test_globals.py` - Global options (region, output, profile)
  - `test_paramfile.py` - File-based parameter input
  - `test_cliinputjson.py` - JSON input handling
  - `test_generatecliskeleton.py` - Skeleton generation
  - `test_table.py` / `test_timeformat.py` - Output formatting
  - `test_streaming_output.py` - Streaming response handling
- S3 functional tests are extensive (1,368 lines for `cp` alone), covering: `cp`, `ls`, `mb`, `mv`, `presign`, `rb`, `rm`, `sync`, `website`, and S3 Object Lambda

### 2.3 Integration Tests (`tests/integration/`)

- **Smoke tests**: Parametrized list of 30+ commands that should return rc=0 and 30+ commands that should produce structured error messages
- **CLI integration tests**: Help output, version output, S3 bucket operations against real AWS
- These tests require real AWS credentials and make actual API calls

### 2.4 Key Takeaways for raws

1. The response-mocking pattern (intercepting HTTP at the endpoint layer) is the most productive testing pattern - adopt the equivalent in Rust
2. Functional tests per service with canned responses provide the best coverage/effort ratio
3. Smoke tests that verify basic request/response for each service catch wiring errors early
4. Output formatting tests are critical for compatibility - every format (JSON, text, table, YAML) needs dedicated tests
5. Configuration resolution has complex precedence rules that need exhaustive testing
6. S3 transfer operations require their own test category due to complexity (multipart, streaming, error recovery)

---

## 3. Test Pyramid

### 3.1 Unit Tests (70% of test volume)

**Location**: Inline `#[cfg(test)] mod tests` in each source file

**Scope**: Individual functions, types, and modules in isolation

**Categories**:

| Category | What to Test | Crate Dependencies |
|---|---|---|
| Argument parsing | CLI arg parsing, shorthand syntax, validation | `rstest` for parameterized tests |
| Configuration | Config file parsing, env var resolution, profile merging, precedence | `rstest`, `tempfile` |
| Credential resolution | Each credential provider in isolation (env, config, SSO token parsing, IMDS response parsing) | `rstest` |
| Output formatting | JSON, text, table, YAML formatters with known inputs | `insta` for snapshot tests |
| Error handling | Error type construction, display formatting, exit codes | `assert_matches` |
| AWS request building | Service-specific request serialization | `aws-smithy-mocks` |
| AWS response parsing | Service-specific response deserialization | `aws-smithy-mocks` |
| S3 transfer logic | Multipart threshold calculation, part sizing, retry logic | - |
| JMESPath/query | Query expression parsing and evaluation | `rstest` |

**Conventions** (per CLAUDE.md):

- Test names use `test_should_` prefix describing behavior
- Use `rstest` for parameterized tests
- Use `proptest` for property-based testing of parsing invariants
- Use `assert!(matches!(...))` for error type assertions
- Tests in the same file as the code under test

### 3.2 Integration Tests (20% of test volume)

**Location**: `tests/` directory at crate root

**Scope**: Multiple modules working together, testing through the public API or CLI binary

**Categories**:

| Category | What to Test | Infrastructure |
|---|---|---|
| CLI end-to-end (mocked) | Full command execution with mocked HTTP | `wiremock` for HTTP mocking |
| Configuration resolution | Full config file + env + profile precedence chain | `tempfile`, `assert_cmd` |
| Credential chain | Full credential resolution chain with mocked endpoints | `wiremock` |
| Output compatibility | Output format matches expected fixtures | `insta` snapshots |
| S3 transfers (mocked) | Multipart upload/download with mocked S3 responses | `wiremock` |
| Error scenarios | Network errors, auth failures, throttling, retries | `wiremock` |
| Help and version | Help text generation for all commands | `assert_cmd` |

**Key integration test patterns**:

```rust
// Example: CLI end-to-end with mocked HTTP
#[tokio::test]
async fn test_should_list_s3_buckets_with_json_output() {
    let mock_server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/"))
        .respond_with(ResponseTemplate::new(200)
            .set_body_raw(include_str!("fixtures/s3_list_buckets.xml"), "application/xml"))
        .mount(&mock_server)
        .await;

    let cmd = Command::cargo_bin("raws")
        .unwrap()
        .args(["s3api", "list-buckets", "--endpoint-url", &mock_server.uri()])
        .env("AWS_ACCESS_KEY_ID", "test")
        .env("AWS_SECRET_ACCESS_KEY", "test")
        .env("AWS_DEFAULT_REGION", "us-east-1")
        .assert()
        .success();

    // Verify JSON output structure
    let output: serde_json::Value = serde_json::from_slice(&cmd.get_output().stdout).unwrap();
    assert!(output["Buckets"].is_array());
}
```

### 3.3 End-to-End Tests (10% of test volume)

**Location**: `tests/e2e/` directory

**Scope**: Full binary execution against real or emulated AWS services

**Sub-categories**:

1. **LocalStack E2E**: Test against LocalStack container (no real AWS credentials needed)
2. **Real AWS E2E**: Test against real AWS APIs (requires credentials, runs in CI nightly)
3. **Compatibility E2E**: Run same commands against both `awscli` and `raws`, diff output

---

## 4. Mocking Strategy

### 4.1 HTTP-Level Mocking with wiremock

For integration tests that need full HTTP interaction:

```toml
[dev-dependencies]
wiremock = "0.6"
```

- Create fixture files under `tests/fixtures/` organized by service
- Fixtures are real AWS API responses (captured or constructed from API documentation)
- wiremock handles request matching (method, path, headers, body) and response templating
- Supports simulating errors: 4xx/5xx responses, connection resets, slow responses, incomplete bodies

**Fixture organization**:

```
tests/
  fixtures/
    s3/
      list_buckets_response.xml
      get_object_response.xml
      error_no_such_bucket.xml
    ec2/
      describe_instances_response.json
    iam/
      list_users_response.json
    sts/
      assume_role_response.xml
      get_caller_identity_response.xml
```

### 4.2 SDK-Level Mocking with aws-smithy-mocks

For unit tests that test SDK interaction logic without HTTP:

```toml
[dev-dependencies]
aws-smithy-mocks = "0.2"
```

- Mock at the SDK client level using `mock_client!` macro
- Define rules that match specific operations and return typed responses
- Test retry sequences by defining response chains (e.g., 503, 503, 200)
- Faster than HTTP mocking, suitable for unit tests

### 4.3 Mocking Hierarchy

| Test Level | Mock Layer | Tool | Speed |
|---|---|---|---|
| Unit test | SDK operation | `aws-smithy-mocks` | Fastest |
| Integration test | HTTP transport | `wiremock` | Fast |
| E2E (local) | AWS service | LocalStack container | Moderate |
| E2E (real) | None | Real AWS | Slowest |

---

## 5. Compatibility Testing

### 5.1 Output Compatibility Harness

Build a test harness that runs identical commands through both `awscli` and `raws`, then compares output:

```
tests/
  compatibility/
    harness.rs         # The comparison framework
    commands.yaml      # List of commands to test
    golden/            # Captured awscli output (golden files)
```

**commands.yaml structure**:

```yaml
- command: "s3 ls"
  output_format: text
  requires_fixture: s3_list_buckets

- command: "ec2 describe-instances --output json"
  output_format: json
  requires_fixture: ec2_describe_instances

- command: "iam list-users --output table"
  output_format: table
  requires_fixture: iam_list_users
```

**Comparison rules**:

- JSON output: Parse and compare structures (ignore key ordering)
- Text output: Exact string match after normalizing whitespace
- Table output: Parse table structure and compare cell values
- Timestamps: Normalize to UTC before comparison
- ARNs/IDs: Substitute with placeholders for comparison

### 5.2 Snapshot Testing with insta

```toml
[dev-dependencies]
insta = { version = "1", features = ["yaml"] }
```

- Capture output for each command and compare against stored snapshots
- Use `cargo insta review` for reviewing changes
- Store snapshots in `tests/snapshots/` organized by service
- Snapshots serve as documentation of expected behavior

### 5.3 Exit Code Compatibility

Verify exit codes match `awscli` conventions:

| Condition | Expected Exit Code |
|---|---|
| Success | 0 |
| Client error (4xx) | 254 |
| Server error (5xx) | 255 |
| Invalid arguments | 2 |
| Missing required arguments | 2 |
| No credentials | 253 |
| Connection error | 255 |

---

## 6. S3 Transfer Testing

S3 transfers are the most complex component and require dedicated testing:

### 6.1 Upload Testing

| Scenario | Test Type | Method |
|---|---|---|
| Small file upload (< 8MB) | Unit + Integration | wiremock with PutObject |
| Multipart upload threshold | Unit | Verify threshold calculation |
| Multipart upload (> 8MB) | Integration | wiremock with CreateMultipartUpload/UploadPart/CompleteMultipartUpload |
| Upload with checksum | Integration | Verify checksum headers |
| Upload retry on failure | Integration | wiremock returning 503 then 200 |
| Upload abort on unrecoverable error | Integration | wiremock returning 403 |
| Concurrent part uploads | Integration | Verify parallel requests to wiremock |
| Upload progress reporting | Integration | Verify stderr output |

### 6.2 Download Testing

| Scenario | Test Type | Method |
|---|---|---|
| Small file download | Integration | wiremock with GetObject |
| Range-based download | Integration | wiremock with Range headers |
| Download to stdout | Integration | Verify stdout content |
| Download retry | Integration | wiremock with intermittent failures |
| Download with integrity check | Integration | Verify checksum validation |

### 6.3 Sync Testing

| Scenario | Test Type | Method |
|---|---|---|
| Sync local to S3 | Integration | wiremock with ListObjects + PutObject |
| Sync S3 to local | Integration | wiremock with ListObjects + GetObject |
| Sync with delete | Integration | Verify DeleteObject calls |
| Sync with exclude/include filters | Unit + Integration | Pattern matching logic |
| Sync size-only comparison | Unit | Verify comparison logic |

### 6.4 Edge Cases

- Zero-byte files
- Files with special characters in names (Unicode, spaces, URL-encoded)
- Extremely large files (>5TB boundary)
- Symlinks
- Empty directories
- Permission errors on local filesystem

---

## 7. Configuration Testing

### 7.1 Credential Resolution Chain

Test each credential source independently and in combination, verifying precedence:

1. **Command-line arguments** (`--profile`)
2. **Environment variables** (`AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, `AWS_SESSION_TOKEN`, `AWS_PROFILE`)
3. **Config file** (`~/.aws/config`)
4. **Credentials file** (`~/.aws/credentials`)
5. **SSO** (token cache, OIDC flow)
6. **IMDS** (EC2 instance metadata - mocked)
7. **ECS task role** (container credentials - mocked)

**Testing approach**:

- Use `tempfile` to create isolated config/credentials files per test
- Use environment variable overrides per test
- Mock IMDS/ECS endpoints with `wiremock`
- Verify correct credential source is selected based on precedence

### 7.2 Config File Parsing

- Valid config with all supported fields
- Multiple profiles
- Profile inheritance (`source_profile`)
- SSO configuration fields
- Custom endpoint URLs
- Retry configuration
- Regional endpoint settings
- Invalid config (missing fields, bad syntax) produces clear error messages

### 7.3 Environment Variable Precedence

Exhaustive matrix of env vars vs config file vs CLI args, verifying which wins:

```rust
#[rstest]
#[case("us-east-1", None, None, "us-east-1")]       // CLI only
#[case(None, "us-west-2", None, "us-west-2")]        // Env only
#[case(None, None, "eu-west-1", "eu-west-1")]        // Config only
#[case("us-east-1", "us-west-2", "eu-west-1", "us-east-1")] // CLI wins
fn test_should_resolve_region_with_correct_precedence(
    #[case] cli_region: Option<&str>,
    #[case] env_region: Option<&str>,
    #[case] config_region: Option<&str>,
    #[case] expected: &str,
) { /* ... */ }
```

---

## 8. Output Format Testing

### 8.1 JSON Output

- Empty response produces no output (matches `awscli`)
- Empty list produces `[]\n`
- Nested structures are properly indented
- Unicode characters are preserved
- Binary data is base64-encoded
- Timestamps use ISO 8601 format
- Pagination tokens are excluded from output

### 8.2 Text Output

- Tab-separated values
- Nested structures are flattened
- Lists are one-per-line
- None/null values produce `None` string

### 8.3 Table Output

- Header row with column names
- Proper column alignment
- Wide terminal vs narrow terminal wrapping
- Nested data rendering
- Empty results produce appropriate message

### 8.4 YAML Output

- Valid YAML syntax
- Consistent quoting rules
- Multi-line string handling

### 8.5 JMESPath Query (`--query`)

- Simple field selection
- Nested field access
- Array slicing
- Filter expressions
- Multi-select lists and hashes
- Function calls (length, sort_by, etc.)

All output format tests should use `insta` snapshot testing for easy maintenance and review.

---

## 9. Performance Benchmarking

### 9.1 Startup Time

Measure cold-start time (time from process launch to first byte of output):

```
Target: raws --version completes in < 10ms (vs awscli ~800ms)
Target: raws s3 ls (with mocked endpoint) completes in < 50ms
```

**Measurement approach**:

- Use `hyperfine` for CLI benchmarking
- Measure in CI with consistent hardware
- Track over time to detect regressions

### 9.2 Throughput Benchmarks

| Benchmark | Measurement | Target |
|---|---|---|
| S3 upload (1GB file) | MB/s throughput | >= awscli throughput |
| S3 download (1GB file) | MB/s throughput | >= awscli throughput |
| S3 sync (1000 files) | Total wall time | < awscli time |
| Large JSON output formatting | Time to format | < awscli time |
| Pagination (10,000 items) | Total wall time | < awscli time |

### 9.3 Memory Usage

- Peak RSS during S3 upload of large file should be bounded (not proportional to file size)
- Streaming responses should not buffer entire response in memory
- Track memory usage in CI to detect leaks

### 9.4 Benchmarking Infrastructure

Use `criterion` crate for micro-benchmarks of hot paths (per CLAUDE.md: "Do not do benchmark tests in early development stage" - add benchmarks only after core functionality stabilizes):

```toml
[dev-dependencies]
criterion = { version = "0.5", features = ["html_reports"] }

[[bench]]
name = "output_formatting"
harness = false

[[bench]]
name = "argument_parsing"
harness = false
```

Use `hyperfine` in CI for macro-benchmarks:

```yaml
# In CI workflow
- name: Benchmark startup time
  run: hyperfine --warmup 3 './target/release/raws --version' 'aws --version'
```

### 9.5 Binary Size

Track binary size over time. Target: < 20MB for the release binary (stripped). Compare against `awscli` installed size (~150MB with dependencies).

---

## 10. CI/CD Pipeline Testing Strategy

### 10.1 PR Check (runs on every PR, < 5 minutes)

```yaml
jobs:
  pr-check:
    steps:
      - cargo fmt --all -- --check
      - cargo clippy --all-targets --all-features --tests --benches -- -D warnings
      - cargo clippy -- -D warnings -W clippy::pedantic  # Stricter lint
      - cargo nextest run --all-features
      - cargo deny check
      - cargo audit
```

**What runs**:

- All unit tests
- All integration tests with `wiremock` mocks
- Clippy lints (strict mode with pedantic)
- Format check
- Dependency audit (`cargo audit`, `cargo deny`)
- Snapshot test validation

**What does NOT run**:

- LocalStack E2E tests (too slow)
- Real AWS E2E tests (requires credentials)
- Performance benchmarks
- Fuzz tests

### 10.2 Merge to master (runs on every merge, < 15 minutes)

Everything from PR Check, plus:

```yaml
jobs:
  post-merge:
    services:
      localstack:
        image: localstack/localstack:latest
        ports:
          - 4566:4566
    steps:
      # ... PR check steps ...
      - cargo nextest run --all-features --run-ignored  # Include slow tests
      - cargo llvm-cov nextest --all-features --lcov --output-path lcov.info
      # LocalStack E2E
      - cargo nextest run -p raws --test e2e_localstack
      # Startup time regression check
      - hyperfine --warmup 3 './target/release/raws --version'
```

**Additional scope**:

- Code coverage generation (via `cargo-llvm-cov`)
- LocalStack E2E tests
- Startup time regression check
- Slow tests (`#[ignore]`)

### 10.3 Nightly Build (runs daily, < 60 minutes)

Everything from Merge, plus:

```yaml
jobs:
  nightly:
    steps:
      # Full E2E against real AWS
      - cargo nextest run -p raws --test e2e_aws
      # Compatibility testing against awscli
      - cargo nextest run -p raws --test compatibility
      # Performance benchmarks with historical tracking
      - cargo bench -- --output-format bencher | tee benchmark_results.txt
      # Fuzz testing (time-bounded)
      - cargo +nightly fuzz run parse_args -- -max_total_time=300
      - cargo +nightly fuzz run parse_response -- -max_total_time=300
      # Cross-platform build verification
      - cross build --target x86_64-unknown-linux-musl
      - cross build --target aarch64-unknown-linux-musl
```

**Additional scope**:

- Real AWS E2E tests (with dedicated test credentials)
- Full compatibility test suite against `awscli`
- Performance benchmark suite with historical tracking
- Time-bounded fuzz testing (5 minutes per target)
- Cross-platform build verification
- MSRV (minimum supported Rust version) check

### 10.4 Release Gate (runs before version tags)

- All nightly tests must have passed within the last 24 hours
- Full compatibility suite must pass
- Performance benchmarks must not regress beyond 10% threshold
- Binary size must not exceed threshold
- All snapshot tests must be up to date

---

## 11. LocalStack Integration Testing

### 11.1 Setup

Use `testcontainers-rs` with the LocalStack module:

```toml
[dev-dependencies]
testcontainers = "0.23"
testcontainers-modules = { version = "0.11", features = ["localstack"] }
```

### 11.2 Test Structure

```rust
use testcontainers::runners::AsyncRunner;
use testcontainers_modules::localstack::LocalStack;

#[tokio::test]
#[ignore] // Only run in CI with Docker
async fn test_should_create_and_list_s3_bucket() {
    let container = LocalStack::default().start().await.unwrap();
    let endpoint = format!(
        "http://{}:{}",
        container.get_host().await.unwrap(),
        container.get_host_port_ipv4(4566).await.unwrap(),
    );

    // Run raws against LocalStack
    let output = Command::cargo_bin("raws")
        .unwrap()
        .args(["s3", "mb", "s3://test-bucket", "--endpoint-url", &endpoint])
        .env("AWS_ACCESS_KEY_ID", "test")
        .env("AWS_SECRET_ACCESS_KEY", "test")
        .env("AWS_DEFAULT_REGION", "us-east-1")
        .output()
        .unwrap();

    assert!(output.status.success());

    // Verify bucket exists
    let output = Command::cargo_bin("raws")
        .unwrap()
        .args(["s3", "ls", "--endpoint-url", &endpoint])
        .env("AWS_ACCESS_KEY_ID", "test")
        .env("AWS_SECRET_ACCESS_KEY", "test")
        .env("AWS_DEFAULT_REGION", "us-east-1")
        .output()
        .unwrap();

    assert!(String::from_utf8_lossy(&output.stdout).contains("test-bucket"));
}
```

### 11.3 Services to Test with LocalStack

Priority services for LocalStack E2E (based on awscli usage frequency):

1. **S3** - Bucket operations, object CRUD, multipart upload/download, sync
2. **STS** - AssumeRole, GetCallerIdentity
3. **IAM** - User/role/policy CRUD
4. **EC2** - Describe operations (instances, security groups, VPCs)
5. **DynamoDB** - Table CRUD, item operations
6. **SQS** - Queue CRUD, send/receive messages
7. **SNS** - Topic CRUD, publish
8. **CloudFormation** - Stack CRUD, describe
9. **Lambda** - Function CRUD, invoke
10. **CloudWatch** - Metrics, alarms, logs

### 11.4 LocalStack Limitations

- Not all AWS services are supported in LocalStack Community Edition
- Some services have partial implementations
- Behavior may diverge from real AWS in edge cases
- Document known divergences in test annotations

---

## 12. Fuzz Testing

### 12.1 Fuzz Targets

Use `cargo-fuzz` with `libfuzzer`:

```toml
# fuzz/Cargo.toml
[package]
name = "raws-fuzz"
version = "0.0.0"
publish = false
edition = "2024"

[dependencies]
libfuzzer-sys = "0.4"
raws = { path = ".." }
```

**Fuzz targets**:

| Target | Input | Goal |
|---|---|---|
| `parse_args` | Arbitrary byte strings as CLI arguments | No panics in argument parser |
| `parse_shorthand` | Arbitrary shorthand syntax strings | No panics in shorthand parser |
| `parse_json_input` | Arbitrary JSON-like byte strings | No panics, proper error handling |
| `parse_s3_uri` | Arbitrary strings as S3 URIs | No panics, proper validation |
| `parse_config` | Arbitrary INI-like byte strings | No panics in config parser |
| `format_json_output` | Arbitrary `serde_json::Value` | No panics in JSON formatter |
| `format_table_output` | Arbitrary structured data | No panics in table formatter |
| `parse_xml_response` | Arbitrary XML byte strings | No panics in XML response parser |
| `parse_query_expression` | Arbitrary JMESPath expressions | No panics in query parser |

### 12.2 Fuzz Corpus

Seed the corpus with:

- Valid AWS CLI commands from the `awscli` test suite
- Valid AWS API responses from fixture files
- Edge-case inputs (empty strings, very long strings, Unicode, null bytes)
- Previously discovered crash inputs (saved in `fuzz/corpus/`)

### 12.3 Property-Based Testing with proptest

For structured inputs where fuzzing raw bytes is inefficient:

```rust
use proptest::prelude::*;

proptest! {
    #[test]
    fn test_s3_uri_parsing_never_panics(s in "s3://[a-z0-9.-]{1,63}(/[^\\x00]*)?") {
        let _ = parse_s3_uri(&s);
    }

    #[test]
    fn test_region_validation_accepts_valid_regions(
        region in "[a-z]{2}-[a-z]+-[0-9]{1,2}"
    ) {
        assert!(is_valid_region(&region));
    }

    #[test]
    fn test_json_output_round_trips(value: serde_json::Value) {
        let formatted = format_json(&value);
        let reparsed: serde_json::Value = serde_json::from_str(&formatted).unwrap();
        assert_eq!(value, reparsed);
    }
}
```

### 12.4 CI Integration

- Run fuzz targets in nightly CI with 5-minute time limit per target
- Store crash artifacts in the repository under `fuzz/artifacts/`
- Any crash input becomes a permanent regression test

---

## 13. Regression Testing

### 13.1 Snapshot-Based Regression

Every time a bug is fixed:

1. Add a test that reproduces the bug (fails before fix)
2. Fix the bug
3. The test now passes and its snapshot is committed
4. Any future regression will cause the snapshot test to fail

### 13.2 Golden File Testing

Maintain golden output files captured from `awscli` for key commands:

```
tests/golden/
  s3_ls_buckets.txt
  s3_ls_objects.txt
  ec2_describe_instances.json
  iam_list_users.json
  iam_list_users.table
  iam_list_users.text
  sts_get_caller_identity.json
```

These golden files are generated by running `awscli` and are compared against `raws` output in CI.

### 13.3 Performance Regression Detection

- Store benchmark results as CI artifacts
- Compare against the previous successful run
- Fail the build if any benchmark regresses beyond a configurable threshold (default: 10%)
- Use `criterion`'s built-in comparison for micro-benchmarks
- Use `hyperfine`'s `--export-json` for macro-benchmarks

---

## 14. Testing Crate Dependencies

Summary of testing-related dependencies:

```toml
[dev-dependencies]
# Test framework
rstest = "0.25"                    # Parameterized tests
proptest = "1"                     # Property-based testing
assert_matches = "1.5"             # Pattern matching assertions

# CLI testing
assert_cmd = "2"                   # CLI binary testing
predicates = "3"                   # Assertion predicates

# Snapshot testing
insta = { version = "1", features = ["yaml", "json"] }

# HTTP mocking
wiremock = "0.6"                   # HTTP mock server

# AWS SDK mocking
aws-smithy-mocks = "0.2"          # SDK-level mocking

# Container testing
testcontainers = "0.23"
testcontainers-modules = { version = "0.11", features = ["localstack"] }

# Filesystem testing
tempfile = "3"                     # Temporary files/directories

# Fuzzing (in fuzz/Cargo.toml)
# libfuzzer-sys = "0.4"
```

---

## 15. Test Organization and Conventions

### 15.1 Directory Structure

```
src/
  lib.rs                           # Unit tests inline
  cli/
    mod.rs                         # Unit tests inline
    args.rs                        # Unit tests inline
  config/
    mod.rs                         # Unit tests inline
  ...

tests/
  common/
    mod.rs                         # Shared test utilities
    fixtures.rs                    # Fixture loading helpers
    wiremock_helpers.rs            # wiremock setup helpers
  integration/
    cli_test.rs                    # CLI integration tests
    config_test.rs                 # Configuration integration tests
    credential_test.rs             # Credential resolution tests
    output_test.rs                 # Output format tests
    s3_transfer_test.rs            # S3 transfer tests
  e2e/
    localstack_test.rs             # LocalStack E2E tests
    aws_test.rs                    # Real AWS E2E tests (nightly)
    compatibility_test.rs          # awscli compatibility tests
  fixtures/
    s3/                            # S3 response fixtures
    ec2/                           # EC2 response fixtures
    iam/                           # IAM response fixtures
    ...
  golden/                          # Golden output files from awscli
  snapshots/                       # insta snapshot files

benches/
  output_formatting.rs             # Output formatter benchmarks
  argument_parsing.rs              # Argument parsing benchmarks

fuzz/
  Cargo.toml
  fuzz_targets/
    parse_args.rs
    parse_shorthand.rs
    parse_config.rs
    parse_s3_uri.rs
    format_json_output.rs
    parse_xml_response.rs
    parse_query_expression.rs
  corpus/                          # Seed corpus files
  artifacts/                       # Crash artifacts
```

### 15.2 Test Naming Conventions

```rust
// Unit tests: test_should_{expected_behavior}[_when_{condition}]
#[test]
fn test_should_parse_s3_uri_with_key() { }

#[test]
fn test_should_return_error_when_bucket_name_is_empty() { }

// Integration tests: test_should_{expected_behavior}_integration
#[tokio::test]
async fn test_should_list_buckets_with_json_output_integration() { }

// E2E tests: test_should_{expected_behavior}_e2e
#[tokio::test]
#[ignore]
async fn test_should_create_and_delete_bucket_e2e() { }

// Parameterized tests with rstest
#[rstest]
#[case("json", expected_json_output())]
#[case("text", expected_text_output())]
#[case("table", expected_table_output())]
fn test_should_format_list_users_in_correct_format(
    #[case] format: &str,
    #[case] expected: &str,
) { }
```

### 15.3 Test Isolation

- Each test must be independent and able to run in any order
- Use `tempfile::TempDir` for filesystem isolation
- Use per-test environment variable scoping (never mutate global env)
- Use unique port allocation for `wiremock` mock servers (automatic)
- Use unique resource names in LocalStack tests

### 15.4 Test Tagging with Attributes

```rust
#[test]                          // Fast unit test
#[tokio::test]                   // Async test
#[ignore]                        // Slow test (run with --ignored)
#[cfg(feature = "localstack")]   // Requires LocalStack
```

---

## 16. Security Testing

### 16.1 Credential Safety

- Verify credentials are never logged (even at trace level)
- Verify credentials are never included in error messages
- Verify credentials are redacted in `Debug` output
- Verify credentials are scrubbed from process arguments (ps output)
- Test `secrecy` crate integration for in-memory credential handling

### 16.2 Input Validation

- Command injection via argument values
- Path traversal in S3 key names and local file paths
- Header injection in custom headers
- Unicode normalization attacks in bucket/key names

### 16.3 TLS Validation

- Verify `rustls` is used (not `native-tls`)
- Verify certificate validation is enforced by default
- Verify `--no-verify-ssl` flag properly disables validation when explicitly requested
- Verify no downgrade to HTTP is possible for AWS endpoints

### 16.4 Dependency Security

- `cargo audit` in every CI run
- `cargo deny check` for license and ban policies
- Pin dependency versions to avoid supply chain attacks

---

## 17. Metrics and Quality Gates

### 17.1 Coverage Targets

| Category | Target |
|---|---|
| Line coverage (overall) | >= 80% |
| Branch coverage (overall) | >= 70% |
| Line coverage (argument parsing) | >= 95% |
| Line coverage (configuration) | >= 95% |
| Line coverage (credential resolution) | >= 90% |
| Line coverage (output formatting) | >= 95% |
| Line coverage (S3 transfers) | >= 85% |

### 17.2 Quality Gates for PR Merge

- All tests pass
- No new clippy warnings (pedantic mode)
- Code coverage does not decrease
- No new security advisories (`cargo audit`)
- All snapshot tests up to date
- Binary size does not increase by more than 5% without justification

### 17.3 Quality Gates for Release

- All nightly tests have passed
- Compatibility suite passes against latest `awscli`
- Performance benchmarks within 10% of previous release
- No known critical or high severity bugs
- All documentation tests pass

---

## 18. Implementation Phases

### Phase 1: Foundation (alongside initial development)

- Set up `cargo nextest` as the test runner (already done in Makefile)
- Configure `cargo-llvm-cov` for coverage
- Add `rstest`, `assert_cmd`, `predicates`, `insta`, `tempfile` as dev-dependencies
- Create `tests/common/mod.rs` with shared utilities
- Write unit tests for each module as it is developed
- Set up snapshot testing workflow

### Phase 2: Integration Testing (after core CLI framework)

- Add `wiremock` and create fixture infrastructure
- Build CLI integration test suite
- Create golden files from `awscli` output
- Set up compatibility test harness

### Phase 3: E2E and Performance (after major features complete)

- Add `testcontainers` and LocalStack integration
- Create E2E test suite
- Set up `criterion` benchmarks for hot paths
- Add `hyperfine` benchmarking to CI
- Set up performance regression detection

### Phase 4: Advanced Testing (ongoing)

- Add fuzz targets as parsers are implemented
- Add `proptest` property tests for invariants
- Expand compatibility test coverage
- Cross-platform testing (Linux, macOS, Windows)
- Add security-focused tests

---

## 19. Appendix: awscli Test Suite File Inventory

For reference, the vendored awscli test suite organization:

| Directory | File Count | Line Count (approx) | Description |
|---|---|---|---|
| `tests/unit/` | ~60 | ~25,000 | Unit tests with mocked HTTP |
| `tests/functional/` | ~300 | ~38,000 | Per-service functional tests |
| `tests/integration/` | ~10 | ~3,500 | Real AWS integration tests |
| `tests/dependencies/` | ~5 | ~2,000 | Dependency validation tests |
| **Total** | **~386** | **~68,500** | |

The `awscli` test suite demonstrates that the majority of testing value comes from functional tests with mocked HTTP responses. The `raws` strategy follows this pattern, with `wiremock`-based integration tests as the primary testing workhouse, supplemented by SDK-level unit tests and selective E2E testing.
