# raws Implementation Plan

## 1. Executive Summary

`raws` is a Rust-native replacement for the AWS CLI (`awscli`). This document lays out the phased strategy for achieving feature parity with awscli v1 (vendored at `./vendors/aws-cli`, version 1.44.33), leveraging the official AWS SDK for Rust (`aws-sdk-*` crates) for all service API calls.

### Scope of awscli

| Metric | Count |
|--------|-------|
| Service data models (botocore) | 410 |
| Total API operations | 17,483 |
| Customization Python code | ~30,000 lines |
| Total awscli Python code | ~40,600 lines |
| Example documentation files | 5,838 (.rst) |
| Services with customizations | ~40 (in customizations/) |
| S3 high-level commands code | ~5,000 lines |
| Top service by operations | EC2 (749 ops) |

### Key Design Decisions

1. **Use AWS SDK for Rust** for all API calls -- no HTTP-level reimplementation
2. **Code-generate CLI commands** from botocore service model JSON files
3. **Use clap** (derive + builder hybrid) for argument parsing
4. **Phase delivery** starting with core framework, then most-used services

---

## 2. How awscli Works Internally

### Architecture Overview

awscli is built on a layered architecture:

```
User Input
  -> CLIDriver (clidriver.py)
    -> MainArgParser (global args: --region, --profile, --output, --query, etc.)
    -> ServiceCommand (one per service: ec2, s3, iam, etc.)
      -> ServiceArgParser (operation selection)
      -> ServiceOperation (one per API call: describe-instances, etc.)
        -> ArgTableArgParser (operation-specific args from service model)
        -> CLIOperationCaller
          -> botocore client.method(**params)
          -> Formatter (json | text | table)
```

### Key Components

| Component | File | Purpose |
|-----------|------|---------|
| CLI Driver | `clidriver.py` | Top-level entry, dispatches to services |
| Commands | `commands.py` | Abstract CLICommand interface |
| Arg Parser | `argparser.py` | Wraps argparse with custom parsers |
| Arg Process | `argprocess.py` | Shorthand syntax, param unpacking |
| Formatter | `formatter.py` | JSON, text, table output formatting |
| Table | `table.py` | ASCII table rendering with color |
| Text | `text.py` | Tab-separated text output |
| Handlers | `handlers.py` | Event-driven plugin registration |
| Customizations | `customizations/` | Service-specific behavior overrides |
| Paginate | `customizations/paginate.py` | Unified pagination (--starting-token, --max-items) |
| Waiters | `customizations/waiters.py` | `aws <svc> wait <waiter-name>` commands |
| S3 | `customizations/s3/` | High-level s3 cp/sync/mv/ls/mb/rb |
| Configure | `customizations/configure/` | `aws configure` command family |

### Event-Driven Customization Model

awscli uses a botocore event system to hook into the command lifecycle. `handlers.py` registers ~60 customization handlers that:

- Rename arguments for consistency (`argrename.py`)
- Add/remove/modify commands (`removals.py`, `preview.py`)
- Inject extra arguments (streaming output, boolean params)
- Override operation behavior (S3 high-level commands, CloudFormation deploy)
- Fix documentation and pagination quirks

### Service Model Structure (botocore)

Each service has a data directory containing:

| File | Purpose |
|------|---------|
| `service-2.json` | Full API model: operations, shapes, metadata |
| `paginators-1.json` | Pagination token mappings |
| `waiters-2.json` | Waiter definitions (polling configs) |
| `completions-1.json` | Shell completion hints |
| `endpoint-rule-set-1.json` | Endpoint resolution rules |

Example `service-2.json` structure:
```json
{
  "version": "2.0",
  "metadata": {
    "apiVersion": "2016-11-15",
    "endpointPrefix": "ec2",
    "protocol": "ec2",
    "serviceId": "EC2",
    "signatureVersion": "v4"
  },
  "operations": {
    "DescribeInstances": {
      "name": "DescribeInstances",
      "http": { "method": "POST", "requestUri": "/" },
      "input": { "shape": "DescribeInstancesRequest" },
      "output": { "shape": "DescribeInstancesResult" }
    }
  },
  "shapes": {
    "DescribeInstancesRequest": {
      "type": "structure",
      "members": {
        "InstanceIds": { "shape": "InstanceIdStringList" },
        "MaxResults": { "shape": "Integer" }
      }
    }
  }
}
```

