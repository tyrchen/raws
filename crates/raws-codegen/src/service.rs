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
use std::path::PathBuf;

use heck::{ToKebabCase, ToSnakeCase, ToUpperCamelCase};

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
    fix_snake_case(&op_name.to_snake_case())
}

/// Convert a member name from `PascalCase` to `kebab-case` for CLI flag usage.
fn member_to_cli_flag(member_name: &str) -> String {
    member_name.to_kebab_case()
}

/// Convert a member name from `PascalCase` to `snake_case` for Rust variable usage.
fn member_to_var_name(member_name: &str) -> String {
    fix_snake_case(&member_name.to_snake_case())
}

/// Convert a botocore `PascalCase` shape name to the SDK's Rust type name.
///
/// The AWS SDK normalizes abbreviations like `SSE` -> `Sse`, `EBS` -> `Ebs`,
/// `VPC` -> `Vpc` by round-tripping through `snake_case` -> `UpperCamelCase`.
/// This matches `heck::ToUpperCamelCase` behavior.
fn shape_to_sdk_type(shape_name: &str) -> String {
    shape_name.to_upper_camel_case()
}

/// Scan the installed AWS SDK crate to find types whose `build()` returns `Result`.
///
/// The AWS SDK builders inconsistently return `T` or `Result<T, BuildError>`.
/// This function scans the crate source in `~/.cargo/registry/` to determine
/// which types need `?` when calling `build()`.
fn scan_sdk_result_types(sdk_crate_id: &str) -> HashSet<String> {
    let mut result_types = HashSet::new();
    let Some(types_dir) = find_sdk_types_dir(sdk_crate_id) else {
        return result_types;
    };

    let Ok(entries) = std::fs::read_dir(&types_dir) else {
        return result_types;
    };

    for entry in entries.filter_map(std::result::Result::ok) {
        let fname = entry.file_name();
        let fname_str = fname.to_string_lossy();
        if !fname_str.starts_with('_') || !fname_str.ends_with(".rs") {
            continue;
        }
        let Ok(content) = std::fs::read_to_string(entry.path()) else {
            continue;
        };
        // Check for `fn build(self) -> ::std::result::Result` including multi-line
        // formatted signatures where the return type is on a different line.
        let has_result_build = content.find("fn build(").is_some_and(|pos| {
            let end = (pos + 300).min(content.len());
            content[pos..end].contains("::std::result::Result")
        });
        if !has_result_build {
            continue;
        }
        // Extract the type name from `pub struct Foo` or `pub enum Foo`
        for line in content.lines() {
            let trimmed = line.trim();
            let type_name = trimmed
                .strip_prefix("pub struct ")
                .or_else(|| trimmed.strip_prefix("pub enum "))
                .and_then(|rest| {
                    rest.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                        .next()
                });
            if let Some(name) = type_name {
                result_types.insert(name.to_string());
                break;
            }
        }
    }

    result_types
}

/// Scan the installed AWS SDK crate to find types declared as `pub enum`.
///
/// This is used to determine which shapes are actually enums (unions) in the SDK,
/// replacing the hardcoded `IMPLICIT_UNION_SHAPES` list which could cause false
/// positives when different services share shape names (e.g., EC2's `AttributeValue`
/// is a struct while `DynamoDB`'s is an enum).
fn scan_sdk_enum_types(sdk_crate_id: &str) -> HashSet<String> {
    let mut enum_types = HashSet::new();
    let Some(types_dir) = find_sdk_types_dir(sdk_crate_id) else {
        return enum_types;
    };

    let Ok(entries) = std::fs::read_dir(&types_dir) else {
        return enum_types;
    };

    for entry in entries.filter_map(std::result::Result::ok) {
        let fname = entry.file_name();
        let fname_str = fname.to_string_lossy();
        if !fname_str.starts_with('_') || !fname_str.ends_with(".rs") {
            continue;
        }
        let Ok(content) = std::fs::read_to_string(entry.path()) else {
            continue;
        };
        // Look for `pub enum FooBar` declarations
        for line in content.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("pub enum ")
                && let Some(name) = rest
                    .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                    .next()
            {
                enum_types.insert(name.to_string());
                break;
            }
        }
    }

    enum_types
}

/// Find the `src/types/` directory for an installed AWS SDK crate.
fn find_sdk_types_dir(sdk_crate_id: &str) -> Option<PathBuf> {
    let home = dirs::home_dir()?;
    let registry_src = home.join(".cargo/registry/src");
    let Ok(index_dirs) = std::fs::read_dir(&registry_src) else {
        return None;
    };

    let crate_prefix = format!("aws-sdk-{sdk_crate_id}-");
    let mut best_path: Option<PathBuf> = None;
    let mut best_version: Vec<u64> = Vec::new();

    for index_dir in index_dirs.filter_map(std::result::Result::ok) {
        let Ok(crates) = std::fs::read_dir(index_dir.path()) else {
            continue;
        };
        for crate_entry in crates.filter_map(std::result::Result::ok) {
            let name = crate_entry.file_name();
            let name_str = name.to_string_lossy();
            if let Some(version_str) = name_str.strip_prefix(&crate_prefix) {
                let parts: Vec<u64> = version_str
                    .split('.')
                    .filter_map(|p| p.parse().ok())
                    .collect();
                if parts.len() >= 2 && parts > best_version {
                    best_version = parts;
                    best_path = Some(crate_entry.path().join("src/types"));
                }
            }
        }
    }

    best_path.filter(|p| p.is_dir())
}

