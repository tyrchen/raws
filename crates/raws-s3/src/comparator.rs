//! File comparison strategies for S3 sync operations.
//!
//! The comparator determines which files need to be transferred during a
//! sync operation by comparing source and destination file metadata.
//! Three strategies are supported: size+time (default), size-only,
//! and exact-timestamps.

use std::collections::HashMap;

use tracing::debug;

use crate::file_info::FileInfo;

/// Strategy for comparing files during sync.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompareStrategy {
    /// Compare by size and last-modified timestamp (default).
    /// A file needs transfer if sizes differ OR source is newer.
    SizeAndTime,
    /// Compare by size only. A file needs transfer only if sizes differ.
    SizeOnly,
    /// Compare by exact timestamps. A file needs transfer if timestamps differ
    /// at all (not just when source is newer).
    ExactTimestamps,
}

/// Result of comparing source and destination file sets.
#[derive(Debug)]
pub struct SyncPlan {
    /// Files that need to be transferred (exist in source, missing or changed in dest).
    pub to_transfer: Vec<FileInfo>,
    /// Files that should be deleted from the destination (only when `--delete` is set).
    pub to_delete: Vec<String>,
}

/// Compare source and destination file sets to produce a sync plan.
///
/// # Arguments
///
/// * `source_files` - Files found in the source location.
/// * `dest_files` - Files found in the destination location.
/// * `strategy` - How to compare files for changes.
/// * `delete` - Whether to include files for deletion (files in dest not in source).
pub fn compute_sync_plan(
    source_files: &[FileInfo],
    dest_files: &[FileInfo],
    strategy: CompareStrategy,
    delete: bool,
) -> SyncPlan {
    // Build a lookup map for destination files
    let dest_map: HashMap<&str, &FileInfo> = dest_files
        .iter()
        .map(|f| (f.relative_key.as_str(), f))
        .collect();

    let source_map: HashMap<&str, &FileInfo> = source_files
        .iter()
        .map(|f| (f.relative_key.as_str(), f))
        .collect();

    // Determine which source files need to be transferred
    let to_transfer: Vec<FileInfo> = source_files
        .iter()
        .filter(|src| {
            match dest_map.get(src.relative_key.as_str()) {
                None => {
                    // File doesn't exist in destination
                    debug!(key = %src.relative_key, "new file, needs transfer");
                    true
                }
                Some(dest) => needs_transfer(src, dest, strategy),
            }
        })
        .cloned()
        .collect();

    // Determine which destination files should be deleted
    let to_delete = if delete {
        dest_files
            .iter()
            .filter(|dest| !source_map.contains_key(dest.relative_key.as_str()))
            .map(|dest| {
                debug!(key = %dest.relative_key, "file not in source, will delete");
                dest.relative_key.clone()
            })
            .collect()
    } else {
        Vec::new()
    };

    SyncPlan {
        to_transfer,
        to_delete,
    }
}

