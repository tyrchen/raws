//! Per-service code generation logic.
//!
//! Generates a Rust module for each AWS service that contains:
//! - A clap `Command` builder with all operations as subcommands
//! - Handler functions that map CLI args to AWS SDK calls
//! - Pagination support for applicable operations
//!
//! Response serialization uses `Debug` formatting because AWS SDK response
//! types do not implement `serde::Serialize`. A future improvement can map
//! individual accessor fields to structured JSON for better output fidelity.

use std::collections::{HashMap, HashSet};

use heck::{ToKebabCase, ToSnakeCase};

use crate::emitter::CodeEmitter;
use crate::model::{MemberRef, ParsedService, Shape};

/// The Rust module path for the SDK crate, given the `sdk_crate_id`.
///
/// The `sdk_crate_id` is derived from the botocore `serviceId` by lowercasing
/// and removing spaces/hyphens (e.g., `"CloudWatch Logs"` -> `"cloudwatchlogs"`).
/// The full Rust module is `aws_sdk_{sdk_crate_id}`.
fn sdk_crate_name(sdk_crate_id: &str) -> String {
    format!("aws_sdk_{sdk_crate_id}")
}

/// Convert an operation name from `PascalCase` to `kebab-case` for CLI usage.
fn operation_to_cli_name(op_name: &str) -> String {
    op_name.to_kebab_case()
}

/// Convert an operation name from `PascalCase` to `snake_case` for Rust usage.
fn operation_to_fn_name(op_name: &str) -> String {
    op_name.to_snake_case()
}

/// Convert a member name from `PascalCase` to `kebab-case` for CLI flag usage.
fn member_to_cli_flag(member_name: &str) -> String {
    member_name.to_kebab_case()
}

/// Convert a member name from `PascalCase` to `snake_case` for Rust variable usage.
fn member_to_var_name(member_name: &str) -> String {
    fix_snake_case(&member_name.to_snake_case())
}

/// SDK accessor names that differ from the `snake_case` member name.
///
/// The AWS SDK renames certain members to avoid collisions with Rust builder
/// methods. For example, a member named `build` becomes accessor `build_value()`
/// because `build()` is the builder finalization method.
const ACCESSOR_OVERRIDES: &[(&str, &str)] = &[("build", "build_value")];

/// Convert a member name to its SDK accessor name. This is usually the same as
/// `member_to_var_name` but handles SDK-specific renames.
fn member_to_accessor_name(member_name: &str) -> String {
    let var = member_to_var_name(member_name);
    for (from, to) in ACCESSOR_OVERRIDES {
        if var == *from {
            return (*to).to_string();
        }
    }
    var
}

/// Fix known issues with `heck`'s `snake_case` conversion for common abbreviations
/// used in AWS APIs. The AWS SDK uses specific `snake_case` forms that differ from
/// what `heck` produces (e.g., `MemoryMiB` -> `memory_mib` not `memory_mi_b`).
///
/// Note: The AWS SDK does NOT always collapse abbreviations the same way as `heck`.
/// For example, `MemoryGiBPerVCpu` becomes `memory_gib_per_v_cpu` in the SDK
/// (the SDK keeps `v_cpu` as two tokens), while `heck` produces `memory_gi_b_per_vcpu`.
/// We fix `heck`'s output to match the SDK's conventions.
fn fix_snake_case(s: &str) -> String {
    s.replace("mi_b", "mib")
        .replace("gi_b", "gib")
        .replace("ki_b", "kib")
        .replace("_i_ops", "_iops")
        .replace("_k_ms", "_kms")
        .replace("i_pv_4", "ipv4")
        .replace("i_pv_6", "ipv6")
        .replace("i_p_v4", "ipv4")
        .replace("i_p_v6", "ipv6")
        .replace("ar_ns", "arns")
        .replace("vp_cs", "vpcs")
        .replace("a_zs", "azs")
        // Note: do NOT collapse _v_cpu -> _vcpu. The SDK keeps it as _v_cpu.
        // Some botocore names are already lowercase and don't get split by heck.
        // The SDK inserts underscores before digit-to-alpha transitions.
        .replace("md5sum", "md5_sum")
        .replace("sha256sum", "sha256_sum")
}

/// Set of Rust reserved keywords that need `r#` escaping when used as identifiers.
const RUST_KEYWORDS: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern",
    "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub",
    "ref", "return", "self", "Self", "static", "struct", "super", "trait", "true", "type",
    "unsafe", "use", "where", "while", "yield", "abstract", "become", "box", "do", "final",
    "macro", "override", "priv", "try", "typeof", "unsized", "virtual", "gen",
];

/// Escape a Rust keyword used as an accessor name with `r#` prefix.
fn escape_keyword(name: &str) -> String {
    if RUST_KEYWORDS.contains(&name) {
        format!("r#{name}")
    } else {
        name.to_string()
    }
}

/// Shapes whose botocore type is wrong; the SDK uses a corrected type.
///
/// Some botocore models declare shapes as "string" that the SDK corrects to
/// "integer" (e.g., route53's `MaxResults` and `PageMaxItems`).
const SHAPE_TYPE_OVERRIDES: &[(&str, &str)] =
    &[("MaxResults", "integer"), ("PageMaxItems", "integer")];

/// Resolve a shape reference to its underlying shape type, following
/// string/integer/etc. aliases through to find the base type.
fn resolve_shape_type<'a>(shapes: &'a HashMap<String, Shape>, shape_name: &str) -> &'a str {
    // Check overrides first.
    for (name, corrected_type) in SHAPE_TYPE_OVERRIDES {
        if shape_name == *name {
            return corrected_type;
        }
    }
    if let Some(shape) = shapes.get(shape_name) {
        &shape.shape_type
    } else {
        "string"
    }
}

/// Check if a shape is a "simple" scalar type that can be a CLI argument directly.
fn is_scalar_type(shapes: &HashMap<String, Shape>, shape_name: &str) -> bool {
    let resolved = resolve_shape_type(shapes, shape_name);
    matches!(
        resolved,
        "string" | "integer" | "long" | "float" | "double" | "boolean" | "timestamp"
    )
}

/// Check if a shape is a list of scalars (can be multi-valued CLI arg).
fn is_scalar_list(shapes: &HashMap<String, Shape>, shape_name: &str) -> bool {
    if let Some(shape) = shapes.get(shape_name)
        && shape.is_list()
        && let Some(member) = &shape.member
    {
        return is_scalar_type(shapes, &member.shape);
    }
    false
}

/// Determine the CLI argument type for a shape.
#[derive(Debug, Clone, PartialEq, Eq)]
enum CliArgType {
    /// A simple string argument.
    String,
    /// A string with enum constraints (SDK enum type, needs `.into()`).
    Enum,
    /// An integer argument.
    Integer,
    /// A long integer argument.
    Long,
    /// A float argument.
    Float,
    /// A double argument.
    Double,
    /// A boolean flag.
    Boolean,
    /// A timestamp (passed as string).
    Timestamp,
    /// A blob (file:// or base64).
    Blob,
    /// A list of strings.
    StringList,
    /// A list of integers (i32).
    IntegerList,
    /// A list of longs (i64).
    LongList,
    /// A complex type (structure, map, or complex list) passed as JSON.
    Json,
}

/// Classify a shape into its CLI argument type.
fn classify_arg_type(shapes: &HashMap<String, Shape>, shape_name: &str) -> CliArgType {
    let Some(shape) = shapes.get(shape_name) else {
        return CliArgType::String;
    };

    // Use resolved type to pick up SHAPE_TYPE_OVERRIDES (e.g., route53 MaxResults).
    match resolve_shape_type(shapes, shape_name) {
        "string" => {
            if shape.enum_values.is_some() {
                CliArgType::Enum
            } else {
                CliArgType::String
            }
        }
        "integer" => CliArgType::Integer,
        "long" => CliArgType::Long,
        "float" => CliArgType::Float,
        "double" => CliArgType::Double,
        "boolean" => CliArgType::Boolean,
        "timestamp" => CliArgType::Timestamp,
        "blob" => CliArgType::Blob,
        "list" => {
            if is_scalar_list(shapes, shape_name) {
                let item_type = shapes
                    .get(shape_name)
                    .and_then(|s| s.member.as_ref())
                    .map_or("string", |m| resolve_shape_type(shapes, &m.shape));
                match item_type {
                    "integer" => CliArgType::IntegerList,
                    "long" => CliArgType::LongList,
                    _ => CliArgType::StringList,
                }
            } else {
                CliArgType::Json
            }
        }
        "structure" | "map" => CliArgType::Json,
        _ => CliArgType::String,
    }
}