/// SDK accessor names that differ from the `snake_case` member name.
///
/// The AWS SDK renames certain members to avoid collisions with Rust builder
/// methods. For example, a member named `build` becomes accessor `build_value()`
/// because `build()` is the builder finalization method.
const ACCESSOR_OVERRIDES: &[(&str, &str)] = &[
    ("build", "build_value"),
    ("builder", "builder_value"),
    ("default", "default_value"),
    ("meta", "meta_value"),
    ("send", "send_value"),
];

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
    s
        // Unit abbreviations (MiB, GiB, KiB, GBs, TBs, MBs)
        .replace("mi_b", "mib")
        .replace("gi_b", "gib")
        .replace("ki_b", "kib")
        .replace("g_bs", "gbs")
        .replace("t_bs", "tbs")
        .replace("m_bs", "mbs")
        // Technical abbreviations (without leading underscore to match both
        // mid-word `_ac_ls` and start-of-word `ac_ls` patterns from heck)
        .replace("i_ops", "iops")
        .replace("io_ps", "iops")
        .replace("k_ms", "kms")
        .replace("i_ds", "ids")
        .replace("ur_ls", "urls")
        .replace("ur_is", "uris")
        .replace("ac_ls", "acls")
        .replace("cid_rs", "cidrs")
        .replace("cnam_es", "cnames")
        .replace("hi_ts", "hits")
        .replace("tt_ps", "ttps")
        // IP version abbreviations (multiple heck output patterns)
        .replace("i_pv_4", "ipv4")
        .replace("i_pv_6", "ipv6")
        .replace("i_p_v4", "ipv4")
        .replace("i_p_v6", "ipv6")
        .replace("i_pv4", "ipv4")
        .replace("i_pv6", "ipv6")
        .replace("ip_v4", "ipv4")
        .replace("ip_v6", "ipv6")
        // Plurals
        .replace("ar_ns", "arns")
        .replace("vp_cs", "vpcs")
        .replace("a_zs", "azs")
        .replace("vcp_us", "vcpus")
        // S3 prefixed names (heck doesn't split these; SDK does)
        .replace("s3uri", "s3_uri")
        .replace("s3key", "s3_key")
        .replace("s3location", "s3_location")
        // DB abbreviation (DynamoDBv2 -> dynamo_dbv2, not dynamo_d_bv2)
        .replace("_d_bv", "_dbv")
        // Medical abbreviations (ICD10CM -> icd10_cm in SDK; heck gives icd10cm)
        .replace("icd10cm", "icd10_cm")
        // Checksum abbreviations
        .replace("md5chksum", "md5_chksum")
        .replace("md5sum", "md5_sum")
        .replace("sha256sum", "sha256_sum")
    // Note: do NOT collapse _v_cpu -> _vcpu. The SDK keeps it as _v_cpu.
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
    /// A streaming blob (SDK expects `ByteStream` instead of `Blob`).
    StreamingBlob,
    /// A list of strings.
    StringList,
    /// A list of integers (i32).
    IntegerList,
    /// A list of longs (i64).
    LongList,
    /// A list of floats (f32).
    FloatList,
    /// A list of doubles (f64).
    DoubleList,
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
                    "float" => CliArgType::FloatList,
                    "double" => CliArgType::DoubleList,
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
    /// Whether this string list needs `Option<String>` items (SDK expects nullable items).
    is_nullable_string_list: bool,
    /// Botocore shape name for `Json` type args (needed for deserialization codegen).
    shape_name: Option<String>,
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
            let mut arg_type = classify_arg_type(&service.model.shapes, &member_ref.shape);
            // Streaming blobs use ByteStream in the SDK, not Blob.
            // Check both the member-level flag and the shape-level flag since
            // some services mark streaming on the shape (e.g., glacier's Stream)
            // while others mark it on the member reference (e.g., s3's Body).
            if arg_type == CliArgType::Blob {
                let shape_streaming = service
                    .model
                    .shapes
                    .get(&member_ref.shape)
                    .is_some_and(|s| s.streaming);
                if member_ref.streaming || shape_streaming {
                    arg_type = CliArgType::StreamingBlob;
                }
            }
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

            let var_name = member_to_var_name(name);
            let is_nullable_string_list = arg_type == CliArgType::StringList
                && NULLABLE_STRING_LIST_PARAMS
                    .iter()
                    .any(|(svc, param)| *svc == service.cli_name && *param == var_name);

            let shape_name = if arg_type == CliArgType::Json {
                Some(member_ref.shape.clone())
            } else {
                None
            };

            OperationArg {
                cli_name: member_to_cli_flag(name),
                var_name,
                arg_type,
                required: is_required,
                doc,
                is_enum_list,
                is_nullable_string_list,
                shape_name,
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

/// Shapes whose list items are wrapped in `Option<T>` by the SDK, making
/// per-member accessors inaccessible without unwrapping. These shapes are
/// treated as opaque (Debug formatted) in list contexts.
const NULLABLE_LIST_ITEM_SHAPES: &[&str] = &[
    "SourceAttribution",                 // qbusiness
    "SearchCasesResponseItem",           // connectcases
    "SearchRelatedItemsResponseItem",    // connectcases
    "SearchAllRelatedItemsResponseItem", // connectcases
    "AuditEvent",                        // connectcases
];

/// Union types are generated as Rust enums in the SDK and do not have
/// per-member accessor methods. The codegen skips member emissions for
/// these shapes and falls back to Debug formatting.
///
/// Uses the SDK-scanned `sdk_enum_types` set to check if the shape is an
/// enum in the actual installed SDK, rather than relying on a hardcoded list.
/// This handles cases where the botocore model does not mark a shape as `union`
/// but the SDK generates it as an enum (implicit unions like `DynamoDB`'s
/// `AttributeValue`), and avoids false positives when different services share
/// shape names (e.g., EC2's `AttributeValue` is a struct).
fn is_union_shape(
    shapes: &HashMap<String, Shape>,
    shape_name: &str,
    sdk_enum_types: &HashSet<String>,
) -> bool {
    // Check botocore union flag first.
    if shapes.get(shape_name).is_some_and(|s| s.union) {
        return true;
    }
    // Check if the SDK declares this type as `pub enum` (handles implicit unions).
    let sdk_type_name = shape_to_sdk_type(shape_name);
    sdk_enum_types.contains(&sdk_type_name)
}

/// Parameters where botocore defines them as "string" but the Rust SDK expects
/// an integer. Format: (`service_cli_name`, `parameter_snake_name`).
/// These parameters need `.parse::<i32>()` before being passed to the SDK builder.
const STRING_TO_INT_PARAMS: &[(&str, &str)] = &[
    ("cloudfront", "max_items"),
    ("glacier", "limit"),
    ("route53", "max_items"),
    ("route53", "max_results"),
];

/// String list parameters where the SDK expects `Vec<Option<String>>` instead
/// of `Vec<String>`. Format: (`service_cli_name`, `parameter_snake_name`).
const NULLABLE_STRING_LIST_PARAMS: &[(&str, &str)] = &[("support", "check_ids")];

/// Output shape members that botocore defines but the SDK does not expose as
/// getters. Format: (`output_shape_name`, `member_name`). These are skipped
/// during response serialization to avoid compile errors.
const SKIP_OUTPUT_MEMBERS: &[(&str, &str)] = &[
    // apigateway: SDK removes `position` pagination cursor from output shapes.
    // The Rust SDK does not expose pagination tokens as output getters.
    ("ApiKeys", "position"),
    ("Authorizers", "position"),
    ("BasePathMappings", "position"),
    ("ClientCertificates", "position"),
    ("Deployments", "position"),
    ("DocumentationParts", "position"),
    ("DocumentationVersions", "position"),
    ("DomainNameAccessAssociations", "position"),
    ("DomainNames", "position"),
    ("GatewayResponses", "position"),
    ("Models", "position"),
    ("RequestValidators", "position"),
    ("Resources", "position"),
    ("RestApis", "position"),
    ("SdkTypes", "position"),
    ("Usage", "position"),
    ("UsagePlanKeys", "position"),
    ("UsagePlans", "position"),
    ("VpcLinks", "position"),
];

/// Known operations where botocore lists a paginator but the SDK does not
/// implement `into_paginator()`. These are skipped for pagination.
///
/// Many older or legacy services have paginator definitions in botocore that
/// the Rust SDK does not implement. This list is auto-generated from build
/// failures and should be updated when SDK versions change.
const PAGINATION_BLOCKLIST: &[(&str, &str)] = &[
    // amplifybackend
    ("amplifybackend", "ListBackendJobs"),
    // apigateway
    ("apigateway", "GetAuthorizers"),
    ("apigateway", "GetDocumentationParts"),
    ("apigateway", "GetDocumentationVersions"),
    ("apigateway", "GetGatewayResponses"),
    ("apigateway", "GetRequestValidators"),
    ("apigateway", "GetSdkTypes"),
    // apigatewayv2
    ("apigatewayv2", "GetApis"),
    ("apigatewayv2", "GetAuthorizers"),
    ("apigatewayv2", "GetDeployments"),
    ("apigatewayv2", "GetDomainNames"),
    ("apigatewayv2", "GetIntegrationResponses"),
    ("apigatewayv2", "GetIntegrations"),
    ("apigatewayv2", "GetModels"),
    ("apigatewayv2", "GetRouteResponses"),
    ("apigatewayv2", "GetRoutes"),
    ("apigatewayv2", "GetStages"),
    ("apigatewayv2", "ListPortalProducts"),
    ("apigatewayv2", "ListPortals"),
    ("apigatewayv2", "ListProductPages"),
    ("apigatewayv2", "ListProductRestEndpointPages"),
    // appstream
    ("appstream", "DescribeDirectoryConfigs"),
    ("appstream", "DescribeFleets"),
    ("appstream", "DescribeImageBuilders"),
    ("appstream", "DescribeSessions"),
    ("appstream", "DescribeStacks"),
    ("appstream", "DescribeUsers"),
    ("appstream", "DescribeUserStackAssociations"),
    ("appstream", "ListAssociatedFleets"),
    ("appstream", "ListAssociatedStacks"),
    // autoscaling-plans
    ("autoscaling-plans", "DescribeScalingPlanResources"),
    ("autoscaling-plans", "DescribeScalingPlans"),
    // clouddirectory
    ("clouddirectory", "ListIncomingTypedLinks"),
    ("clouddirectory", "ListOutgoingTypedLinks"),
    // codedeploy
    ("codedeploy", "ListDeploymentTargets"),
    ("codedeploy", "ListGitHubAccountTokenNames"),
    ("codedeploy", "ListOnPremisesInstances"),
    // dax
    ("dax", "DescribeClusters"),
    ("dax", "DescribeDefaultParameters"),
    ("dax", "DescribeEvents"),
    ("dax", "DescribeParameterGroups"),
    ("dax", "DescribeParameters"),
    ("dax", "DescribeSubnetGroups"),
    ("dax", "ListTags"),
    // devicefarm
    ("devicefarm", "ListDeviceInstances"),
    ("devicefarm", "ListInstanceProfiles"),
    ("devicefarm", "ListNetworkProfiles"),
    ("devicefarm", "ListOfferingPromotions"),
    ("devicefarm", "ListRemoteAccessSessions"),
    ("devicefarm", "ListVPCEConfigurations"),
    // directconnect
    ("directconnect", "DescribeDirectConnectGatewayAssociations"),
    ("directconnect", "DescribeDirectConnectGatewayAttachments"),
    ("directconnect", "DescribeDirectConnectGateways"),
    // dynamodb
    ("dynamodb", "ListBackups"),
    ("dynamodb", "ListTagsOfResource"),
    // ec2
    ("ec2", "DescribeSpotFleetInstances"),
    ("ec2", "DescribeVpcEndpointServices"),
    // elasticbeanstalk
    ("elasticbeanstalk", "DescribeApplicationVersions"),
    ("elasticbeanstalk", "DescribeEnvironments"),
    // elb
    ("elb", "DescribeAccountLimits"),
    // elbv2
    ("elbv2", "DescribeSSLPolicies"),
    // events / eventbridge
    ("events", "ListRuleNamesByTarget"),
    ("events", "ListRules"),
    ("events", "ListTargetsByRule"),
    // greengrass
    ("greengrass", "ListBulkDeploymentDetailedReports"),
    ("greengrass", "ListBulkDeployments"),
    ("greengrass", "ListConnectorDefinitions"),
    ("greengrass", "ListConnectorDefinitionVersions"),
    ("greengrass", "ListCoreDefinitions"),
    ("greengrass", "ListCoreDefinitionVersions"),
    ("greengrass", "ListDeployments"),
    ("greengrass", "ListDeviceDefinitions"),
    ("greengrass", "ListDeviceDefinitionVersions"),
    ("greengrass", "ListFunctionDefinitions"),
    ("greengrass", "ListFunctionDefinitionVersions"),
    ("greengrass", "ListGroups"),
    ("greengrass", "ListGroupVersions"),
    ("greengrass", "ListLoggerDefinitions"),
    ("greengrass", "ListLoggerDefinitionVersions"),
    ("greengrass", "ListResourceDefinitions"),
    ("greengrass", "ListResourceDefinitionVersions"),
    ("greengrass", "ListSubscriptionDefinitions"),
    ("greengrass", "ListSubscriptionDefinitionVersions"),
    // iotsitewise
    ("iotsitewise", "ExecuteQuery"),
    ("iotsitewise", "ListActions"),
    // kinesis
    ("kinesis", "DescribeStream"),
    ("kinesis", "ListShards"),
    // license-manager
    ("license-manager", "ListAssociationsForLicenseConfiguration"),
    ("license-manager", "ListLicenseConfigurations"),
    ("license-manager", "ListLicenseSpecificationsForResource"),
    ("license-manager", "ListResourceInventory"),
    ("license-manager", "ListUsageForLicenseConfiguration"),
    // lightsail
    ("lightsail", "GetActiveNames"),
    ("lightsail", "GetBlueprints"),
    ("lightsail", "GetBundles"),
    ("lightsail", "GetCloudFormationStackRecords"),
    ("lightsail", "GetDisks"),
    ("lightsail", "GetDiskSnapshots"),
    ("lightsail", "GetDomains"),
    ("lightsail", "GetExportSnapshotRecords"),
    ("lightsail", "GetInstances"),
    ("lightsail", "GetInstanceSnapshots"),
    ("lightsail", "GetKeyPairs"),
    ("lightsail", "GetLoadBalancers"),
    ("lightsail", "GetOperations"),
    ("lightsail", "GetRelationalDatabaseBlueprints"),
    ("lightsail", "GetRelationalDatabaseBundles"),
    ("lightsail", "GetRelationalDatabaseEvents"),
    ("lightsail", "GetRelationalDatabaseParameters"),
    ("lightsail", "GetRelationalDatabases"),
    ("lightsail", "GetRelationalDatabaseSnapshots"),
    ("lightsail", "GetStaticIps"),
    // logs
    ("logs", "DescribeExportTasks"),
    ("logs", "DescribeQueries"),
    ("logs", "DescribeResourcePolicies"),
    // polly
    ("polly", "DescribeVoices"),
    ("polly", "ListLexicons"),
    // route53
    ("route53", "ListResourceRecordSets"),
    ("route53", "ListVPCAssociationAuthorizations"),
    // servicecatalog
    ("servicecatalog", "ListProvisionedProductPlans"),
    ("servicecatalog", "ListRecordHistory"),
    ("servicecatalog", "ScanProvisionedProducts"),
    // ses
    ("ses", "ListConfigurationSets"),
    ("ses", "ListReceiptRuleSets"),
    ("ses", "ListTemplates"),
    // timestream-query
    ("timestream-query", "Query"),
    // waf
    ("waf", "GetRateBasedRuleManagedKeys"),
    ("waf", "ListActivatedRulesInRuleGroup"),
    ("waf", "ListByteMatchSets"),
    ("waf", "ListGeoMatchSets"),
    ("waf", "ListIPSets"),
    ("waf", "ListLoggingConfigurations"),
    ("waf", "ListRateBasedRules"),
    ("waf", "ListRegexMatchSets"),
    ("waf", "ListRegexPatternSets"),
    ("waf", "ListRuleGroups"),
    ("waf", "ListRules"),
    ("waf", "ListSizeConstraintSets"),
    ("waf", "ListSqlInjectionMatchSets"),
    ("waf", "ListSubscribedRuleGroups"),
    ("waf", "ListWebACLs"),
    ("waf", "ListXssMatchSets"),
    // workspaces
    ("workspaces", "DescribeAccountModifications"),
    ("workspaces", "DescribeIpGroups"),
    ("workspaces", "DescribeWorkspaceImages"),
    ("workspaces", "DescribeWorkspacesConnectionStatus"),
    ("workspaces", "ListAvailableManagementCidrRanges"),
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

/// Maximum depth for recursive shape deserialization to avoid infinite loops.
const MAX_DESER_DEPTH: usize = 8;

/// Collect all unique shapes transitively referenced by `CliArgType::Json` arguments
/// in a service. Returns shape names in a deterministic sorted order.
fn collect_deserialize_shapes(
    service: &ParsedService,
    sdk_enum_types: &HashSet<String>,
) -> Vec<String> {
    let mut needed: HashSet<String> = HashSet::new();
    let shapes = &service.model.shapes;

    // Gather top-level shapes from all operations' Json args.
    for op_name in service.model.operations.keys() {
        let args = collect_operation_args(service, op_name);
        for arg in &args {
            if arg.arg_type == CliArgType::Json
                && let Some(ref sn) = arg.shape_name
            {
                collect_shape_tree(shapes, sn, &mut needed, 0, sdk_enum_types);
            }
        }
    }

    // Safety net: ensure structure item/value types are included for all list/map shapes.
    // When generate_list_deserializer or generate_map_deserializer creates code for
    // complex types, it calls deserialize_{item}() which must exist.
    let collected_shapes: Vec<String> = needed.iter().cloned().collect();
    for shape_name in &collected_shapes {
        if let Some(shape) = shapes.get(shape_name) {
            match shape.shape_type.as_str() {
                "list" => {
                    if let Some(ref member) = shape.member {
                        let item_type = resolve_shape_type(shapes, &member.shape);
                        if item_type == "structure" || item_type == "list" || item_type == "map" {
                            collect_shape_tree(
                                shapes,
                                &member.shape,
                                &mut needed,
                                0,
                                sdk_enum_types,
                            );
                        }
                    }
                }
                "map" => {
                    if let Some(ref val) = shape.value {
                        let val_type = resolve_shape_type(shapes, &val.shape);
                        if val_type == "structure" || val_type == "list" || val_type == "map" {
                            collect_shape_tree(shapes, &val.shape, &mut needed, 0, sdk_enum_types);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    let mut result: Vec<String> = needed.into_iter().collect();
    result.sort();
    result
}

/// Recursively collect a shape and all child shapes it references.
fn collect_shape_tree(
    shapes: &HashMap<String, Shape>,
    shape_name: &str,
    needed: &mut HashSet<String>,
    depth: usize,
    sdk_enum_types: &HashSet<String>,
) {
    if depth > MAX_DESER_DEPTH || !needed.insert(shape_name.to_string()) {
        return;
    }
    let Some(shape) = shapes.get(shape_name) else {
        return;
    };
    match shape.shape_type.as_str() {
        "structure" => {
            // For unions, ALL member shapes need deserializers (including scalars wrapped in structures)
            let is_union = is_union_shape(shapes, shape_name, sdk_enum_types);
            for mref in shape.members.values() {
                let child_type = resolve_shape_type(shapes, &mref.shape);
                if is_union {
                    // Union members: collect structure, list, and map types
                    match child_type {
                        "structure" | "list" | "map" => {
                            collect_shape_tree(
                                shapes,
                                &mref.shape,
                                needed,
                                depth + 1,
                                sdk_enum_types,
                            );
                        }
                        _ => {}
                    }
                } else {
                    // Regular structures: collect nested complex types
                    match child_type {
                        "structure" | "list" | "map" => {
                            collect_shape_tree(
                                shapes,
                                &mref.shape,
                                needed,
                                depth + 1,
                                sdk_enum_types,
                            );
                        }
                        _ => {}
                    }
                }
            }
        }
        "list" => {
            if let Some(ref member) = shape.member {
                let item_type = resolve_shape_type(shapes, &member.shape);
                match item_type {
                    "structure" | "list" | "map" => {
                        collect_shape_tree(
                            shapes,
                            &member.shape,
                            needed,
                            depth + 1,
                            sdk_enum_types,
                        );
                    }
                    _ => {}
                }
            }
        }
        "map" => {
            if let Some(ref val) = shape.value {
                let val_type = resolve_shape_type(shapes, &val.shape);
                match val_type {
                    "structure" | "list" | "map" => {
                        collect_shape_tree(shapes, &val.shape, needed, depth + 1, sdk_enum_types);
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

/// Generate all `deserialize_*` functions for the shapes used by Json args in a service.
fn generate_deserialize_functions(
    e: &mut CodeEmitter,
    service: &ParsedService,
    deser_shapes: &[String],
    sdk_enum_types: &HashSet<String>,
) {
    let shapes = &service.model.shapes;
    let sdk_crate = sdk_crate_name(&service.sdk_crate_id);

    // Scan installed SDK crate to determine which types have build() -> Result.
    let result_types = scan_sdk_result_types(&service.sdk_crate_id);

    for shape_name in deser_shapes {
        let Some(shape) = shapes.get(shape_name) else {
            continue;
        };

        // Skip document types - they are handled as aws_smithy_types::Document
        // and don't need custom deserializers.
        if shape.document {
            continue;
        }

        let fn_name = format!("deserialize_{}", member_to_var_name(shape_name));
        match shape.shape_type.as_str() {
            "structure" => {
                generate_struct_deserializer(
                    e,
                    shapes,
                    shape_name,
                    shape,
                    &sdk_crate,
                    &fn_name,
                    &result_types,
                    sdk_enum_types,
                );
            }
            "list" => {
                generate_list_deserializer(e, shapes, shape_name, shape, &sdk_crate, &fn_name);
            }
            "map" => {
                generate_map_deserializer(e, shapes, shape_name, shape, &sdk_crate, &fn_name);
            }
            _ => {}
        }
        e.blank();
    }
}

/// Generate a deserializer function for a structure shape.
#[allow(clippy::too_many_arguments)]
fn generate_struct_deserializer(
    e: &mut CodeEmitter,
    shapes: &HashMap<String, Shape>,
    shape_name: &str,
    shape: &Shape,
    sdk_crate: &str,
    fn_name: &str,
    result_types: &HashSet<String>,
    sdk_enum_types: &HashSet<String>,
) {
    let sdk_type_name = shape_to_sdk_type(shape_name);
    let sdk_type = format!("{sdk_crate}::types::{sdk_type_name}");

    // Union types need special handling - detect which variant is present.
    if is_union_shape(shapes, shape_name, sdk_enum_types) {
        generate_union_deserializer(e, shapes, shape_name, shape, sdk_crate, fn_name);
        return;
    }

    // Determine if build() returns Result by checking the installed SDK source.
    let build_returns_result = result_types.contains(&sdk_type_name);

    e.block(
        &format!("fn {fn_name}(val: &serde_json::Value) -> Result<{sdk_type}>"),
        |e| {
            e.line("let obj = val.as_object()");
            e.line(&format!(
                "    .ok_or_else(|| anyhow::anyhow!(\"expected object for {shape_name}\"))?;"
            ));
            e.line(&format!("let mut builder = {sdk_type}::builder();"));

            let mut members: Vec<(&String, &MemberRef)> = shape.members.iter().collect();
            members.sort_by_key(|(name, _)| (*name).clone());

            for (name, mref) in &members {
                if mref.deprecated {
                    continue;
                }
                let var = member_to_var_name(name);
                let raw_var = member_to_var_name(name).replace("r#", "");
                let resolved = resolve_shape_type(shapes, &mref.shape);
                let is_enum = shapes
                    .get(&mref.shape)
                    .is_some_and(|s| s.enum_values.is_some() && s.shape_type == "string");

                e.block(&format!("if let Some(v) = obj.get(\"{name}\")"), |e| {
                    emit_value_to_builder(
                        e,
                        shapes,
                        &mref.shape,
                        resolved,
                        is_enum,
                        &var,
                        &raw_var,
                        sdk_crate,
                        sdk_enum_types,
                    );
                });
            }

            // SDK builders return either `T` or `Result<T, BuildError>` depending
            // on whether the type has required fields. We check the actual SDK source.
            if build_returns_result {
                e.line("Ok(builder.build()?)");
            } else {
                e.line("Ok(builder.build())");
            }
        },
    );
}

/// Emit code to extract a value from JSON and pass it to a builder via `set_*`.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn emit_value_to_builder(
    e: &mut CodeEmitter,
    shapes: &HashMap<String, Shape>,
    shape_name: &str,
    resolved_type: &str,
    is_enum: bool,
    var: &str,
    raw_var: &str,
    _sdk_crate: &str,
    sdk_enum_types: &HashSet<String>,
) {
    match resolved_type {
        "string" if is_enum => {
            e.line(&format!(
                "builder = builder.set_{raw_var}(Some(v.as_str()\
                    .ok_or_else(|| anyhow::anyhow!(\"expected string for {var}\"))?\
                    .into()));"
            ));
        }
        "string" => {
            e.line(&format!(
                "builder = builder.set_{raw_var}(Some(v.as_str()\
                    .ok_or_else(|| anyhow::anyhow!(\"expected string for {var}\"))?\
                    .to_string()));"
            ));
        }
        "integer" => {
            emit_numeric_to_builder(e, raw_var, var, "i64", "as i32");
        }
        "long" => {
            emit_numeric_to_builder(e, raw_var, var, "i64", "");
        }
        "float" => {
            emit_numeric_to_builder(e, raw_var, var, "f64", "as f32");
        }
        "double" => {
            emit_numeric_to_builder(e, raw_var, var, "f64", "");
        }
        "boolean" => {
            e.line("let b = if let Some(b) = v.as_bool() { b }");
            e.line(&format!(
                "    else if let Some(s) = v.as_str() {{ s.parse::<bool>()\
                    .context(\"expected boolean for {var}\")? }}"
            ));
            e.line(&format!(
                "    else {{ anyhow::bail!(\"expected boolean for {var}\"); }};"
            ));
            e.line(&format!("builder = builder.set_{raw_var}(Some(b));"));
        }
        "timestamp" => {
            e.line(&format!(
                "let ts_str = v.as_str()\
                    .ok_or_else(|| anyhow::anyhow!(\"expected string for timestamp {var}\"))?;"
            ));
            e.line(&format!(
                "let ts = aws_smithy_types::DateTime::from_str(ts_str, \
                    aws_smithy_types::date_time::Format::DateTime)\
                    .or_else(|_| aws_smithy_types::DateTime::from_str(ts_str, \
                    aws_smithy_types::date_time::Format::EpochSeconds))\
                    .context(\"invalid timestamp for {var}\")?;"
            ));
            e.line(&format!("builder = builder.set_{raw_var}(Some(ts));"));
        }
        "blob" => {
            e.line(&format!(
                "let blob_str = v.as_str()\
                    .ok_or_else(|| anyhow::anyhow!(\"expected base64 string for blob {var}\"))?;"
            ));
            e.line("use base64::Engine;");
            e.line(
                "let blob_bytes = base64::engine::general_purpose::STANDARD.decode(blob_str)\
                    .context(\"invalid base64 for blob\")?;",
            );
            e.line(&format!(
                "builder = builder.set_{raw_var}(Some(aws_smithy_types::Blob::new(blob_bytes)));"
            ));
        }
        "structure" => {
            // Check if this is a document type
            let is_document = shapes.get(shape_name).is_some_and(|s| s.document);

            if is_document {
                // Document types: convert serde_json::Value to aws_smithy_types::Document
                e.line(&format!(
                    "builder = builder.set_{raw_var}(Some(json_to_document(v)));"
                ));
            } else if is_union_shape(shapes, shape_name, sdk_enum_types) {
                // Union types: deserialize then wrap in Some
                let deser_fn = format!("deserialize_{}", member_to_var_name(shape_name));
                e.line(&format!(
                    "builder = builder.set_{raw_var}(Some({deser_fn}(v)?));"
                ));
            } else {
                let deser_fn = format!("deserialize_{}", member_to_var_name(shape_name));
                e.line(&format!(
                    "builder = builder.set_{raw_var}(Some({deser_fn}(v)?));"
                ));
            }
        }
        "list" => {
            let item_shape = shapes
                .get(shape_name)
                .and_then(|s| s.member.as_ref())
                .map(|m| m.shape.as_str());
            let item_type = item_shape.map_or("string", |s| resolve_shape_type(shapes, s));

            e.line("let arr = v.as_array()");
            e.line(&format!(
                "    .ok_or_else(|| anyhow::anyhow!(\"expected array for {var}\"))?;"
            ));

            if item_type == "structure" || item_type == "list" || item_type == "map" {
                if let Some(is) = item_shape {
                    let item_deser = format!("deserialize_{}", member_to_var_name(is));
                    e.line(&format!(
                        "let items: Vec<_> = arr.iter().map(|item| {item_deser}(item)).collect::<Result<Vec<_>>>()?;"
                    ));
                }
            } else {
                emit_scalar_list_deser(e, item_type, item_shape, shapes);
            }
            e.line(&format!("builder = builder.set_{raw_var}(Some(items));"));
        }
        "map" => {
            let map_shape = shapes.get(shape_name);
            let key_shape = map_shape.and_then(|s| s.key.as_ref());
            let val_shape = map_shape
                .and_then(|s| s.value.as_ref())
                .map(|v| v.shape.as_str());
            let val_type = val_shape.map_or("string", |s| resolve_shape_type(shapes, s));

            // Check if the map key is an enum type
            let key_is_enum = key_shape.is_some_and(|kr| {
                shapes
                    .get(&kr.shape)
                    .is_some_and(|s| s.enum_values.is_some() && s.shape_type == "string")
            });
            let key_expr = if key_is_enum {
                "k.as_str().into()".to_string()
            } else {
                "k.clone()".to_string()
            };

            if val_type == "structure" || val_type == "list" || val_type == "map" {
                if let Some(vs) = val_shape {
                    let val_deser = format!("deserialize_{}", member_to_var_name(vs));
                    e.line("let obj_map = v.as_object()");
                    e.line(&format!(
                        "    .ok_or_else(|| anyhow::anyhow!(\"expected object for map {var}\"))?;"
                    ));
                    e.line("let mut map = std::collections::HashMap::new();");
                    e.block("for (k, v) in obj_map", |e| {
                        e.line(&format!("map.insert({key_expr}, {val_deser}(v)?);"));
                    });
                    e.line(&format!("builder = builder.set_{raw_var}(Some(map));"));
                }
            } else {
                // Map with scalar values
                let deser_fn = format!("deserialize_{}", member_to_var_name(shape_name));
                e.line(&format!(
                    "builder = builder.set_{raw_var}(Some({deser_fn}(v)?));"
                ));
            }
        }
        _ => {
            // Unknown type: pass as string
            e.line(&format!(
                "builder = builder.set_{raw_var}(v.as_str().map(|s| s.to_string()));"
            ));
        }
    }
}

/// Emit code to deserialize a numeric value with shorthand coercion.
fn emit_numeric_to_builder(
    e: &mut CodeEmitter,
    raw_var: &str,
    var: &str,
    json_type: &str,
    cast: &str,
) {
    let as_method = if json_type == "i64" {
        "as_i64"
    } else {
        "as_f64"
    };
    let cast_expr = if cast.is_empty() {
        String::new()
    } else {
        format!(" {cast}")
    };
    e.line(&format!(
        "let n = if let Some(n) = v.{as_method}() {{ n{cast_expr} }}"
    ));
    e.line(&format!(
        "    else if let Some(s) = v.as_str() {{ s.parse().context(\"expected number for {var}\")? }}"
    ));
    e.line(&format!(
        "    else {{ anyhow::bail!(\"expected number for {var}\"); }};"
    ));
    e.line(&format!("builder = builder.set_{raw_var}(Some(n));"));
}

/// Emit scalar list deserialization (list of strings, ints, etc.).
fn emit_scalar_list_deser(
    e: &mut CodeEmitter,
    item_type: &str,
    item_shape: Option<&str>,
    shapes: &HashMap<String, Shape>,
) {
    let is_enum = item_shape.is_some_and(|s| {
        shapes
            .get(s)
            .is_some_and(|sh| sh.enum_values.is_some() && sh.shape_type == "string")
    });

    match item_type {
        "string" if is_enum => {
            e.line("let items: Vec<_> = arr.iter().map(|item| {");
            e.line("    item.as_str().map(|s| s.into()).ok_or_else(|| anyhow::anyhow!(\"expected string in list\"))");
            e.line("}).collect::<Result<Vec<_>>>()?;");
        }
        "string" => {
            e.line("let items: Vec<String> = arr.iter().map(|item| {");
            e.line(
                "    item.as_str().map(|s| s.to_string()).ok_or_else(|| anyhow::anyhow!(\"expected string in list\"))",
            );
            e.line("}).collect::<Result<Vec<_>>>()?;");
        }
        "integer" => {
            e.line("let items: Vec<i32> = arr.iter().map(|item| {");
            e.line("    if let Some(n) = item.as_i64() { Ok(n as i32) }");
            e.line("    else if let Some(s) = item.as_str() { s.parse::<i32>().context(\"expected integer in list\") }");
            e.line("    else { anyhow::bail!(\"expected integer in list\") }");
            e.line("}).collect::<Result<Vec<_>>>()?;");
        }
        "long" => {
            e.line("let items: Vec<i64> = arr.iter().map(|item| {");
            e.line("    if let Some(n) = item.as_i64() { Ok(n) }");
            e.line("    else if let Some(s) = item.as_str() { s.parse::<i64>().context(\"expected long in list\") }");
            e.line("    else { anyhow::bail!(\"expected long in list\") }");
            e.line("}).collect::<Result<Vec<_>>>()?;");
        }
        "float" => {
            e.line("let items: Vec<f32> = arr.iter().map(|item| {");
            e.line("    if let Some(n) = item.as_f64() { Ok(n as f32) }");
            e.line("    else if let Some(s) = item.as_str() { s.parse::<f32>().context(\"expected float in list\") }");
            e.line("    else { anyhow::bail!(\"expected float in list\") }");
            e.line("}).collect::<Result<Vec<_>>>()?;");
        }
        "double" => {
            e.line("let items: Vec<f64> = arr.iter().map(|item| {");
            e.line("    if let Some(n) = item.as_f64() { Ok(n) }");
            e.line("    else if let Some(s) = item.as_str() { s.parse::<f64>().context(\"expected double in list\") }");
            e.line("    else { anyhow::bail!(\"expected double in list\") }");
            e.line("}).collect::<Result<Vec<_>>>()?;");
        }
        "boolean" => {
            e.line("let items: Vec<bool> = arr.iter().map(|item| {");
            e.line("    if let Some(b) = item.as_bool() { Ok(b) }");
            e.line("    else if let Some(s) = item.as_str() { s.parse::<bool>().context(\"expected boolean in list\") }");
            e.line("    else { anyhow::bail!(\"expected boolean in list\") }");
            e.line("}).collect::<Result<Vec<_>>>()?;");
        }
        "blob" => {
            e.line("use base64::Engine;");
            e.line("let items: Vec<aws_smithy_types::Blob> = arr.iter().map(|item| {");
            e.line("    let s = item.as_str().ok_or_else(|| anyhow::anyhow!(\"expected base64 string in blob list\"))?;");
            e.line("    let bytes = base64::engine::general_purpose::STANDARD.decode(s).context(\"invalid base64 in blob list\")?;");
            e.line("    Ok(aws_smithy_types::Blob::new(bytes))");
            e.line("}).collect::<Result<Vec<_>>>()?;");
        }
        _ => {
            // Default fallback for unknown types - treat as string list
            e.line("let items: Vec<String> = arr.iter().map(|item| {");
            e.line(
                "    item.as_str().map(|s| s.to_string()).ok_or_else(|| anyhow::anyhow!(\"expected string in list\"))",
            );
            e.line("}).collect::<Result<Vec<_>>>()?;");
        }
    }
}

/// Generate a deserializer for a union (tagged enum) shape.
#[allow(clippy::too_many_lines)]
fn generate_union_deserializer(
    e: &mut CodeEmitter,
    shapes: &HashMap<String, Shape>,
    shape_name: &str,
    shape: &Shape,
    sdk_crate: &str,
    fn_name: &str,
) {
    let sdk_type_name = shape_to_sdk_type(shape_name);
    let sdk_type = format!("{sdk_crate}::types::{sdk_type_name}");

    e.block(
        &format!("fn {fn_name}(val: &serde_json::Value) -> Result<{sdk_type}>"),
        |e| {
            e.line("let obj = val.as_object()");
            e.line(&format!(
                "    .ok_or_else(|| anyhow::anyhow!(\"expected object for {shape_name}\"))?;"
            ));

            let mut members: Vec<(&String, &MemberRef)> = shape.members.iter().collect();
            members.sort_by_key(|(name, _)| (*name).clone());

            for (i, (name, mref)) in members.iter().enumerate() {
                if mref.deprecated {
                    continue;
                }
                let resolved = resolve_shape_type(shapes, &mref.shape);
                // AWS SDK normalizes variant names to PascalCase (e.g. NULL -> Null, BOOL -> Bool)
                // Use the same normalization as type names.
                let variant = escape_keyword(&shape_to_sdk_type(name));

                let cond = if i == 0 {
                    format!("if let Some(v) = obj.get(\"{name}\")")
                } else {
                    format!("else if let Some(v) = obj.get(\"{name}\")")
                };
                e.block(&cond, |e| {
                    match resolved {
                        "string" => {
                            e.line(&format!(
                                "return Ok({sdk_type}::{variant}(v.as_str()\
                                    .ok_or_else(|| anyhow::anyhow!(\"expected string for {name}\"))?\
                                    .to_string()));"
                            ));
                        }
                        "integer" => {
                            e.line(&format!(
                                "return Ok({sdk_type}::{variant}(v.as_i64()\
                                    .ok_or_else(|| anyhow::anyhow!(\"expected integer for {name}\"))? as i32));"
                            ));
                        }
                        "long" => {
                            e.line(&format!(
                                "return Ok({sdk_type}::{variant}(v.as_i64()\
                                    .ok_or_else(|| anyhow::anyhow!(\"expected long for {name}\"))?));"
                            ));
                        }
                        "boolean" => {
                            e.line(&format!(
                                "return Ok({sdk_type}::{variant}(v.as_bool()\
                                    .ok_or_else(|| anyhow::anyhow!(\"expected boolean for {name}\"))?));"
                            ));
                        }
                        "structure" => {
                            let deser_fn = format!("deserialize_{}", member_to_var_name(&mref.shape));
                            e.line(&format!(
                                "return Ok({sdk_type}::{variant}({deser_fn}(v)?));"
                            ));
                        }
                        "list" => {
                            // For list variants, call the list deserializer function
                            let deser_fn = format!("deserialize_{}", member_to_var_name(&mref.shape));
                            e.line(&format!(
                                "return Ok({sdk_type}::{variant}({deser_fn}(v)?));"
                            ));
                        }
                        "map" => {
                            // For map variants, call the map deserializer function
                            let deser_fn = format!("deserialize_{}", member_to_var_name(&mref.shape));
                            e.line(&format!(
                                "return Ok({sdk_type}::{variant}({deser_fn}(v)?));"
                            ));
                        }
                        "float" => {
                            e.line(&format!(
                                "return Ok({sdk_type}::{variant}(v.as_f64()\
                                    .ok_or_else(|| anyhow::anyhow!(\"expected float for {name}\"))? as f32));"
                            ));
                        }
                        "double" => {
                            e.line(&format!(
                                "return Ok({sdk_type}::{variant}(v.as_f64()\
                                    .ok_or_else(|| anyhow::anyhow!(\"expected double for {name}\"))?));"
                            ));
                        }
                        "blob" => {
                            e.line("use base64::Engine;");
                            e.line(&format!(
                                "let blob_str = v.as_str()\
                                    .ok_or_else(|| anyhow::anyhow!(\"expected base64 string for blob {name}\"))?;"
                            ));
                            e.line(
                                "let blob_bytes = base64::engine::general_purpose::STANDARD.decode(blob_str)\
                                    .context(\"invalid base64 for blob\")?;",
                            );
                            e.line(&format!(
                                "return Ok({sdk_type}::{variant}(aws_smithy_types::Blob::new(blob_bytes)));"
                            ));
                        }
                        &_ => {
                            // Default fallback for unknown types - try string
                            e.line(&format!(
                                "return Ok({sdk_type}::{variant}(v.as_str()\
                                    .ok_or_else(|| anyhow::anyhow!(\"expected string for {name}\"))?\
                                    .to_string()));"
                            ));
                        }
                    }
                });
            }

            e.line(&format!(
                "anyhow::bail!(\"no matching variant found for {shape_name}\");"
            ));
        },
    );
}

/// Generate a deserializer function for a list shape.
fn generate_list_deserializer(
    e: &mut CodeEmitter,
    shapes: &HashMap<String, Shape>,
    _shape_name: &str,
    shape: &Shape,
    sdk_crate: &str,
    fn_name: &str,
) {
    let Some(ref member) = shape.member else {
        return;
    };
    let item_type = resolve_shape_type(shapes, &member.shape);

    // Determine the Rust return type
    let rust_item_type = match item_type {
        "structure" => format!("{sdk_crate}::types::{}", shape_to_sdk_type(&member.shape)),
        "string" => {
            if shapes
                .get(&member.shape)
                .is_some_and(|s| s.enum_values.is_some())
            {
                format!("{sdk_crate}::types::{}", shape_to_sdk_type(&member.shape))
            } else {
                "String".to_string()
            }
        }
        "integer" => "i32".to_string(),
        "long" => "i64".to_string(),
        "float" => "f32".to_string(),
        "double" => "f64".to_string(),
        "boolean" => "bool".to_string(),
        "blob" => "aws_smithy_types::Blob".to_string(),
        _ => "String".to_string(),
    };

    e.block(
        &format!("fn {fn_name}(val: &serde_json::Value) -> Result<Vec<{rust_item_type}>>"),
        |e| {
            e.line("let arr = val.as_array()");
            e.line("    .ok_or_else(|| anyhow::anyhow!(\"expected array\"))?;");

            if item_type == "structure" {
                let item_deser = format!("deserialize_{}", member_to_var_name(&member.shape));
                e.line(&format!(
                    "arr.iter().map(|item| {item_deser}(item)).collect::<Result<Vec<_>>>()"
                ));
            } else {
                emit_scalar_list_deser(e, item_type, Some(&member.shape), shapes);
                e.line("Ok(items)");
            }
        },
    );
}

/// Generate a deserializer function for a map shape.
fn generate_map_deserializer(
    e: &mut CodeEmitter,
    shapes: &HashMap<String, Shape>,
    _shape_name: &str,
    shape: &Shape,
    sdk_crate: &str,
    fn_name: &str,
) {
    let Some(ref val_ref) = shape.value else {
        return;
    };
    let key_ref = shape.key.as_ref();
    let val_type = resolve_shape_type(shapes, &val_ref.shape);

    // Determine key type - might be an enum
    let key_is_enum = key_ref.is_some_and(|kr| {
        shapes
            .get(&kr.shape)
            .is_some_and(|s| s.enum_values.is_some() && s.shape_type == "string")
    });
    let rust_key_type = if key_is_enum {
        let key_shape = &key_ref.unwrap().shape;
        format!("{sdk_crate}::types::{}", shape_to_sdk_type(key_shape))
    } else {
        "String".to_string()
    };

    // Determine value type
    let rust_val_type = map_value_rust_type(shapes, &val_ref.shape, val_type, sdk_crate);

    e.block(
        &format!(
            "fn {fn_name}(val: &serde_json::Value) -> Result<std::collections::HashMap<{rust_key_type}, {rust_val_type}>>"
        ),
        |e| {
            e.line("let obj = val.as_object()");
            e.line("    .ok_or_else(|| anyhow::anyhow!(\"expected object for map\"))?;");
            e.line("let mut map = std::collections::HashMap::new();");

            e.block("for (k, v) in obj", |e| {
                // Key conversion
                let key_expr = if key_is_enum {
                    "k.as_str().into()".to_string()
                } else {
                    "k.clone()".to_string()
                };

                // Value conversion
                emit_map_value_insert(e, shapes, &val_ref.shape, val_type, sdk_crate, &key_expr);
            });

            e.line("Ok(map)");
        },
    );
}

/// Get the Rust type for a map value shape.
fn map_value_rust_type(
    shapes: &HashMap<String, Shape>,
    shape_name: &str,
    resolved_type: &str,
    sdk_crate: &str,
) -> String {
    match resolved_type {
        "structure" => format!("{sdk_crate}::types::{}", shape_to_sdk_type(shape_name)),
        "string" => {
            if shapes
                .get(shape_name)
                .is_some_and(|s| s.enum_values.is_some())
            {
                format!("{sdk_crate}::types::{}", shape_to_sdk_type(shape_name))
            } else {
                "String".to_string()
            }
        }
        "integer" => "i32".to_string(),
        "long" => "i64".to_string(),
        "float" => "f32".to_string(),
        "double" => "f64".to_string(),
        "boolean" => "bool".to_string(),
        "list" => {
            if let Some(list_shape) = shapes.get(shape_name)
                && let Some(ref member) = list_shape.member
            {
                let inner_type = resolve_shape_type(shapes, &member.shape);
                let inner_rust = match inner_type {
                    "structure" => {
                        format!("{sdk_crate}::types::{}", shape_to_sdk_type(&member.shape))
                    }
                    "string" => {
                        if shapes
                            .get(&member.shape)
                            .is_some_and(|s| s.enum_values.is_some())
                        {
                            format!("{sdk_crate}::types::{}", shape_to_sdk_type(&member.shape))
                        } else {
                            "String".to_string()
                        }
                    }
                    "integer" => "i32".to_string(),
                    "long" => "i64".to_string(),
                    "float" => "f32".to_string(),
                    "double" => "f64".to_string(),
                    "boolean" => "bool".to_string(),
                    _ => "String".to_string(),
                };
                return format!("Vec<{inner_rust}>");
            }
            "Vec<String>".to_string()
        }
        "map" => {
            // Map value is itself a map - recursively determine the inner map type
            if let Some(map_shape) = shapes.get(shape_name)
                && let Some(ref val_ref) = map_shape.value
            {
                let inner_val_type = resolve_shape_type(shapes, &val_ref.shape);
                let inner_rust =
                    map_value_rust_type(shapes, &val_ref.shape, inner_val_type, sdk_crate);
                // Check if the inner map has an enum key type
                let inner_key_type = if let Some(ref key_ref) = map_shape.key
                    && shapes
                        .get(&key_ref.shape)
                        .is_some_and(|s| s.enum_values.is_some() && s.shape_type == "string")
                {
                    format!("{sdk_crate}::types::{}", shape_to_sdk_type(&key_ref.shape))
                } else {
                    "String".to_string()
                };
                return format!("std::collections::HashMap<{inner_key_type}, {inner_rust}>");
            }
            "std::collections::HashMap<String, String>".to_string()
        }
        _ => "String".to_string(),
    }
}

/// Emit the value insertion for a map entry.
fn emit_map_value_insert(
    e: &mut CodeEmitter,
    shapes: &HashMap<String, Shape>,
    val_shape_name: &str,
    val_type: &str,
    _sdk_crate: &str,
    key_expr: &str,
) {
    match val_type {
        "structure" => {
            let val_deser = format!("deserialize_{}", member_to_var_name(val_shape_name));
            e.line(&format!("map.insert({key_expr}, {val_deser}(v)?);"));
        }
        "string" => {
            let is_enum = shapes
                .get(val_shape_name)
                .is_some_and(|s| s.enum_values.is_some());
            if is_enum {
                e.line(&format!(
                    "map.insert({key_expr}, v.as_str()\
                        .ok_or_else(|| anyhow::anyhow!(\"expected string value in map\"))?\
                        .into());"
                ));
            } else {
                e.line(&format!(
                    "map.insert({key_expr}, v.as_str()\
                        .ok_or_else(|| anyhow::anyhow!(\"expected string value in map\"))?\
                        .to_string());"
                ));
            }
        }
        "integer" => {
            e.line(&format!(
                "map.insert({key_expr}, v.as_i64()\
                    .ok_or_else(|| anyhow::anyhow!(\"expected integer value in map\"))? as i32);"
            ));
        }
        "long" => {
            e.line(&format!(
                "map.insert({key_expr}, v.as_i64()\
                    .ok_or_else(|| anyhow::anyhow!(\"expected long value in map\"))?);"
            ));
        }
        "boolean" => {
            e.line(&format!(
                "map.insert({key_expr}, v.as_bool()\
                    .ok_or_else(|| anyhow::anyhow!(\"expected boolean value in map\"))?);"
            ));
        }
        "list" => {
            // Map value is a list - need nested deserialization
            let list_deser = format!("deserialize_{}", member_to_var_name(val_shape_name));
            e.line(&format!("map.insert({key_expr}, {list_deser}(v)?);"));
        }
        "map" => {
            // Map value is itself a map - need nested deserialization
            let map_deser = format!("deserialize_{}", member_to_var_name(val_shape_name));
            e.line(&format!("map.insert({key_expr}, {map_deser}(v)?);"));
        }
        _ => {
            e.line(&format!(
                "map.insert({key_expr}, v.as_str()\
                    .ok_or_else(|| anyhow::anyhow!(\"expected string value in map\"))?\
                    .to_string());"
            ));
        }
    }
}

/// Generate the complete Rust module for a single service.
pub fn generate_service_module(service: &ParsedService) -> String {
    let mut e = CodeEmitter::new();
    let cli_name = &service.cli_name;
    e.file_header(cli_name);

    // Scan installed SDK crate to determine which types are declared as `pub enum`.
    // This is used by `is_union_shape` to correctly scope union detection per-SDK,
    // avoiding false positives from shared shape names across services.
    let sdk_enum_types = scan_sdk_enum_types(&service.sdk_crate_id);

    // Imports.
    e.line("use std::io::Write;");
    e.blank();
    e.line("use anyhow::{Context, Result};");
    e.line("use clap::{Command, Arg, ArgMatches, ArgAction};");
    e.line("use raws_core::{AwsContext, IntoOpt, json_to_document, resolve_param_value, parse_input_value};");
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
        generate_operation_handler(&mut e, service, op_name, &sdk_enum_types);
        e.blank();
    }

    // Generate deserializer functions for complex input types (structures, lists, maps).
    let deser_shapes = collect_deserialize_shapes(service, &sdk_enum_types);
    if !deser_shapes.is_empty() {
        generate_deserialize_functions(&mut e, service, &deser_shapes, &sdk_enum_types);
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
                    CliArgType::StringList | CliArgType::IntegerList | CliArgType::LongList | CliArgType::FloatList | CliArgType::DoubleList => {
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
fn generate_operation_handler(
    e: &mut CodeEmitter,
    service: &ParsedService,
    op_name: &str,
    sdk_enum_types: &HashSet<String>,
) {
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
                    generate_resp_to_json(e, service, op_name, "resp", sdk_enum_types);
                });
                e.block("else", |e| {
                    e.line("let mut pages: Vec<serde_json::Value> = Vec::new();");
                    e.line("let mut paginator = builder.into_paginator().send();");
                    e.line("while let Some(page) = paginator.try_next().await.context(\"pagination failed\")? {");
                    e.indent();
                    generate_resp_to_json_let(e, service, op_name, "page", "val", sdk_enum_types);
                    e.line("pages.push(val);");
                    e.dedent();
                    e.line("}");
                    e.line("merge_pages(&pages)");
                });
                e.line(";");
            } else {
                e.blank();
                e.line("let resp = builder.send().await.context(\"API call failed\")?;");
                generate_resp_to_json_let(e, service, op_name, "resp", "output", sdk_enum_types);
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
    sdk_enum_types: &HashSet<String>,
) {
    let output_shape = get_output_shape(service, op_name);
    match output_shape {
        Some((shape_name, shape)) if !shape.members.is_empty() => {
            emit_shape_to_json_named(
                e,
                &service.model.shapes,
                shape,
                resp_var,
                0,
                Some(shape_name),
                sdk_enum_types,
            );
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
    sdk_enum_types: &HashSet<String>,
) {
    let output_shape = get_output_shape(service, op_name);
    match output_shape {
        Some((shape_name, shape)) if !shape.members.is_empty() => {
            e.line(&format!("let {binding} = {{"));
            e.indent();
            emit_shape_members_to_map_named(
                e,
                &service.model.shapes,
                shape,
                resp_var,
                0,
                Some(shape_name),
                sdk_enum_types,
            );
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
fn emit_shape_to_json_named(
    e: &mut CodeEmitter,
    shapes: &HashMap<String, Shape>,
    shape: &Shape,
    var: &str,
    depth: usize,
    shape_name: Option<&str>,
    sdk_enum_types: &HashSet<String>,
) {
    if shape.members.is_empty() || depth > MAX_SHAPE_DEPTH {
        e.line(&format!(
            "serde_json::Value::String(format!(\"{{:?}}\", {var}))"
        ));
        return;
    }
    e.line("{");
    e.indent();
    emit_shape_members_to_map_named(e, shapes, shape, var, depth, shape_name, sdk_enum_types);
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
    sdk_enum_types: &HashSet<String>,
) {
    emit_shape_members_to_map_named(e, shapes, shape, var, depth, None, sdk_enum_types);
}

/// Same as `emit_shape_members_to_map` but with an optional shape name for
/// filtering members that the SDK doesn't expose (see `SKIP_OUTPUT_MEMBERS`).
fn emit_shape_members_to_map_named(
    e: &mut CodeEmitter,
    shapes: &HashMap<String, Shape>,
    shape: &Shape,
    var: &str,
    depth: usize,
    shape_name: Option<&str>,
    sdk_enum_types: &HashSet<String>,
) {
    e.line("let mut map = serde_json::Map::new();");

    let mut members: Vec<(&String, &MemberRef)> = shape.members.iter().collect();
    members.sort_by_key(|(name, _)| (*name).clone());

    for (name, mref) in &members {
        if mref.deprecated {
            continue;
        }
        // Skip members that the SDK does not expose as getters.
        if let Some(sn) = shape_name {
            let var_name = member_to_var_name(name);
            if SKIP_OUTPUT_MEMBERS
                .iter()
                .any(|(s, m)| *s == sn && *m == var_name)
            {
                continue;
            }
        }
        let acc = member_to_accessor_name(name);
        emit_member_json(
            e,
            shapes,
            name,
            &acc,
            &mref.shape,
            var,
            depth,
            sdk_enum_types,
        );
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
    sdk_enum_types: &HashSet<String>,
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
    let is_union = is_union_shape(shapes, shape_name, sdk_enum_types);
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
                    "integer" | "long" => {
                        e.line("serde_json::Value::Number(serde_json::Number::from(*item))");
                    }
                    "boolean" => e.line("serde_json::Value::Bool(*item)"),
                    "structure" if depth < MAX_SHAPE_DEPTH => {
                        let item_is_union =
                            item_shape.is_some_and(|s| is_union_shape(shapes, s, sdk_enum_types));
                        let item_is_nullable =
                            item_shape.is_some_and(|s| NULLABLE_LIST_ITEM_SHAPES.contains(&s));
                        if !item_is_union
                            && !item_is_nullable
                            && let Some(nested) = item_shape.and_then(|s| shapes.get(s))
                            && !nested.members.is_empty()
                        {
                            emit_list_item_struct(e, shapes, nested, depth, sdk_enum_types);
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
            let struct_is_union = is_union_shape(shapes, shape_name, sdk_enum_types);
            let struct_is_nullable = NULLABLE_LIST_ITEM_SHAPES.contains(&shape_name);
            if !struct_is_union
                && !struct_is_nullable
                && depth < MAX_SHAPE_DEPTH
                && let Some(nested) = shapes.get(shape_name)
                && !nested.members.is_empty()
            {
                e.block(
                    &format!("if let Some(v) = {parent}.{safe}().into_opt()"),
                    |e| {
                        e.line("let nested = {");
                        e.indent();
                        emit_shape_members_to_map(
                            e,
                            shapes,
                            nested,
                            "v",
                            depth + 1,
                            sdk_enum_types,
                        );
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
                                "integer" | "long" => {
                                    "serde_json::Value::Number(serde_json::Number::from(*mv))"
                                }
                                "boolean" => "serde_json::Value::Bool(*mv)",
                                // Use Debug format for strings and other types to
                                // handle both `String` and `Option<String>` values.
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
    sdk_enum_types: &HashSet<String>,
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
        emit_member_json(
            e,
            shapes,
            mname,
            &acc,
            &mref.shape,
            "item",
            depth + 1,
            sdk_enum_types,
        );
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
                    "let {var}_raw: String = matches.get_one::<String>(\"{flag}\").cloned().ok_or_else(|| anyhow::anyhow!(\"--{flag} is required\"))?;"
                ));
                e.line(&format!(
                    "let {var}_val = String::from_utf8(resolve_param_value(&{var}_raw)?).context(\"--{flag} file is not valid UTF-8\")?;"
                ));
                e.line(&format!("builder = builder.{setter}({var}_val);"));
            } else {
                e.block(
                    &format!("if let Some({var}_raw) = matches.get_one::<String>(\"{flag}\")"),
                    |e| {
                        e.line(&format!(
                            "let {var}_val = String::from_utf8(resolve_param_value({var}_raw)?).context(\"--{flag} file is not valid UTF-8\")?;"
                        ));
                        e.line(&format!("builder = builder.{setter}({var}_val);"));
                    },
                );
            }
        }
        CliArgType::Blob => {
            if arg.required {
                e.line(&format!(
                    "let {var}_raw: String = matches.get_one::<String>(\"{flag}\").cloned().ok_or_else(|| anyhow::anyhow!(\"--{flag} is required\"))?;"
                ));
                e.line(&format!(
                    "builder = builder.{setter}(aws_smithy_types::Blob::new(resolve_param_value(&{var}_raw)?));"
                ));
            } else {
                e.block(
                    &format!("if let Some({var}_raw) = matches.get_one::<String>(\"{flag}\")"),
                    |e| {
                        e.line(&format!(
                            "builder = builder.{setter}(aws_smithy_types::Blob::new(resolve_param_value({var}_raw)?));"
                        ));
                    },
                );
            }
        }
        CliArgType::StreamingBlob => {
            // Streaming inputs require ByteStream, not Blob.
            if arg.required {
                e.line(&format!(
                    "let {var}_raw: String = matches.get_one::<String>(\"{flag}\").cloned().ok_or_else(|| anyhow::anyhow!(\"--{flag} is required\"))?;"
                ));
                e.line(&format!(
                    "builder = builder.{setter}(aws_smithy_types::byte_stream::ByteStream::from(resolve_param_value(&{var}_raw)?));"
                ));
            } else {
                e.block(
                    &format!("if let Some({var}_raw) = matches.get_one::<String>(\"{flag}\")"),
                    |e| {
                        e.line(&format!(
                            "builder = builder.{setter}(aws_smithy_types::byte_stream::ByteStream::from(resolve_param_value({var}_raw)?));"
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
                    } else if arg.is_nullable_string_list {
                        e.line("let items: Vec<Option<String>> = values.map(|v| Some(v.clone())).collect();");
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
                    e.line("let items: Vec<i32> = values.map(|v| v.parse::<i32>().context(\"invalid integer\")).collect::<Result<Vec<_>>>()?;");
                    e.line(&format!("builder = builder.set_{raw_var}(Some(items));"));
                },
            );
        }
        CliArgType::LongList => {
            e.block(
                &format!("if let Some(values) = matches.get_many::<String>(\"{flag}\")"),
                |e| {
                    e.line("let items: Vec<i64> = values.map(|v| v.parse::<i64>().context(\"invalid long integer\")).collect::<Result<Vec<_>>>()?;");
                    e.line(&format!("builder = builder.set_{raw_var}(Some(items));"));
                },
            );
        }
        CliArgType::FloatList => {
            e.block(
                &format!("if let Some(values) = matches.get_many::<String>(\"{flag}\")"),
                |e| {
                    e.line("let items: Vec<f32> = values.map(|v| v.parse::<f32>().context(\"invalid float\")).collect::<Result<Vec<_>>>()?;");
                    e.line(&format!("builder = builder.set_{raw_var}(Some(items));"));
                },
            );
        }
        CliArgType::DoubleList => {
            e.block(
                &format!("if let Some(values) = matches.get_many::<String>(\"{flag}\")"),
                |e| {
                    e.line("let items: Vec<f64> = values.map(|v| v.parse::<f64>().context(\"invalid double\")).collect::<Result<Vec<_>>>()?;");
                    e.line(&format!("builder = builder.set_{raw_var}(Some(items));"));
                },
            );
        }
        CliArgType::Json => {
            // Complex type arguments (structures, maps, complex lists).
            // Parse as JSON or shorthand, then deserialize to SDK types via generated functions.
            if let Some(ref shape_name) = arg.shape_name {
                let deser_fn = format!("deserialize_{}", member_to_var_name(shape_name));
                if arg.required {
                    e.line(&format!(
                        "let {var}_raw: String = matches.get_one::<String>(\"{flag}\").cloned().ok_or_else(|| anyhow::anyhow!(\"--{flag} is required\"))?;"
                    ));
                    e.line(&format!("let {var}_json = parse_input_value(&{var}_raw)?;"));
                    e.line(&format!(
                        "builder = builder.set_{raw_var}(Some({deser_fn}(&{var}_json)?));"
                    ));
                } else {
                    e.block(
                        &format!("if let Some({var}_raw) = matches.get_one::<String>(\"{flag}\")"),
                        |e| {
                            e.line(&format!("let {var}_json = parse_input_value({var}_raw)?;"));
                            e.line(&format!(
                                "builder = builder.set_{raw_var}(Some({deser_fn}(&{var}_json)?));"
                            ));
                        },
                    );
                }
            } else {
                // No shape info available: accept but warn
                if arg.required {
                    e.line(&format!(
                        "let _{var}_raw: String = matches.get_one::<String>(\"{flag}\").cloned().ok_or_else(|| anyhow::anyhow!(\"--{flag} is required\"))?;"
                    ));
                    e.line(&format!(
                        "debug!(\"complex input for --{flag} accepted but shape info not available\");"
                    ));
                } else {
                    e.block(
                        &format!(
                            "if let Some(_{var}_raw) = matches.get_one::<String>(\"{flag}\")"
                        ),
                        |e| {
                            e.line(&format!(
                                "debug!(\"complex input for --{flag} accepted but shape info not available\");"
                            ));
                        },
                    );
                }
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

    // --- fix_snake_case: a non-trivial string transformation chain ---
    //
    // The heck crate produces snake_case that differs from what the AWS SDK
    // actually uses for method names. If any of these corrections are wrong
    // or missing, the generated code will reference nonexistent SDK methods
    // and fail to compile. This is the #1 source of codegen compile failures.

    #[test]
    fn test_should_fix_heck_abbreviations_to_match_sdk() {
        let cases = [
            ("memory_mi_b", "memory_mib"),
            ("size_in_gi_b", "size_in_gib"),
            ("size_in_ki_b", "size_in_kib"),
            ("baseline_i_ops", "baseline_iops"),
            ("_k_ms", "_kms"),
            ("i_pv_4", "ipv4"),
            ("i_p_v4", "ipv4"),
            ("i_pv_6", "ipv6"),
            ("resource_ar_ns", "resource_arns"),
            ("vp_cs", "vpcs"),
            ("a_zs", "azs"),
            ("md5sum", "md5_sum"),
            ("sha256sum", "sha256_sum"),
        ];
        for (input, expected) in cases {
            assert_eq!(
                fix_snake_case(input),
                expected,
                "fix_snake_case({input:?}) should produce {expected:?}"
            );
        }
        // v_cpu must NOT be collapsed -- SDK keeps it as two tokens
        assert!(
            fix_snake_case("memory_gib_per_v_cpu").contains("v_cpu"),
            "v_cpu must remain two tokens"
        );

        // operation_to_fn_name tests for special patterns
        let op_cases = [
            ("InferICD10CM", "infer_icd10_cm"),
            (
                "DescribeICD10CMInferenceJob",
                "describe_icd10_cm_inference_job",
            ),
            ("ListWebACLs", "list_web_acls"),
            ("DynamoDBv2", "dynamo_dbv2"),
        ];
        for (input, expected) in op_cases {
            assert_eq!(
                operation_to_fn_name(input),
                expected,
                "operation_to_fn_name({input:?}) should produce {expected:?}"
            );
        }
    }

    // --- truncate_doc: UTF-8 boundary handling ---
    //
    // Botocore docs contain multi-byte characters (smart quotes, etc.).
    // Truncating at an arbitrary byte offset would panic on slice indexing.

    #[test]
    fn test_should_truncate_doc_without_splitting_multibyte_chars() {
        // U+2019 (right single quote) is 3 bytes in UTF-8.
        // If we naively slice at byte 20, we'd split inside this character.
        let doc = "This won\u{2019}t change categorization for the previous months.";
        let truncated = truncate_doc(doc, 20);
        assert!(
            truncated.is_char_boundary(truncated.len()),
            "truncation split a multi-byte character: {truncated:?}"
        );
    }

    // --- has_pagination: blocklist prevents compile errors ---
    //
    // Some botocore services define paginators that the Rust SDK doesn't
    // implement. If we emit `.into_paginator()` for them, the generated
    // code won't compile. This blocklist is the safety net.

    #[test]
    fn test_should_block_pagination_for_blocklisted_operations() {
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
                    m.insert(
                        "DescribeSpotFleetInstances".to_string(),
                        Paginator {
                            input_token: Some(PaginatorToken::Single("NextToken".to_string())),
                            output_token: Some(PaginatorToken::Single("NextToken".to_string())),
                            limit_key: None,
                            result_key: None,
                            more_results: None,
                        },
                    );
                    m.insert(
                        "DescribeInstances".to_string(),
                        Paginator {
                            input_token: Some(PaginatorToken::Single("NextToken".to_string())),
                            output_token: Some(PaginatorToken::Single("NextToken".to_string())),
                            limit_key: None,
                            result_key: None,
                            more_results: None,
                        },
                    );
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

        assert!(!has_pagination(&service, "DescribeSpotFleetInstances"));
        assert!(has_pagination(&service, "DescribeInstances"));
        assert!(!has_pagination(&service, "RunInstances"));
    }

    // --- Codegen roundtrip: the real end-to-end test ---
    //
    // Loads actual botocore models and generates code. Verifies structural
    // properties that would cause compile failures if wrong.

    fn models_dir() -> std::path::PathBuf {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../codegen/models")
    }

    /// Generates code for STS (small service, ~8 operations) and verifies
    /// that every non-deprecated operation gets both a `Command::new()` and
    /// a handler function. If codegen silently skips an operation, the
    /// dispatch match arm will reference a nonexistent function.
    #[test]
    fn test_should_generate_handler_for_every_non_deprecated_operation() {
        let dir = models_dir();
        if !dir.exists() {
            return;
        }
        let service = crate::model::load_service(&dir, "sts").unwrap();
        let code = generate_service_module(&service);

        for (op_name, op) in &service.model.operations {
            if op.deprecated {
                let cli_name = operation_to_cli_name(op_name);
                assert!(
                    !code.contains(&format!("Command::new(\"{cli_name}\")")),
                    "deprecated op {op_name} should not generate a subcommand"
                );
                continue;
            }
            let fn_name = operation_to_fn_name(op_name);
            let cli_name = operation_to_cli_name(op_name);
            assert!(
                code.contains(&format!("async fn {fn_name}(")),
                "missing handler function for {op_name}"
            );
            assert!(
                code.contains(&format!("Command::new(\"{cli_name}\")")),
                "missing subcommand for {op_name}"
            );
            assert!(
                code.contains(&format!("\"{cli_name}\" => {fn_name}(")),
                "missing dispatch arm for {op_name}"
            );
        }
    }

    /// Generates code for EC2 (largest service, 500+ operations) to verify
    /// the codegen doesn't crash, OOM, or produce malformed output on the
    /// biggest real-world input.
    #[test]
    fn test_should_generate_ec2_without_panic() {
        let dir = models_dir();
        if !dir.exists() {
            return;
        }
        let service = crate::model::load_service(&dir, "ec2").unwrap();
        let code = generate_service_module(&service);

        let non_deprecated = service
            .model
            .operations
            .values()
            .filter(|op| !op.deprecated)
            .count();
        assert!(non_deprecated > 500);

        // Verify the generated code has roughly the right structure
        let handler_count = code.matches("async fn ").count();
        // Each operation gets one handler, plus we expect at least the dispatch fn
        assert!(
            handler_count >= non_deprecated,
            "expected {non_deprecated}+ handler fns, found {handler_count}"
        );
    }

    /// Verifies that `collect_operation_args` correctly sorts required args
    /// before optional ones and extracts the right CLI flag names from a
    /// real botocore model. This ordering matters for CLI UX.
    #[test]
    fn test_should_sort_required_args_before_optional() {
        let dir = models_dir();
        if !dir.exists() {
            return;
        }
        let service = crate::model::load_service(&dir, "sts").unwrap();
        let args = collect_operation_args(&service, "AssumeRole");
        assert!(!args.is_empty(), "AssumeRole should have arguments");

        // Required args must come before optional args
        let mut seen_optional = false;
        for arg in &args {
            if arg.required {
                assert!(
                    !seen_optional,
                    "required arg --{} appears after optional args",
                    arg.cli_name
                );
            } else {
                seen_optional = true;
            }
        }

        // AssumeRole requires RoleArn and RoleSessionName
        let required_flags: Vec<&str> = args
            .iter()
            .filter(|a| a.required)
            .map(|a| a.cli_name.as_str())
            .collect();
        assert!(
            required_flags.contains(&"role-arn"),
            "AssumeRole should require --role-arn"
        );
        assert!(
            required_flags.contains(&"role-session-name"),
            "AssumeRole should require --role-session-name"
        );
    }
}