---

## 3. AWS SDK for Rust Assessment

### Current State (as of early 2025)

- **GA since November 2023**, actively maintained by AWS
- **400+ service crates** on crates.io (`aws-sdk-{service}`)
- Latest `aws-sdk-s3` at v1.121.0, `aws-config` at v1.8.13+
- Requires Rust 1.88.0+ minimum
- Built on `smithy-rs` code generator (Kotlin) from Smithy models
- Runtime stack: Tokio + Hyper + Tower middleware + `rustls`

### What the Rust SDK Provides

| Feature | Status | Notes |
|---------|--------|-------|
| Service API calls | GA | All 400+ services |
| Credential chain | GA | Env, profile, SSO, IMDS, ECS, assume-role |
| Region resolution | GA | Env, profile, IMDS |
| Retry with backoff | GA | Standard + adaptive strategies |
| Paginators | GA | `into_paginator()` on operation builders |
| Waiters | GA | `<service>::client::Waiters` trait |
| Endpoint resolution | GA | Endpoint rules engine |
| HTTP client | GA | `rustls` + `aws-lc-rs` by default |
| S3 Transfer Manager | Developer Preview | `aws-sdk-s3-transfer-manager` v0.1.3 |
| S3 Express One Zone | GA | Supported |

### What the Rust SDK Does NOT Provide

These are what `raws` must implement:

1. **CLI argument parsing** -- the SDK is a library, not a CLI
2. **Output formatting** -- JSON, text, table, YAML
3. **JMESPath `--query` filtering** -- needs `jmespath`/`jmespatch` crate
4. **Shorthand syntax** -- awscli's `--filters Name=foo,Values=bar` syntax
5. **S3 high-level commands** -- `cp`, `sync`, `mv`, `ls`, `mb`, `rb`, `presign`, `website`
6. **`aws configure`** -- interactive config/credential file management
7. **Waiter CLI integration** -- `aws <svc> wait <name>` subcommands
8. **Pagination CLI args** -- `--starting-token`, `--max-items`, `--page-size`
9. **CLI-specific customizations** -- arg renames, doc fixes, service quirks
10. **Shell completions** -- bash, zsh, fish
11. **Plugin system** -- if desired (awscli has a plugin mechanism)
12. **Help system** -- man-page style help from operation docs

---

## 4. Implementation Strategy

### 4.1 Code Generation Architecture

The core insight: with 410 services and 17,483 operations, hand-writing CLI bindings is infeasible. We must **code-generate** from the botocore service model JSON files.

#### Code Generator Design

Build a Rust build-time (or offline) code generator that:

1. Reads `service-2.json` for each service
2. Reads `paginators-1.json` and `waiters-2.json`
3. Generates:
   - A clap `Command` definition for each service
   - A clap `Command` for each operation within the service
   - Argument definitions from the operation's input shape
   - A dispatch function that maps parsed args to SDK client calls
   - Paginator integration where applicable
   - Waiter subcommands (`wait`) where applicable

#### Generator Output Structure

```
src/
  generated/
    mod.rs              # Service registry
    ec2/
      mod.rs            # Service command + operation dispatch
      describe_instances.rs
      run_instances.rs
      ...
    s3api/
      mod.rs
      ...
    iam/
      mod.rs
      ...
```

#### Why Not Use smithy-rs Directly?

smithy-rs generates SDK client crates, not CLI bindings. Our code generator is different:
- Input: botocore JSON models (same source data, easier to parse than Smithy IDL)
- Output: clap CLI command trees + glue code that calls the already-generated SDK crates

#### Shape-to-Argument Mapping

| Botocore Shape Type | CLI Argument Type | Notes |
|--------------------|-------------------|-------|
| `string` | `String` | Direct mapping |
| `integer` / `long` | `i64` | Parse from string |
| `boolean` | `bool` | `--flag` / `--no-flag` |
| `timestamp` | `String` | ISO 8601 string |
| `blob` | `String` | Base64 or file:// URI |
| `list` | `Vec<String>` | Space-separated or JSON |
| `map` | `String` | JSON or shorthand |
| `structure` | `String` | JSON or shorthand |

