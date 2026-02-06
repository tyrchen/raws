# raws - Devil's Advocate Analysis

**Date**: 2026-02-05
**Type**: Critical Risk Assessment
**Status**: Complete

---

## Executive Summary

This document provides a brutally honest assessment of building `raws` -- an AWS CLI replacement in Rust. While there are legitimate benefits to a native AWS CLI, the scope of this project is staggering and the risk of building an incomplete, unmaintainable tool is high. The analysis recommends a drastically narrowed scope with a focus on **high-value, high-frequency commands** rather than attempting full awscli parity.

**Verdict**: Conditionally worth doing, but only with ruthless scope discipline. A full replacement is a multi-year, multi-team effort. A focused tool targeting the top 10-20 commands used in CI/CD and scripting is achievable and valuable.

---

## 1. Is This Worth Doing? Quantified Cost-Benefit Analysis

### Benefits (Quantified)

| Metric | awscli (Python) | raws (Rust, projected) | Improvement |
|--------|-----------------|------------------------|-------------|
| Cold startup time | ~800ms-1.5s (Python interpreter + module loading) | ~5-20ms (native binary) | 40-300x faster |
| Memory usage (idle) | ~60-80MB (Python runtime) | ~5-15MB (native) | 4-16x less |
| Binary distribution | ~120MB installed, requires Python | ~15-30MB single binary | 4-8x smaller, zero deps |
| S3 transfer throughput | Limited by GIL, single-threaded design | True parallel I/O possible | Potentially 5-10x for batch ops |
| CI/CD pipeline overhead | 2-5s per CLI call (startup + network) | Potential for connection pooling, daemon mode | Significant for 50+ calls per pipeline |

### Costs (Quantified)

| Cost Factor | Estimate |
|-------------|----------|
| AWS services with examples in vendored awscli | **189 services** |
| Custom service integrations (non-trivial) | **66 customization files, 18 complex subdirectories** |
| Total Python LOC in awscli (excluding tests) | **~40,664 lines** |
| Total Python LOC in customizations alone | **~30,367 lines** |
| Total test LOC | **~68,484 lines across 386 test files** |
| Estimated Rust equivalent (2x Python LOC for type safety) | **~80,000-120,000 lines** |
| Full-time developer effort for parity | **2-4 years for a small team (2-3 devs)** |
| Ongoing maintenance (tracking AWS API changes) | **Perpetual; AWS adds ~50 services/year** |

### Verdict on ROI

The startup time improvement alone is compelling for CI/CD pipelines that invoke `aws` hundreds of times. A pipeline running 100 AWS CLI commands saves 80-150 seconds just in startup overhead. However, achieving this benefit does NOT require full awscli parity. A focused tool covering the top 20 commands would capture 90%+ of the value at 10% of the cost.

---

## 2. Scope Risk Assessment

### Service & Command Inventory from Vendored Code

The vendored awscli source reveals the true scope:

- **189 service directories** in the examples folder (each representing a distinct AWS service)
- **66 customization entries** (files and directories) providing non-trivial behavior beyond simple API proxying
- **18 complex service customizations** with their own subdirectories (S3, EMR, EC2, ECS, EKS, CloudFormation, CloudTrail, etc.)

### Customization Complexity Ranking (LOC)

| Service | Customization LOC | Complexity Assessment |
|---------|------------------|-----------------------|
| EMR | 5,932 | Extremely high -- step functions, instance fleets, spark |
| S3 | 5,528 | Very high -- file sync, multipart, streaming, transfer config |
| CloudFormation | 1,724 | High -- stack operations, change sets, drift detection |
| CodeDeploy | 1,476 | High -- deployment orchestration |
| CloudTrail | 1,346 | Medium-high -- log validation, event parsing |
| EKS | 1,048 | Medium-high -- kubeconfig generation |
| History | 1,010 | Medium -- command history tracking |
| DataPipeline | 977 | Medium -- pipeline definitions |
| EC2 | 901 | Medium -- security group simplification, password decryption |
| Configure | 871 | Medium -- INI file manipulation, profile management |

