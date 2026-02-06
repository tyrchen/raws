# raws Feature Parity Audit vs awscli

**Date**: 2026-02-06
**Auditor**: Architect Agent
**Scope**: Full comparison of `vendors/aws-cli/awscli/` vs `crates/raws-*/`

---

## Executive Summary

raws has strong foundations: 408 generated services compiling with `--all-features`, 7 hand-written services with custom logic, 4 output formatters (JSON, text, table, YAML), shorthand parsing, JMESPath queries, and a pagination framework. However, there are significant feature gaps that prevent production use as a drop-in awscli replacement. The most critical gaps are: complex input type deserialization (9,808 stub-only struct/list parameters), missing `--cli-input-json` / `--generate-cli-skeleton`, no `file://`/`fileb://` protocol for generated services, missing `--no-verify-ssl`, no waiter commands, no streaming output handling, and no pager support.

---

## 1. Global Arguments

### awscli global args (from `customizations/globalargs.py` + `clidriver.py`)

| Argument | awscli | raws | Status | Priority |
|---|---|---|---|---|
| `--region` | Yes | Yes (`cli.rs:24`) | Complete | - |
| `--profile` | Yes | Yes (`cli.rs:28`) | Complete | - |
| `--output` (json/text/table/yaml) | Yes | Yes (`cli.rs:31`) | Complete | - |
| `--query` (JMESPath) | Yes | Yes (`cli.rs:36`) | Complete | - |
| `--endpoint-url` | Yes | Yes (`cli.rs:39`) | Complete | - |
| `--no-paginate` | Yes | Yes (`cli.rs:43`) | Complete | - |
| `--no-sign-request` | Yes | Yes (`cli.rs:47`) | Parsed but **not wired** - `config.rs` reads it but `AwsContext::from_options` never sets `UNSIGNED` signature | **P0** |
| `--debug` | Yes | Yes (`cli.rs:51`) | Complete | - |
| `--ca-bundle` | Yes | Parsed (`cli.rs:55`) but **not wired** to SDK TLS config | **P1** |
| `--cli-read-timeout` | Yes | Parsed (`cli.rs:59`) but **not wired** to SDK HTTP client | **P1** |
| `--cli-connect-timeout` | Yes | Parsed (`cli.rs:63`) but **not wired** to SDK HTTP client | **P1** |
| `--no-verify-ssl` | Yes | **Missing** | **P0** |
| `--no-cli-pager` | Yes | **Missing** | **P1** |
| `--no-cli-auto-prompt` | Yes | **Missing** (low priority, interactive feature) | P2 |
| `--cli-binary-format` (base64/raw-in-base64-out) | Yes | **Missing** | **P1** |
| `--color` (on/off/auto) | Yes | **Missing** | P2 |
| `--page-size` (global) | Yes (per-op via pagination) | Per-op in generated code | Partial | P2 |

### Gaps

1. **P0: `--no-sign-request` not wired** (`config.rs:88`): The flag is parsed but `AwsContext::from_options` does not configure `UNSIGNED` signature version in the SDK config. All unsigned requests still get signed.
   - **Fix**: In `AwsContext::from_options`, when `options.no_sign_request` is true, set `config_loader = config_loader.no_credentials()` or configure the SDK with `UNSIGNED` signing.

2. **P0: `--no-verify-ssl` missing**: awscli allows disabling SSL verification (`globalargs.py:75-88`). raws does not have this flag.
   - **Fix**: Add `--no-verify-ssl` flag to `Cli` struct. Wire it to disable certificate verification in the SDK HTTP client via `HttpConnectorSettings`.

3. **P1: `--ca-bundle`, `--cli-read-timeout`, `--cli-connect-timeout` not wired**: These are parsed but never applied to the SDK config or HTTP client.
   - **Fix**: Use `aws_config::SdkConfig` timeout configuration and custom `HttpConnectorSettings` to apply these values.

4. **P1: No pager support**: awscli v2 pipes output through a system pager (e.g., `less`). raws writes directly to stdout.
   - **Fix**: Check `AWS_PAGER` env var and `cli_pager` config. If set, pipe output through the pager process. Support `--no-cli-pager`.

---

## 2. Output Formatting