### 4.2 CLI Framework (clap)

Use **clap 4.x** with a hybrid approach:

- **Derive macros** for the top-level `raws` command and global args
- **Builder API** for dynamically-generated service/operation commands (from codegen)

```rust
#[derive(Parser)]
#[command(name = "raws", about = "AWS CLI in Rust")]
struct Cli {
    #[arg(long, global = true)]
    region: Option<String>,

    #[arg(long, global = true)]
    profile: Option<String>,

    #[arg(long, global = true, value_enum)]
    output: Option<OutputFormat>,

    #[arg(long, global = true)]
    query: Option<String>,

    #[arg(long, global = true)]
    endpoint_url: Option<String>,

    #[arg(long, global = true)]
    no_paginate: bool,

    #[arg(long, global = true)]
    no_sign_request: bool,

    #[arg(long, global = true)]
    debug: bool,

    #[command(subcommand)]
    service: ServiceCommand,
}
```

### 4.3 Configuration & Credentials

Leverage `aws-config` crate which already implements the full credential chain:

| Provider | Source | aws-config Support |
|----------|--------|-------------------|
| Environment | `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY` | Yes |
| Profile | `~/.aws/credentials`, `~/.aws/config` | Yes |
| SSO | `aws sso login` tokens | Yes |
| IMDS | EC2 instance metadata | Yes |
| ECS | Container credentials | Yes |
| Assume Role | STS AssumeRole chain | Yes |
| Web Identity | OIDC token file | Yes |

`raws` needs to implement:
- `raws configure` -- interactive setup (write `~/.aws/config` and `~/.aws/credentials`)
- `raws configure set/get/list` -- non-interactive config management
- `raws configure sso` -- SSO profile setup
- Profile selection via `--profile` or `AWS_PROFILE`

### 4.4 Output Formatting

Implement four output formatters matching awscli behavior:

| Format | Description | Crate |
|--------|-------------|-------|
| `json` | Pretty-printed JSON | `serde_json` |
| `text` | Tab-separated flat text | Custom (port from `text.py`) |
| `table` | ASCII table with optional color | Custom (port from `table.py`) |
| `yaml` | YAML output (awscli v2 feature) | `serde_yaml` |

Plus JMESPath `--query` filtering using the `jmespatch` crate (maintained fork).

### 4.5 Pagination

The AWS Rust SDK already provides paginators via `into_paginator()`. For the CLI layer:

1. Add `--starting-token`, `--max-items`, `--page-size` global arguments
2. When `--no-paginate` is set, make a single API call
3. Default behavior: auto-paginate and merge results (matching awscli)
4. The code generator reads `paginators-1.json` to know which operations support pagination

### 4.6 Waiters

The AWS Rust SDK provides waiters via the `Waiters` trait. For the CLI:

1. Code generator reads `waiters-2.json` for each service
2. Generates `wait` subcommand with one sub-subcommand per waiter
3. Each waiter command accepts the same args as the underlying operation
4. Example: `raws ec2 wait instance-running --instance-ids i-1234567890`

### 4.7 S3 High-Level Commands

The most complex customization. awscli provides `aws s3` (distinct from `aws s3api`):

| Command | Description | Complexity |
|---------|-------------|------------|
| `s3 ls` | List buckets/objects | Medium |
| `s3 cp` | Copy files to/from S3 | High (multipart, streaming) |
| `s3 mv` | Move files (copy + delete) | High |
| `s3 sync` | Sync directory trees | Very High (comparison, filters) |
| `s3 rm` | Delete objects | Medium |
| `s3 mb` | Make bucket | Low |
| `s3 rb` | Remove bucket | Low |
| `s3 presign` | Generate presigned URL | Low |
| `s3 website` | Configure website hosting | Low |

**Strategy**: Use `aws-sdk-s3-transfer-manager` (developer preview, v0.1.3) for multipart upload/download when it stabilizes. For initial implementation, build on `aws-sdk-s3` directly with manual multipart handling. The transfer manager supports:
- Automatic request splitting for parallel transfers
- Automatic retry of failed chunks
- Directory-level operations
- Dynamic parallelism tuning

