//! Botocore JSON model parser.
//!
//! Parses `service-2.json`, `paginators-1.json`, and `waiters-2.json` files
//! into strongly-typed Rust structs for code generation.
//!
//! Many fields in the model structs are required for complete JSON deserialization
//! of the botocore schema but are not yet consumed by the code generator.
#![allow(dead_code)]

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Context, Result};
use serde::Deserialize;

/// Top-level service model parsed from `service-2.json`.
#[derive(Debug, Deserialize)]
pub struct ServiceModel {
    /// Model version (typically "2.0"). Not present in all service models.
    pub version: Option<String>,
    /// Service metadata (name, protocol, endpoint prefix, etc.).
    pub metadata: ServiceMetadata,
    /// Map of operation name to operation definition.
    pub operations: HashMap<String, Operation>,
    /// Map of shape name to shape definition.
    pub shapes: HashMap<String, Shape>,
}

/// Service metadata from the model.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceMetadata {
    /// API version string (e.g., "2016-11-15").
    pub api_version: String,
    /// Service endpoint prefix (e.g., "ec2", "sts").
    pub endpoint_prefix: String,
    /// Wire protocol (e.g., "json", "query", "ec2", "rest-json", "rest-xml").
    pub protocol: String,
    /// Full service name (e.g., "Amazon Elastic Compute Cloud").
    pub service_full_name: String,
    /// Short service identifier (e.g., "EC2", "STS").
    pub service_id: String,
    /// Signature version (e.g., "v4").
    pub signature_version: Option<String>,
    /// Service abbreviation (e.g., "AWS STS").
    pub service_abbreviation: Option<String>,
}

/// An API operation definition.
#[derive(Debug, Deserialize)]
pub struct Operation {
    /// Operation name (`PascalCase`, e.g., `DescribeInstances`).
    pub name: String,
    /// HTTP method and URI.
    pub http: Option<HttpInfo>,
    /// Reference to the input shape.
    pub input: Option<ShapeRef>,
    /// Reference to the output shape.
    pub output: Option<ShapeRef>,
    /// Error shapes this operation can return.
    #[serde(default)]
    pub errors: Vec<ShapeRef>,
    /// Operation documentation (HTML).
    pub documentation: Option<String>,
    /// Whether this operation is deprecated.
    #[serde(default)]
    pub deprecated: bool,
}

/// HTTP method and request URI for an operation.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HttpInfo {
    /// HTTP method (GET, POST, PUT, DELETE, etc.).
    pub method: String,
    /// Request URI template.
    pub request_uri: String,
}

/// A reference to a shape by name.
#[derive(Debug, Deserialize)]
pub struct ShapeRef {
    /// Shape name.
    pub shape: String,
    /// Documentation override for this reference.
    pub documentation: Option<String>,
    /// Location name for serialization.
    #[serde(rename = "locationName")]
    pub location_name: Option<String>,
    /// Location type (e.g., "header", "querystring", "uri").
    pub location: Option<String>,
}

/// A shape definition (type, members, constraints).
///
/// The boolean fields are dictated by the botocore JSON schema and cannot be refactored.
#[derive(Debug, Deserialize)]
#[allow(clippy::struct_field_names, clippy::struct_excessive_bools)]
pub struct Shape {
    /// Shape type: "structure", "list", "map", "string", "integer", "long",
    /// "float", "double", "boolean", "timestamp", "blob", "enum".
    #[serde(rename = "type")]
    pub shape_type: String,
    /// Required member names (for structure shapes).
    #[serde(default)]
    pub required: Vec<String>,
    /// Structure members (field name -> shape reference).
    #[serde(default)]
    pub members: HashMap<String, MemberRef>,
    /// List member shape (for list shapes).
    pub member: Option<Box<MemberRef>>,
    /// Map key shape (for map shapes).
    pub key: Option<Box<MemberRef>>,
    /// Map value shape (for map shapes).
    pub value: Option<Box<MemberRef>>,
    /// Enum values (for enum/string shapes with enum constraint).
    #[serde(rename = "enum")]
    pub enum_values: Option<Vec<String>>,
    /// Documentation for this shape.
    pub documentation: Option<String>,
    /// Minimum value constraint.
    pub min: Option<serde_json::Value>,
    /// Maximum value constraint.
    pub max: Option<serde_json::Value>,
    /// String pattern constraint.
    pub pattern: Option<String>,
    /// Whether the shape is deprecated.
    #[serde(default)]
    pub deprecated: bool,
    /// Whether this is an event stream shape.
    #[serde(default)]
    pub eventstream: bool,
    /// Whether this is a union (tagged enum) type.
    /// Union shapes are generated as Rust enums in the SDK and do not have
    /// per-member accessor methods.
    #[serde(default)]
    pub union: bool,
    /// Whether this is a sensitive value (should not be logged).
    #[serde(default)]
    pub sensitive: bool,
    /// Whether this is an exception type.
    #[serde(default)]
    pub exception: bool,
    /// Whether this is an error type.
    #[serde(default)]
    pub error: Option<ErrorInfo>,
}

