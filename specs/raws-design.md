# raws - Technical Architecture Design

## 1. Executive Summary

`raws` is a Rust-native replacement for the AWS CLI. It aims for full command-line
compatibility with `awscli` while delivering dramatically better startup time, lower
memory usage, and native binary distribution. The architecture leverages the official
AWS SDK for Rust (`aws-sdk-*` crates) for service communication and builds a layered
CLI framework on top.

Key design decisions:

- **Workspace with per-concern crates**, not per-service crates (unlike the SDK itself).
  Service dispatch is data-driven via code generation from botocore/Smithy models.
- **Feature-flag-gated service support** to control binary size and compile time.
- **Middleware pipeline** modeled as a Tower-like layer stack for request/response
  processing, output formatting, and pagination.
- **Actor-based S3 transfer engine** for high-throughput parallel transfers.
- **Code generation** from botocore JSON service models for CLI argument tables,
  help text, and command routing.

---

## 2. awscli Architecture Analysis

Understanding the existing awscli internals is essential for a faithful reimplementation.

### 2.1 Core Dispatch Flow

```
awscli main()
  |
  v
CLIDriver
  |-- _build_command_table()     # one ServiceCommand per AWS service
  |-- _build_argument_table()    # global args: --region, --profile, --output, etc.
  |-- _create_parser()           # MainArgParser (wraps argparse)
  |-- main(args)
        |-- parse_known_args()
        |-- _handle_top_level_args()  # apply --region, --profile, --debug
        |-- command_table[command](remaining, parsed_globals)
              |
              v
        ServiceCommand.__call__()
              |-- _create_command_table()   # one ServiceOperation per API op
              |-- service_parser.parse_known_args()
              |-- command_table[operation](remaining, parsed_globals)
                    |
                    v
              ServiceOperation.__call__()
                    |-- _create_argument_table()  # from botocore input_shape
                    |-- parse args
                    |-- _build_call_parameters()
                    |-- CLIOperationCaller.invoke()
                          |-- create client
                          |-- paginate or single call
                          |-- get_formatter(output).format(response)
```

### 2.2 Event/Plugin System

awscli uses a `HierarchicalEmitter` for extensibility. Events are emitted at key
lifecycle points:

- `building-command-table.main` -- lets plugins inject/rename commands (e.g., s3 -> s3api rename)
- `building-command-table.<service>` -- inject operations
- `building-argument-table.<service>.<operation>` -- modify arguments
- `before-building-argument-table-parser.<service>.<op>` -- pre-parse hooks
- `operation-args-parsed.<service>.<operation>` -- post-parse hooks
- `calling-command.<service>.<operation>` -- override execution
- `session-initialized` -- post-init hooks

The `handlers.py` module registers ~80 customization handlers at startup. Major
customizations include:

- **s3 high-level commands**: ls, cp, mv, rm, sync, mb, rb, presign
- **configure**: get, set, list, add-model
- **cloudformation deploy/package**
- **ec2 run-instances** shortcuts
- **SSO/assume-role** credential providers
- **scalar parsing**, **arg renames**, **pagination injection**

### 2.3 Output Formatters

Four output modes: `json`, `text`, `table`, `yaml` (v2 only). All support JMESPath
`--query` filtering via the `jmespath` library. The `TableFormatter` recursively
walks the response to build ASCII tables.

### 2.4 S3 Transfer Architecture

The S3 high-level commands (`cp`, `mv`, `sync`, `rm`) use `s3transfer` library:

- `FileGenerator` -- yields source/dest file pairs
- `Comparator` -- determines what needs syncing
- `S3TransferHandler` -- wraps `s3transfer.TransferManager`
- Parallel multipart uploads/downloads with configurable:
  - `multipart_threshold`: 8MB default
  - `multipart_chunksize`: 8MB default
  - `max_concurrent_requests`: 10 default
  - `max_queue_size`: 1000 default
  - `max_bandwidth`: optional rate limiting
- Result subscribers for progress reporting

### 2.5 Configuration Layering

Config resolution order (highest to lowest priority):

1. CLI flags (`--region`, `--profile`, `--output`)
2. Environment variables (`AWS_DEFAULT_REGION`, `AWS_PROFILE`, etc.)
3. Config file (`~/.aws/config`) with profile sections
4. Credentials file (`~/.aws/credentials`)
5. Instance metadata / container credentials / SSO

---

## 3. Workspace and Crate Structure