Key S3 subsystems to implement:
- **FileGenerator**: Walk local dirs or list S3 prefixes
- **Comparator**: Determine which files need sync (size, mtime, etag)
- **Filters**: `--include`, `--exclude` glob patterns
- **TransferConfig**: Multipart thresholds, concurrency, part size
- **S3Handler**: Orchestrate transfers with progress reporting

### 4.8 Shorthand Syntax

awscli supports shorthand syntax for complex parameters:
```
--filters Name=instance-state-name,Values=running
--tag-specifications ResourceType=instance,Tags=[{Key=Name,Value=test}]
```

This requires a custom parser that converts shorthand notation into the JSON structure expected by the SDK. Port the logic from `argprocess.py` / `shorthand.py`.

---

## 5. Phased Delivery Plan

### Phase 0: Foundation (Weeks 1-3)

**Goal**: Skeleton CLI that can make one real API call.

- [ ] Project structure: binary crate + library crate workspace
- [ ] clap top-level command with global args (region, profile, output, query, debug, endpoint-url)
- [ ] `aws-config` integration for credential/region loading
- [ ] Output formatter trait + JSON formatter
- [ ] Error handling framework (anyhow + thiserror)
- [ ] Tracing/logging setup
- [ ] One hand-written service: `raws sts get-caller-identity`

**Deliverable**: `raws --profile myprofile sts get-caller-identity` works.

### Phase 1: Code Generator MVP (Weeks 4-7)

**Goal**: Auto-generate CLI bindings for all services.

- [ ] Botocore JSON model parser (read service-2.json, paginators-1.json, waiters-2.json)
- [ ] Code generator: service -> clap Command + operation dispatch
- [ ] Shape-to-argument mapping (all primitive types)
- [ ] Complex type handling (structures, lists, maps as JSON input)
- [ ] `--cli-input-json` support (pass entire request as JSON file)
- [ ] Generate all 410 services (compile-time feature flags to control which are included)
- [ ] Text output formatter
- [ ] Table output formatter
- [ ] YAML output formatter

**Deliverable**: `raws ec2 describe-instances --region us-east-1` works with all output formats.

### Phase 2: CLI Polish (Weeks 8-10)

**Goal**: Feature parity for basic CLI behavior.

- [ ] JMESPath `--query` filtering
- [ ] Shorthand syntax parser
- [ ] Auto-pagination with `--starting-token`, `--max-items`, `--page-size`
- [ ] Waiter subcommands (`raws <svc> wait <name>`)
- [ ] `raws configure` (interactive, set, get, list)
- [ ] `--no-paginate`, `--no-sign-request`, `--no-verify-ssl`
- [ ] `--cli-read-timeout`, `--cli-connect-timeout`
- [ ] `--ca-bundle` support
- [ ] Shell completions (bash, zsh, fish) via clap_complete
- [ ] `--generate-cli-skeleton` support
- [ ] Help text from service model documentation
- [ ] `--debug` verbose logging
- [ ] `--version`

**Deliverable**: Full CLI behavior matching awscli for all auto-generated service commands.

### Phase 3: S3 High-Level Commands (Weeks 11-15)

**Goal**: Full `raws s3` command suite.

- [ ] `s3 ls` -- list buckets and objects
- [ ] `s3 mb` / `s3 rb` -- make/remove bucket
- [ ] `s3 presign` -- generate presigned URLs
- [ ] `s3 cp` -- copy local<->S3 and S3<->S3
  - [ ] Multipart upload for large files
  - [ ] Byte-range download for large files
  - [ ] Progress bar
  - [ ] Content-type detection
  - [ ] `--storage-class`, `--acl`, `--sse` options
- [ ] `s3 mv` -- move (copy + delete)
- [ ] `s3 rm` -- delete objects (recursive)
- [ ] `s3 sync` -- bidirectional sync
  - [ ] File comparison (size, timestamp, etag)
  - [ ] `--include`/`--exclude` filters
  - [ ] `--delete` flag
  - [ ] `--dryrun`
- [ ] `s3 website` -- configure static website hosting
- [ ] Transfer configuration (multipart threshold, part size, concurrency)

**Deliverable**: `raws s3 sync ./local s3://bucket/prefix --delete` works.

