//! S3 URI parsing utilities.
//!
//! Parses `s3://bucket/key` style URIs used by the `aws s3` commands.

use crate::error::S3Error;

/// A parsed S3 URI with bucket and optional key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct S3Uri {
    /// The bucket name.
    pub bucket: String,
    /// The object key (may be empty for bucket-level operations).
    pub key: String,
}

impl S3Uri {
    /// Parse an S3 URI string like `s3://bucket/key/path`.
    ///
    /// # Errors
    ///
    /// Returns [`S3Error::InvalidUri`] if the string is not a valid S3 URI.
    pub fn parse(uri: &str) -> Result<Self, S3Error> {
        let stripped = uri
            .strip_prefix("s3://")
            .ok_or_else(|| S3Error::InvalidUri(format!("must start with s3://: {uri}")))?;

        if stripped.is_empty() {
            return Err(S3Error::InvalidUri("empty bucket name".to_string()));
        }

        let (bucket, key) = match stripped.find('/') {
            Some(idx) => (stripped[..idx].to_string(), stripped[idx + 1..].to_string()),
            None => (stripped.to_string(), String::new()),
        };

        if bucket.is_empty() {
            return Err(S3Error::InvalidUri("empty bucket name".to_string()));
        }

        Ok(Self { bucket, key })
    }

    /// Check if this URI refers to a bucket root (no key).
    pub fn is_bucket_root(&self) -> bool {
        self.key.is_empty()
    }

    /// Check if this URI ends with a `/`, indicating a prefix/directory.
    pub fn is_prefix(&self) -> bool {
        self.key.ends_with('/')
    }
}

impl std::fmt::Display for S3Uri {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.key.is_empty() {
            write!(f, "s3://{}", self.bucket)
        } else {
            write!(f, "s3://{}/{}", self.bucket, self.key)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_should_parse_bucket_only_uri() {
        let uri = S3Uri::parse("s3://my-bucket").unwrap();
        assert_eq!(uri.bucket, "my-bucket");
        assert_eq!(uri.key, "");
        assert!(uri.is_bucket_root());
    }

    #[test]
    fn test_should_parse_bucket_with_key() {
        let uri = S3Uri::parse("s3://my-bucket/path/to/object.txt").unwrap();
        assert_eq!(uri.bucket, "my-bucket");
        assert_eq!(uri.key, "path/to/object.txt");
        assert!(!uri.is_bucket_root());
    }

    #[test]
    fn test_should_parse_bucket_with_trailing_slash() {
        let uri = S3Uri::parse("s3://my-bucket/prefix/").unwrap();
        assert_eq!(uri.bucket, "my-bucket");
        assert_eq!(uri.key, "prefix/");
        assert!(uri.is_prefix());
    }

    #[test]
    fn test_should_reject_missing_scheme() {
        assert!(S3Uri::parse("my-bucket/key").is_err());
    }

    #[test]
    fn test_should_reject_empty_bucket() {
        assert!(S3Uri::parse("s3://").is_err());
        assert!(S3Uri::parse("s3:///key").is_err());
    }

    #[test]
    fn test_should_display_round_trip() {
        let uri = S3Uri::parse("s3://my-bucket/my-key").unwrap();
        assert_eq!(uri.to_string(), "s3://my-bucket/my-key");
    }

    #[test]
    fn test_should_display_round_trip_bucket_only() {
        let uri = S3Uri::parse("s3://my-bucket").unwrap();
        assert_eq!(uri.to_string(), "s3://my-bucket");
    }

    #[test]
    fn test_should_display_round_trip_with_prefix() {
        let uri = S3Uri::parse("s3://my-bucket/prefix/").unwrap();
        assert_eq!(uri.to_string(), "s3://my-bucket/prefix/");
    }

    #[test]
    fn test_should_parse_deeply_nested_key() {
        let uri = S3Uri::parse("s3://bucket/a/b/c/d/e/file.txt").unwrap();
        assert_eq!(uri.bucket, "bucket");
        assert_eq!(uri.key, "a/b/c/d/e/file.txt");
    }

    #[test]
    fn test_should_parse_key_with_special_characters() {
        let uri = S3Uri::parse("s3://bucket/path with spaces/file (1).txt").unwrap();
        assert_eq!(uri.bucket, "bucket");
        assert_eq!(uri.key, "path with spaces/file (1).txt");
    }

    #[test]
    fn test_should_parse_key_with_dots() {
        let uri = S3Uri::parse("s3://my.bucket.name/my.key.name").unwrap();
        assert_eq!(uri.bucket, "my.bucket.name");
        assert_eq!(uri.key, "my.key.name");
    }

    #[test]
    fn test_should_parse_key_with_equals_and_ampersand() {
        let uri = S3Uri::parse("s3://bucket/key=value&other=data").unwrap();
        assert_eq!(uri.key, "key=value&other=data");
    }

    #[test]
    fn test_should_not_be_prefix_for_key_without_trailing_slash() {
        let uri = S3Uri::parse("s3://bucket/file.txt").unwrap();
        assert!(!uri.is_prefix());
    }

    #[test]
    fn test_should_not_be_bucket_root_when_key_present() {
        let uri = S3Uri::parse("s3://bucket/key").unwrap();
        assert!(!uri.is_bucket_root());
    }

    #[test]
    fn test_should_reject_http_scheme() {
        assert!(S3Uri::parse("http://bucket/key").is_err());
    }

    #[test]
    fn test_should_reject_empty_string() {
        assert!(S3Uri::parse("").is_err());
    }

    #[test]
    fn test_should_reject_s3_scheme_only() {
        assert!(S3Uri::parse("s3://").is_err());
    }

    #[test]
    fn test_should_reject_just_slash_after_scheme() {
        assert!(S3Uri::parse("s3:///").is_err());
    }

    #[test]
    fn test_should_parse_single_char_bucket() {
        let uri = S3Uri::parse("s3://a/key").unwrap();
        assert_eq!(uri.bucket, "a");
        assert_eq!(uri.key, "key");
    }

    #[test]
    fn test_should_parse_empty_key_with_just_slash() {
        let uri = S3Uri::parse("s3://bucket/").unwrap();
        assert_eq!(uri.bucket, "bucket");
        assert_eq!(uri.key, "");
        assert!(uri.is_bucket_root());
    }

    #[test]
    fn test_should_support_clone_and_eq() {
        let uri1 = S3Uri::parse("s3://bucket/key").unwrap();
        let uri2 = uri1.clone();
        assert_eq!(uri1, uri2);
    }

    #[test]
    fn test_should_support_debug_format() {
        let uri = S3Uri::parse("s3://bucket/key").unwrap();
        let debug = format!("{uri:?}");
        assert!(debug.contains("bucket"));
        assert!(debug.contains("key"));
    }
}