/// Error information for error shapes.
#[derive(Debug, Deserialize)]
pub struct ErrorInfo {
    /// HTTP status code for this error.
    pub code: Option<String>,
    /// HTTP status code number.
    #[serde(rename = "httpStatusCode")]
    pub http_status_code: Option<i32>,
}

/// A member reference within a structure shape.
#[derive(Debug, Deserialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct MemberRef {
    /// Target shape name.
    pub shape: String,
    /// Documentation for this member.
    pub documentation: Option<String>,
    /// Serialization location name.
    #[serde(rename = "locationName")]
    pub location_name: Option<String>,
    /// Where this member is sent (header, querystring, uri).
    pub location: Option<String>,
    /// Whether this member is deprecated.
    #[serde(default)]
    pub deprecated: bool,
    /// Idempotency token.
    #[serde(rename = "idempotencyToken", default)]
    pub idempotency_token: bool,
    /// Whether the field holds streaming content.
    #[serde(default)]
    pub streaming: bool,
    /// Whether this is an XML attribute.
    #[serde(rename = "xmlAttribute", default)]
    pub xml_attribute: bool,
}

/// Paginators model parsed from `paginators-1.json`.
#[derive(Debug, Deserialize)]
pub struct PaginatorsModel {
    /// Map of operation name to paginator definition.
    pub pagination: HashMap<String, Paginator>,
}

/// A paginator definition for an operation.
#[derive(Debug, Deserialize)]
pub struct Paginator {
    /// Input token parameter name(s).
    pub input_token: Option<PaginatorToken>,
    /// Output token parameter name(s).
    pub output_token: Option<PaginatorToken>,
    /// Limit key parameter name.
    pub limit_key: Option<String>,
    /// Result key(s) to merge across pages.
    pub result_key: Option<PaginatorToken>,
    /// Field that indicates if there are more results.
    pub more_results: Option<String>,
}

/// A paginator token can be a single string or a list of strings.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum PaginatorToken {
    /// Single token field name.
    Single(String),
    /// Multiple token field names.
    Multiple(Vec<String>),
}

impl PaginatorToken {
    /// Get the first token name.
    pub fn first(&self) -> &str {
        match self {
            Self::Single(s) => s,
            Self::Multiple(v) => v.first().map_or("", String::as_str),
        }
    }
}

/// Waiters model parsed from `waiters-2.json`.
#[derive(Debug, Deserialize)]
pub struct WaitersModel {
    /// Waiters version.
    pub version: Option<i32>,
    /// Map of waiter name to waiter definition.
    pub waiters: HashMap<String, Waiter>,
}

/// A waiter definition.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Waiter {
    /// Delay between polling attempts in seconds.
    pub delay: u32,
    /// The operation to poll.
    pub operation: String,
    /// Maximum number of polling attempts.
    pub max_attempts: u32,
    /// Acceptor rules that determine waiter state transitions.
    #[serde(default)]
    pub acceptors: Vec<WaiterAcceptor>,
    /// Description of what this waiter does.
    pub description: Option<String>,
}