```
raws/
|-- Cargo.toml                   # workspace root
|-- crates/
|   |-- raws-core/               # shared types, error handling, config
|   |   |-- src/
|   |   |   |-- lib.rs
|   |   |   |-- config.rs        # AWS config/credentials loading
|   |   |   |-- error.rs         # domain error types (thiserror)
|   |   |   |-- output.rs        # output format types
|   |   |   |-- types.rs         # shared types (region, profile, etc.)
|   |   |   |-- middleware.rs    # middleware trait definitions
|   |   |-- Cargo.toml
|   |
|   |-- raws-cli/                # CLI entry point, arg parsing, dispatch
|   |   |-- src/
|   |   |   |-- main.rs
|   |   |   |-- app.rs           # clap App definition with global args
|   |   |   |-- dispatch.rs      # command routing
|   |   |   |-- global_args.rs   # --region, --profile, --output, etc.
|   |   |-- Cargo.toml           # depends on raws-core, raws-services, raws-output
|   |
|   |-- raws-output/             # output formatters
|   |   |-- src/
|   |   |   |-- lib.rs
|   |   |   |-- json.rs
|   |   |   |-- text.rs
|   |   |   |-- table.rs
|   |   |   |-- yaml.rs
|   |   |   |-- query.rs         # JMESPath integration
|   |   |-- Cargo.toml
|   |
|   |-- raws-services/           # generated service command modules
|   |   |-- src/
|   |   |   |-- lib.rs           # re-exports all enabled services
|   |   |   |-- generated/       # code-gen output: one module per service
|   |   |   |   |-- mod.rs
|   |   |   |   |-- ec2.rs
|   |   |   |   |-- s3api.rs
|   |   |   |   |-- iam.rs
|   |   |   |   |-- ...
|   |   |   |-- registry.rs      # service name -> handler mapping
|   |   |-- Cargo.toml           # feature flags per service
|   |
|   |-- raws-s3/                 # S3 high-level transfer commands
|   |   |-- src/
|   |   |   |-- lib.rs
|   |   |   |-- cp.rs
|   |   |   |-- mv.rs
|   |   |   |-- sync.rs
|   |   |   |-- rm.rs
|   |   |   |-- ls.rs
|   |   |   |-- mb.rs
|   |   |   |-- rb.rs
|   |   |   |-- presign.rs
|   |   |   |-- transfer/
|   |   |   |   |-- mod.rs
|   |   |   |   |-- manager.rs   # transfer manager (actor)
|   |   |   |   |-- config.rs    # multipart thresholds, concurrency
|   |   |   |   |-- progress.rs  # progress reporting
|   |   |   |-- file_generator.rs
|   |   |   |-- comparator.rs
|   |   |   |-- filters.rs
|   |   |-- Cargo.toml
|   |
|   |-- raws-configure/          # `raws configure` subcommands
|   |   |-- src/
|   |   |   |-- lib.rs
|   |   |   |-- get.rs
|   |   |   |-- set.rs
|   |   |   |-- list.rs
|   |   |   |-- sso.rs
|   |   |-- Cargo.toml
|   |
|   |-- raws-codegen/            # build-time code generator (build dependency)
|   |   |-- src/
|   |   |   |-- main.rs          # standalone binary for codegen
|   |   |   |-- model.rs         # botocore JSON model parser
|   |   |   |-- emitter.rs       # Rust source code emitter
|   |   |   |-- service.rs       # per-service generation logic
|   |   |-- Cargo.toml
|   |
|   |-- raws-customizations/     # hand-written service customizations
|   |   |-- src/
|   |   |   |-- lib.rs
|   |   |   |-- ec2.rs           # EC2 shortcuts (run-instances, etc.)
|   |   |   |-- cloudformation.rs
|   |   |   |-- lambda.rs
|   |   |   |-- ecs.rs
|   |   |   |-- eks.rs
|   |   |-- Cargo.toml
|
|-- codegen/                     # botocore model data + codegen scripts
|   |-- models/                  # botocore JSON service models (git-ignored, fetched)
|   |-- templates/               # code generation templates
|
|-- specs/                       # design specs
|-- docs/                        # documentation
|-- vendors/                     # vendored aws-cli source (reference)
|-- Makefile
```

### 3.1 Crate Dependency Graph

```
                    raws-cli (binary)
                   /    |    \      \
                  v     v     v      v
           raws-s3  raws-services  raws-configure  raws-customizations
              |         |              |                |
              v         v              v                v
           raws-core  raws-core     raws-core       raws-core
              |         |              |
              v         v              v
           raws-output raws-output  raws-output
```

### 3.2 Rationale: Why Not Per-Service Crates?

The AWS SDK for Rust already provides one crate per service. Adding another layer of
per-service crates for the CLI would create 300+ crates, making the workspace
unmanageable. Instead:

- **raws-services** is a single crate with Cargo **feature flags** per service
  (e.g., `ec2`, `s3`, `iam`, `lambda`).
- The generated code per service is a module, not a crate.
- A `default` feature set includes the ~30 most commonly used services.
- A `full` feature includes all services.
- Individual services can be opted in/out.

This keeps compile times reasonable (only enabled services compile) while avoiding
workspace explosion.

---

## 4. Command Dispatch Architecture

### 4.1 Two-Level Routing

```
raws <service> <operation> [args...]
     ^          ^
     |          |
     Level 1    Level 2
     (ServiceRouter)  (OperationRouter)
```

**Level 1 -- Service dispatch** is handled by clap's subcommand mechanism. However,
with 300+ services, using clap's derive macro for all of them is impractical. Instead:

```rust
/// Dispatch strategy: a thin clap wrapper that delegates to a runtime registry
#[derive(Parser)]
#[command(name = "raws", version, about)]
struct Cli {
    #[command(flatten)]
    global: GlobalArgs,

    /// Service name (e.g., ec2, s3, iam)
    service: Option<String>,

    /// Remaining args passed to service handler
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    args: Vec<String>,
}
```

The `service` string is looked up in a `ServiceRegistry`:

```rust
pub struct ServiceRegistry {
    services: HashMap<String, Box<dyn ServiceHandler>>,
}

pub trait ServiceHandler: Send + Sync {
    fn name(&self) -> &str;
    fn handle(
        &self,
        operation: &str,
        args: &[String],
        globals: &GlobalArgs,
        config: &AwsConfig,
    ) -> impl Future<Output = Result<i32>>;
}
```

**Level 2 -- Operation dispatch** within each service handler uses the generated
argument tables. Each generated service module contains:

```rust
pub struct Ec2Service;

impl ServiceHandler for Ec2Service {
    fn name(&self) -> &str { "ec2" }

    async fn handle(&self, operation: &str, args: &[String],
                    globals: &GlobalArgs, config: &AwsConfig) -> Result<i32> {
        match operation {
            "describe-instances" => self.describe_instances(args, globals, config).await,
            "run-instances" => self.run_instances(args, globals, config).await,
            // ... generated match arms
            _ => Err(Error::UnknownOperation(operation.to_string())),
        }
    }
}
```

### 4.2 Special Command Registration

Non-API commands register themselves as first-class service handlers:

| Command | Handler | Notes |
|---------|---------|-------|
| `s3` | `raws-s3` crate | High-level transfer commands |
| `s3api` | Generated from botocore model | Raw S3 API |
| `configure` | `raws-configure` crate | Config management |
| `help` | Built into `raws-cli` | Help system |

The `s3` command is not generated; it is a hand-written customization that provides
the familiar `ls`, `cp`, `mv`, `rm`, `sync`, `mb`, `rb`, `presign` subcommands.
The original S3 service API is exposed as `s3api` (matching awscli behavior).

---

## 5. Middleware Pipeline

### 5.1 Request Processing Layers

```
CLI Input
  |
  v
[Arg Parsing Layer]        -- clap-based arg parsing per operation
  |
  v
[Parameter Building Layer] -- convert parsed args to SDK input structs
  |
  v
[Middleware Stack]         -- composable request/response processors
  |  +-- Auth/Credentials Layer      (from aws-config)
  |  +-- Region Resolution Layer     (cli flag > env > config file)
  |  +-- Endpoint Resolution Layer   (custom endpoint-url support)
  |  +-- Retry Layer                 (SDK built-in, configurable)
  |  +-- Pagination Layer            (auto-pagination unless --no-paginate)
  |  +-- Waiter Layer                (--wait flag support)
  |  +-- Debug/Logging Layer         (--debug flag)
  |
  v
[AWS SDK Client Call]      -- actual HTTP request via aws-sdk-* crate
  |
  v
[Response Processing]
  |  +-- JMESPath Query Layer  (--query flag)
  |  +-- Output Format Layer   (--output json|text|table|yaml)
  |  +-- Pagination Merge      (combine pages if auto-paginating)
  |
  v
stdout / stderr
```

### 5.2 Middleware Trait

```rust
/// Middleware processes a service call, wrapping the inner handler.
///
/// The pipeline is built by composing layers. Each layer receives the
/// invocation context and can modify the request, response, or control flow.
pub trait Middleware: Send + Sync {
    async fn process(
        &self,
        ctx: &mut InvocationContext,
        next: &dyn Middleware,
    ) -> Result<()>;
}

/// InvocationContext carries all data through the middleware pipeline.
pub struct InvocationContext {
    pub global_args: GlobalArgs,
    pub config: AwsConfig,
    pub service_name: String,
    pub operation_name: String,
    pub parameters: serde_json::Value,
    pub response: Option<serde_json::Value>,
    pub output_stream: Box<dyn Write + Send>,
}
```

The pipeline is **not** built on Tower directly. Tower's `Service` trait is
async-fn-in-trait unfriendly and adds complexity for our use case. The AWS SDK
already uses Tower internally for HTTP-level middleware; our middleware operates
at a higher abstraction level (CLI invocation, not HTTP request).

### 5.3 Pagination Strategy

awscli auto-paginates by default. We replicate this:

```rust
pub struct PaginationMiddleware;

impl Middleware for PaginationMiddleware {
    async fn process(&self, ctx: &mut InvocationContext, next: &dyn Middleware) -> Result<()> {
        if ctx.global_args.no_paginate {
            return next.process(ctx).await;
        }

        // Use the SDK paginator if available for this operation.
        // Merge all pages into a single response.
        let mut pages = Vec::new();
        // ... paginator loop using the SDK's built-in paginator support
        ctx.response = Some(merge_pages(pages));
        Ok(())
    }
}
```

The AWS SDK for Rust provides built-in `.into_paginator()` on operations that
support pagination. We use this directly rather than reimplementing token-based
pagination.

---

## 6. Configuration System

### 6.1 Config Resolution

```
+------------------+
|  CLI Flags       |  --region, --profile, --output, --endpoint-url
+------------------+
        |
        v
+------------------+
|  Env Variables   |  AWS_DEFAULT_REGION, AWS_PROFILE, AWS_ACCESS_KEY_ID, etc.
+------------------+
        |
        v
+------------------+
|  Config File     |  ~/.aws/config  [profile xyz] / [default]
+------------------+
        |
        v
+------------------+
|  Credentials     |  ~/.aws/credentials
+------------------+
        |
        v
+------------------+
|  Provider Chain  |  SSO, AssumeRole, Instance Metadata, Container Creds
+------------------+
```

### 6.2 Implementation