**Critical insight**: These customizations are NOT simple API call wrappers. They implement complex client-side logic (file sync algorithms, diff comparators, transfer managers) that the AWS SDK alone does not provide. Each one is essentially a mini-application.

### The Long Tail Problem

Even if you implement the top 10 customized services, the remaining 179 "simple" services still require:
- Argument parsing and validation per-command
- Output formatting (JSON, table, text)
- Pagination handling
- Waiter support
- Error message customization

This is the classic 80/20 trap: the "easy" 80% still represents thousands of individual API operations.

---

## 3. Existing Alternatives

### Direct Competitors

| Project | Language | Status | Services | Notes |
|---------|----------|--------|----------|-------|
| [awscli-rs](https://github.com/awscli-rs/awscli) | Rust | Early stage, 5 stars, 218 commits | Limited | Uses AWS SDK for Rust. Modular per-service crate design. Very low adoption. |
| [s5cmd](https://github.com/peak/s5cmd) | Go | Mature, actively maintained | S3 only | 32x faster than s3cmd, 12x faster than awscli for S3 uploads. Focused scope = success. |
| [s3-cli](https://github.com/koblas/s3-cli) | Go | Maintained | S3 only | Drop-in s3cmd replacement |
| [chamber](https://github.com/segmentio/chamber) | Go | Mature | SSM/Secrets only | Focused on secrets management |
| Official AWS CLI v2 | Python | Canonical | All | The reference implementation; any replacement must match it |

### Key Takeaway

**Every successful AWS CLI alternative has succeeded by being narrow and focused.** s5cmd won by doing S3 brilliantly. chamber won by doing secrets management well. awscli-rs attempted broad coverage and has 5 GitHub stars after 218 commits. The pattern is clear: broad scope = failure, narrow scope = success.

---

## 4. AWS SDK for Rust Maturity Assessment

### Current State (as of February 2026)

- **GA since August 2025**: Production-ready status officially declared
- **300+ services supported**: Comprehensive API coverage
- **Active development**: Regular releases, most recent February 2, 2026
- **Minimum Rust version**: 1.88.0

### Known Gaps and Risks

| Issue | Severity | Impact on raws |
|-------|----------|----------------|
| **Compile times**: Individual service crates are large; ec2 alone is massive | Medium | Development velocity suffers; CI builds slow |
| **Binary size**: aws-lc-rs adds ~4MB; total binary could reach 30MB+ with multiple services | Medium | Defeats part of the distribution advantage |
| **HTTPS stack transition**: Moving from hyper 0.14 to hyper 1.x, TLS provider changes | High | Breaking changes for BehaviorVersion pre-v2025_01_17 |
| **IMDS v1 not supported**: Only IMDS v2 auth; breaks some MicroVM/container scenarios | Medium | Edge case but affects specific deployment patterns |
| **No S3 Transfer Manager**: SDK provides raw S3 API, not the high-level cp/sync/mv semantics | Critical | You must build the entire S3 transfer layer yourself |
| **No CLI config parsing**: SDK does not parse ~/.aws/config the same way botocore does | High | Must replicate awscli's config file behavior exactly |
| **Event system absent**: awscli's plugin/event system (botocore events) has no Rust equivalent | Medium | Cannot support awscli plugins |

### The S3 Transfer Manager Gap

This is the single biggest risk. The Python awscli uses `s3transfer` (a separate library with ~10,000 LOC) plus awscli's own S3 customization layer (~5,500 LOC) to provide:
- Multipart upload/download with configurable thresholds
- Parallel transfer with configurable concurrency
- File sync with multiple strategies (size-only, exact-timestamps, delete, case-conflict)
- Progress reporting with multiple output modes
- Streaming stdin/stdout support
- MIME type guessing
- Glob-based include/exclude filters
- S3 Express One Zone bucket detection
- ACL, encryption (SSE, SSE-C, SSE-KMS), storage class handling

None of this exists in the AWS SDK for Rust. You would be building approximately **15,000-20,000 lines of Rust** just for S3 high-level operations.

---

## 5. S3 Complexity Deep Dive

### What `aws s3 cp/sync/mv` Actually Does (from vendored code)

The vendored S3 customization (`/vendors/aws-cli/awscli/customizations/s3/`) reveals a complex pipeline:

1. **FileGenerator** (375 LOC): Walks local filesystem or lists S3 objects, handling pagination, symlinks, and path normalization
2. **Comparator** (145 LOC): Implements sync comparison logic -- determines which files need transfer
3. **SyncStrategy** (5 strategies, ~500 LOC total): Pluggable sync decision algorithms
   - `MissingFileSync`: Transfer if destination doesn't exist
   - `SizeAndLastModifiedSync`: Compare size and modification time
   - `NeverSync` / `AlwaysSync`: Override strategies
   - `CaseConflictSync`: Handle case-insensitive filesystem conflicts
4. **S3TransferHandlerFactory** (569 LOC): Orchestrates the actual transfers using s3transfer
5. **Subcommands** (1,619 LOC): `cp`, `mv`, `sync`, `rm`, `ls`, `mb`, `rb`, `presign`, `website` -- each with unique argument handling
6. **Filters** (153 LOC): Glob-based --include/--exclude pattern matching
7. **TransferConfig** (118 LOC): Configurable multipart thresholds, chunk sizes, concurrency limits
8. **Results** (676 LOC): Progress tracking, error reporting, dry-run simulation

### Edge Cases That Will Bite You

- S3 Express One Zone buckets use different authentication (documented in `utils.py`)
- File sync must handle timezone normalization between local filesystem and S3 (uses dateutil)
- Case-insensitive filesystem detection for macOS/Windows (CaseConflictSync)
- Streaming mode for piping to/from stdin/stdout
- Resumable multipart uploads
- Cross-region copy with different encryption settings
- Content-Type guessing from file extensions
- Symlink following/not-following behavior

---

## 6. Configuration Edge Cases

### What `aws configure` Actually Manages

From the vendored configure customization (`/vendors/aws-cli/awscli/customizations/configure/`):

- **Two files**: `~/.aws/config` (settings) and `~/.aws/credentials` (secrets) -- credentials are ALWAYS written to the credentials file, never config
- **Profile sections**: Complex INI-like format with `[profile name]` in config but `[name]` in credentials
- **Nested values**: Sub-attributes with indentation (e.g., `s3 = \n  max_concurrent_requests = 20`)
- **Interactive prompting**: Masking for access key/secret key display
- **ConfigFileWriter** (211 LOC): Custom INI parser/writer that preserves comments, handles section creation, and supports nested key-value pairs

### Hidden Complexity

The INI format used by AWS is NOT standard INI. It has:
- Nested sub-sections (indented key-value pairs under a parent key)
- Mixed section naming (`[default]`, `[profile myprofile]`)
- Comment preservation requirements (must not destroy user comments)
- Atomic-ish file writes (creates parent directories, sets permissions to 0o600)
- Profile-to-section mapping logic that differs between config and credentials files

### Credential Provider Chain

The full credential resolution order that awscli implements:
1. Command line options (`--profile`)
2. Environment variables (`AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, `AWS_SESSION_TOKEN`)
3. AWS SSO (via `sso_start_url`, `sso_account_id`, etc.)
4. Web identity token (`AWS_WEB_IDENTITY_TOKEN_FILE`)
5. Shared credentials file (`~/.aws/credentials`)
6. AWS config file (`~/.aws/config`)
7. Assume role with MFA
8. Assume role chain
9. Container credentials (ECS)
10. Instance metadata (IMDS v2)
11. Process credentials (`credential_process`)

Each of these has sub-behaviors, caching strategies (JSON file cache in `~/.aws/cli/cache/`), and error handling. The AWS SDK for Rust handles some of this, but matching awscli's exact behavior -- including the caching, profile chaining, and SSO flow -- requires significant additional work.

---

## 7. Plugin Ecosystem Analysis

### How awscli Plugins Work

The plugin system is based on botocore's `HierarchicalEmitter` -- a pub/sub event system where Python modules register handlers for named events. The entry point is `awscli/plugin.py` (63 LOC) which dynamically imports Python modules and calls their `awscli_initialize()` function.

### Scale of Dependence on the Event System

The `awscli/handlers.py` file (the built-in plugin) alone makes **98 event registrations** covering:
- Argument renaming, removal, and injection across dozens of services
- Custom argument parsing (shorthand syntax, CLI input JSON)
- Output documentation injection (examples, streaming args)
- Pagination overrides (EC2 page size, DynamoDB paginator fix)
- Service-specific initializers (S3, EMR, ECS, EKS, CloudFormation, etc.)
- Scalar parsing, boolean parameter handling, waiter registration

This means the event system is not a peripheral feature -- it IS the architecture. Every service customization hooks in through events. The CLI driver dispatches events at every stage of request processing: argument building, argument parsing, parameter validation, request signing, response parsing, and error handling.

### Impact of Not Implementing Plugins

| Impact | Severity |
|--------|----------|
| No third-party plugin support | Low -- very few users write custom awscli plugins |
| Must hardcode all customizations | Medium -- each customization that was event-driven becomes a direct function call or match arm |
| No extensibility for enterprise use | Medium -- some organizations use plugins for auth, logging, or custom commands |
| Architecture becomes more rigid | Low-Medium -- acceptable for a focused tool |

### Recommendation

Do not replicate the event system. For a focused CLI tool, direct function dispatch is simpler, faster, and more maintainable than pub/sub events. The event system exists in awscli because Python needed dynamic extensibility for 300+ services without recompilation. In Rust, you compile all supported services in, so the indirection provides no benefit and adds significant complexity.

If third-party extensibility is ever needed, consider a WASM plugin system or a subprocess-based plugin model -- both are more secure than Python's dynamic import approach.

---

## 8. Testing Challenge

### How awscli Tests Today

The vendored test suite reveals a three-tier strategy:

| Tier | Location | Files | LOC | What It Tests |
|------|----------|-------|-----|---------------|
| Unit tests | `tests/unit/` | ~200+ | ~30K | Argument parsing, formatting, customization logic in isolation |
| Functional tests | `tests/functional/` | ~150+ | ~30K | Full CLI invocation with mocked HTTP responses (no real AWS calls) |
| Integration tests | `tests/integration/` | ~5 | ~8K | Real API calls against AWS (expensive, slow, credential-required) |

The critical insight: **95%+ of awscli testing uses mocked HTTP responses**, not real AWS calls. The functional tests stub out the HTTP layer with predefined request/response pairs. This is how they test 189 services without bankruptcy.

### Testing Strategy for raws

**What works in Python may not translate directly to Rust:**

- Python's functional tests use `botocore.stub.Stubber` to inject fake HTTP responses. In Rust, you would need to build an equivalent HTTP mock layer using `wiremock` or a custom `tower::Service` interceptor for the AWS SDK.
- The Python tests rely on botocore's JSON model definitions to validate requests. The Rust SDK generates types at compile time, so the testing approach differs fundamentally.
- Integration tests require real AWS credentials, real S3 buckets, and real API calls. Cost estimates: ~$5-20/month for a reasonable integration test suite hitting S3, STS, and EC2.

### Specific Testing Risks

| Risk | Mitigation |
|------|------------|
| **Output compatibility verification** | Build a differential test harness: run the same command through `aws` and `raws`, diff outputs. This is the single most valuable test investment. |
| **S3 transfer correctness** | Requires real S3 buckets with various object sizes, encryption settings, and storage classes. Consider LocalStack or MinIO for local testing. |
| **Credential chain edge cases** | Hard to test SSO, IMDS, container credentials, process credentials in CI. May need dedicated test environments. |
| **Pagination correctness** | Must verify page token handling matches awscli exactly. AWS services have inconsistent pagination patterns. |
| **Cross-platform filesystem behavior** | S3 sync must handle case-insensitive filesystems (macOS), symlinks, special characters in filenames. CI needs both Linux and macOS runners. |
| **Cost of integration testing** | Budget for dedicated AWS test account with strict billing alerts. Use lowest-cost regions and smallest resource sizes. Estimate: $50-100/month for thorough integration testing. |

### Recommended Test Architecture

1. **Layer 1 -- Unit tests**: Test argument parsing, config reading, output formatting, filter logic in isolation. Pure Rust, no AWS SDK, fast.
2. **Layer 2 -- SDK mock tests**: Use `wiremock` to intercept HTTP calls from the AWS SDK. Validate request construction and response parsing.
3. **Layer 3 -- Differential tests**: Shell script harness that runs identical commands through `aws` and `raws`, compares exit codes, stdout, and stderr. This is the compatibility oracle.
4. **Layer 4 -- Integration tests**: Real AWS calls, gated behind `#[ignore]` and a CI environment flag. Run daily, not per-commit.

---

## 9. Backwards Compatibility Risks

### Output Format Compatibility

Scripts depend on exact output formatting. awscli produces:
- **JSON output**: Specific key ordering, null handling, date formatting
- **Table output**: Column widths, truncation behavior, unicode handling
- **Text output**: Tab-separated values with specific None handling

Any deviation will break existing scripts. The Python `jmespath` query engine used by `--query` must produce identical results.

### Behavioral Compatibility

- **Exit codes**: Must match awscli exactly (0 for success, 1 for client error, 2 for usage error, 130 for SIGINT, 252 for command not found, 253 for invalid parameter, 254 for tool error, 255 for general error)
- **Pagination behavior**: Implicit pagination by default, with `--no-paginate` to disable
- **Waiter behavior**: Polling intervals, timeout durations, error conditions
- **Error message format**: Many scripts parse error messages
- **Environment variable handling**: Exact precedence and interaction
- **Shorthand syntax**: awscli's custom shorthand parser (503 LOC of complex parsing logic)

### The JMESPath Challenge

awscli uses JMESPath for `--query` filtering. The Rust JMESPath ecosystem is sparse. The Python implementation is the reference and has subtle behaviors around:
- Type coercion
- Null/None propagation
- Unicode normalization
- Custom function extensions

---

## 10. Realistic MVP Scope Recommendation

### Recommended MVP: "raws s3" + "raws sts" + "raws configure"

Focus exclusively on the commands that benefit most from native performance:

**Phase 1: Core Infrastructure (4-6 weeks)**
- Config/credentials file parsing (read-only initially)
- Credential provider chain (using AWS SDK for Rust defaults, extend as needed)
- Output formatting (JSON only initially, then text and table)
- Global args (`--region`, `--profile`, `--output`, `--query`)
- Error handling and exit codes

**Phase 2: S3 Operations (6-10 weeks)**
- `raws s3 ls` -- list objects/buckets
- `raws s3 cp` -- copy (local-to-S3, S3-to-local, S3-to-S3)
- `raws s3 mv` -- move
- `raws s3 rm` -- delete
- `raws s3 sync` -- synchronize (basic: missing + size/timestamp)
- `raws s3 mb/rb` -- create/remove bucket
- `raws s3 presign` -- generate presigned URLs
- Multipart upload/download with configurable thresholds
- Progress reporting
- Include/exclude filters

**Phase 3: STS + Common Operations (3-4 weeks)**
- `raws sts get-caller-identity`
- `raws sts assume-role`
- `raws configure` (interactive setup)
- `raws configure get/set/list`

**Phase 4: EC2 + IAM Basics (4-6 weeks)**
- `raws ec2 describe-instances`
- `raws ec2 run-instances`
- `raws ec2 start/stop/terminate-instances`
- `raws iam list-users/roles/policies`
- `raws iam get-user/role`

### Total MVP Timeline: 4-6 months for one experienced Rust developer

### What the MVP Deliberately Excludes
- EMR (5,932 LOC of customizations -- not worth the effort)
- CloudFormation (complex stack lifecycle management)
- All other 180+ services (use standard awscli for these)
- Plugin system
- Shorthand syntax (require full JSON input initially)
- Table output format (JSON and text only)
- Waiters (complex polling machinery)

---

## 11. Alternative Approaches

### Approach A: Focused S3 Tool (Recommended)

Build `raws` as a **fast S3 tool** that can also do basic STS/IAM/EC2. Accept that it will never replace awscli for all services. Users run `raws s3 sync ...` for speed and fall back to `aws` for everything else.

**Pros**: Achievable, high value, clear differentiation from awscli
**Cons**: Not a "replacement" -- more of a supplement

### Approach B: Thin Wrapper with Codegen

Use the AWS SDK for Rust's Smithy model definitions to auto-generate CLI commands. The SDK is code-generated from Smithy models; the CLI layer could be too. This would give you "pass-through" support for all 300+ services with zero custom logic.

**Pros**: Broad service coverage, low per-service effort
**Cons**: No custom behaviors (S3 sync, EMR steps, etc.), massive binary if all services included, still need significant infrastructure (arg parsing, output formatting, pagination)

### Approach C: Hybrid -- Codegen + Manual Customizations

Combine Approach B for "simple" services with hand-written customizations for the top 10 services. Ship a single binary that supports all services at a basic level and excels at the most common ones.

**Pros**: Best of both worlds
**Cons**: Most complex to build and maintain, codegen infrastructure is a project in itself

### Approach D: Fork the existing awscli-rs project

The existing [awscli-rs](https://github.com/awscli-rs/awscli) project has 218 commits and a modular design. Contributing to or forking it could provide a head start.

**Pros**: Existing foundation, community (however small)
**Cons**: 5 stars suggests design/execution issues, may inherit technical debt

### Approach E: Daemon Mode for Existing awscli

Instead of rewriting, build a Rust daemon that keeps a persistent Python process running and routes commands to it, eliminating the startup overhead.

**Pros**: Zero compatibility risk, minimal effort, addresses the main pain point (startup time)
**Cons**: Still requires Python, doesn't solve distribution/memory issues, architecturally ugly

---

## 12. Final Recommendations

1. **Do NOT attempt full awscli parity.** The 189-service scope is a multi-year, team-level effort that will likely stall at 20% completion.

2. **Start with Approach A (Focused S3 Tool)** with a path toward Approach C (Hybrid). The S3 use case has the clearest ROI and the most performance-sensitive users.

3. **Use the AWS SDK for Rust aggressively** but accept you must build the S3 transfer layer from scratch. Budget 6-10 weeks for this alone.

4. **Ship early and narrow.** A tool that does `s3 cp/sync` 10x faster than awscli is more valuable than a tool that does 50 commands at the same speed.

5. **Establish a compatibility test suite immediately.** Run the same commands through both `aws` and `raws` and diff the outputs. This is the only way to catch behavioral divergence before users do.

6. **Plan for the JMESPath problem early.** Either find/build a compatible Rust JMESPath implementation or accept that `--query` support will lag.

7. **Do not replicate the event/plugin system.** It adds enormous complexity for a feature almost no one uses directly.

8. **Consider the maintenance burden honestly.** AWS adds services and changes APIs constantly. Even a narrow tool requires ongoing effort to stay compatible with SDK updates.

---

## Appendix: Raw Data from Vendored Source Analysis

### Codebase Size

| Component | Files | Lines of Code |
|-----------|-------|---------------|
| awscli Python source (excluding tests) | 217 | 40,664 |
| awscli customizations | ~66 entries | 30,367 |
| awscli tests | 386 | 68,484 |
| S3 customizations alone | 20 | 5,528 |
| S3 functional tests | -- | 3,319 |
| Core infrastructure (clidriver, argparser, formatter, etc.) | 6 | 2,399 |
| Configure customization | 7 | 871 |

### Service Customization Complexity (Top 10 by LOC)

1. EMR: 5,932 lines
2. S3: 5,528 lines
3. CloudFormation: 1,724 lines
4. CodeDeploy: 1,476 lines
5. CloudTrail: 1,346 lines
6. EKS: 1,048 lines
7. History: 1,010 lines
8. DataPipeline: 977 lines
9. EC2: 901 lines
10. Configure: 871 lines