/// A waiter acceptor rule.
#[derive(Debug, Deserialize)]
pub struct WaiterAcceptor {
    /// Expected value to match.
    pub expected: serde_json::Value,
    /// How to match: "status", "error", "path", "pathAll", "pathAny".
    pub matcher: String,
    /// Resulting state: "success", "failure", "retry".
    pub state: String,
    /// `JMESPath` expression for path-based matchers.
    pub argument: Option<String>,
}

/// Parsed service data combining all model files.
#[derive(Debug)]
pub struct ParsedService {
    /// Service model from `service-2.json`.
    pub model: ServiceModel,
    /// Paginators from `paginators-1.json`.
    pub paginators: PaginatorsModel,
    /// Waiters from `waiters-2.json`.
    pub waiters: WaitersModel,
    /// CLI name for this service (e.g., "ec2", "s3", "sts").
    pub cli_name: String,
    /// The API version directory name.
    pub api_version: String,
    /// The SDK crate name derived from `serviceId` (e.g., "cloudwatchlogs", "ec2").
    ///
    /// This is the crate-name suffix: the full crate is `aws-sdk-{sdk_crate_id}`.
    /// Derived by lowercasing `serviceId` and removing spaces/hyphens.
    pub sdk_crate_id: String,
}

/// Load and parse all model files for a service from the models directory.
///
/// # Errors
///
/// Returns an error if any model file cannot be read or parsed.
pub fn load_service(models_dir: &Path, service_name: &str) -> Result<ParsedService> {
    let service_dir = models_dir.join(service_name);
    anyhow::ensure!(
        service_dir.is_dir(),
        "service directory not found: {}",
        service_dir.display()
    );

    // Find the latest API version (alphabetically last directory).
    let api_version = find_latest_version(&service_dir)
        .with_context(|| format!("no API version found for service '{service_name}'"))?;

    let version_dir = service_dir.join(&api_version);

    // Parse service-2.json (required).
    let service_path = version_dir.join("service-2.json");
    let service_json = std::fs::read_to_string(&service_path)
        .with_context(|| format!("failed to read {}", service_path.display()))?;
    let model: ServiceModel = serde_json::from_str(&service_json)
        .with_context(|| format!("failed to parse {}", service_path.display()))?;

    // Parse paginators-1.json (optional).
    let paginators_path = version_dir.join("paginators-1.json");
    let paginators = if paginators_path.exists() {
        let json = std::fs::read_to_string(&paginators_path)
            .with_context(|| format!("failed to read {}", paginators_path.display()))?;
        serde_json::from_str(&json)
            .with_context(|| format!("failed to parse {}", paginators_path.display()))?
    } else {
        PaginatorsModel {
            pagination: HashMap::new(),
        }
    };

    // Parse waiters-2.json (optional).
    let waiters_path = version_dir.join("waiters-2.json");
    let waiters = if waiters_path.exists() {
        let json = std::fs::read_to_string(&waiters_path)
            .with_context(|| format!("failed to read {}", waiters_path.display()))?;
        serde_json::from_str(&json)
            .with_context(|| format!("failed to parse {}", waiters_path.display()))?
    } else {
        WaitersModel {
            version: None,
            waiters: HashMap::new(),
        }
    };

    // Derive SDK crate ID from serviceId (e.g., "CloudWatch Logs" -> "cloudwatchlogs").
    let sdk_crate_id = model
        .metadata
        .service_id
        .to_lowercase()
        .replace([' ', '-'], "");

    Ok(ParsedService {
        model,
        paginators,
        waiters,
        cli_name: service_name.to_string(),
        api_version,
        sdk_crate_id,
    })
}

/// Discover all service directories under the models directory.
///
/// Returns a sorted list of service names (directory names that contain at least
/// one API version subdirectory with a `service-2.json` file).
///
/// # Errors
///
/// Returns an error if the models directory cannot be read.
pub fn discover_services(models_dir: &Path) -> Result<Vec<String>> {
    let mut services = Vec::new();

    let entries = std::fs::read_dir(models_dir)
        .with_context(|| format!("failed to read models directory: {}", models_dir.display()))?;

    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }

        let name = entry.file_name().to_string_lossy().to_string();

        // Skip hidden dirs and non-service entries.
        if name.starts_with('.') || name.starts_with('_') {
            continue;
        }

        // Check that this directory has at least one version subdir with service-2.json.
        if find_latest_version(&path).is_some() {
            services.push(name);
        }
    }

    services.sort();
    Ok(services)
}

