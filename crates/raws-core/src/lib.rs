//! Core types, error handling, and AWS configuration for the raws CLI.
//!
//! This crate provides the foundational abstractions used by all other raws crates:
//! - Error types with domain-specific enums
//! - AWS configuration and credential management
//! - Common types used across the CLI

pub mod config;
pub mod error;
pub mod input;
pub mod paramfile;
pub mod sdk;
pub mod shorthand;
pub mod types;

pub use config::AwsContext;
pub use error::{RawsError, Result};
pub use input::parse_input_value;
pub use paramfile::{is_param_file_uri, resolve_param_value};
pub use sdk::{IntoOpt, json_to_document};
pub use shorthand::ShorthandParser;
pub use types::{OutputFormat, ServiceOperation};