/// Check whether a source file needs to be transferred to replace the destination.
fn needs_transfer(source: &FileInfo, dest: &FileInfo, strategy: CompareStrategy) -> bool {
    match strategy {
        CompareStrategy::SizeOnly => {
            let changed = source.size != dest.size;
            if changed {
                debug!(
                    key = %source.relative_key,
                    src_size = source.size,
                    dst_size = dest.size,
                    "size differs, needs transfer"
                );
            }
            changed
        }
        CompareStrategy::SizeAndTime => {
            if source.size != dest.size {
                debug!(
                    key = %source.relative_key,
                    src_size = source.size,
                    dst_size = dest.size,
                    "size differs, needs transfer"
                );
                return true;
            }
            // Transfer if source is newer than destination
            if let (Some(src_time), Some(dst_time)) = (source.last_modified, dest.last_modified) {
                let newer = src_time > dst_time;
                if newer {
                    debug!(
                        key = %source.relative_key,
                        "source is newer, needs transfer"
                    );
                }
                newer
            } else {
                debug!(
                    key = %source.relative_key,
                    "missing timestamp, needs transfer"
                );
                true
            }
        }
        CompareStrategy::ExactTimestamps => {
            if source.size != dest.size {
                debug!(
                    key = %source.relative_key,
                    src_size = source.size,
                    dst_size = dest.size,
                    "size differs, needs transfer"
                );
                return true;
            }
            if let (Some(src_time), Some(dst_time)) = (source.last_modified, dest.last_modified) {
                let differs = src_time != dst_time;
                if differs {
                    debug!(
                        key = %source.relative_key,
                        "timestamps differ, needs transfer"
                    );
                }
                differs
            } else {
                debug!(
                    key = %source.relative_key,
                    "missing timestamp, needs transfer"
                );
                true
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime};

    use super::*;

    fn make_file(key: &str, size: u64, time: Option<SystemTime>) -> FileInfo {
        FileInfo {
            relative_key: key.to_string(),
            size,
            last_modified: time,
            etag: None,
        }
    }

    fn now() -> SystemTime {
        SystemTime::now()
    }

    fn past() -> SystemTime {
        SystemTime::now() - Duration::from_secs(3600)
    }

    #[test]
    fn test_should_transfer_new_files() {
        let source = vec![make_file("new.txt", 100, Some(now()))];
        let dest = vec![];

        let plan = compute_sync_plan(&source, &dest, CompareStrategy::SizeAndTime, false);
        assert_eq!(plan.to_transfer.len(), 1);
        assert_eq!(plan.to_transfer[0].relative_key, "new.txt");
        assert!(plan.to_delete.is_empty());
    }

    #[test]
    fn test_should_skip_unchanged_files_size_only() {
        let t = now();
        let source = vec![make_file("same.txt", 100, Some(t))];
        let dest = vec![make_file("same.txt", 100, Some(past()))];

        let plan = compute_sync_plan(&source, &dest, CompareStrategy::SizeOnly, false);
        assert!(plan.to_transfer.is_empty());
    }

    #[test]
    fn test_should_transfer_changed_size() {
        let source = vec![make_file("changed.txt", 200, Some(now()))];
        let dest = vec![make_file("changed.txt", 100, Some(now()))];

        let plan = compute_sync_plan(&source, &dest, CompareStrategy::SizeOnly, false);
        assert_eq!(plan.to_transfer.len(), 1);
    }

    #[test]
    fn test_should_transfer_newer_file_size_and_time() {
        let source = vec![make_file("file.txt", 100, Some(now()))];
        let dest = vec![make_file("file.txt", 100, Some(past()))];

        let plan = compute_sync_plan(&source, &dest, CompareStrategy::SizeAndTime, false);
        assert_eq!(plan.to_transfer.len(), 1);
    }

    #[test]
    fn test_should_skip_older_source_size_and_time() {
        let source = vec![make_file("file.txt", 100, Some(past()))];
        let dest = vec![make_file("file.txt", 100, Some(now()))];

        let plan = compute_sync_plan(&source, &dest, CompareStrategy::SizeAndTime, false);
        assert!(plan.to_transfer.is_empty());
    }

    #[test]
    fn test_should_transfer_on_any_timestamp_diff_exact() {
        let source = vec![make_file("file.txt", 100, Some(past()))];
        let dest = vec![make_file("file.txt", 100, Some(now()))];

        let plan = compute_sync_plan(&source, &dest, CompareStrategy::ExactTimestamps, false);
        assert_eq!(plan.to_transfer.len(), 1);
    }

    #[test]
    fn test_should_plan_deletions_when_enabled() {
        let source = vec![];
        let dest = vec![make_file("orphan.txt", 50, Some(now()))];

        let plan = compute_sync_plan(&source, &dest, CompareStrategy::SizeAndTime, true);
        assert!(plan.to_transfer.is_empty());
        assert_eq!(plan.to_delete.len(), 1);
        assert_eq!(plan.to_delete[0], "orphan.txt");
    }

    #[test]
    fn test_should_not_delete_when_disabled() {
        let source = vec![];
        let dest = vec![make_file("orphan.txt", 50, Some(now()))];

        let plan = compute_sync_plan(&source, &dest, CompareStrategy::SizeAndTime, false);
        assert!(plan.to_delete.is_empty());
    }

    #[test]
    fn test_should_handle_missing_timestamps() {
        let source = vec![make_file("file.txt", 100, None)];
        let dest = vec![make_file("file.txt", 100, Some(now()))];

        // With missing timestamps, we transfer to be safe
        let plan = compute_sync_plan(&source, &dest, CompareStrategy::SizeAndTime, false);
        assert_eq!(plan.to_transfer.len(), 1);
    }
}
