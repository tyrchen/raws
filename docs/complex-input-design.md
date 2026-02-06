# Design: Complex Input Type Deserialization

**Date**: 2026-02-06
**Author**: Architect Agent
**Status**: Proposed
**Related**: `docs/feature-parity-audit.md` Gap #10 (P0)

---

## Problem Statement

9,808 CLI parameters across 408 generated services accept user input but silently discard it. These are structure, map, and complex list parameters classified as `CliArgType::Json` in the codegen. The generated code currently reads the CLI string value, logs a debug message, and never passes it to the SDK builder:

```rust
// Current generated code (BAD - drops user input silently)
if let Some(_tags_json) = matches.get_one::<String>("tags") {
    debug!("complex input for --tags accepted but not yet forwarded to SDK");
}
```

Users expect to provide these values as JSON or shorthand syntax and have them forwarded to the AWS API.

---

## Key Question: Can We Use `serde::Deserialize`?

**Answer: No.** The AWS Rust SDK types do NOT implement `serde::Deserialize`.

Evidence:
- `aws-sdk-sts` (v1.97.0) `Cargo.toml`: No `serde-deserialize` feature exists. Only features are `behavior-version-latest`, `default`, `rustls`, `rt-tokio`, `test-util`, `gated-tests`.
- `aws-sdk-ec2` (v1.207.0) `Cargo.toml`: Same - no serde features at all. `serde_json` only in `dev-dependencies`.
- SDK type definitions (e.g., `Tag`, `TagSpecification`) derive only `Clone`, `PartialEq`, `Debug`. No `Deserialize`.

This means we **cannot** do `serde_json::from_value::<Tag>(json_val)`. We must use the builder pattern exposed by each SDK type.

---

## Approach: Codegen Builder-Based Deserialization

Since the botocore model gives us the complete type schema and we already walk it for output serialization, we can generate the inverse -- walking a `serde_json::Value` and mapping fields to builder `set_*` calls.

### Architecture

```
User input (CLI string)
    |
    v
[1. Parse as JSON, fall back to shorthand]
    |
    v
serde_json::Value
    |
    v
[2. Generated deserialize function]  <-- walks the JSON value,
    |                                      calls builder methods
    v
SDK type (e.g., aws_sdk_ec2::types::Tag)
```

### Step 1: Parse User Input to `serde_json::Value`

Add a utility function in `raws-core` that handles the input parsing pipeline:

```rust
/// Parse a CLI parameter value that could be JSON or shorthand syntax.
/// Also resolves `file://` and `fileb://` prefixes.
pub fn parse_input_value(input: &str) -> Result<serde_json::Value> {
    // 1. Resolve file:// and fileb:// prefixes
    let resolved = resolve_paramfile(input)?;
    let input_str = resolved.as_deref().unwrap_or(input);

    // 2. Try JSON first (starts with { or [)
    if input_str.starts_with('{') || input_str.starts_with('[') {
        if let Ok(val) = serde_json::from_str(input_str) {
            return Ok(val);
        }
    }

    // 3. Fall back to shorthand syntax
    let parser = ShorthandParser::new();
    parser.parse(input_str).map_err(|e| anyhow::anyhow!("{e}"))
}
```

### Step 2: Generate Per-Type Deserialize Functions

For each complex shape referenced by input parameters, generate a function that converts `serde_json::Value` to the SDK type via builders.

#### Structure Types

For a botocore shape like:
```json
{
  "Tag": {
    "type": "structure",
    "members": {
      "Key": { "shape": "TagKey" },
      "Value": { "shape": "TagValue" }
    }
  }
}
```

Generate:
```rust
fn deserialize_tag(val: &serde_json::Value) -> Result<aws_sdk_ec2::types::Tag> {
    let obj = val.as_object()
        .ok_or_else(|| anyhow::anyhow!("expected object for Tag"))?;
    let mut builder = aws_sdk_ec2::types::Tag::builder();
    if let Some(v) = obj.get("Key") {
        builder = builder.set_key(Some(
            v.as_str()
                .ok_or_else(|| anyhow::anyhow!("expected string for Key"))?
                .to_string()
        ));
    }
    if let Some(v) = obj.get("Value") {
        builder = builder.set_value(Some(
            v.as_str()
                .ok_or_else(|| anyhow::anyhow!("expected string for Value"))?
                .to_string()
        ));
    }
    Ok(builder.build())
}
```

#### Nested Structure Types

For `TagSpecification` which contains a `Vec<Tag>`:
```rust
fn deserialize_tag_specification(val: &serde_json::Value) -> Result<aws_sdk_ec2::types::TagSpecification> {
    let obj = val.as_object()
        .ok_or_else(|| anyhow::anyhow!("expected object for TagSpecification"))?;
    let mut builder = aws_sdk_ec2::types::TagSpecification::builder();
    if let Some(v) = obj.get("ResourceType") {
        builder = builder.set_resource_type(Some(
            v.as_str()
                .ok_or_else(|| anyhow::anyhow!("expected string for ResourceType"))?
                .into()  // SDK enum conversion
        ));
    }
    if let Some(v) = obj.get("Tags") {
        let arr = v.as_array()
            .ok_or_else(|| anyhow::anyhow!("expected array for Tags"))?;
        let items: Vec<_> = arr.iter()
            .map(|item| deserialize_tag(item))
            .collect::<Result<Vec<_>>>()?;
        builder = builder.set_tags(Some(items));
    }
    Ok(builder.build())
}
```

#### List of Structures

For parameters like `--tag-specifications` (list of `TagSpecification`):
```rust
// At the call site:
if let Some(val_str) = matches.get_one::<String>("tag-specifications") {
    let json_val = raws_core::parse_input_value(val_str)?;
    let arr = json_val.as_array()
        .ok_or_else(|| anyhow::anyhow!("expected array for --tag-specifications"))?;
    let items: Vec<_> = arr.iter()
        .map(|item| deserialize_tag_specification(item))
        .collect::<Result<Vec<_>>>()?;
    builder = builder.set_tag_specifications(Some(items));
}
```

#### Map Types

For botocore maps (key shape + value shape):
```json
{
  "EnvironmentVariables": {
    "type": "map",
    "key": { "shape": "NonEmptyString" },
    "value": { "shape": "String" }
  }
}
```

Generate:
```rust
fn deserialize_environment_variables(val: &serde_json::Value) -> Result<HashMap<String, String>> {
    let obj = val.as_object()
        .ok_or_else(|| anyhow::anyhow!("expected object for map"))?;
    let mut map = HashMap::new();
    for (k, v) in obj {
        map.insert(
            k.clone(),
            v.as_str()
                .ok_or_else(|| anyhow::anyhow!("expected string value in map"))?
                .to_string()
        );
    }
    Ok(map)
}
```

#### Enum Types (Input)

SDK enums implement `From<&str>`, so string values convert with `.into()`:
```rust
if let Some(v) = obj.get("ResourceType") {
    let s: aws_sdk_ec2::types::ResourceType = v.as_str()
        .ok_or_else(|| anyhow::anyhow!("expected string for ResourceType"))?
        .into();
    builder = builder.set_resource_type(Some(s));
}
```

#### Scalar Types in Structures

| Botocore Type | Rust Conversion |
|---|---|
| `string` | `v.as_str().unwrap().to_string()` |
| `string` (enum) | `v.as_str().unwrap().into()` |
| `integer` | `v.as_i64().unwrap() as i32` |
| `long` | `v.as_i64().unwrap()` |
| `float` | `v.as_f64().unwrap() as f32` |
| `double` | `v.as_f64().unwrap()` |
| `boolean` | `v.as_bool().unwrap()` |
| `timestamp` | `aws_smithy_types::DateTime::from_str(v.as_str().unwrap(), ...)` |
| `blob` | `aws_smithy_types::Blob::new(base64::decode(v.as_str().unwrap()))` |

---

## Codegen Implementation Plan

### Changes to `crates/raws-codegen/src/service.rs`

#### 1. New Function: `emit_json_to_builder`

Add a new codegen function analogous to the existing `emit_shape_to_json_named` (output serialization) but in reverse (input deserialization). This walks a shape's member definitions and generates code to extract values from a `serde_json::Value` and pass them to a builder.

```
fn emit_json_to_builder(
    e: &mut CodeEmitter,
    shapes: &HashMap<String, Shape>,
    shape_name: &str,
    sdk_crate: &str,    // e.g., "aws_sdk_ec2"
    depth: usize,
) {
    // Generates a function: fn deserialize_{snake_name}(val: &serde_json::Value) -> Result<{SdkType}>
}
```

#### 2. Shape Name to SDK Type Mapping

We need to map botocore shape names to fully-qualified SDK Rust type paths. The pattern is:
- Shape `Tag` in service `ec2` -> `aws_sdk_ec2::types::Tag`
- Shape `TagSpecification` -> `aws_sdk_ec2::types::TagSpecification`
- Enum `ResourceType` -> `aws_sdk_ec2::types::ResourceType`

The SDK type name is the botocore shape name in `PascalCase` (usually already `PascalCase` in botocore). The module path is always `{sdk_crate}::types::{ShapeName}`.

#### 3. Modify `CliArgType::Json` Handler

Replace the current stub with actual deserialization:

```rust
CliArgType::Json => {
    if arg.required {
        e.line(&format!(
            "let {var}_json: String = matches.get_one::<String>(\"{flag}\").cloned().ok_or_else(|| anyhow::anyhow!(\"--{flag} is required\"))?;"
        ));
    } else {
        e.block(
            &format!("if let Some({var}_json) = matches.get_one::<String>(\"{flag}\")"),
            |e| { /* ... deserialization code ... */ },
        );
    }
    // Parse the JSON/shorthand value
    e.line(&format!(
        "let {var}_val = raws_core::parse_input_value(&{var}_json)?;"
    ));
    // Call the generated deserializer and pass to builder
    // Shape-specific: structure, list-of-struct, map
}
```

#### 4. Deduplication Strategy

Many shapes are shared across operations (e.g., `Tag` used in 50+ EC2 operations). Generate each deserialize function once per shape per service module, then call it from each operation handler.

Strategy: Collect all unique shapes referenced by `CliArgType::Json` args, generate a `deserialize_{shape}` function for each, and call them from the operation handlers.

#### 5. Recursive Shape Walking with Cycle Detection

Like the existing output serializer, use a `depth` counter and a visited-shapes set to avoid infinite recursion on recursive shapes. At `MAX_SHAPE_DEPTH`, fall back to `serde_json::Value::to_string()` and log a warning.

---

## Member Name Matching: `PascalCase` JSON Keys

awscli uses `PascalCase` keys in JSON input (matching the API wire format), e.g.:
```json
{"TagSpecifications": [{"ResourceType": "instance", "Tags": [{"Key": "Name", "Value": "web"}]}]}
```

The botocore model member names are already `PascalCase`, so our generated code should use the botocore member name directly as the JSON key to look up in `obj.get("MemberName")`.

For the SDK builder `set_*` calls, we use the `snake_case` method name derived from the member name (already computed by `member_to_var_name`).

---

## Union Types

Union shapes (where `shape.union == true` or in `IMPLICIT_UNION_SHAPES`) are SDK enums with per-variant constructors. For input, we need to detect which variant the user provided. Strategy:

1. The JSON object will have exactly one key matching a variant name
2. Look up the key, determine the variant, and construct using the SDK's enum variant constructors

This is complex but applies to a small number of shapes. We can initially fall back to a debug warning for union types and address them in a follow-up.

---

## Shorthand Compatibility and Type Coercion

When the user provides shorthand syntax instead of JSON, our `ShorthandParser` returns all values as strings. We need type coercion similar to awscli's `BackCompatVisitor`:

1. For `integer`/`long` fields: parse string to number
2. For `float`/`double` fields: parse string to number
3. For `boolean` fields: `"true"` -> `true`, `"false"` -> `false`
4. For `list` fields: wrap scalar in `[scalar]` if the model expects a list

This coercion should happen in the generated deserialize functions, which already know the expected type from the botocore schema.

The generated code should check `v.is_string()` and parse to the correct type when the schema expects a non-string:
```rust
// For an integer field where shorthand may provide a string:
if let Some(v) = obj.get("Count") {
    let n = if let Some(n) = v.as_i64() {
        n as i32
    } else if let Some(s) = v.as_str() {
        s.parse::<i32>().context("expected integer for Count")?
    } else {
        anyhow::bail!("expected integer for Count");
    };
    builder = builder.set_count(Some(n));
}
```

---

## Compilation Impact

### Binary Size

Generating deserializer functions for all shapes will increase binary size. For EC2 alone, there are ~800 shapes. However:
- These are simple match-and-assign functions with no generics
- Dead code elimination will remove unused deserializers
- Each function is small (10-30 lines)

### Compile Time

The generated code will grow. The current `ec2.rs` is already very large. However:
- We already compile 408 service files
- The deserializer functions are simple procedural code
- Feature flags gate services, so only enabled services compile

### Stack Size

The existing 16 MiB stack size should be sufficient. Deserializer functions are not deeply recursive in practice (most shapes are 2-3 levels deep).

---

## Alternative Approaches Considered

### 1. Runtime Schema-Driven Deserialization
Parse the botocore JSON model at runtime and use it to drive field-by-field `serde_json::Value` -> builder mapping dynamically.

**Rejected**: This would require shipping botocore JSON with the binary (100+ MB), and dynamic dispatch would be slower than generated code. The codegen approach is simpler and produces faster, type-safe code.

### 2. Implement Custom `Deserialize` for SDK Types
Create wrapper types with `serde::Deserialize` implementations that delegate to builders.

**Rejected**: This would require a separate wrapper type for every SDK type (thousands), with fragile maintenance as SDK versions change. The codegen approach generates code that directly calls SDK public APIs and is resilient to SDK changes.

### 3. Use `aws-smithy-types` Intermediate Representation
Parse to `aws_smithy_types::Document` and use SDK internal serialization.

**Rejected**: `Document` is for document types only, not for general structure deserialization. The SDK doesn't expose a generic "deserialize from Document" API for input types.

### 4. Contribute `serde::Deserialize` to the AWS SDK
Open a PR to `aws-sdk-rust` adding optional `serde::Deserialize` derives.

**Deferred**: This would be the ideal long-term solution but depends on upstream acceptance and would take months. The codegen approach works now and can be replaced later if the SDK adds serde support.

---

## Rollout Plan

### Phase 1: Core Infrastructure
1. Add `parse_input_value()` to `raws-core` (JSON + shorthand + file:// resolution)
2. Add `emit_json_to_builder()` to codegen for structure shapes
3. Handle scalar member types (string, integer, long, float, double, boolean, enum)
4. Test with `sts assume-role --tags` and `ec2 run-instances --tag-specifications`

### Phase 2: Complex Types
5. Handle nested structures (struct containing struct)
6. Handle list-of-struct
7. Handle map types
8. Handle timestamp and blob members

### Phase 3: Edge Cases
9. Handle union types (best-effort)
10. Implement shorthand type coercion (`BackCompatVisitor` equivalent)
11. Handle recursive shapes with depth limits

### Verification
- After regenerating, all 408 services must still compile with `--all-features`
- `grep -r "complex input for" crates/raws-cli/src/generated/ | wc -l` should drop from 9,808 to ~0 (minus union types)
- Integration tests: verify `sts assume-role --tags`, `ec2 run-instances --tag-specifications`, `iam create-policy --policy-document`

---

## Code Location Reference

| File | Purpose |
|---|---|
| `crates/raws-codegen/src/service.rs:1557-1580` | Current `CliArgType::Json` stub handler |
| `crates/raws-codegen/src/service.rs:976-997` | Existing `emit_shape_to_json_named` (output, for reference) |
| `crates/raws-codegen/src/service.rs:231-272` | `classify_arg_type` - identifies Json args |
| `crates/raws-codegen/src/service.rs:310-327` | `OperationArg` struct |
| `crates/raws-codegen/src/model.rs:94-150` | `Shape` struct (schema info) |
| `crates/raws-core/src/shorthand.rs` | ShorthandParser |
| `~/.cargo/registry/src/*/aws-sdk-ec2-*/src/types/_tag.rs` | Example SDK type with builder |