/// Strip HTML tags from documentation to produce plain text.
fn strip_html(html: &str) -> String {
    let mut result = String::with_capacity(html.len());
    let mut in_tag = false;
    for ch in html.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => result.push(ch),
            _ => {}
        }
    }
    result.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Truncate a documentation string to a reasonable length for a CLI help message.
fn truncate_doc(doc: &str, max_len: usize) -> String {
    let clean = strip_html(doc);
    if clean.len() <= max_len {
        return clean;
    }
    // Find the last char boundary at or before max_len to avoid panicking on
    // multi-byte UTF-8 characters.
    let boundary = clean
        .char_indices()
        .take_while(|(i, _)| *i <= max_len)
        .last()
        .map_or(0, |(i, _)| i);
    let truncated = &clean[..boundary];
    if let Some(pos) = truncated.rfind(". ") {
        format!("{}.", &truncated[..pos])
    } else {
        format!("{truncated}...")
    }
}

/// Information about an operation's input members that will become CLI arguments.
#[derive(Debug)]
struct OperationArg {
    /// CLI flag name (`kebab-case`).
    cli_name: String,
    /// Rust variable name (`snake_case`).
    var_name: String,
    /// CLI argument type classification.
    arg_type: CliArgType,
    /// Whether this argument is required.
    required: bool,
    /// Documentation string (truncated, HTML-stripped).
    doc: String,
    /// Whether this is a list of enum values (needs `.into()` conversion per item).
    is_enum_list: bool,
}