We rely on `aws-config` crate for the heavy lifting:

```rust
use aws_config::BehaviorVersion;

pub async fn load_config(globals: &GlobalArgs) -> Result<aws_config::SdkConfig> {
    let mut loader = aws_config::defaults(BehaviorVersion::latest());

    if let Some(ref region) = globals.region {
        loader = loader.region(aws_config::Region::new(region.clone()));
    }
    if let Some(ref profile) = globals.profile {
        loader = loader.profile_name(profile);
    }
    if let Some(ref endpoint) = globals.endpoint_url {
        loader = loader.endpoint_url(endpoint);
    }

    Ok(loader.load().await)
}
```

The `aws-config` crate handles:
- Profile parsing (`~/.aws/config` and `~/.aws/credentials`)
- SSO token refresh and credential resolution
- AssumeRole with MFA
- Instance metadata service (IMDS)
- Container credential provider (ECS)
- Environment variable credentials
- Credential caching

### 6.3 raws-Specific Config

Beyond AWS config, `raws` has its own settings (stored in `~/.aws/config` under
`[profile ...]` sections or a dedicated `~/.config/raws/config.yaml`):

```yaml
# ~/.config/raws/config.yaml
s3:
  multipart_threshold: "8MB"
  multipart_chunksize: "8MB"
  max_concurrent_requests: 10
  max_queue_size: 1000
  max_bandwidth: null
output:
  default_format: json
  color: auto
cli:
  pager: less
```

---

## 7. Output System

### 7.1 Formatter Architecture

```rust
pub trait OutputFormatter: Send + Sync {
    fn format(
        &self,
        response: &serde_json::Value,
        writer: &mut dyn Write,
    ) -> Result<()>;
}

pub fn create_formatter(
    format: OutputFormat,
    color: ColorMode,
) -> Box<dyn OutputFormatter> {
    match format {
        OutputFormat::Json => Box::new(JsonFormatter),
        OutputFormat::Text => Box::new(TextFormatter),
        OutputFormat::Table => Box::new(TableFormatter::new(color)),
        OutputFormat::Yaml => Box::new(YamlFormatter),
    }
}
```

### 7.2 JMESPath Query Support

The `--query` flag applies a JMESPath expression to the response before formatting.
We use the `jmespath` crate (v0.4):

```rust
pub fn apply_query(
    response: &serde_json::Value,
    query: &str,
) -> Result<serde_json::Value> {
    let expr = jmespath::compile(query)
        .context("invalid JMESPath expression")?;
    let data = jmespath::Variable::from_json(
        &serde_json::to_string(response)?
    )?;
    let result = expr.search(&data)?;
    // Convert back to serde_json::Value
    Ok(serde_json::from_str(&result.to_string())?)
}
```

### 7.3 Table Formatter

The table formatter recursively walks the response JSON, separating scalar keys
(rendered as table columns) from nested structures (rendered as sub-tables). This
matches awscli's `TableFormatter` behavior. We use the `comfy-table` crate for
terminal table rendering with color support.

### 7.4 Text Formatter

The text formatter outputs tab-separated values, one record per line, matching
awscli's `text.format_text()` behavior. Nested structures are flattened with a
label prefix on each line.

---

## 8. S3 Transfer Engine

### 8.1 Architecture Overview

```
 User Command (cp / mv / sync / rm)
          |
          v
 +-------------------+
 | FileGenerator     |  Yields (source, dest) pairs from local/S3 paths
 +-------------------+
          |
          v
 +-------------------+
 | Comparator        |  (sync only) Filters based on size/timestamp/existence
 +-------------------+
          |
          v
 +-------------------+
 | Filter Chain      |  --include / --exclude glob patterns
 +-------------------+
          |
          v
 +-------------------+
 | TransferManager   |  Actor-based, owns TransferConfig
 |  (actor)          |
 |  +-- upload()     |  Uses multipart for files > threshold
 |  +-- download()   |  Uses byte-range GET for large files
 |  +-- copy()       |  S3-to-S3 server-side copy
 |  +-- delete()     |  Batch delete
 +-------------------+
     |          |
     v          v
 [Worker Pool]  [Progress Reporter]
 (tokio tasks)  (actor, receives events via channel)
```

### 8.2 TransferManager Actor

```rust
pub struct TransferManager {
    config: TransferConfig,
    s3_client: aws_sdk_s3::Client,
    progress_tx: mpsc::Sender<ProgressEvent>,
    shutdown: AtomicBool,
}

pub struct TransferConfig {
    pub multipart_threshold: u64,     // default: 8MB
    pub multipart_chunksize: u64,     // default: 8MB
    pub max_concurrent_requests: usize, // default: 10
    pub max_queue_size: usize,        // default: 1000
    pub max_bandwidth: Option<u64>,   // bytes/sec, optional
}
```

The `TransferManager` is an actor that:
1. Receives transfer requests via an `mpsc` channel
2. Spawns up to `max_concurrent_requests` tokio tasks
3. Each task handles one transfer (or one part of a multipart transfer)
4. Reports progress events back via the `progress_tx` channel
5. Respects the `shutdown` signal for graceful cancellation

### 8.3 Multipart Upload Strategy