/// Find the latest API version directory (alphabetically last) within a service dir.
fn find_latest_version(service_dir: &Path) -> Option<String> {
    let mut versions: Vec<String> = std::fs::read_dir(service_dir)
        .ok()?
        .filter_map(std::result::Result::ok)
        .filter(|e| {
            let p = e.path();
            p.is_dir() && p.join("service-2.json").exists()
        })
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();

    versions.sort();
    versions.pop()
}

impl Shape {
    /// Check if this shape is a structure type.
    pub fn is_structure(&self) -> bool {
        self.shape_type == "structure"
    }

    /// Check if this shape is a list type.
    pub fn is_list(&self) -> bool {
        self.shape_type == "list"
    }

    /// Check if this shape is a map type.
    pub fn is_map(&self) -> bool {
        self.shape_type == "map"
    }

    /// Check if this shape is a string type (including enums).
    pub fn is_string(&self) -> bool {
        self.shape_type == "string"
    }

    /// Check if this shape is an integer or long type.
    pub fn is_integer(&self) -> bool {
        self.shape_type == "integer" || self.shape_type == "long"
    }

    /// Check if this shape is a boolean type.
    pub fn is_boolean(&self) -> bool {
        self.shape_type == "boolean"
    }

    /// Check if this shape is a float or double type.
    pub fn is_float(&self) -> bool {
        self.shape_type == "float" || self.shape_type == "double"
    }

    /// Check if this shape is a timestamp.
    pub fn is_timestamp(&self) -> bool {
        self.shape_type == "timestamp"
    }

    /// Check if this shape is a blob type.
    pub fn is_blob(&self) -> bool {
        self.shape_type == "blob"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn models_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../codegen/models")
    }

    #[test]
    fn test_should_discover_services() {
        let dir = models_dir();
        if !dir.exists() {
            return; // Skip if models not present.
        }
        let services = discover_services(&dir).unwrap();
        assert!(services.contains(&"sts".to_string()));
        assert!(services.contains(&"ec2".to_string()));
        assert!(services.contains(&"iam".to_string()));
        assert!(services.len() > 100);
    }

    #[test]
    fn test_should_load_sts_service() {
        let dir = models_dir();
        if !dir.exists() {
            return;
        }
        let service = load_service(&dir, "sts").unwrap();
        assert_eq!(service.model.metadata.service_id, "STS");
        assert!(service.model.operations.contains_key("GetCallerIdentity"));
        assert!(service.model.operations.contains_key("AssumeRole"));
    }

    #[test]
    fn test_should_load_iam_service_with_paginators_and_waiters() {
        let dir = models_dir();
        if !dir.exists() {
            return;
        }
        let service = load_service(&dir, "iam").unwrap();
        assert_eq!(service.model.metadata.service_id, "IAM");
        assert!(!service.paginators.pagination.is_empty());
        assert!(!service.waiters.waiters.is_empty());
    }

    #[test]
    fn test_should_load_ec2_service() {
        let dir = models_dir();
        if !dir.exists() {
            return;
        }
        let service = load_service(&dir, "ec2").unwrap();
        assert_eq!(service.model.metadata.service_id, "EC2");
        assert!(service.model.operations.len() > 500);
    }

    // --- Parse all 415 botocore models ---

    #[test]
    fn test_should_parse_all_botocore_models_without_error() {
        let dir = models_dir();
        if !dir.exists() {
            return;
        }
        let services = discover_services(&dir).unwrap();
        assert!(
            services.len() >= 400,
            "expected 400+ services, got {}",
            services.len()
        );

        let mut failures: Vec<String> = Vec::new();
        for svc_name in &services {
            if let Err(e) = load_service(&dir, svc_name) {
                failures.push(format!("{svc_name}: {e:#}"));
            }
        }

        assert!(
            failures.is_empty(),
            "failed to parse {} services:\n{}",
            failures.len(),
            failures.join("\n")
        );
    }

