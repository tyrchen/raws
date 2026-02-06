//! Hand-written service command handlers.
//!
//! Routes hand-written service commands (s3, configure, ecr, eks, logs,
//! lambda, cloudformation, ssm) to their handlers. Generated services
//! (sts, iam, ec2, etc.) are dispatched via the `generated` module instead.

pub mod cloudformation;
pub mod configure;
pub mod ecr;
pub mod eks;
pub mod lambda;
pub mod logs;
pub mod s3;
pub mod ssm;
