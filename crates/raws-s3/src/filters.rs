//! Glob-based include/exclude pattern matching for S3 transfers.
//!
//! Implements the `--include` and `--exclude` CLI flags for filtering files
//! during `cp`, `mv`, `sync`, and `rm` operations. Patterns follow the same
//! semantics as the `aws s3` CLI: glob patterns are evaluated in order, with
//! the last matching pattern determining inclusion or exclusion.

use globset::{Glob, GlobMatcher};

use crate::error::S3Error;

/// A single include or exclude filter rule.
#[derive(Debug)]
enum FilterRule {
    /// Include files matching this pattern.
    Include(GlobMatcher),
    /// Exclude files matching this pattern.
    Exclude(GlobMatcher),
}

/// A chain of include/exclude filter rules.
///
/// Rules are evaluated in order. The last matching rule wins. If no rules
/// match, the file is included by default.
///
/// # Examples
///
/// ```
/// use raws_s3::filters::FilterChain;
///
/// let chain = FilterChain::new(
///     &["*.txt".to_string()],
///     &["*.log".to_string()],
/// ).unwrap();
///
/// assert!(chain.should_include("data.txt"));
/// assert!(!chain.should_include("error.log"));
/// assert!(!chain.should_include("image.png"));
/// ```
#[derive(Debug)]
pub struct FilterChain {
    rules: Vec<FilterRule>,
}

impl FilterChain {
    /// Build a filter chain from include and exclude pattern lists.
    ///
    /// The rules are interleaved in the order: excludes first, then includes.
    /// This matches the AWS CLI behavior where `--include` overrides `--exclude`.
    ///
    /// # Errors
    ///
    /// Returns [`S3Error::Transfer`] if a glob pattern is invalid.
    pub fn new(include: &[String], exclude: &[String]) -> Result<Self, S3Error> {
        let mut rules = Vec::with_capacity(include.len() + exclude.len());

        for pattern in exclude {
            let glob = Glob::new(pattern).map_err(|e| {
                S3Error::Transfer(format!("invalid exclude pattern '{pattern}': {e}"))
            })?;
            rules.push(FilterRule::Exclude(glob.compile_matcher()));
        }

        for pattern in include {
            let glob = Glob::new(pattern).map_err(|e| {
                S3Error::Transfer(format!("invalid include pattern '{pattern}': {e}"))
            })?;
            rules.push(FilterRule::Include(glob.compile_matcher()));
        }

        Ok(Self { rules })
    }

    /// Check whether a path should be included based on the filter rules.
    ///
    /// Rules are evaluated in order and the last matching rule wins.
    /// If no rules match, the file is included by default.
    /// If only exclude rules exist and none match, the file is included.
    pub fn should_include(&self, path: &str) -> bool {
        if self.rules.is_empty() {
            return true;
        }

        // Extract the filename for matching (basename-only matching like AWS CLI)
        let filename = path.rsplit('/').next().unwrap_or(path);

        let mut result = if self.has_include_rules() {
            // When include rules exist, default to exclude
            false
        } else {
            // When only exclude rules exist, default to include
            true
        };

        for rule in &self.rules {
            match rule {
                FilterRule::Include(matcher) => {
                    if matcher.is_match(filename) || matcher.is_match(path) {
                        result = true;
                    }
                }
                FilterRule::Exclude(matcher) => {
                    if matcher.is_match(filename) || matcher.is_match(path) {
                        result = false;
                    }
                }
            }
        }

        result
    }

    /// Check if this filter chain has any rules.
    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    fn has_include_rules(&self) -> bool {
        self.rules
            .iter()
            .any(|r| matches!(r, FilterRule::Include(_)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_should_include_all_when_no_filters() {
        let chain = FilterChain::new(&[], &[]).unwrap();
        assert!(chain.should_include("anything.txt"));
        assert!(chain.should_include("path/to/file.rs"));
    }

    #[test]
    fn test_should_exclude_matching_patterns() {
        let chain = FilterChain::new(&[], &["*.log".to_string()]).unwrap();
        assert!(!chain.should_include("error.log"));
        assert!(chain.should_include("data.txt"));
    }

    #[test]
    fn test_should_include_only_matching_patterns() {
        let chain = FilterChain::new(&["*.txt".to_string()], &[]).unwrap();
        assert!(chain.should_include("data.txt"));
        assert!(!chain.should_include("image.png"));
    }

    #[test]
    fn test_should_let_include_override_exclude() {
        let chain =
            FilterChain::new(&["important.log".to_string()], &["*.log".to_string()]).unwrap();
        // "*.log" excludes all .log files, but "important.log" overrides for that specific file
        assert!(chain.should_include("important.log"));
        assert!(!chain.should_include("debug.log"));
    }

    #[test]
    fn test_should_match_on_filename_or_full_path() {
        let chain = FilterChain::new(&[], &["*.tmp".to_string()]).unwrap();
        assert!(!chain.should_include("path/to/file.tmp"));
        assert!(!chain.should_include("file.tmp"));
    }

    #[test]
    fn test_should_report_empty_chain() {
        let chain = FilterChain::new(&[], &[]).unwrap();
        assert!(chain.is_empty());

        let chain = FilterChain::new(&["*.txt".to_string()], &[]).unwrap();
        assert!(!chain.is_empty());
    }

    #[test]
    fn test_should_reject_invalid_glob_pattern() {
        let result = FilterChain::new(&["[invalid".to_string()], &[]);
        assert!(result.is_err());
    }
}