    // --- Service metadata validation ---

    #[test]
    fn test_should_derive_correct_sdk_crate_ids() {
        let dir = models_dir();
        if !dir.exists() {
            return;
        }

        // Test known service ID -> SDK crate ID mappings
        let cases = [
            ("sts", "sts"),
            ("ec2", "ec2"),
            ("iam", "iam"),
        ];

        for (svc_name, expected_crate_id) in &cases {
            let service = load_service(&dir, svc_name).unwrap();
            assert_eq!(
                service.sdk_crate_id, *expected_crate_id,
                "sdk_crate_id mismatch for {svc_name}"
            );
        }
    }

    #[test]
    fn test_should_set_cli_name_to_directory_name() {
        let dir = models_dir();
        if !dir.exists() {
            return;
        }
        let service = load_service(&dir, "sts").unwrap();
        assert_eq!(service.cli_name, "sts");
    }

    // --- Shape type validation ---

    #[test]
    fn test_should_parse_ec2_shapes_correctly() {
        let dir = models_dir();
        if !dir.exists() {
            return;
        }
        let service = load_service(&dir, "ec2").unwrap();

        // EC2 should have structure shapes
        let structure_count = service
            .model
            .shapes
            .values()
            .filter(|s| s.is_structure())
            .count();
        assert!(
            structure_count > 100,
            "EC2 should have 100+ structure shapes, got {structure_count}"
        );

        // EC2 should have list shapes
        let list_count = service
            .model
            .shapes
            .values()
            .filter(|s| s.is_list())
            .count();
        assert!(list_count > 50, "EC2 should have 50+ list shapes, got {list_count}");

        // EC2 should have enum (string with values) shapes
        let enum_count = service
            .model
            .shapes
            .values()
            .filter(|s| s.is_string() && s.enum_values.is_some())
            .count();
        assert!(enum_count > 50, "EC2 should have 50+ enum shapes, got {enum_count}");
    }

    #[test]
    fn test_should_detect_union_shapes_in_services() {
        let dir = models_dir();
        if !dir.exists() {
            return;
        }
        // Check all services for union shapes (they exist in several services)
        let services = discover_services(&dir).unwrap();
        let mut total_unions = 0;
        for svc_name in &services {
            if let Ok(service) = load_service(&dir, svc_name) {
                total_unions += service
                    .model
                    .shapes
                    .values()
                    .filter(|s| s.union)
                    .count();
            }
        }
        // Multiple services have union types
        assert!(total_unions > 0, "should find union shapes across services");
    }

    #[test]
    fn test_should_detect_eventstream_shapes() {
        let dir = models_dir();
        if !dir.exists() {
            return;
        }
        let services = discover_services(&dir).unwrap();
        let mut total_eventstreams = 0;
        for svc_name in &services {
            if let Ok(service) = load_service(&dir, svc_name) {
                total_eventstreams += service
                    .model
                    .shapes
                    .values()
                    .filter(|s| s.eventstream)
                    .count();
            }
        }
        assert!(
            total_eventstreams > 0,
            "should find event stream shapes across services"
        );
    }

    // --- Paginator validation ---

    #[test]
    fn test_should_parse_ec2_paginators() {
        let dir = models_dir();
        if !dir.exists() {
            return;
        }
        let service = load_service(&dir, "ec2").unwrap();
        assert!(
            !service.paginators.pagination.is_empty(),
            "EC2 should have paginators"
        );
        // DescribeInstances should be paginated
        assert!(
            service.paginators.pagination.contains_key("DescribeInstances"),
            "DescribeInstances should have a paginator"
        );
    }

    #[test]
    fn test_should_parse_paginator_tokens_correctly() {
        let dir = models_dir();
        if !dir.exists() {
            return;
        }
        let service = load_service(&dir, "iam").unwrap();
        let paginator = service.paginators.pagination.get("ListUsers").unwrap();
        assert!(paginator.input_token.is_some());
        assert!(paginator.output_token.is_some());
        assert!(paginator.limit_key.is_some());
    }

