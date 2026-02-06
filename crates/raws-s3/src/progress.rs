//! Progress reporting for S3 transfer operations.
//!
//! Uses the `indicatif` crate to display transfer progress bars in the terminal.
//! The progress reporter runs as an actor, receiving progress events via a channel.

use std::sync::Arc;

use indicatif::{MultiProgress, ProgressBar, ProgressStyle};
use tokio::sync::mpsc;
use tracing::debug;

/// Events sent to the progress reporter actor.
#[derive(Debug)]
pub enum ProgressEvent {
    /// A new transfer has started.
    Started {
        /// Unique transfer identifier.
        id: u64,
        /// Human-readable description (e.g., `"upload: file.txt -> s3://bucket/key"`).
        description: String,
        /// Total bytes to transfer (0 for unknown/delete).
        total_bytes: u64,
    },
    /// Bytes have been transferred for an ongoing operation.
    BytesTransferred {
        /// Transfer identifier matching a prior `Started` event.
        id: u64,
        /// Number of bytes just transferred.
        bytes: u64,
    },
    /// A transfer has completed.
    Completed {
        /// Transfer identifier.
        id: u64,
    },
    /// A transfer has failed.
    Failed {
        /// Transfer identifier.
        id: u64,
        /// Error message.
        error: String,
    },
}

/// Handle for sending progress events to the reporter.
#[derive(Debug, Clone)]
pub struct ProgressSender {
    tx: mpsc::UnboundedSender<ProgressEvent>,
    next_id: Arc<std::sync::atomic::AtomicU64>,
}

impl ProgressSender {
    /// Allocate a new unique transfer ID.
    pub fn next_id(&self) -> u64 {
        self.next_id
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    }

    /// Send a progress event. Silently drops if the receiver is gone.
    pub fn send(&self, event: ProgressEvent) {
        let _ = self.tx.send(event);
    }
}

/// The progress reporter actor.
///
/// Receives [`ProgressEvent`] messages and renders progress bars.
/// When `quiet` mode is enabled, events are silently consumed without display.
#[derive(Debug)]
pub struct ProgressReporter {
    rx: mpsc::UnboundedReceiver<ProgressEvent>,
    quiet: bool,
}

/// Create a progress reporter and its sender handle.
pub fn create_progress_channel(quiet: bool) -> (ProgressSender, ProgressReporter) {
    let (tx, rx) = mpsc::unbounded_channel();
    let sender = ProgressSender {
        tx,
        next_id: Arc::new(std::sync::atomic::AtomicU64::new(1)),
    };
    let reporter = ProgressReporter { rx, quiet };
    (sender, reporter)
}

impl ProgressReporter {
    /// Run the progress reporter actor until the channel is closed.
    ///
    /// This should be spawned on a separate task. It exits when all senders
    /// are dropped.
    pub async fn run(mut self) {
        use std::collections::HashMap;

        let multi = MultiProgress::new();
        let mut bars: HashMap<u64, ProgressBar> = HashMap::new();

        let style = ProgressStyle::with_template(
            "{prefix:.bold} [{bar:40.cyan/blue}] {bytes}/{total_bytes} ({bytes_per_sec})",
        )
        .unwrap_or_else(|_| ProgressStyle::default_bar())
        .progress_chars("=> ");

        while let Some(event) = self.rx.recv().await {
            match event {
                ProgressEvent::Started {
                    id,
                    description,
                    total_bytes,
                } => {
                    if self.quiet {
                        continue;
                    }
                    if total_bytes == 0 {
                        // For zero-byte or unknown size operations, just print the description
                        let pb = multi.add(ProgressBar::new_spinner());
                        pb.set_prefix(description);
                        pb.enable_steady_tick(std::time::Duration::from_millis(100));
                        bars.insert(id, pb);
                    } else {
                        let pb = multi.add(ProgressBar::new(total_bytes));
                        pb.set_style(style.clone());
                        pb.set_prefix(description);
                        bars.insert(id, pb);
                    }
                }
                ProgressEvent::BytesTransferred { id, bytes } => {
                    if let Some(pb) = bars.get(&id) {
                        pb.inc(bytes);
                    }
                }
                ProgressEvent::Completed { id } => {
                    if let Some(pb) = bars.remove(&id) {
                        pb.finish_and_clear();
                    }
                }
                ProgressEvent::Failed { id, error } => {
                    if let Some(pb) = bars.remove(&id) {
                        pb.abandon_with_message(format!("FAILED: {error}"));
                    }
                    debug!(id, %error, "transfer failed");
                }
            }
        }

        // Clean up remaining bars
        for (_, pb) in bars {
            pb.finish_and_clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_should_allocate_unique_ids() {
        let (sender, _reporter) = create_progress_channel(true);
        let id1 = sender.next_id();
        let id2 = sender.next_id();
        let id3 = sender.next_id();
        assert_eq!(id1, 1);
        assert_eq!(id2, 2);
        assert_eq!(id3, 3);
    }

    #[tokio::test]
    async fn test_should_run_and_exit_when_senders_dropped() {
        let (sender, reporter) = create_progress_channel(true);
        let handle = tokio::spawn(reporter.run());

        sender.send(ProgressEvent::Started {
            id: 1,
            description: "test".to_string(),
            total_bytes: 100,
        });
        sender.send(ProgressEvent::BytesTransferred { id: 1, bytes: 50 });
        sender.send(ProgressEvent::Completed { id: 1 });

        drop(sender);
        handle.await.unwrap();
    }

    #[tokio::test]
    async fn test_should_handle_failed_event() {
        let (sender, reporter) = create_progress_channel(true);
        let handle = tokio::spawn(reporter.run());

        sender.send(ProgressEvent::Started {
            id: 1,
            description: "test".to_string(),
            total_bytes: 100,
        });
        sender.send(ProgressEvent::Failed {
            id: 1,
            error: "network error".to_string(),
        });

        drop(sender);
        handle.await.unwrap();
    }
}