```
File > multipart_threshold?
  |
  Yes --> Split into multipart_chunksize chunks
  |       |-- CreateMultipartUpload
  |       |-- UploadPart (parallel, up to max_concurrent_requests)
  |       |-- CompleteMultipartUpload (or AbortMultipartUpload on failure)
  |
  No  --> PutObject (single request)
```

### 8.4 Multipart Download Strategy

```
Object > multipart_threshold?
  |
  Yes --> Issue parallel byte-range GET requests
  |       |-- Each range = multipart_chunksize
  |       |-- Write parts to temp file, assemble on completion
  |
  No  --> GetObject (single request, stream to file)
```

### 8.5 Integration with aws-sdk-s3-transfer-manager

The `aws-sdk-s3-transfer-manager` crate (currently in developer preview) provides
multipart upload/download functionality. We evaluate two strategies:

**Option A -- Use `aws-sdk-s3-transfer-manager` directly:**
- Pros: Less code to maintain, AWS-supported, handles edge cases
- Cons: Developer preview (API may change), less control over progress reporting

**Option B -- Custom implementation using `aws-sdk-s3` primitives:**
- Pros: Full control, stable API dependency, custom progress reporting
- Cons: More code, must handle multipart edge cases ourselves

**Recommendation**: Start with Option B for the core transfer logic using
`aws-sdk-s3` directly. This gives us full control over the progress reporting
pipeline and avoids depending on a preview crate. Once `aws-sdk-s3-transfer-manager`
reaches GA, evaluate migration.

---

## 9. Code Generation System

### 9.1 Why Code Generation?

AWS has 300+ services with thousands of operations. Hand-writing CLI argument tables,
help text, and dispatch logic for each is infeasible. awscli solves this by
dynamically loading botocore JSON models at runtime. We solve it at compile time
with code generation.

### 9.2 Source Models

The source of truth is the botocore service model JSON files, which have this
structure:

```json
{
  "version": "2.0",
  "metadata": {
    "apiVersion": "2016-11-15",
    "endpointPrefix": "ec2",
    "protocol": "ec2",
    "serviceFullName": "Amazon Elastic Compute Cloud",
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
        "Filters": { "shape": "FilterList" },
        "InstanceIds": { "shape": "InstanceIdStringList" },
        "MaxResults": { "shape": "Integer" },
        "NextToken": { "shape": "String" }
      }
    }
  }
}
```

These models are fetched from the botocore GitHub repository (not vendored with
awscli, which only contains `cli.json` in its data dir). We store them in
`codegen/models/` (git-ignored, fetched via Makefile target).

### 9.3 Code Generation Pipeline

```
botocore JSON models (codegen/models/)
          |
          v
  raws-codegen binary
    |-- Parse service-2.json
    |-- Extract: service name, operations, input/output shapes
    |-- Transform operation names: DescribeInstances -> describe-instances
    |-- Generate per-service Rust module:
    |     - operation match arms
    |     - clap argument definitions from input shapes
    |     - parameter building (CLI args -> SDK input structs)
    |     - pagination detection (operations with NextToken)
    |-- Generate registry module (service name -> handler mapping)
          |
          v
  crates/raws-services/src/generated/
    |-- mod.rs
    |-- ec2.rs
    |-- s3api.rs
    |-- iam.rs
    |-- ...
```

### 9.4 Generated Code Example

For `ec2 describe-instances`:

```rust
// crates/raws-services/src/generated/ec2.rs (generated, do not edit)

use aws_sdk_ec2 as ec2;
use clap::Args;

#[derive(Debug, Args)]
pub struct DescribeInstancesArgs {
    /// The instance IDs
    #[arg(long, value_delimiter = ' ')]
    instance_ids: Vec<String>,

    /// The filters
    #[arg(long)]
    filters: Vec<String>,

    /// Maximum number of results
    #[arg(long)]
    max_results: Option<i32>,
}

pub async fn describe_instances(
    args: &DescribeInstancesArgs,
    globals: &GlobalArgs,
    config: &aws_config::SdkConfig,
) -> Result<serde_json::Value> {
    let client = ec2::Client::new(config);
    let mut req = client.describe_instances();

    if !args.instance_ids.is_empty() {
        req = req.set_instance_ids(Some(args.instance_ids.clone()));
    }
    if let Some(max) = args.max_results {
        req = req.max_results(max);
    }

    // Auto-pagination support
    if globals.paginate {
        let paginator = req.into_paginator().send();
        let pages: Vec<_> = paginator.try_collect().await?;
        Ok(merge_pages(&pages))
    } else {
        let resp = req.send().await?;
        Ok(serde_json::to_value(&resp)?)
    }
}
```

### 9.5 Feature Flag Generation

The codegen also produces the feature flag definitions for `raws-services/Cargo.toml`:

```toml
[features]
default = ["core-services"]
full = ["ec2", "s3", "iam", "lambda", "dynamodb", "cloudformation", ...]

# ~30 most-used services
core-services = ["ec2", "s3", "iam", "sts", "lambda", "dynamodb",
                 "cloudformation", "cloudwatch", "logs", "sns", "sqs",
                 "rds", "ecs", "eks", "route53", "secretsmanager",
                 "ssm", "kms", "elasticloadbalancingv2", "autoscaling",
                 "cloudfront", "apigateway", "stepfunctions", "kinesis",
                 "ses", "cognito-identity", "cognito-idp", "ecr"]

ec2 = ["dep:aws-sdk-ec2"]
s3 = ["dep:aws-sdk-s3"]
iam = ["dep:aws-sdk-iam"]
# ... one feature per service
```