/// Collect the CLI arguments for an operation from its input shape.
fn collect_operation_args(service: &ParsedService, op_name: &str) -> Vec<OperationArg> {
    let Some(op) = service.model.operations.get(op_name) else {
        return Vec::new();
    };
    let Some(input_ref) = &op.input else {
        return Vec::new();
    };
    let Some(input_shape) = service.model.shapes.get(&input_ref.shape) else {
        return Vec::new();
    };

    let required_set: HashSet<&str> = input_shape.required.iter().map(String::as_str).collect();

    let mut args: Vec<OperationArg> = input_shape
        .members
        .iter()
        .filter(|(_, member_ref)| !member_ref.deprecated)
        .map(|(name, member_ref)| {
            let arg_type = classify_arg_type(&service.model.shapes, &member_ref.shape);
            let is_required = required_set.contains(name.as_str());
            let doc = member_ref
                .documentation
                .as_deref()
                .map(|d| truncate_doc(d, 200))
                .unwrap_or_default();

            let is_enum_list =
                if arg_type == CliArgType::StringList {
                    if let Some(shape) = service.model.shapes.get(&member_ref.shape) {
                        if let Some(member) = &shape.member {
                            service.model.shapes.get(&member.shape).is_some_and(|s| {
                                s.enum_values.is_some() && s.shape_type == "string"
                            })
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                } else {
                    false
                };

            OperationArg {
                cli_name: member_to_cli_flag(name),
                var_name: member_to_var_name(name),
                arg_type,
                required: is_required,
                doc,
                is_enum_list,
            }
        })
        .collect();

    args.sort_by(|a, b| {
        b.required
            .cmp(&a.required)
            .then_with(|| a.cli_name.cmp(&b.cli_name))
    });

    args
}

/// Check if a shape is a union type in the botocore model.
///
/// Union types are generated as Rust enums in the SDK and do not have
/// per-member accessor methods. The codegen skips member emissions for
/// these shapes and falls back to Debug formatting.
fn is_union_shape(shapes: &HashMap<String, Shape>, shape_name: &str) -> bool {
    shapes.get(shape_name).is_some_and(|s| s.union)
}

/// Parameters where botocore defines them as "string" but the Rust SDK expects
/// an integer. Format: (`service_cli_name`, `parameter_snake_name`).
/// These parameters need `.parse::<i32>()` before being passed to the SDK builder.
const STRING_TO_INT_PARAMS: &[(&str, &str)] =
    &[("route53", "max_items"), ("route53", "max_results")];

/// Known operations where botocore lists a paginator but the SDK does not
/// implement `into_paginator()`. These are skipped for pagination.
const PAGINATION_BLOCKLIST: &[(&str, &str)] = &[
    ("dynamodb", "ListBackups"),
    ("dynamodb", "ListTagsOfResource"),
    ("ec2", "DescribeSpotFleetInstances"),
    ("ec2", "DescribeVpcEndpointServices"),
    ("kinesis", "DescribeStream"),
    ("kinesis", "ListShards"),
    ("logs", "DescribeExportTasks"),
    ("logs", "DescribeQueries"),
    ("logs", "DescribeResourcePolicies"),
    ("route53", "ListResourceRecordSets"),
    ("route53", "ListVPCAssociationAuthorizations"),
];

/// Check if an operation supports pagination.
///
/// An operation is considered paginated only if:
/// 1. It has an entry in `paginators-1.json`
/// 2. That entry has both `input_token` and `output_token`
/// 3. It is not in the known blocklist of SDK-unsupported paginators
fn has_pagination(service: &ParsedService, op_name: &str) -> bool {
    if PAGINATION_BLOCKLIST
        .iter()
        .any(|(svc, op)| *svc == service.cli_name && *op == op_name)
    {
        return false;
    }

    service
        .paginators
        .pagination
        .get(op_name)
        .is_some_and(|p| p.input_token.is_some() && p.output_token.is_some())
}

/// Generate the complete Rust module for a single service.
pub fn generate_service_module(service: &ParsedService) -> String {
    let mut e = CodeEmitter::new();
    let cli_name = &service.cli_name;
    e.file_header(cli_name);

    // Imports.
    e.line("use std::io::Write;");
    e.blank();
    e.line("use anyhow::{Context, Result};");
    e.line("use clap::{Command, Arg, ArgMatches, ArgAction};");
    e.line("use raws_core::{AwsContext, IntoOpt};");
    e.line("use tracing::debug;");
    e.blank();

    // Collect non-deprecated operations, sorted by name.
    let mut operations: Vec<(&String, &crate::model::Operation)> = service
        .model
        .operations
        .iter()
        .filter(|(_, op)| !op.deprecated)
        .collect();
    operations.sort_by_key(|(name, _)| (*name).clone());

    // Generate the clap Command builder function.
    generate_command_builder(&mut e, service, &operations);
    e.blank();

    // Generate the dispatch function.
    generate_dispatch(&mut e, service, &operations);
    e.blank();

    // Generate individual operation handler functions.
    for (op_name, _op) in &operations {
        generate_operation_handler(&mut e, service, op_name);
        e.blank();
    }

    e.finish()
}

/// Generate the `build_command()` function that creates a clap `Command` with all operations.
fn generate_command_builder(
    e: &mut CodeEmitter,
    service: &ParsedService,
    operations: &[(&String, &crate::model::Operation)],
) {
    let full_name = &service.model.metadata.service_full_name;

    e.doc(&format!(
        "Build the clap `Command` for the `{}` service.",
        service.cli_name
    ));
    e.block("pub fn build_command() -> Command", |e| {
        e.line(&format!("Command::new(\"{}\")", service.cli_name));
        e.indent();
        e.line(&format!(".about(\"{full_name}\")"));

        for (op_name, op) in operations {
            let cli_op = operation_to_cli_name(op_name);
            let about = op
                .documentation
                .as_deref()
                .map(|d| truncate_doc(d, 120))
                .unwrap_or_default();
            let about_escaped = about.replace('\\', "\\\\").replace('"', "\\\"");

            e.line(".subcommand(");
            e.indent();

            let args = collect_operation_args(service, op_name);
            e.line(&format!("Command::new(\"{cli_op}\")"));
            e.indent();
            e.line(&format!(".about(\"{about_escaped}\")"));

            for arg in &args {
                let doc_escaped = arg.doc.replace('\\', "\\\\").replace('"', "\\\"");
                let flag = &arg.cli_name;

                match &arg.arg_type {
                    CliArgType::Boolean => {
                        e.line(&format!(
                            ".arg(Arg::new(\"{flag}\").long(\"{flag}\").help(\"{doc_escaped}\").action(ArgAction::SetTrue))"
                        ));
                    }
                    CliArgType::StringList | CliArgType::IntegerList | CliArgType::LongList => {
                        if arg.required {
                            e.line(&format!(
                                ".arg(Arg::new(\"{flag}\").long(\"{flag}\").help(\"{doc_escaped}\").required(true).action(ArgAction::Append))"
                            ));
                        } else {
                            e.line(&format!(
                                ".arg(Arg::new(\"{flag}\").long(\"{flag}\").help(\"{doc_escaped}\").action(ArgAction::Append))"
                            ));
                        }
                    }
                    _ => {
                        if arg.required {
                            e.line(&format!(
                                ".arg(Arg::new(\"{flag}\").long(\"{flag}\").help(\"{doc_escaped}\").required(true))"
                            ));
                        } else {
                            e.line(&format!(
                                ".arg(Arg::new(\"{flag}\").long(\"{flag}\").help(\"{doc_escaped}\"))"
                            ));
                        }
                    }
                }
            }

            e.dedent();
            e.dedent();
            e.line(")");
        }
        e.dedent();
    });
}

/// Generate the `dispatch()` function that routes subcommands to handlers.
fn generate_dispatch(
    e: &mut CodeEmitter,
    service: &ParsedService,
    operations: &[(&String, &crate::model::Operation)],
) {
    e.doc("Dispatch a subcommand to its handler.");
    e.block(
        "pub async fn dispatch(ctx: &AwsContext, matches: &ArgMatches) -> Result<()>",
        |e| {
            e.line(
                "let (subcommand, sub_matches) = matches.subcommand().ok_or_else(|| {",
            );
            e.indent();
            e.line(&format!(
                "anyhow::anyhow!(\"no operation specified for '{}'. Use --help to see available operations.\")",
                service.cli_name
            ));
            e.dedent();
            e.line("})?;");
            e.blank();
            e.block("match subcommand", |e| {
                for (op_name, _) in operations {
                    let cli_op = operation_to_cli_name(op_name);
                    let fn_name = operation_to_fn_name(op_name);
                    e.line(&format!(
                        "\"{cli_op}\" => {fn_name}(ctx, sub_matches).await,"
                    ));
                }
                e.line(&format!(
                    "other => anyhow::bail!(\"unknown operation '{{}}' for '{}'. Use --help to see available operations.\", other),",
                    service.cli_name
                ));
            });
        },
    );
}

/// Maximum recursion depth for nested shape serialization.
const MAX_SHAPE_DEPTH: usize = 3;

/// Generate a single operation handler function with accessor-based JSON output.
fn generate_operation_handler(e: &mut CodeEmitter, service: &ParsedService, op_name: &str) {
    let fn_name = operation_to_fn_name(op_name);
    let cli_op = operation_to_cli_name(op_name);
    let args = collect_operation_args(service, op_name);
    let paginated = has_pagination(service, op_name);
    let sdk_crate = sdk_crate_name(&service.sdk_crate_id);

    e.doc(&format!("Handle the `{cli_op}` operation."));
    e.block(
        &format!("async fn {fn_name}(ctx: &AwsContext, matches: &ArgMatches) -> Result<()>"),
        |e| {
            e.line(&format!(
                "debug!(\"executing {} {cli_op}\");",
                service.cli_name
            ));
            e.line(&format!(
                "let client = {sdk_crate}::Client::new(ctx.sdk_config());"
            ));
            e.blank();
            e.line(&format!("let mut builder = client.{fn_name}();"));
            e.blank();

            for arg in &args {
                generate_arg_extraction(e, arg, &service.cli_name);
            }

            if paginated {
                e.blank();
                e.block("let output = if ctx.no_paginate()", |e| {
                    e.line("let resp = builder.send().await.context(\"API call failed\")?;");
                    generate_resp_to_json(e, service, op_name, "resp");
                });
                e.block("else", |e| {
                    e.line("let mut pages: Vec<serde_json::Value> = Vec::new();");
                    e.line("let mut paginator = builder.into_paginator().send();");
                    e.line("while let Some(page) = paginator.try_next().await.context(\"pagination failed\")? {");
                    e.indent();
                    generate_resp_to_json_let(e, service, op_name, "page", "val");
                    e.line("pages.push(val);");
                    e.dedent();
                    e.line("}");
                    e.line("merge_pages(&pages)");
                });
                e.line(";");
            } else {
                e.blank();
                e.line("let resp = builder.send().await.context(\"API call failed\")?;");
                generate_resp_to_json_let(e, service, op_name, "resp", "output");
            }

            e.blank();
            e.line("let format = ctx.output_format().to_string();");
            e.line("let mut stdout = std::io::stdout().lock();");
            e.line("raws_output::format_output(&output, &format, ctx.query(), &mut stdout)?;");
            e.line("Ok(())");
        },
    );
}

/// Generate code converting a response to JSON (trailing expression, no semicolon).
fn generate_resp_to_json(
    e: &mut CodeEmitter,
    service: &ParsedService,
    op_name: &str,
    resp_var: &str,
) {
    let output_shape = get_output_shape(service, op_name);
    match output_shape {
        Some((_, shape)) if !shape.members.is_empty() => {
            emit_shape_to_json(e, &service.model.shapes, shape, resp_var, 0);
        }
        _ => e.line("serde_json::Value::Object(serde_json::Map::new())"),
    }
}

/// Generate code converting a response to JSON assigned to a `let` binding.
fn generate_resp_to_json_let(
    e: &mut CodeEmitter,
    service: &ParsedService,
    op_name: &str,
    resp_var: &str,
    binding: &str,
) {
    let output_shape = get_output_shape(service, op_name);
    match output_shape {
        Some((_, shape)) if !shape.members.is_empty() => {
            e.line(&format!("let {binding} = {{"));
            e.indent();
            emit_shape_members_to_map(e, &service.model.shapes, shape, resp_var, 0);
            e.line("serde_json::Value::Object(map)");
            e.dedent();
            e.line("};");
        }
        _ => {
            e.line(&format!(
                "let {binding} = serde_json::Value::Object(serde_json::Map::new());"
            ));
        }
    }
}

/// Get the output shape for an operation.
fn get_output_shape<'a>(service: &'a ParsedService, op_name: &str) -> Option<(&'a str, &'a Shape)> {
    let op = service.model.operations.get(op_name)?;
    let shape_name = op.output.as_ref()?.shape.as_str();
    let shape = service.model.shapes.get(shape_name)?;
    Some((shape_name, shape))
}

/// Emit a JSON object expression from a shape (trailing expression, no semicolon).
fn emit_shape_to_json(
    e: &mut CodeEmitter,
    shapes: &HashMap<String, Shape>,
    shape: &Shape,
    var: &str,
    depth: usize,
) {
    if shape.members.is_empty() || depth > MAX_SHAPE_DEPTH {
        e.line(&format!(
            "serde_json::Value::String(format!(\"{{:?}}\", {var}))"
        ));
        return;
    }
    e.line("{");
    e.indent();
    emit_shape_members_to_map(e, shapes, shape, var, depth);
    e.line("serde_json::Value::Object(map)");
    e.dedent();
    e.line("}");
}

/// Emit code populating a `map` variable from all members of a shape.
///
/// All scalar fields use the `.into_opt()` pattern from `raws_core::IntoOpt`
/// to uniformly handle both direct (`T`) and optional (`Option<T>`) SDK getter
/// return types. This avoids needing to predict SDK optionality from botocore
/// metadata, which is unreliable for output shapes.
fn emit_shape_members_to_map(
    e: &mut CodeEmitter,
    shapes: &HashMap<String, Shape>,
    shape: &Shape,
    var: &str,
    depth: usize,
) {
    e.line("let mut map = serde_json::Map::new();");

    let mut members: Vec<(&String, &MemberRef)> = shape.members.iter().collect();
    members.sort_by_key(|(name, _)| (*name).clone());

    for (name, mref) in &members {
        if mref.deprecated {
            continue;
        }
        let acc = member_to_accessor_name(name);
        emit_member_json(e, shapes, name, &acc, &mref.shape, var, depth);
    }
}

/// Emit code reading one member from a struct and inserting into `map`.
///
/// Uses `IntoOpt` trait to uniformly handle both direct (`T`) and optional
/// (`Option<T>`) SDK getter return types for scalar fields.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn emit_member_json(
    e: &mut CodeEmitter,
    shapes: &HashMap<String, Shape>,
    name: &str,
    accessor: &str,
    shape_name: &str,
    parent: &str,
    depth: usize,
) {
    let safe = escape_keyword(accessor);
    let resolved = resolve_shape_type(shapes, shape_name);

    // Skip event stream members - they return `&EventReceiver<...>` which cannot
    // be serialized to JSON.
    if shapes.get(shape_name).is_some_and(|s| s.eventstream) {
        return;
    }

    // Union types (tagged enums in the SDK) don't have per-member accessors.
    // Fall back to Debug formatting.
    let is_union = is_union_shape(shapes, shape_name);
    if is_union {
        e.block(&format!("if let Some(v) = {parent}.{safe}().into_opt()"), |e| {
            e.line(&format!(
                "map.insert(\"{name}\".to_string(), serde_json::Value::String(format!(\"{{v:?}}\")));"
            ));
        });
        return;
    }

    let is_enum = shapes
        .get(shape_name)
        .is_some_and(|s| s.enum_values.is_some() && s.shape_type == "string");

    match resolved {
        "string" => {
            let expr = if is_enum {
                "serde_json::Value::String(v.as_str().to_string())"
            } else {
                "serde_json::Value::String(v.to_string())"
            };
            emit_scalar(e, name, &safe, parent, expr);
        }
        "integer" | "long" => {
            emit_scalar(
                e,
                name,
                &safe,
                parent,
                "serde_json::Value::Number(serde_json::Number::from(v))",
            );
        }
        "float" | "double" => {
            e.block(
                &format!("if let Some(fv) = {parent}.{safe}().into_opt()"),
                |e| {
                    e.block(
                        "if let Some(n) = serde_json::Number::from_f64(fv as f64)",
                        |e| {
                            e.line(&format!(
                                "map.insert(\"{name}\".to_string(), serde_json::Value::Number(n));"
                            ));
                        },
                    );
                },
            );
        }
        "boolean" => {
            emit_scalar(e, name, &safe, parent, "serde_json::Value::Bool(v)");
        }
        "timestamp" => {
            emit_scalar(
                e,
                name,
                &safe,
                parent,
                "serde_json::Value::String(format!(\"{v}\"))",
            );
        }
        "blob" => {
            e.block(&format!("if let Some(v) = {parent}.{safe}().into_opt()"), |e| {
                e.line(&format!(
                    "map.insert(\"{name}\".to_string(), serde_json::Value::String(format!(\"{{v:?}}\")));"
                ));
            });
        }
        "list" => {
            let item_shape = shapes
                .get(shape_name)
                .and_then(|s| s.member.as_ref())
                .map(|m| m.shape.as_str());
            let item_type = item_shape.map_or("string", |s| resolve_shape_type(shapes, s));
            let item_is_enum = item_shape
                .and_then(|s| shapes.get(s))
                .is_some_and(|s| s.enum_values.is_some() && s.shape_type == "string");

            e.line("{");
            e.indent();
            e.line(&format!("let items = {parent}.{safe}();"));
            e.block("if !items.is_empty()", |e| {
                e.line("let arr: Vec<serde_json::Value> = items.iter().map(|item| {");
                e.indent();
                match item_type {
                    "string" if item_is_enum => {
                        e.line("serde_json::Value::String(item.as_str().to_string())");
                    }
                    "string" => e.line("serde_json::Value::String(item.to_string())"),
                    "integer" | "long" => {
                        e.line("serde_json::Value::Number(serde_json::Number::from(*item))");
                    }
                    "boolean" => e.line("serde_json::Value::Bool(*item)"),
                    "structure" if depth < MAX_SHAPE_DEPTH => {
                        let item_is_union = item_shape
                            .and_then(|s| shapes.get(s))
                            .is_some_and(|s| s.union);
                        if !item_is_union
                            && let Some(nested) = item_shape.and_then(|s| shapes.get(s))
                            && !nested.members.is_empty()
                        {
                            emit_list_item_struct(e, shapes, nested, depth);
                        } else {
                            e.line("serde_json::Value::String(format!(\"{item:?}\"))");
                        }
                    }
                    _ => e.line("serde_json::Value::String(format!(\"{item:?}\"))"),
                }
                e.dedent();
                e.line("}).collect();");
                e.line(&format!(
                    "map.insert(\"{name}\".to_string(), serde_json::Value::Array(arr));"
                ));
            });
            e.dedent();
            e.line("}");
        }
        "structure" => {
            let struct_is_union = is_union_shape(shapes, shape_name);
            if !struct_is_union
                && depth < MAX_SHAPE_DEPTH
                && let Some(nested) = shapes.get(shape_name)
                && !nested.members.is_empty()
            {
                e.block(
                    &format!("if let Some(v) = {parent}.{safe}().into_opt()"),
                    |e| {
                        e.line("let nested = {");
                        e.indent();
                        emit_shape_members_to_map(e, shapes, nested, "v", depth + 1);
                        e.line("serde_json::Value::Object(map)");
                        e.dedent();
                        e.line("};");
                        e.line(&format!("map.insert(\"{name}\".to_string(), nested);"));
                    },
                );
                return;
            }
            e.block(&format!("if let Some(v) = {parent}.{safe}().into_opt()"), |e| {
                e.line(&format!(
                    "map.insert(\"{name}\".to_string(), serde_json::Value::String(format!(\"{{v:?}}\")));"
                ));
            });
        }
        "map" => {
            // Map accessors return `&HashMap<K, V>` directly (not Option).
            // Use `.into_opt()` to normalize.
            e.block(
                &format!("if let Some(v) = {parent}.{safe}().into_opt()"),
                |e| {
                    e.block("if !v.is_empty()", |e| {
                        let value_shape = shapes
                            .get(shape_name)
                            .and_then(|s| s.value.as_ref())
                            .map(|v| v.shape.as_str());
                        let value_type =
                            value_shape.map_or("string", |s| resolve_shape_type(shapes, s));
                        e.line("let mut m = serde_json::Map::new();");
                        e.block("for (mk, mv) in v", |e| {
                            let val_expr = match value_type {
                                "string" => "serde_json::Value::String(mv.to_string())",
                                "integer" | "long" => {
                                    "serde_json::Value::Number(serde_json::Number::from(*mv))"
                                }
                                "boolean" => "serde_json::Value::Bool(*mv)",
                                _ => "serde_json::Value::String(format!(\"{mv:?}\"))",
                            };
                            e.line(&format!("m.insert(mk.to_string(), {val_expr});"));
                        });
                        e.line(&format!(
                            "map.insert(\"{name}\".to_string(), serde_json::Value::Object(m));"
                        ));
                    });
                },
            );
        }
        _ => {
            e.block(&format!("if let Some(v) = {parent}.{safe}().into_opt()"), |e| {
                e.line(&format!(
                    "map.insert(\"{name}\".to_string(), serde_json::Value::String(format!(\"{{v:?}}\")));"
                ));
            });
        }
    }
}