### awscli formatters (from `formatter.py`, `text.py`, `table.py`)

| Feature | awscli | raws | Status | Priority |
|---|---|---|---|---|
| JSON formatter | Yes | Yes (`raws-output/src/json.rs`) | Complete | - |
| Text formatter | Yes (streaming for paginated) | Yes (`raws-output/src/text.rs`) | Partial | P1 |
| Table formatter | Yes (MultiTable, colorized) | Yes (`raws-output/src/table.rs`) | Partial | P1 |
| YAML formatter | Yes (yaml-stream for paginated) | Yes (`raws-output/src/yaml.rs`) | Complete | - |
| `ResponseMetadata` stripping | Yes (`formatter.py:34-39`) | **Missing** - generated code never includes it | Implicit | - |
| Color support (on/off/auto) | Yes (`table.py` ColorizedStyler) | **Missing** | P2 |
| Streaming text output for paginated responses | Yes (`TextFormatter.__call__` in `formatter.py:230-261`) | **Missing** - all output is fully buffered | **P1** |

### Gaps

5. **P1: Text formatter incomplete for paginated output**: awscli's `TextFormatter` streams text output page-by-page for paginated responses, including printing `NextToken` info. raws buffers all pages into memory first via `merge_pages`, then formats. This works but is memory-inefficient and differs in output behavior.
   - **Impact**: For very large paginated results (e.g., 100K+ items), raws will buffer everything in memory before printing.
   - **Fix**: Consider streaming output for paginated operations in text/yaml modes.

6. **P1: Table formatter lacks nested sub-table support**: awscli's `TableFormatter._build_table` recursively creates indented sub-tables for nested objects within arrays. raws's table formatter serializes nested objects as JSON strings in cells.
   - **Fix**: Implement recursive sub-table rendering in `raws-output/src/table.rs`.

---

## 3. Shorthand Syntax Parser

### awscli parser (from `shorthand.py`)

| Feature | awscli | raws | Status | Priority |
|---|---|---|---|---|
| Key=Value pairs | Yes | Yes | Complete | - |
| CSV lists (Key=a,b,c) | Yes | Yes | Complete | - |
| Explicit lists ([a,b,c]) | Yes | Yes | Complete | - |
| Hash literals ({K=V}) | Yes | Yes | Complete | - |
| Quoted values (single/double) | Yes | Yes | Complete | - |
| Escaped commas (\\,) | Yes | Yes | Complete | - |
| Duplicate key detection | Yes | Yes | Complete | - |
| `@=` file reference syntax | Yes (`shorthand.py:192-193`) | **Missing** | **P1** |
| `BackCompatVisitor` type coercion | Yes (`shorthand.py:446-503`) | **Missing** | **P1** |
| Document type blocking | Yes (`shorthand.py:494-503`) | **Missing** | P2 |

### Gaps

7. **P1: `@=` file reference syntax in shorthand**: awscli supports `key@=file://path` syntax within shorthand expressions to load values from files. raws does not support this.
   - **Fix**: Add `@=` parsing to `ShorthandParser`, resolving `file://` and `fileb://` prefixes.

8. **P1: `BackCompatVisitor` type coercion**: awscli's `BackCompatVisitor` uses the JSON model to convert shorthand string values to proper types (integers, floats, booleans, wrapping scalars in lists). raws's shorthand parser returns everything as strings.
   - **Impact**: Without type coercion, `--filters Name=foo,Values=bar` produces `{"Values": "bar"}` instead of `{"Values": ["bar"]}` (should be a list). Numeric values like `--duration-seconds 300` in shorthand would be strings.
   - **Fix**: Either implement model-aware post-processing or add type coercion based on the codegen-generated argument metadata.

---

## 4. Parameter File Support (`file://` and `fileb://`)

### awscli (from `paramfile.py`)

| Feature | awscli | raws | Status | Priority |
|---|---|---|---|---|
| `file://` prefix (text) | Yes | Lambda only (`services/lambda.rs:127`) | Partial | **P0** |
| `fileb://` prefix (binary) | Yes | Lambda only (`services/lambda.rs:130`) | Partial | **P0** |
| `http://` / `https://` prefix | Yes (configurable) | **Missing** | P2 |
| `PARAMFILE_DISABLED` allowlist | Yes (100+ entries) | **Missing** | **P1** |
| Global paramfile resolution | Yes (via `load-cli-arg` event) | **Missing** for generated services | **P0** |