    // --- Waiter validation ---

    #[test]
    fn test_should_parse_ec2_waiters() {
        let dir = models_dir();
        if !dir.exists() {
            return;
        }
        let service = load_service(&dir, "ec2").unwrap();
        assert!(
            !service.waiters.waiters.is_empty(),
            "EC2 should have waiters"
        );
    }

    // --- Shape helper method tests ---

    #[test]
    fn test_should_identify_shape_types_via_helpers() {
        let structure = Shape {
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
        };
        assert!(structure.is_structure());
        assert!(!structure.is_list());
        assert!(!structure.is_map());
        assert!(!structure.is_string());
        assert!(!structure.is_integer());
        assert!(!structure.is_boolean());
        assert!(!structure.is_float());
        assert!(!structure.is_timestamp());
        assert!(!structure.is_blob());
    }

    #[test]
    fn test_should_identify_all_shape_type_variants() {
        let type_checks: Vec<(&str, fn(&Shape) -> bool)> = vec![
            ("structure", Shape::is_structure),
            ("list", Shape::is_list),
            ("map", Shape::is_map),
            ("string", Shape::is_string),
            ("integer", Shape::is_integer),
            ("long", Shape::is_integer),
            ("boolean", Shape::is_boolean),
            ("float", Shape::is_float),
            ("double", Shape::is_float),
            ("timestamp", Shape::is_timestamp),
            ("blob", Shape::is_blob),
        ];

        for (shape_type, check_fn) in &type_checks {
            let shape = Shape {
                shape_type: (*shape_type).to_string(),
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
            };
            assert!(
                check_fn(&shape),
                "Shape type '{shape_type}' should pass its type check"
            );
        }
    }

    // --- PaginatorToken tests ---

    #[test]
    fn test_should_get_first_from_single_token() {
        let token = PaginatorToken::Single("NextToken".to_string());
        assert_eq!(token.first(), "NextToken");
    }

    #[test]
    fn test_should_get_first_from_multiple_tokens() {
        let token = PaginatorToken::Multiple(vec![
            "Token1".to_string(),
            "Token2".to_string(),
        ]);
        assert_eq!(token.first(), "Token1");
    }

    #[test]
    fn test_should_return_empty_for_empty_multiple_tokens() {
        let token = PaginatorToken::Multiple(Vec::new());
        assert_eq!(token.first(), "");
    }

    // --- Error handling tests ---

    #[test]
    fn test_should_fail_on_nonexistent_service() {
        let dir = models_dir();
        if !dir.exists() {
            return;
        }
        let result = load_service(&dir, "nonexistent-fake-service");
        assert!(result.is_err());
    }

    #[test]
    fn test_should_fail_on_nonexistent_models_dir() {
        let result = discover_services(Path::new("/nonexistent/models/dir"));
        assert!(result.is_err());
    }

    // --- Service count verification ---

    #[test]
    fn test_should_discover_at_least_415_services() {
        let dir = models_dir();
        if !dir.exists() {
            return;
        }
        let services = discover_services(&dir).unwrap();
        assert!(
            services.len() >= 415,
            "expected at least 415 services, got {}",
            services.len()
        );
    }

    #[test]
    fn test_should_discover_services_in_sorted_order() {
        let dir = models_dir();
        if !dir.exists() {
            return;
        }
        let services = discover_services(&dir).unwrap();
        let mut sorted = services.clone();
        sorted.sort();
        assert_eq!(services, sorted, "services should be returned in sorted order");
    }

    // --- Key services present ---

    #[test]
    fn test_should_discover_all_core_services() {
        let dir = models_dir();
        if !dir.exists() {
            return;
        }
        let services = discover_services(&dir).unwrap();
        let core = [
            "ec2", "iam", "sts", "s3", "lambda", "dynamodb", "cloudformation",
            "cloudwatch", "sns", "sqs", "ecs", "eks", "rds", "kms",
            "secretsmanager", "route53", "elasticache",
        ];
        for svc in &core {
            assert!(
                services.contains(&(*svc).to_string()),
                "core service '{svc}' should be discovered"
            );
        }
    }
}