### 9.6 Makefile Integration

```makefile
codegen-fetch-models:
	@mkdir -p codegen/models
	@git clone --depth 1 https://github.com/boto/botocore.git /tmp/botocore-models
	@cp -r /tmp/botocore-models/botocore/data/* codegen/models/
	@rm -rf /tmp/botocore-models

codegen-generate:
	@cargo run -p raws-codegen -- \
		--models-dir codegen/models \
		--output-dir crates/raws-services/src/generated

codegen: codegen-fetch-models codegen-generate
```

---

## 10. Error Handling

### 10.1 Error Hierarchy

Following CLAUDE.md guidelines: `thiserror` for library error types, `anyhow` for
application-level error handling.

```rust
// crates/raws-core/src/error.rs

/// Core library errors used across all raws crates.
#[derive(Debug, thiserror::Error)]
pub enum RawsError {
    #[error("unknown service: {0}")]
    UnknownService(String),

    #[error("unknown operation '{operation}' for service '{service}'")]
    UnknownOperation {
        service: String,
        operation: String,
    },

    #[error("configuration error: {0}")]
    Config(#[source] ConfigError),

    #[error("AWS SDK error: {0}")]
    Sdk(#[source] Box<dyn std::error::Error + Send + Sync>),

    #[error("output formatting error: {0}")]
    Format(#[source] FormatError),

    #[error("S3 transfer error: {0}")]
    Transfer(#[source] TransferError),

    #[error("argument error: {0}")]
    Argument(String),

    #[error("JMESPath query error: {0}")]
    Query(String),
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("profile not found: {0}")]
    ProfileNotFound(String),

    #[error("no region configured")]
    NoRegion,

    #[error("no credentials configured")]
    NoCredentials,

    #[error("invalid config: {0}")]
    Invalid(String),

    #[error("config file error: {source}")]
    Io {
        #[source]
        source: std::io::Error,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum TransferError {
    #[error("multipart upload failed for {key}: {source}")]
    MultipartUpload {
        key: String,
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },

    #[error("download failed for {key}: {source}")]
    Download {
        key: String,
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },

    #[error("file I/O error: {source}")]
    Io {
        #[source]
        source: std::io::Error,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum FormatError {
    #[error("JSON serialization error: {0}")]
    Json(#[source] serde_json::Error),

    #[error("I/O error writing output: {0}")]
    Io(#[source] std::io::Error),
}
```

### 10.2 Exit Codes

Matching awscli conventions:

| Code | Meaning |
|------|---------|
| 0 | Success |
| 1 | General error |
| 2 | Usage/argument error |
| 130 | SIGINT (Ctrl+C) |
| 252 | Command not found / not supported |
| 253 | Invalid parameter value |
| 254 | No credentials |
| 255 | Unhandled exception |

### 10.3 Application-Level Error Handling

```rust
// crates/raws-cli/src/main.rs

#[tokio::main]
async fn main() {
    let exit_code = run().await;
    std::process::exit(exit_code);
}

async fn run() -> i32 {
    match execute().await {
        Ok(code) => code,
        Err(e) => {
            // Use anyhow's error chain for display
            eprintln!("{e:#}");
            match e.downcast_ref::<RawsError>() {
                Some(RawsError::Argument(_)) => 2,
                Some(RawsError::Config(ConfigError::NoCredentials)) => 254,
                Some(RawsError::UnknownService(_) | RawsError::UnknownOperation { .. }) => 252,
                _ => 1,
            }
        }
    }
}
```

---

## 11. Async Architecture

### 11.1 Runtime

Tokio multi-threaded runtime, configured explicitly:

```rust
#[tokio::main(flavor = "multi_thread")]
async fn main() {
    // ...
}
```

### 11.2 Concurrency Model

| Component | Pattern | Justification |
|-----------|---------|---------------|
| S3 TransferManager | Actor (channel-based) | Owns transfer state, manages worker pool |
| Progress Reporter | Actor (channel-based) | Receives events, writes to terminal |
| Service API calls | Direct async/await | Simple request/response, no shared state |
| Pagination | async Stream | Natural fit for page-by-page iteration |
| File scanning (s3 sync) | spawn_blocking | File system traversal is blocking I/O |

### 11.3 Graceful Shutdown

```rust
pub struct ShutdownSignal {
    flag: Arc<AtomicBool>,
    notify: Arc<tokio::sync::Notify>,
}

impl ShutdownSignal {
    pub fn new() -> Self { /* ... */ }

    pub fn trigger(&self) {
        self.flag.store(true, Ordering::SeqCst);
        self.notify.notify_waiters();
    }

    pub fn is_triggered(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }

    pub async fn wait(&self) {
        self.notify.notified().await;
    }
}
```

SIGINT/SIGTERM handlers trigger the shutdown signal. All actors and long-running
tasks check this signal and exit gracefully:

- S3 TransferManager: completes in-progress uploads, aborts queued ones
- Progress Reporter: flushes final summary
- Pagination: stops fetching after current page

### 11.4 Task Panic Handling

All spawned tasks use `JoinSet` for structured concurrency:

