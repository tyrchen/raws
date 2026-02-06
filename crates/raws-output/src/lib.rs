//! Output formatting and `JMESPath` query support for the raws CLI.
//!
//! Provides formatters for JSON, text, table, and YAML output modes,
//! matching the behavior of awscli's output system.

pub mod formatter;
pub mod json;
pub mod query;
pub mod table;
pub mod text;
pub mod yaml;

pub use formatter::{Formatter, format_output};