### Gaps

9. **P0: `file://`/`fileb://` protocol not supported in generated services**: awscli resolves `file://` and `fileb://` prefixes for ANY parameter value across ALL services. raws only supports it for `lambda invoke --payload`. All 408 generated services lack this capability.
   - **Impact**: Users cannot do `raws ec2 run-instances --user-data file://script.sh` or `raws iam create-policy --policy-document file://policy.json`.
   - **Fix**: Add a global parameter file resolver in the dispatch layer that processes all string arguments before passing to the SDK builder. The resolver should check `PARAMFILE_DISABLED` to skip parameters that represent actual URIs.

---

## 5. Complex Input Types (Structures & Lists)

### Current state

| Feature | awscli | raws | Status | Priority |
|---|---|---|---|---|
| JSON input for struct params | Yes | **9,808 stubs** with `debug!("complex input for ...")` | **P0** | **P0** |
| Shorthand input for struct params | Yes | **Missing** | **P0** | **P0** |
| List input (multiple --arg values) | Yes | Partial (some `ArgAction::Append`) | Partial | **P0** |

### Gaps

10. **P0: 9,808 complex input parameters are accepted but silently ignored**: The generated code accepts the value as a string, logs a debug message, and does NOT pass it to the SDK builder. This means operations like `sts assume-role --tags Key=Name,Value=test` or `ec2 run-instances --tag-specifications ...` silently drop the input.
    - **Impact**: This is the single biggest blocker for production use. Users provide valid input that appears to work but is silently discarded.
    - **Fix**: In `raws-codegen/src/service.rs`, implement JSON and shorthand deserialization for structure/list/map input parameters. Parse the string value as JSON first, fall back to shorthand syntax, then call the appropriate `set_*` method on the SDK builder.

---

## 6. Pagination

### awscli (from `customizations/paginate.py`)

| Feature | awscli | raws | Status | Priority |
|---|---|---|---|---|
| Automatic pagination (loop + merge) | Yes | Yes (generated code has pagination loops + `merge_pages`) | Complete | - |
| `--no-paginate` | Yes | Yes (global arg, checked in generated code) | Complete | - |
| `--starting-token` | Yes | **Accepted but not used** in most generated ops | **P1** |
| `--max-items` | Yes | **Accepted but not used** in most generated ops | **P1** |
| `--page-size` | Yes | Some generated code supports it | Partial | **P1** |
| Hide service-specific pagination params | Yes | **Not hidden** - both `--max-items` and service `--max-results` visible | P2 |
| `NextToken` in text output when truncated | Yes (`formatter.py:248-254`) | **Missing** | P2 |

### Gaps

11. **P1: `--starting-token` and `--max-items` not wired**: The generated code declares these as clap arguments but does not use them to control the pagination loop (start from a token, stop after N items).
    - **Fix**: Wire `--starting-token` to set the initial pagination token, and `--max-items` to limit the total number of collected items across pages.

---

## 7. CLI Input JSON (`--cli-input-json`)

### awscli (from `customizations/cliinputjson.py`)

| Feature | awscli | raws | Status | Priority |
|---|---|---|---|---|
| `--cli-input-json` | Yes | **Missing** | **P0** |
| Read from `file://` | Yes | **Missing** | **P0** |
| CLI args override JSON values | Yes | **Missing** | **P0** |
| Make all args optional when provided | Yes | **Missing** | **P0** |

### Gaps

12. **P0: `--cli-input-json` completely missing**: This is one of the most-used awscli features. Users generate a JSON skeleton with `--generate-cli-skeleton`, fill it in, and pass it with `--cli-input-json file://params.json`. raws has no support for this.
    - **Fix**: Add `--cli-input-json` as a global argument. Before building the SDK request, parse the JSON file/string and use it to populate parameters. CLI args should override JSON values.

---

## 8. Generate CLI Skeleton (`--generate-cli-skeleton`)

### awscli (from `customizations/generatecliskeleton.py`)