```rust
let mut tasks = tokio::task::JoinSet::new();
for chunk in chunks {
    tasks.spawn(async move {
        upload_part(chunk).await
    });
}

while let Some(result) = tasks.join_next().await {
    match result {
        Ok(Ok(part)) => completed_parts.push(part),
        Ok(Err(e)) => return Err(e),          // task returned error
        Err(join_err) => {                     // task panicked
            tracing::error!("task panicked: {join_err}");
            return Err(anyhow!("internal error: task panicked"));
        }
    }
}
```

---

## 12. Binary Size and Compile Time Strategy

### 12.1 The Problem

Including all 300+ AWS service SDK crates would produce a massive binary and take
a long time to compile. `aws-sdk-ec2` alone adds significant code due to EC2's
enormous API surface.

### 12.2 Strategy: Tiered Feature Flags

```
Tier 1 ("core-services", default):
  ~30 most-used services
  Estimated binary size: ~15-20MB (stripped, release)
  Compile time: ~2-4 minutes

Tier 2 ("extended"):
  ~80 common services (includes Tier 1)
  Estimated binary size: ~40-50MB
  Compile time: ~5-8 minutes

Tier 3 ("full"):
  All ~300 services
  Estimated binary size: ~100-150MB
  Compile time: ~15-25 minutes
```

### 12.3 Compile Time Optimizations

- **Parallel compilation**: workspace crates compile in parallel
- **Codegen caching**: generated code is checked into the repo (not regenerated
  every build)
- **Feature-gated dependencies**: each `aws-sdk-*` crate is only compiled if its
  feature is enabled
- **LTO only in release**: `[profile.release] lto = "thin"`
- **Split debug info**: `[profile.dev] split-debuginfo = "unpacked"`

### 12.4 Binary Size Optimizations (Release)

```toml
# Cargo.toml workspace root
[profile.release]
lto = "thin"
codegen-units = 1
strip = true
opt-level = "s"     # optimize for size
panic = "abort"     # smaller than unwinding
```

### 12.5 Dynamic Loading Alternative (Future)

If binary size becomes prohibitive, a future enhancement could use dynamic loading:

- Build each service as a shared library (`.dylib`/`.so`)
- Load on demand when the user invokes that service
- Core binary stays small (~5MB), services loaded as needed

This is a future optimization, not needed for initial release.

---

## 13. Logging and Observability

### 13.1 Tracing Setup

```rust
use tracing_subscriber::{fmt, EnvFilter};

pub fn init_logging(debug: bool) {
    let filter = if debug {
        EnvFilter::new("raws=debug,aws_config=debug,aws_sdk=debug")
    } else {
        EnvFilter::new("raws=warn")
    };

    fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_target(true)
        .init();
}
```

### 13.2 Structured Spans

```rust
#[tracing::instrument(skip(config), fields(service = %service, operation = %operation))]
async fn dispatch_operation(
    service: &str,
    operation: &str,
    args: &[String],
    globals: &GlobalArgs,
    config: &aws_config::SdkConfig,
) -> Result<i32> {
    // ...
}
```

### 13.3 Debug Mode (--debug flag)

When `--debug` is set:
- Tracing level set to DEBUG for all raws/aws crates
- HTTP request/response headers logged
- SDK retry attempts logged
- Credential resolution steps logged
- Timing information for each operation

---

## 14. Security Considerations

### 14.1 TLS

The AWS SDK for Rust uses `rustls` by default with `aws-lc-rs` as the crypto
backend. This aligns with CLAUDE.md requirements (no OpenSSL, no `native-tls`).

### 14.2 Credential Safety

- Credentials are never logged, even at DEBUG level
- Use `secrecy::SecretString` for wrapping credential values in custom code
- AWS SDK handles credential caching and rotation internally
- Support for `--no-sign-request` to skip credential loading entirely

### 14.3 Input Validation

- CLI arguments are validated by clap (type checking, required fields)
- S3 paths are validated for bucket naming rules
- File paths are canonicalized to prevent directory traversal
- Custom endpoint URLs are validated as proper URIs

---

## 15. Global CLI Arguments

Matching awscli's global options:

```rust
#[derive(Debug, clap::Args)]
pub struct GlobalArgs {
    /// Turn on debug logging
    #[arg(long)]
    pub debug: bool,

    /// Override command's default URL with the given URL
    #[arg(long)]
    pub endpoint_url: Option<String>,

    /// Do not verify SSL certificates
    #[arg(long)]
    pub no_verify_ssl: bool,

    /// Disable automatic pagination
    #[arg(long)]
    pub no_paginate: bool,

    /// The formatting style for command output
    #[arg(long, value_enum)]
    pub output: Option<OutputFormat>,

    /// A JMESPath query to use in filtering the response data
    #[arg(long)]
    pub query: Option<String>,

    /// Use a specific profile from your credential file
    #[arg(long)]
    pub profile: Option<String>,

    /// The region to use
    #[arg(long)]
    pub region: Option<String>,

    /// Display the version of this tool
    #[arg(long)]
    pub version: bool,

    /// Turn on/off color output
    #[arg(long, value_enum, default_value = "auto")]
    pub color: ColorMode,

    /// Do not sign requests
    #[arg(long)]
    pub no_sign_request: bool,

    /// The CA certificate bundle to use when verifying SSL certificates
    #[arg(long)]
    pub ca_bundle: Option<String>,

    /// The maximum socket read time in seconds
    #[arg(long)]
    pub cli_read_timeout: Option<u64>,

    /// The maximum socket connect time in seconds
    #[arg(long)]
    pub cli_connect_timeout: Option<u64>,
}

#[derive(Debug, Clone, clap::ValueEnum)]
pub enum OutputFormat {
    Json,
    Text,
    Table,
    Yaml,
}

#[derive(Debug, Clone, clap::ValueEnum)]
pub enum ColorMode {
    On,
    Off,
    Auto,
}
```

