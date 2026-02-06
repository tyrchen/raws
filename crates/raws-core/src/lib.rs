//! Core types, error handling, and AWS configuration for the raws CLI.
//!
//! This crate provides the foundational abstractions used by all other raws crates:
//! - Error types with domain-specific enums
//! - AWS configuration and credential management
//! - Common types used across the CLI

pub mod config;
pub mod error;
pub mod sdk;
pub mod shorthand;
pub mod types;

pub use config::AwsContext;
pub use error::{RawsError, Result};
pub use sdk::IntoOpt;
pub use shorthand::ShorthandParser;
pub use types::{OutputFormat, ServiceOperation};