### Phase 4: Service Customizations (Weeks 16-19)

**Goal**: Implement the most important service-specific customizations.

Priority customizations (based on usage frequency):

| Priority | Customization | Description |
|----------|---------------|-------------|
| P0 | `configure sso` | SSO profile configuration |
| P0 | `ec2` customizations | Security group simplification, run-instances |
| P0 | Boolean params | `--no-` prefix for boolean args |
| P0 | Streaming output | Download to file for blob responses |
| P1 | `cloudformation deploy` | Stack deployment |
| P1 | `cloudformation package` | Template packaging |
| P1 | `ecr get-login-password` | Docker auth |
| P1 | `eks update-kubeconfig` | Kubernetes config |
| P1 | `logs tail` | CloudWatch log streaming |
| P1 | `lambda invoke` | Lambda invocation with payload |
| P2 | `emr` customizations | EMR cluster management |
| P2 | `codedeploy` customizations | Deployment management |
| P2 | `rds generate-db-auth-token` | RDS IAM auth |
| P2 | `ecs execute-command` | ECS Exec |

### Phase 5: Production Readiness (Weeks 20-22)

- [ ] Comprehensive integration test suite (against AWS or localstack)
- [ ] Performance benchmarking vs awscli
- [ ] Binary size optimization (feature flags for service subsets)
- [ ] Cross-platform builds (Linux x86_64, ARM64, macOS, Windows)
- [ ] CI/CD pipeline
- [ ] Documentation
- [ ] Homebrew formula, cargo-binstall, GitHub releases

---

## 6. Service Prioritization

### Tier 1 -- Launch (Must Have)

Services most commonly used in production workflows:

| Service | CLI Name | Operations | Rationale |
|---------|----------|------------|-----------|
| STS | `sts` | 9 | Identity verification, assume-role |
| S3 | `s3` + `s3api` | 110 + custom | Most used service |
| EC2 | `ec2` | 749 | Core compute |
| IAM | `iam` | 176 | Security management |
| Lambda | `lambda` | 66 | Serverless |
| CloudFormation | `cloudformation` | 53 | IaC |
| ECS | `ecs` | 56 | Container orchestration |
| EKS | `eks` | 33 | Kubernetes |
| DynamoDB | `dynamodb` | 35 | NoSQL database |
| CloudWatch Logs | `logs` | 34 | Logging |
| SSM | `ssm` | 146 | Systems management |
| ECR | `ecr` | 30 | Container registry |
| Route 53 | `route53` | 26 | DNS |
| SNS | `sns` | 25 | Notifications |
| SQS | `sqs` | 22 | Message queues |

### Tier 2 -- Fast Follow

| Service | CLI Name | Operations |
|---------|----------|------------|
| RDS | `rds` | 163 |
| ElastiCache | `elasticache` | 89 |
| Secrets Manager | `secretsmanager` | 21 |
| KMS | `kms` | 37 |
| CloudFront | `cloudfront` | 152 |
| API Gateway | `apigateway` / `apigatewayv2` | 124 / 51 |
| Step Functions | `stepfunctions` | 29 |
| CodeBuild | `codebuild` | 42 |
| CodePipeline | `codepipeline` | 28 |
| EventBridge | `events` | 34 |

### Tier 3 -- All Remaining

All other 380+ services via code generation. These work automatically once the code generator is complete -- they just need testing.

---

## 7. Dependency Choices

### Core Dependencies

| Crate | Version | Purpose |
|-------|---------|---------|
| `clap` | ~4.5 | CLI argument parsing |
| `clap_complete` | ~4.5 | Shell completion generation |
| `aws-config` | ~1.8 | Credential and region loading |
| `aws-sdk-*` | ~1.x | Per-service SDK crates |
| `tokio` | ~1.47 | Async runtime |
| `serde` | ~1.0 | Serialization framework |
| `serde_json` | ~1.0 | JSON formatting |
| `serde_yaml` | ~0.9 | YAML formatting |
| `jmespatch` | latest | JMESPath query support |
| `anyhow` | ~1.0 | Application error handling |
| `thiserror` | ~2.0 | Library error types |
| `tracing` | ~0.1 | Structured logging |
| `tracing-subscriber` | ~0.3 | Log output configuration |
| `comfy-table` | latest | ASCII table rendering |
| `console` | latest | Terminal colors and styling |
| `indicatif` | latest | Progress bars (for S3 transfers) |
| `dialoguer` | latest | Interactive prompts (for configure) |
| `dirs` | latest | Platform-specific directories |