---

## 16. Testing Strategy Overview

### 16.1 Test Levels

| Level | Location | What It Tests |
|-------|----------|---------------|
| Unit | `#[cfg(test)] mod tests` in each file | Individual functions, parsers, formatters |
| Integration | `tests/` in each crate | Crate-level behavior, mock AWS responses |
| E2E | `tests/e2e/` in workspace root | Full CLI invocations against localstack |
| Compatibility | `tests/compat/` | Output parity with awscli for known commands |

### 16.2 Mocking

- **wiremock**: Mock HTTP responses for AWS API calls
- **aws-smithy-runtime**: Provides test utilities for SDK response mocking
- **localstack**: Docker-based AWS emulator for E2E tests
- **rstest**: Parameterized tests for formatter edge cases

### 16.3 Compatibility Testing

A test harness runs the same command against both `aws` (real awscli) and `raws`,
comparing the output. This ensures behavioral compatibility for:
- Output format (JSON structure, text format, table layout)
- Exit codes
- Error messages
- Pagination behavior

---

## 17. Implementation Phases

### Phase 1: Foundation (MVP)

- Workspace setup with crate structure
- raws-core: config loading, error types, global args
- raws-output: JSON and text formatters
- raws-cli: main entry point, dispatch skeleton
- Manual implementation of 3-5 services (sts, s3api, ec2, iam)
- Basic codegen prototype

**Deliverable**: `raws sts get-caller-identity`, `raws ec2 describe-instances`

### Phase 2: Code Generation

- Full codegen pipeline from botocore models
- Feature-flag system for services
- Generated code for all core services (~30)
- JMESPath query support
- Table and YAML formatters
- Pagination support

**Deliverable**: Feature parity for core services with output formatting

### Phase 3: S3 Transfer Engine

- raws-s3 crate with cp, mv, sync, rm, ls, mb, rb, presign
- Transfer manager actor
- Multipart upload/download
- Progress reporting
- --include/--exclude filters
- Sync comparator

**Deliverable**: `raws s3 cp`, `raws s3 sync` with full feature set

### Phase 4: Customizations and Polish

- raws-configure crate
- Service-specific customizations (EC2 run-instances, Lambda, CloudFormation)
- Shell completion generation
- Alias support
- Waiter support
- `--cli-input-json` / `--generate-cli-skeleton` support

**Deliverable**: Near-complete awscli compatibility

### Phase 5: Optimization and Release

- Binary size optimization
- Performance benchmarking vs awscli
- Extended service support (Tier 2, Tier 3)
- Documentation
- Release automation

**Deliverable**: Production-ready release

---

## 18. Key Dependencies

| Crate | Purpose | Version Strategy |
|-------|---------|-----------------|
| `aws-config` | AWS configuration and credentials | `~1` |
| `aws-sdk-*` | Per-service SDK clients | `~1` |
| `aws-smithy-types` | Shared AWS types | `~1` |
| `tokio` | Async runtime | `~1` (rt-multi-thread, macros, fs, io-util, signal) |
| `clap` | CLI argument parsing | `~4` (derive feature) |
| `serde` | Serialization | `~1` (derive feature) |
| `serde_json` | JSON handling | `~1` |
| `serde_yaml` | YAML output | `~0.9` |
| `jmespath` | JMESPath query | `~0.4` |
| `comfy-table` | Table output | `~7` |
| `thiserror` | Library error types | `~2` |
| `anyhow` | Application errors | `~1` |
| `tracing` | Structured logging | `~0.1` |
| `tracing-subscriber` | Log output | `~0.3` |

---

## 19. Appendix: awscli Customization Mapping

The following table maps awscli customizations to their raws equivalents:

| awscli Customization | raws Approach |
|---------------------|---------------|
| s3 high-level commands | `raws-s3` crate |
| configure commands | `raws-configure` crate |
| cloudformation deploy/package | `raws-customizations` module |
| ec2 run-instances shortcuts | `raws-customizations` module |
| ec2 security group simplify | `raws-customizations` module |
| lambda create-function zip | `raws-customizations` module |
| eks get-token / update-kubeconfig | `raws-customizations` module |
| ecs execute-command / deploy | `raws-customizations` module |
| ssm start-session | `raws-customizations` module |
| pagination injection | Built into middleware pipeline |
| scalar parsing | Built into codegen output type handling |
| arg renames | Built into codegen (maps CLI names to SDK names) |
| assume-role provider | Handled by `aws-config` crate |
| SSO login | Handled by `aws-config` crate |
| history mode | Future enhancement |
| waiters | Built into middleware (SDK has native waiter support) |
| cli-input-json | Built into codegen (deserialize JSON to args) |
| generate-cli-skeleton | Built into codegen (emit input shape as JSON) |