/// Emit code for a scalar member using `.into_opt()` to handle both direct and
/// `Option` SDK getters uniformly.
fn emit_scalar(e: &mut CodeEmitter, name: &str, accessor: &str, parent: &str, to_value: &str) {
    e.block(
        &format!("if let Some(v) = {parent}.{accessor}().into_opt()"),
        |e| {
            e.line(&format!("map.insert(\"{name}\".to_string(), {to_value});"));
        },
    );
}

/// Emit code to convert a list item that is a structure into JSON.
fn emit_list_item_struct(
    e: &mut CodeEmitter,
    shapes: &HashMap<String, Shape>,
    shape: &Shape,
    depth: usize,
) {
    e.line("{");
    e.indent();
    e.line("let mut map = serde_json::Map::new();");

    let mut members: Vec<(&String, &MemberRef)> = shape.members.iter().collect();
    members.sort_by_key(|(name, _)| (*name).clone());

    for (mname, mref) in &members {
        if mref.deprecated {
            continue;
        }
        let acc = member_to_accessor_name(mname);
        emit_member_json(e, shapes, mname, &acc, &mref.shape, "item", depth + 1);
    }

    e.line("serde_json::Value::Object(map)");
    e.dedent();
    e.line("}");
}

/// Generate code to extract a single argument from `ArgMatches` and apply it to the builder.
#[allow(clippy::too_many_lines)]
fn generate_arg_extraction(e: &mut CodeEmitter, arg: &OperationArg, service_cli_name: &str) {
    let flag = &arg.cli_name;
    let var = &arg.var_name;
    let setter = &escape_keyword(&arg.var_name);
    // For `set_*` methods, never escape with `r#` since `set_type` is not a keyword
    let raw_var = &arg.var_name;

    // Check if this string parameter should be parsed as i32 for the SDK.
    let is_string_to_int = arg.arg_type == CliArgType::String
        && STRING_TO_INT_PARAMS
            .iter()
            .any(|(svc, param)| *svc == service_cli_name && *param == arg.var_name);

    match &arg.arg_type {
        CliArgType::Boolean => {
            e.block(&format!("if matches.get_flag(\"{flag}\")"), |e| {
                e.line(&format!("builder = builder.{setter}(true);"));
            });
        }
        CliArgType::String if is_string_to_int => {
            // Botocore defines this as string but the SDK expects i32.
            if arg.required {
                e.line(&format!(
                    "let {var}_val: String = matches.get_one::<String>(\"{flag}\").cloned().ok_or_else(|| anyhow::anyhow!(\"--{flag} is required\"))?;"
                ));
                e.line(&format!(
                    "builder = builder.{setter}({var}_val.parse::<i32>().context(\"--{flag} must be an integer\")?);"
                ));
            } else {
                e.block(
                    &format!("if let Some({var}_val) = matches.get_one::<String>(\"{flag}\")"),
                    |e| {
                        e.line(&format!(
                            "builder = builder.{setter}({var}_val.parse::<i32>().context(\"--{flag} must be an integer\")?);"
                        ));
                    },
                );
            }
        }
        CliArgType::String => {
            if arg.required {
                e.line(&format!(
                    "let {var}_val: String = matches.get_one::<String>(\"{flag}\").cloned().ok_or_else(|| anyhow::anyhow!(\"--{flag} is required\"))?;"
                ));
                e.line(&format!("builder = builder.{setter}({var}_val);"));
            } else {
                e.block(
                    &format!("if let Some({var}_val) = matches.get_one::<String>(\"{flag}\")"),
                    |e| {
                        e.line(&format!("builder = builder.{setter}({var}_val.clone());"));
                    },
                );
            }
        }
        CliArgType::Blob => {
            if arg.required {
                e.line(&format!(
                    "let {var}_val: String = matches.get_one::<String>(\"{flag}\").cloned().ok_or_else(|| anyhow::anyhow!(\"--{flag} is required\"))?;"
                ));
                e.line(&format!(
                    "builder = builder.{setter}(aws_smithy_types::Blob::new({var}_val.into_bytes()));"
                ));
            } else {
                e.block(
                    &format!("if let Some({var}_val) = matches.get_one::<String>(\"{flag}\")"),
                    |e| {
                        e.line(&format!(
                            "builder = builder.{setter}(aws_smithy_types::Blob::new({var}_val.as_bytes().to_vec()));"
                        ));
                    },
                );
            }
        }
        CliArgType::Timestamp => {
            if arg.required {
                e.line(&format!(
                    "let {var}_str: String = matches.get_one::<String>(\"{flag}\").cloned().ok_or_else(|| anyhow::anyhow!(\"--{flag} is required\"))?;"
                ));
                e.line(&format!(
                    "let {var}_val = aws_smithy_types::DateTime::from_str(&{var}_str, aws_smithy_types::date_time::Format::DateTime).context(\"invalid timestamp for --{flag}\")?;"
                ));
                e.line(&format!("builder = builder.{setter}({var}_val);"));
            } else {
                e.block(
                    &format!("if let Some({var}_str) = matches.get_one::<String>(\"{flag}\")"),
                    |e| {
                        e.line(&format!(
                            "let {var}_val = aws_smithy_types::DateTime::from_str({var}_str, aws_smithy_types::date_time::Format::DateTime).context(\"invalid timestamp for --{flag}\")?;"
                        ));
                        e.line(&format!("builder = builder.{setter}({var}_val);"));
                    },
                );
            }
        }
        CliArgType::Enum => {
            if arg.required {
                e.line(&format!(
                    "let {var}_val: String = matches.get_one::<String>(\"{flag}\").cloned().ok_or_else(|| anyhow::anyhow!(\"--{flag} is required\"))?;"
                ));
                e.line(&format!(
                    "builder = builder.{setter}({var}_val.as_str().into());"
                ));
            } else {
                e.block(
                    &format!("if let Some({var}_val) = matches.get_one::<String>(\"{flag}\")"),
                    |e| {
                        e.line(&format!(
                            "builder = builder.{setter}({var}_val.as_str().into());"
                        ));
                    },
                );
            }
        }
        CliArgType::Integer => {
            if arg.required {
                e.line(&format!(
                    "let {var}_val: i32 = matches.get_one::<String>(\"{flag}\").ok_or_else(|| anyhow::anyhow!(\"--{flag} is required\"))?.parse().context(\"invalid integer for --{flag}\")?;"
                ));
                e.line(&format!("builder = builder.{setter}({var}_val);"));
            } else {
                e.block(
                    &format!("if let Some({var}_str) = matches.get_one::<String>(\"{flag}\")"),
                    |e| {
                        e.line(&format!(
                            "let {var}_val: i32 = {var}_str.parse().context(\"invalid integer for --{flag}\")?;"
                        ));
                        e.line(&format!("builder = builder.{setter}({var}_val);"));
                    },
                );
            }
        }
        CliArgType::Long => {
            if arg.required {
                e.line(&format!(
                    "let {var}_val: i64 = matches.get_one::<String>(\"{flag}\").ok_or_else(|| anyhow::anyhow!(\"--{flag} is required\"))?.parse().context(\"invalid integer for --{flag}\")?;"
                ));
                e.line(&format!("builder = builder.{setter}({var}_val);"));
            } else {
                e.block(
                    &format!("if let Some({var}_str) = matches.get_one::<String>(\"{flag}\")"),
                    |e| {
                        e.line(&format!(
                            "let {var}_val: i64 = {var}_str.parse().context(\"invalid integer for --{flag}\")?;"
                        ));
                        e.line(&format!("builder = builder.{setter}({var}_val);"));
                    },
                );
            }
        }
        CliArgType::Float => {
            if arg.required {
                e.line(&format!(
                    "let {var}_val: f32 = matches.get_one::<String>(\"{flag}\").ok_or_else(|| anyhow::anyhow!(\"--{flag} is required\"))?.parse().context(\"invalid float for --{flag}\")?;"
                ));
                e.line(&format!("builder = builder.{setter}({var}_val);"));
            } else {
                e.block(
                    &format!("if let Some({var}_str) = matches.get_one::<String>(\"{flag}\")"),
                    |e| {
                        e.line(&format!(
                            "let {var}_val: f32 = {var}_str.parse().context(\"invalid float for --{flag}\")?;"
                        ));
                        e.line(&format!("builder = builder.{setter}({var}_val);"));
                    },
                );
            }
        }
        CliArgType::Double => {
            if arg.required {
                e.line(&format!(
                    "let {var}_val: f64 = matches.get_one::<String>(\"{flag}\").ok_or_else(|| anyhow::anyhow!(\"--{flag} is required\"))?.parse().context(\"invalid float for --{flag}\")?;"
                ));
                e.line(&format!("builder = builder.{setter}({var}_val);"));
            } else {
                e.block(
                    &format!("if let Some({var}_str) = matches.get_one::<String>(\"{flag}\")"),
                    |e| {
                        e.line(&format!(
                            "let {var}_val: f64 = {var}_str.parse().context(\"invalid float for --{flag}\")?;"
                        ));
                        e.line(&format!("builder = builder.{setter}({var}_val);"));
                    },
                );
            }
        }
        CliArgType::StringList => {
            e.block(
                &format!("if let Some(values) = matches.get_many::<String>(\"{flag}\")"),
                |e| {
                    if arg.is_enum_list {
                        e.line("let items = values.map(|v| v.as_str().into()).collect();");
                    } else {
                        e.line("let items: Vec<String> = values.cloned().collect();");
                    }
                    e.line(&format!("builder = builder.set_{raw_var}(Some(items));"));
                },
            );
        }
        CliArgType::IntegerList => {
            e.block(
                &format!("if let Some(values) = matches.get_many::<String>(\"{flag}\")"),
                |e| {
                    e.line("let items: Vec<i32> = values.map(|v| v.parse::<i32>().unwrap_or(0)).collect();");
                    e.line(&format!("builder = builder.set_{raw_var}(Some(items));"));
                },
            );
        }
        CliArgType::LongList => {
            e.block(
                &format!("if let Some(values) = matches.get_many::<String>(\"{flag}\")"),
                |e| {
                    e.line("let items: Vec<i64> = values.map(|v| v.parse::<i64>().unwrap_or(0)).collect();");
                    e.line(&format!("builder = builder.set_{raw_var}(Some(items));"));
                },
            );
        }
        CliArgType::Json => {
            // Complex type arguments (structures, maps, complex lists).
            // AWS SDK types don't implement serde::Deserialize, so we accept
            // the JSON string but log it. Full SDK forwarding to be added later.
            if arg.required {
                e.line(&format!(
                    "let _{var}_json: String = matches.get_one::<String>(\"{flag}\").cloned().ok_or_else(|| anyhow::anyhow!(\"--{flag} is required\"))?;"
                ));
                e.line(&format!(
                    "debug!(\"complex input for --{flag} accepted but not yet forwarded to SDK\");"
                ));
            } else {
                e.block(
                    &format!(
                        "if let Some(_{var}_json) = matches.get_one::<String>(\"{flag}\")"
                    ),
                    |e| {
                        e.line(&format!(
                            "debug!(\"complex input for --{flag} accepted but not yet forwarded to SDK\");"
                        ));
                    },
                );
            }
        }
    }
}