### Build-Time Dependencies

| Crate | Purpose |
|-------|---------|
| `serde_json` | Parse botocore model JSON |
| `heck` | Case conversion (PascalCase <-> snake_case <-> kebab-case) |
| `quote` + `proc-macro2` | If using proc macros for codegen |

---

## 8. Binary Size and Compile Time Strategy

### The Problem

410 services with 17,483 operations would create an enormous binary. EC2 alone has 749 operations and 3,872 shapes.

### Solutions

1. **Cargo feature flags per service**: Each service is gated behind a feature flag. Default features include Tier 1 services. Users can compile a custom subset.

```toml
[features]
default = ["s3", "ec2", "iam", "lambda", "sts", "cloudformation", "ecs", "eks"]
full = ["s3", "ec2", "iam", ..., "xray"]
s3 = ["dep:aws-sdk-s3"]
ec2 = ["dep:aws-sdk-ec2"]
# ... etc
```

2. **Lazy service loading**: For a "full" build, consider dlopen or lazy initialization to avoid linking all service code at startup.

3. **Compile-time code generation**: Use `build.rs` or offline generation to create service modules only for enabled features.

4. **LTO and strip**: Use link-time optimization and symbol stripping for release builds.

---

## 9. Code Generator Technical Design

### Input

- `vendors/aws-cli/` or system-installed botocore data directory
- `service-2.json`, `paginators-1.json`, `waiters-2.json` per service

### Processing Pipeline

```
Read service-2.json
  -> Parse metadata (service name, protocol, endpoint prefix)
  -> Parse operations (name, input shape, output shape, errors, http)
  -> Parse shapes (types, members, required, enum values, documentation)
  -> Read paginators-1.json (token mappings per operation)
  -> Read waiters-2.json (waiter definitions)

Generate Rust code:
  -> Service module (mod.rs with clap Command)
  -> Per-operation function:
      1. clap Arg definitions from input shape members
      2. Argument parsing + validation
      3. SDK client call construction
      4. Response handling + formatting
  -> Paginator integration
  -> Waiter subcommands
```

### Shape Resolution

Shapes reference other shapes recursively. The generator must:

1. Build a shape registry from the `shapes` section
2. Resolve `$ref`-style shape references
3. Handle recursive shapes (e.g., nested structures)
4. Map each shape to a Rust type for argument parsing
5. Handle required vs optional members
6. Generate shorthand syntax support for top-level structure members

### Output Mapping

For each operation's output shape, generate code that:

1. Serializes the response to `serde_json::Value`
2. Strips `ResponseMetadata` (matching awscli behavior)
3. Applies JMESPath query if `--query` is set
4. Passes through the selected output formatter

---

## 10. Risk Assessment

| Risk | Severity | Mitigation |
|------|----------|------------|
| Binary size explosion | High | Feature flags, service subsets |
| Compile time | High | Feature flags, incremental compilation |
| Service model quirks | Medium | Test against real AWS APIs |
| S3 transfer complexity | High | Leverage transfer manager when stable, thorough testing |
| Shorthand syntax corner cases | Medium | Port awscli parser logic, extensive tests |
| Breaking changes in botocore models | Low | Pin vendored version, update cycle |
| AWS SDK Rust breaking changes | Low | SDK is GA, follows semver |

---

## 11. Success Metrics

### Phase 0-1 (Foundation)
- `raws sts get-caller-identity` matches awscli output exactly
- All 410 services compile (with feature flags)
- CI pipeline green

### Phase 2 (CLI Polish)
- `--query`, `--output`, pagination work for all services
- Shell completions work
- `raws configure` can set up credentials

### Phase 3 (S3)
- `raws s3 sync` matches awscli behavior for common cases
- Transfer performance within 80% of awscli

### Phase 5 (Production)
- Binary startup < 10ms (vs ~800ms for Python awscli)
- Memory usage < 50MB for typical operations
- Pass compatibility tests against awscli for Tier 1 services