| Feature | awscli | raws | Status | Priority |
|---|---|---|---|---|
| `--generate-cli-skeleton input` | Yes | **Missing** | **P1** |
| `--generate-cli-skeleton output` | Yes | **Missing** | P2 |
| Skip actual API call | Yes | **Missing** | **P1** |

### Gaps

13. **P1: `--generate-cli-skeleton` completely missing**: This generates a JSON template showing all possible input parameters for an operation. Combined with `--cli-input-json`, this is the primary workflow for complex operations.
    - **Fix**: Use botocore model data (already available in `vendors/botocore/`) to generate input skeletons during codegen or at runtime. The `input` mode generates a skeleton of the input shape; the `output` mode makes a stubbed API call.

---

## 9. Waiter Commands

### awscli (from `customizations/waiters.py`)

| Feature | awscli | raws | Status | Priority |
|---|---|---|---|---|
| `<service> wait <condition>` commands | Yes | **Missing** | **P1** |
| Waiter model from botocore | Yes | **Missing** | **P1** |
| Configurable delay/max-attempts | Yes | **Missing** | **P1** |

### Gaps

14. **P1: Waiter commands completely missing**: awscli provides `aws ec2 wait instance-running`, `aws rds wait db-instance-available`, etc. These poll an API until a condition is met. raws has no waiter support.
    - **Fix**: The AWS Rust SDK supports waiters natively. Generate `wait` subcommands in codegen by reading the waiter model from `vendors/botocore/botocore/data/<service>/*/waiters-2.json`. Each waiter becomes a subcommand under `<service> wait <waiter-name>`.

---

## 10. Streaming Output

### awscli (from `customizations/streamingoutputarg.py`)

| Feature | awscli | raws | Status | Priority |
|---|---|---|---|---|
| `outfile` positional arg for streaming ops | Yes | Lambda only | Partial | **P1** |
| Save streaming body to file | Yes | Lambda only | Partial | **P1** |
| Remove streaming field from JSON response | Yes | Lambda only | Partial | **P1** |

### Gaps

15. **P1: Streaming output not handled for generated services**: Operations with streaming output (e.g., `s3api get-object`, `kinesis subscribe-to-shard`, `bedrock-runtime invoke-model`) need an `outfile` positional argument to save the streaming body. Currently, only the hand-written `lambda invoke` handles this.
    - **Fix**: In codegen, detect `has_streaming_output` on the operation model and:
      1. Add `outfile` as a required positional argument
      2. Save the streaming body to the file
      3. Remove the streaming field from the JSON output

---

## 11. Service-Specific Customizations

### Key awscli customizations (from `customizations/` directory)