/// Generate the module-level `merge_pages` helper function for pagination support.
pub fn generate_merge_pages_fn() -> String {
    let mut e = CodeEmitter::new();
    e.doc("Merge multiple paginated response pages into a single JSON value.");
    e.doc("");
    e.doc("For each key in the responses, if the values are arrays, they are");
    e.doc("concatenated. Otherwise, the value from the last page is used.");
    e.block(
        "fn merge_pages(pages: &[serde_json::Value]) -> serde_json::Value",
        |e| {
            e.block("if pages.is_empty()", |e| {
                e.line("return serde_json::Value::Object(serde_json::Map::new());");
            });
            e.block("if pages.len() == 1", |e| {
                e.line("return pages[0].clone();");
            });
            e.blank();
            e.line("let mut merged = serde_json::Map::new();");
            e.block("for page in pages", |e| {
                e.block("if let serde_json::Value::Object(map) = page", |e| {
                    e.block("for (key, value) in map", |e| {
                        e.block("match merged.get_mut(key)", |e| {
                            e.line("Some(serde_json::Value::Array(existing)) => {");
                            e.indent();
                            e.block("if let serde_json::Value::Array(new_items) = value", |e| {
                                e.line("existing.extend(new_items.iter().cloned());");
                            });
                            e.dedent();
                            e.line("}");
                            e.line("Some(existing) => { *existing = value.clone(); }");
                            e.line("None => { merged.insert(key.clone(), value.clone()); }");
                        });
                    });
                });
            });
            e.line("serde_json::Value::Object(merged)");
        },
    );
    e.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_should_convert_operation_names() {
        assert_eq!(
            operation_to_cli_name("DescribeInstances"),
            "describe-instances"
        );
        assert_eq!(
            operation_to_fn_name("DescribeInstances"),
            "describe_instances"
        );
        assert_eq!(
            operation_to_cli_name("GetCallerIdentity"),
            "get-caller-identity"
        );
    }

    #[test]
    fn test_should_convert_member_names() {
        assert_eq!(member_to_cli_flag("InstanceIds"), "instance-ids");
        assert_eq!(member_to_var_name("InstanceIds"), "instance_ids");
        assert_eq!(member_to_cli_flag("MaxResults"), "max-results");
    }

    #[test]
    fn test_should_strip_html() {
        assert_eq!(
            strip_html("<p>Returns a <b>set</b> of credentials.</p>"),
            "Returns a set of credentials."
        );
    }

    #[test]
    fn test_should_truncate_doc() {
        let long_doc = "A".repeat(300);
        let truncated = truncate_doc(&long_doc, 100);
        assert!(truncated.len() <= 103); // 100 + "..."
    }

    #[test]
    fn test_should_truncate_doc_with_multibyte_chars() {
        // Smart quotes are 3-byte UTF-8 chars; truncation must not split them.
        let doc = "This won\u{2019}t change categorization for the previous months and more text to exceed the limit.";
        let truncated = truncate_doc(doc, 20);
        assert!(truncated.len() <= 23); // 20 + "..."
        assert!(truncated.is_char_boundary(truncated.len()));
    }

    #[test]
    fn test_should_generate_sdk_crate_name() {
        // sdk_crate_id is derived from serviceId (lowercased, spaces/hyphens removed)
        assert_eq!(sdk_crate_name("ec2"), "aws_sdk_ec2");
        assert_eq!(sdk_crate_name("sts"), "aws_sdk_sts");
        assert_eq!(sdk_crate_name("iam"), "aws_sdk_iam");
        assert_eq!(sdk_crate_name("s3"), "aws_sdk_s3");
        assert_eq!(sdk_crate_name("cloudwatchlogs"), "aws_sdk_cloudwatchlogs");
    }

    // --- fix_snake_case tests ---

    #[test]
    fn test_should_fix_mib_abbreviation() {
        assert_eq!(fix_snake_case("memory_mi_b"), "memory_mib");
        assert_eq!(fix_snake_case("baseline_bandwidth_in_mi_b"), "baseline_bandwidth_in_mib");
    }

    #[test]
    fn test_should_fix_gib_abbreviation() {
        assert_eq!(fix_snake_case("memory_gi_b"), "memory_gib");
        assert_eq!(fix_snake_case("size_in_gi_b"), "size_in_gib");
    }

    #[test]
    fn test_should_fix_kib_abbreviation() {
        assert_eq!(fix_snake_case("size_in_ki_b"), "size_in_kib");
    }

    #[test]
    fn test_should_fix_iops_abbreviation() {
        assert_eq!(fix_snake_case("baseline_i_ops"), "baseline_iops");
    }

    #[test]
    fn test_should_fix_kms_abbreviation() {
        assert_eq!(fix_snake_case("_k_ms"), "_kms");
    }

    #[test]
    fn test_should_fix_ipv4_abbreviation() {
        assert_eq!(fix_snake_case("i_pv_4"), "ipv4");
        assert_eq!(fix_snake_case("i_p_v4"), "ipv4");
    }

    #[test]
    fn test_should_fix_ipv6_abbreviation() {
        assert_eq!(fix_snake_case("i_pv_6"), "ipv6");
        assert_eq!(fix_snake_case("i_p_v6"), "ipv6");
    }

    #[test]
    fn test_should_fix_arns_abbreviation() {
        assert_eq!(fix_snake_case("resource_ar_ns"), "resource_arns");
    }

    #[test]
    fn test_should_fix_vpcs_abbreviation() {
        assert_eq!(fix_snake_case("vp_cs"), "vpcs");
    }

    #[test]
    fn test_should_fix_azs_abbreviation() {
        assert_eq!(fix_snake_case("a_zs"), "azs");
    }

    #[test]
    fn test_should_fix_md5sum() {
        assert_eq!(fix_snake_case("md5sum"), "md5_sum");
    }

    #[test]
    fn test_should_fix_sha256sum() {
        assert_eq!(fix_snake_case("sha256sum"), "sha256_sum");
    }

    #[test]
    fn test_should_not_modify_already_correct_names() {
        assert_eq!(fix_snake_case("instance_id"), "instance_id");
        assert_eq!(fix_snake_case("max_results"), "max_results");
        assert_eq!(fix_snake_case("bucket_name"), "bucket_name");
    }

    #[test]
    fn test_should_preserve_v_cpu_as_two_tokens() {
        // SDK keeps _v_cpu, should NOT collapse to _vcpu
        let result = fix_snake_case("memory_gib_per_v_cpu");
        assert!(result.contains("v_cpu"), "v_cpu should remain as two tokens");
    }

    #[test]
    fn test_should_fix_heck_output_for_memory_gib_per_vcpu() {
        // heck produces "memory_gi_b_per_vcpu" for MemoryGiBPerVCpu
        // fix_snake_case should fix gi_b -> gib
        let heck_output = "memory_gi_b_per_vcpu";
        assert_eq!(fix_snake_case(heck_output), "memory_gib_per_vcpu");
    }

    // --- escape_keyword tests ---

    #[test]
    fn test_should_escape_type_keyword() {
        assert_eq!(escape_keyword("type"), "r#type");
    }

    #[test]
    fn test_should_escape_async_keyword() {
        assert_eq!(escape_keyword("async"), "r#async");
    }

    #[test]
    fn test_should_escape_match_keyword() {
        assert_eq!(escape_keyword("match"), "r#match");
    }

    #[test]
    fn test_should_not_escape_non_keyword() {
        assert_eq!(escape_keyword("name"), "name");
        assert_eq!(escape_keyword("instance_id"), "instance_id");
    }

    // --- member_to_accessor_name tests ---

    #[test]
    fn test_should_override_build_accessor() {
        assert_eq!(member_to_accessor_name("Build"), "build_value");
    }

    #[test]
    fn test_should_not_override_normal_accessor() {
        assert_eq!(member_to_accessor_name("InstanceId"), "instance_id");
    }

    // --- is_union_shape tests ---

    #[test]
    fn test_should_detect_union_shape() {
        let mut shapes = HashMap::new();
        shapes.insert("MyUnion".to_string(), Shape {
            shape_type: "structure".to_string(),
            required: Vec::new(),
            members: HashMap::new(),
            member: None,
            key: None,
            value: None,
            enum_values: None,
            documentation: None,
            min: None,
            max: None,
            pattern: None,
            deprecated: false,
            eventstream: false,
            union: true,
            sensitive: false,
            exception: false,
            error: None,
        });
        assert!(is_union_shape(&shapes, "MyUnion"));
    }

    #[test]
    fn test_should_not_detect_non_union_shape() {
        let mut shapes = HashMap::new();
        shapes.insert("MyStruct".to_string(), Shape {
            shape_type: "structure".to_string(),
            required: Vec::new(),
            members: HashMap::new(),
            member: None,
            key: None,
            value: None,
            enum_values: None,
            documentation: None,
            min: None,
            max: None,
            pattern: None,
            deprecated: false,
            eventstream: false,
            union: false,
            sensitive: false,
            exception: false,
            error: None,
        });
        assert!(!is_union_shape(&shapes, "MyStruct"));
    }

    #[test]
    fn test_should_return_false_for_missing_shape() {
        let shapes = HashMap::new();
        assert!(!is_union_shape(&shapes, "NonExistent"));
    }

    // --- classify_arg_type tests ---

    fn make_shape(shape_type: &str) -> Shape {
        Shape {
            shape_type: shape_type.to_string(),
            required: Vec::new(),
            members: HashMap::new(),
            member: None,
            key: None,
            value: None,
            enum_values: None,
            documentation: None,
            min: None,
            max: None,
            pattern: None,
            deprecated: false,
            eventstream: false,
            union: false,
            sensitive: false,
            exception: false,
            error: None,
        }
    }

    #[test]
    fn test_should_classify_string_type() {
        let mut shapes = HashMap::new();
        shapes.insert("MyString".to_string(), make_shape("string"));
        assert_eq!(classify_arg_type(&shapes, "MyString"), CliArgType::String);
    }

    #[test]
    fn test_should_classify_enum_type() {
        let mut shapes = HashMap::new();
        let mut shape = make_shape("string");
        shape.enum_values = Some(vec!["Active".to_string(), "Inactive".to_string()]);
        shapes.insert("StatusType".to_string(), shape);
        assert_eq!(classify_arg_type(&shapes, "StatusType"), CliArgType::Enum);
    }

    #[test]
    fn test_should_classify_integer_type() {
        let mut shapes = HashMap::new();
        shapes.insert("MyInt".to_string(), make_shape("integer"));
        assert_eq!(classify_arg_type(&shapes, "MyInt"), CliArgType::Integer);
    }

    #[test]
    fn test_should_classify_long_type() {
        let mut shapes = HashMap::new();
        shapes.insert("MyLong".to_string(), make_shape("long"));
        assert_eq!(classify_arg_type(&shapes, "MyLong"), CliArgType::Long);
    }

    #[test]
    fn test_should_classify_float_type() {
        let mut shapes = HashMap::new();
        shapes.insert("MyFloat".to_string(), make_shape("float"));
        assert_eq!(classify_arg_type(&shapes, "MyFloat"), CliArgType::Float);
    }

    #[test]
    fn test_should_classify_double_type() {
        let mut shapes = HashMap::new();
        shapes.insert("MyDouble".to_string(), make_shape("double"));
        assert_eq!(classify_arg_type(&shapes, "MyDouble"), CliArgType::Double);
    }

    #[test]
    fn test_should_classify_boolean_type() {
        let mut shapes = HashMap::new();
        shapes.insert("MyBool".to_string(), make_shape("boolean"));
        assert_eq!(classify_arg_type(&shapes, "MyBool"), CliArgType::Boolean);
    }

    #[test]
    fn test_should_classify_timestamp_type() {
        let mut shapes = HashMap::new();
        shapes.insert("MyTs".to_string(), make_shape("timestamp"));
        assert_eq!(classify_arg_type(&shapes, "MyTs"), CliArgType::Timestamp);
    }

    #[test]
    fn test_should_classify_blob_type() {
        let mut shapes = HashMap::new();
        shapes.insert("MyBlob".to_string(), make_shape("blob"));
        assert_eq!(classify_arg_type(&shapes, "MyBlob"), CliArgType::Blob);
    }

    #[test]
    fn test_should_classify_string_list_type() {
        let mut shapes = HashMap::new();
        shapes.insert("StringVal".to_string(), make_shape("string"));
        let mut list_shape = make_shape("list");
        list_shape.member = Some(Box::new(MemberRef {
            shape: "StringVal".to_string(),
            documentation: None,
            location_name: None,
            location: None,
            deprecated: false,
            idempotency_token: false,
            streaming: false,
            xml_attribute: false,
        }));
        shapes.insert("StringList".to_string(), list_shape);
        assert_eq!(classify_arg_type(&shapes, "StringList"), CliArgType::StringList);
    }

    #[test]
    fn test_should_classify_integer_list_type() {
        let mut shapes = HashMap::new();
        shapes.insert("IntVal".to_string(), make_shape("integer"));
        let mut list_shape = make_shape("list");
        list_shape.member = Some(Box::new(MemberRef {
            shape: "IntVal".to_string(),
            documentation: None,
            location_name: None,
            location: None,
            deprecated: false,
            idempotency_token: false,
            streaming: false,
            xml_attribute: false,
        }));
        shapes.insert("IntList".to_string(), list_shape);
        assert_eq!(classify_arg_type(&shapes, "IntList"), CliArgType::IntegerList);
    }

    #[test]
    fn test_should_classify_structure_as_json() {
        let mut shapes = HashMap::new();
        shapes.insert("MyStruct".to_string(), make_shape("structure"));
        assert_eq!(classify_arg_type(&shapes, "MyStruct"), CliArgType::Json);
    }

    #[test]
    fn test_should_classify_map_as_json() {
        let mut shapes = HashMap::new();
        shapes.insert("MyMap".to_string(), make_shape("map"));
        assert_eq!(classify_arg_type(&shapes, "MyMap"), CliArgType::Json);
    }

    #[test]
    fn test_should_classify_unknown_shape_as_string() {
        let shapes = HashMap::new();
        assert_eq!(classify_arg_type(&shapes, "NonExistent"), CliArgType::String);
    }

    // --- resolve_shape_type tests ---

    #[test]
    fn test_should_apply_shape_type_override() {
        let shapes = HashMap::new();
        // MaxResults is overridden to integer
        assert_eq!(resolve_shape_type(&shapes, "MaxResults"), "integer");
    }

    #[test]
    fn test_should_apply_page_max_items_override() {
        let shapes = HashMap::new();
        assert_eq!(resolve_shape_type(&shapes, "PageMaxItems"), "integer");
    }

    #[test]
    fn test_should_resolve_normal_shape_type() {
        let mut shapes = HashMap::new();
        shapes.insert("MyString".to_string(), make_shape("string"));
        assert_eq!(resolve_shape_type(&shapes, "MyString"), "string");
    }

    #[test]
    fn test_should_default_missing_shape_to_string() {
        let shapes = HashMap::new();
        assert_eq!(resolve_shape_type(&shapes, "NotFound"), "string");
    }

    // --- is_scalar_type / is_scalar_list tests ---

    #[test]
    fn test_should_identify_scalar_types() {
        let mut shapes = HashMap::new();
        shapes.insert("S".to_string(), make_shape("string"));
        shapes.insert("I".to_string(), make_shape("integer"));
        shapes.insert("L".to_string(), make_shape("long"));
        shapes.insert("F".to_string(), make_shape("float"));
        shapes.insert("D".to_string(), make_shape("double"));
        shapes.insert("B".to_string(), make_shape("boolean"));
        shapes.insert("T".to_string(), make_shape("timestamp"));
        shapes.insert("Struct".to_string(), make_shape("structure"));

        assert!(is_scalar_type(&shapes, "S"));
        assert!(is_scalar_type(&shapes, "I"));
        assert!(is_scalar_type(&shapes, "L"));
        assert!(is_scalar_type(&shapes, "F"));
        assert!(is_scalar_type(&shapes, "D"));
        assert!(is_scalar_type(&shapes, "B"));
        assert!(is_scalar_type(&shapes, "T"));
        assert!(!is_scalar_type(&shapes, "Struct"));
    }

    #[test]
    fn test_should_identify_scalar_list() {
        let mut shapes = HashMap::new();
        shapes.insert("StringVal".to_string(), make_shape("string"));
        let mut list_shape = make_shape("list");
        list_shape.member = Some(Box::new(MemberRef {
            shape: "StringVal".to_string(),
            documentation: None,
            location_name: None,
            location: None,
            deprecated: false,
            idempotency_token: false,
            streaming: false,
            xml_attribute: false,
        }));
        shapes.insert("StrList".to_string(), list_shape);
        assert!(is_scalar_list(&shapes, "StrList"));
    }

    #[test]
    fn test_should_reject_non_scalar_list() {
        let mut shapes = HashMap::new();
        shapes.insert("StructVal".to_string(), make_shape("structure"));
        let mut list_shape = make_shape("list");
        list_shape.member = Some(Box::new(MemberRef {
            shape: "StructVal".to_string(),
            documentation: None,
            location_name: None,
            location: None,
            deprecated: false,
            idempotency_token: false,
            streaming: false,
            xml_attribute: false,
        }));
        shapes.insert("StructList".to_string(), list_shape);
        assert!(!is_scalar_list(&shapes, "StructList"));
    }

    // --- strip_html tests ---

    #[test]
    fn test_should_strip_nested_html_tags() {
        assert_eq!(
            strip_html("<div><p>Hello <a href='#'>world</a></p></div>"),
            "Hello world"
        );
    }

    #[test]
    fn test_should_handle_empty_string() {
        assert_eq!(strip_html(""), "");
    }

    #[test]
    fn test_should_handle_no_tags() {
        assert_eq!(strip_html("plain text"), "plain text");
    }

    #[test]
    fn test_should_collapse_whitespace() {
        assert_eq!(
            strip_html("<p>  multiple   spaces  </p>"),
            "multiple spaces"
        );
    }

    // --- truncate_doc tests ---

    #[test]
    fn test_should_truncate_at_sentence_boundary() {
        let doc = "First sentence. Second sentence is longer and exceeds the limit by quite a bit.";
        let truncated = truncate_doc(doc, 30);
        assert_eq!(truncated, "First sentence.");
    }

    #[test]
    fn test_should_not_truncate_short_doc() {
        let doc = "Short doc.";
        assert_eq!(truncate_doc(doc, 100), "Short doc.");
    }

    // --- has_pagination tests ---

    #[test]
    fn test_should_detect_pagination_blocklist() {
        use crate::model::*;

        let service = ParsedService {
            model: ServiceModel {
                version: None,
                metadata: ServiceMetadata {
                    api_version: "2016-11-15".to_string(),
                    endpoint_prefix: "ec2".to_string(),
                    protocol: "ec2".to_string(),
                    service_full_name: "Amazon EC2".to_string(),
                    service_id: "EC2".to_string(),
                    signature_version: None,
                    service_abbreviation: None,
                },
                operations: HashMap::new(),
                shapes: HashMap::new(),
            },
            paginators: PaginatorsModel {
                pagination: {
                    let mut m = HashMap::new();
                    m.insert("DescribeSpotFleetInstances".to_string(), Paginator {
                        input_token: Some(PaginatorToken::Single("NextToken".to_string())),
                        output_token: Some(PaginatorToken::Single("NextToken".to_string())),
                        limit_key: None,
                        result_key: None,
                        more_results: None,
                    });
                    m
                },
            },
            waiters: WaitersModel {
                version: None,
                waiters: HashMap::new(),
            },
            cli_name: "ec2".to_string(),
            api_version: "2016-11-15".to_string(),
            sdk_crate_id: "ec2".to_string(),
        };

        // Blocklisted operation should not be paginated
        assert!(!has_pagination(&service, "DescribeSpotFleetInstances"));
    }

    // --- Codegen roundtrip tests using real botocore models ---

    fn models_dir() -> std::path::PathBuf {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../codegen/models")
    }

    #[test]
    fn test_should_generate_sts_module_with_expected_operations() {
        let dir = models_dir();
        if !dir.exists() {
            return;
        }
        let service = crate::model::load_service(&dir, "sts").unwrap();
        let code = generate_service_module(&service);

        // Should contain the build_command function
        assert!(code.contains("pub fn build_command() -> Command"));
        // Should contain dispatch function
        assert!(code.contains("pub async fn dispatch("));
        // Should contain key STS operations
        assert!(code.contains("get-caller-identity"));
        assert!(code.contains("assume-role"));
        assert!(code.contains("get-session-token"));
        assert!(code.contains("assume-role-with-saml"));
        assert!(code.contains("assume-role-with-web-identity"));
    }

    #[test]
    fn test_should_generate_iam_module_with_many_operations() {
        let dir = models_dir();
        if !dir.exists() {
            return;
        }
        let service = crate::model::load_service(&dir, "iam").unwrap();
        let op_count = service
            .model
            .operations
            .values()
            .filter(|op| !op.deprecated)
            .count();
        // IAM has many operations (100+)
        assert!(op_count > 100, "IAM should have 100+ operations, got {op_count}");

        let code = generate_service_module(&service);
        assert!(code.contains("list-users"));
        assert!(code.contains("create-role"));
        assert!(code.contains("attach-role-policy"));
        assert!(code.contains("get-user"));
    }

    #[test]
    fn test_should_generate_ec2_module_with_500_plus_operations() {
        let dir = models_dir();
        if !dir.exists() {
            return;
        }
        let service = crate::model::load_service(&dir, "ec2").unwrap();
        let op_count = service
            .model
            .operations
            .values()
            .filter(|op| !op.deprecated)
            .count();
        assert!(op_count > 500, "EC2 should have 500+ operations, got {op_count}");

        let code = generate_service_module(&service);
        assert!(code.contains("describe-instances"));
        assert!(code.contains("run-instances"));
        assert!(code.contains("describe-vpcs"));
        assert!(code.contains("create-security-group"));
    }

    #[test]
    fn test_should_generate_valid_rust_imports() {
        let dir = models_dir();
        if !dir.exists() {
            return;
        }
        let service = crate::model::load_service(&dir, "sts").unwrap();
        let code = generate_service_module(&service);

        // Check required imports are present
        assert!(code.contains("use anyhow::{Context, Result};"));
        assert!(code.contains("use clap::{Command, Arg, ArgMatches, ArgAction};"));
        assert!(code.contains("use raws_core::{AwsContext, IntoOpt};"));
        assert!(code.contains("use tracing::debug;"));
    }

    #[test]
    fn test_should_include_into_opt_calls_in_generated_code() {
        let dir = models_dir();
        if !dir.exists() {
            return;
        }
        let service = crate::model::load_service(&dir, "sts").unwrap();
        let code = generate_service_module(&service);

        // Generated response serialization should use into_opt()
        assert!(code.contains(".into_opt()"), "Generated code should use IntoOpt trait");
    }

    #[test]
    fn test_should_skip_deprecated_operations() {
        let dir = models_dir();
        if !dir.exists() {
            return;
        }
        let service = crate::model::load_service(&dir, "iam").unwrap();
        let deprecated_ops: Vec<&str> = service
            .model
            .operations
            .iter()
            .filter(|(_, op)| op.deprecated)
            .map(|(name, _)| name.as_str())
            .collect();

        let code = generate_service_module(&service);

        // None of the deprecated operations should appear as CLI subcommands
        for dep_op in &deprecated_ops {
            let cli_name = operation_to_cli_name(dep_op);
            // Check it's not registered as a subcommand (it might appear in comments)
            assert!(
                !code.contains(&format!("Command::new(\"{cli_name}\")")),
                "deprecated operation {dep_op} should not appear as subcommand"
            );
        }
    }

    #[test]
    fn test_should_generate_merge_pages_function() {
        let code = generate_merge_pages_fn();
        assert!(code.contains("fn merge_pages("));
        assert!(code.contains("serde_json::Value"));
        assert!(code.contains("merged"));
    }

    #[test]
    fn test_should_generate_file_header() {
        let dir = models_dir();
        if !dir.exists() {
            return;
        }
        let service = crate::model::load_service(&dir, "sts").unwrap();
        let code = generate_service_module(&service);
        assert!(code.contains("//! Generated CLI bindings for the `sts` service."));
        assert!(code.contains("auto-generated by raws-codegen"));
    }
}