| Customization | awscli File | raws Status | Priority |
|---|---|---|---|
| S3 high-level commands (cp/sync/mv/ls/rm) | `customizations/s3/` (14 files) | Hand-written in `raws-s3` crate | Complete |
| ECR `get-login-password` | `customizations/ecr.py` | Hand-written | Complete |
| EKS `update-kubeconfig` | `customizations/eks.py` (partial) | Hand-written | Complete |
| CloudFormation `deploy` | `customizations/cloudformation/deploy.py` | Hand-written | Complete |
| CloudFormation `package` | `customizations/cloudformation/package.py` | **Missing** | P2 |
| SSM `start-session` | `customizations/sessionmanager.py` | Hand-written | Complete |
| Lambda `invoke` (payload/outfile) | `customizations/awslambda.py` | Hand-written | Complete |
| CloudWatch Logs `tail` | `customizations/logs/` | Hand-written | Complete |
| `configure` commands | `customizations/configure/` | Hand-written | Complete |
| DynamoDB type serialization | `customizations/dynamodb.py` | **Missing** | **P1** |
| EC2 `wait` commands | `customizations/waiters.py` | **Missing** (see #14) | **P1** |
| CloudFront `create-invalidation` | `customizations/cloudfront.py` | **Missing** | P2 |
| CodeArtifact `login` | `customizations/codeartifact/login.py` | **Missing** | P2 |
| Route53 `change-resource-record-sets` | `customizations/route53.py` | **Missing** | P2 |
| Binary hoisting | `customizations/binaryhoist.py` | **Missing** | P2 |
| Top-level bool params | `customizations/toplevelbool.py` | **Missing** | **P1** |
| Arg renames/hidden aliases | `customizations/argrename.py` | **Missing** | P2 |
| S3 error messages | `customizations/s3errormsg.py` | **Missing** | P2 |
| Scalar parsing (timestamps/blobs) | `customizations/scalarparse.py` | **Missing** | **P1** |

### Gaps

16. **P1: DynamoDB type serialization**: awscli converts between natural JSON (`{"name": "foo"}`) and DynamoDB wire format (`{"name": {"S": "foo"}}`). raws does not.

17. **P1: Top-level bool params**: awscli's `toplevelbool.py` converts boolean parameters into `--flag` / `--no-flag` pairs. raws generated code treats booleans as string parameters requiring explicit `true`/`false` values.
    - **Fix**: In codegen, detect boolean input parameters and generate `--flag` / `--no-flag` clap arguments.

18. **P1: Scalar parsing (timestamps, blobs)**: awscli has configurable timestamp formatting (`wire` vs `iso8601`) and keeps binary blobs base64-encoded for display. raws outputs timestamps in whatever format the SDK returns and has no binary handling strategy.

---

## 12. Error Handling & Retry

| Feature | awscli | raws | Status | Priority |
|---|---|---|---|---|
| Structured error output | Yes (JSON error with Code, Message) | Yes (via `anyhow` + `RawsError`) | Partial | **P1** |
| Error message matches awscli format | Yes | **Different format** | **P1** |
| Retry configuration | Yes (max_attempts config) | SDK defaults | Partial | P2 |
| Exit codes | Yes (0, 1, 2, 130, 252-255) | Yes (`error.rs:91-99`) | Complete | - |

### Gaps

19. **P1: Error output format differs**: awscli outputs errors as structured JSON to stderr in a specific format. raws uses `tracing::error!` which produces a different format.
    - **Fix**: Format AWS SDK errors as JSON matching awscli's error format: `{"Error": {"Code": "...", "Message": "..."}}`.

---

## 13. Configuration

| Feature | awscli | raws | Status | Priority |
|---|---|---|---|---|
| `~/.aws/config` + `~/.aws/credentials` | Yes | Yes (via `aws-config` crate) | Complete | - |
| `configure set/get/list` | Yes | Yes (hand-written) | Complete | - |
| `configure sso` | Yes | **Missing** | P2 |
| `configure import` | Yes | **Missing** | P2 |
| `configure export-credentials` | Yes | **Missing** | P2 |
| `configure list-profiles` | Yes | **Missing** | P2 |
| Config file output format | Yes | Not read from config file | **P1** |
| Config file default region | Yes | Via `aws-config` crate | Complete | - |

### Gaps

20. **P1: Config file `output` setting not read**: awscli reads `output = text` from `~/.aws/config` profile sections. raws only checks the `--output` CLI flag but does not fall back to config file.
    - **Fix**: Read `output` from the AWS config file and use it as default when `--output` is not specified.

---

## Priority Summary

### P0 (Critical - Must Fix for Basic Functionality)

| # | Gap | Effort |
|---|---|---|
| 10 | 9,808 complex input params silently ignored | Large (codegen change) |
| 9 | `file://`/`fileb://` not supported in generated services | Medium |
| 12 | `--cli-input-json` missing | Medium |
| 1 | `--no-sign-request` not wired | Small |
| 2 | `--no-verify-ssl` missing | Small |

### P1 (Important - Required for Production Use)

| # | Gap | Effort |
|---|---|---|
| 11 | `--starting-token`/`--max-items` not wired | Medium |
| 13 | `--generate-cli-skeleton` missing | Medium |
| 14 | Waiter commands missing | Medium (codegen) |
| 15 | Streaming output not handled in generated services | Medium (codegen) |
| 17 | Top-level bool params | Medium (codegen) |
| 18 | Scalar parsing (timestamps/blobs) | Medium |
| 8 | Shorthand `BackCompatVisitor` type coercion | Medium |
| 7 | Shorthand `@=` file reference syntax | Small |
| 16 | DynamoDB type serialization | Medium |
| 19 | Error output format | Small |
| 20 | Config file `output` setting | Small |
| 3 | `--ca-bundle`, `--cli-read-timeout`, `--cli-connect-timeout` not wired | Small |
| 4 | No pager support | Medium |
| 5 | Text formatter streaming for paginated output | Medium |
| 6 | Table formatter nested sub-tables | Medium |

### P2 (Nice to Have)

| # | Gap | Effort |
|---|---|---|
| - | `--color` flag | Small |
| - | `--no-cli-auto-prompt` | Medium |
| - | `--cli-binary-format` | Small |
| - | `http://`/`https://` paramfile resolution | Small |
| - | `PARAMFILE_DISABLED` allowlist | Small |
| - | CloudFormation `package` | Medium |
| - | `configure sso/import/export` | Medium |
| - | Arg renames/hidden aliases | Small |
| - | S3 error messages customization | Small |
| - | `NextToken` in text output | Small |

---

## Recommended Implementation Order

### Phase 1: Fix Silent Failures (P0)
1. Wire `--no-sign-request` (1 hour)
2. Add `--no-verify-ssl` (2 hours)
3. Implement global `file://`/`fileb://` resolution for all parameters (1 day)
4. Fix complex input deserialization in codegen - JSON parsing for struct/list/map params (3-5 days)
5. Implement `--cli-input-json` (2-3 days)

### Phase 2: Complete Core Features (P1)
6. Wire `--starting-token` / `--max-items` / `--page-size` in pagination (1 day)
7. Implement `--generate-cli-skeleton` (2 days)
8. Add waiter command generation in codegen (2-3 days)
9. Handle streaming output in codegen (1-2 days)
10. Implement top-level bool params in codegen (1 day)
11. Implement scalar parsing (timestamp/blob formatting) (1 day)
12. Wire remaining global args (`--ca-bundle`, timeouts) (1 day)
13. Implement pager support (1 day)
14. Fix error output format (1 day)
15. Read `output` setting from config file (2 hours)
16. Improve text/table formatters (2 days)

### Phase 3: Polish (P2)
17. DynamoDB type serialization
18. Shorthand `BackCompatVisitor` and `@=` syntax
19. Color support
20. Service-specific customizations (cloudfront, codeartifact, etc.)

---

## Code Location Reference

### awscli key files
- Global args: `vendors/aws-cli/awscli/customizations/globalargs.py`
- Formatter: `vendors/aws-cli/awscli/formatter.py`
- Text output: `vendors/aws-cli/awscli/text.py`
- Table output: `vendors/aws-cli/awscli/table.py`
- Shorthand parser: `vendors/aws-cli/awscli/shorthand.py`
- Pagination: `vendors/aws-cli/awscli/customizations/paginate.py`
- Param files: `vendors/aws-cli/awscli/paramfile.py`
- CLI input JSON: `vendors/aws-cli/awscli/customizations/cliinputjson.py`
- CLI skeleton: `vendors/aws-cli/awscli/customizations/generatecliskeleton.py`
- Waiters: `vendors/aws-cli/awscli/customizations/waiters.py`
- Streaming output: `vendors/aws-cli/awscli/customizations/streamingoutputarg.py`
- Scalar parsing: `vendors/aws-cli/awscli/customizations/scalarparse.py`
- Bool params: `vendors/aws-cli/awscli/customizations/toplevelbool.py`
- S3 customizations: `vendors/aws-cli/awscli/customizations/s3/` (14 files)

### raws key files
- CLI args: `crates/raws-cli/src/cli.rs`
- Main dispatch: `crates/raws-cli/src/main.rs`
- AWS context: `crates/raws-core/src/config.rs`
- Error types: `crates/raws-core/src/error.rs`
- Shorthand parser: `crates/raws-core/src/shorthand.rs`
- Output formatters: `crates/raws-output/src/` (formatter.rs, json.rs, text.rs, table.rs, yaml.rs)
- JMESPath: `crates/raws-output/src/query.rs`
- Generated services: `crates/raws-cli/src/generated/` (408 files)
- Codegen: `crates/raws-codegen/src/service.rs`
- S3 high-level: `crates/raws-s3/src/` (12 files)
- Hand-written services: `crates/raws-cli/src/services/` (9 files)
