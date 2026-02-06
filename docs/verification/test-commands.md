# Test Commands Reference

This document contains reference commands for testing each AWS service with the raws CLI.

## General Command Structure

```bash
raws --profile iostream <service> <operation> [options]
```

## Common Test Patterns

### List Operations
```bash
# List all resources
raws --profile iostream <service> list-<resources>

# List with table output
raws --profile iostream <service> list-<resources> --output table

# List with specific query
raws --profile iostream <service> list-<resources> --query "..."
```

### Describe Operations
```bash
# Describe specific resource
raws --profile iostream <service> describe-<resource> --<id-param> <id>

# Describe with JSON output (default)
raws --profile iostream <service> describe-<resource> --<id-param> <id> --output json

# Describe with YAML output
raws --profile iostream <service> describe-<resource> --<id-param> <id> --output yaml
```

### Get Operations
```bash
# Get specific resource
raws --profile iostream <service> get-<resource> --<id-param> <id>
```

## Service-Specific Commands

### ec2 (Elastic Compute Cloud)
```bash
# List instances
raws --profile iostream ec2 describe-instances

# List instances in table format
raws --profile iostream ec2 describe-instances --output table

# Describe specific instance
raws --profile iostream ec2 describe-instances --instance-ids i-xxxxx

# List security groups
raws --profile iostream ec2 describe-security-groups

# List VPCs
raws --profile iostream ec2 describe-vpcs

# List regions
raws --profile iostream ec2 describe-regions
```

### s3 (Simple Storage Service)
```bash
# List buckets
raws --profile iostream s3 list-buckets

# List objects in bucket
raws --profile iostream s3 list-objects-v2 --bucket my-bucket

# Get bucket location
raws --profile iostream s3 get-bucket-location --bucket my-bucket

# Get bucket versioning
raws --profile iostream s3 get-bucket-versioning --bucket my-bucket
```

### iam (Identity and Access Management)
```bash
# List users
raws --profile iostream iam list-users

# List roles
raws --profile iostream iam list-roles

# List policies
raws --profile iostream iam list-policies

# Get user
raws --profile iostream iam get-user --user-name username

# List access keys
raws --profile iostream iam list-access-keys --user-name username
```

### dynamodb (DynamoDB)
```bash
# List tables
raws --profile iostream dynamodb list-tables

# Describe table
raws --profile iostream dynamodb describe-table --table-name my-table

# List backups
raws --profile iostream dynamodb list-backups

# Describe limits
raws --profile iostream dynamodb describe-limits
```

### cloudwatch (CloudWatch)
```bash
# List metrics
raws --profile iostream cloudwatch list-metrics

# List alarms
raws --profile iostream cloudwatch describe-alarms

# Get metric statistics
raws --profile iostream cloudwatch get-metric-statistics \
  --namespace AWS/EC2 \
  --metric-name CPUUtilization \
  --start-time 2026-02-01T00:00:00Z \
  --end-time 2026-02-06T00:00:00Z \
  --period 3600 \
  --statistics Average
```

### rds (Relational Database Service)
```bash
# List DB instances
raws --profile iostream rds describe-db-instances

# List DB snapshots
raws --profile iostream rds describe-db-snapshots

# Describe specific DB instance
raws --profile iostream rds describe-db-instances --db-instance-identifier my-db

# List DB engine versions
raws --profile iostream rds describe-db-engine-versions
```

### ecs (Elastic Container Service)
```bash
# List clusters
raws --profile iostream ecs list-clusters

# Describe clusters
raws --profile iostream ecs describe-clusters --clusters my-cluster

# List services
raws --profile iostream ecs list-services --cluster my-cluster

# List tasks
raws --profile iostream ecs list-tasks --cluster my-cluster
```

### elb (Elastic Load Balancing - Classic)
```bash
# Describe load balancers
raws --profile iostream elb describe-load-balancers

# Describe specific load balancer
raws --profile iostream elb describe-load-balancers --load-balancer-names my-lb
```

### elbv2 (Elastic Load Balancing v2)
```bash
# Describe load balancers
raws --profile iostream elbv2 describe-load-balancers

# Describe target groups
raws --profile iostream elbv2 describe-target-groups

# Describe listeners
raws --profile iostream elbv2 describe-listeners --load-balancer-arn arn:aws:...
```

### route53 (Route 53)
```bash
# List hosted zones
raws --profile iostream route53 list-hosted-zones

# List resource record sets
raws --profile iostream route53 list-resource-record-sets --hosted-zone-id Z123456

# Get hosted zone
raws --profile iostream route53 get-hosted-zone --id Z123456
```

### kms (Key Management Service)
```bash
# List keys
raws --profile iostream kms list-keys

# Describe key
raws --profile iostream kms describe-key --key-id xxxxx-xxxx-xxxx

# List aliases
raws --profile iostream kms list-aliases
```

### sns (Simple Notification Service)
```bash
# List topics
raws --profile iostream sns list-topics

# List subscriptions
raws --profile iostream sns list-subscriptions

# Get topic attributes
raws --profile iostream sns get-topic-attributes --topic-arn arn:aws:sns:...
```

### sqs (Simple Queue Service)
```bash
# List queues
raws --profile iostream sqs list-queues

# Get queue attributes
raws --profile iostream sqs get-queue-attributes --queue-url https://sqs...

# Get queue url
raws --profile iostream sqs get-queue-url --queue-name my-queue
```

### autoscaling (Auto Scaling)
```bash
# Describe auto scaling groups
raws --profile iostream autoscaling describe-auto-scaling-groups

# Describe launch configurations
raws --profile iostream autoscaling describe-launch-configurations

# Describe scaling policies
raws --profile iostream autoscaling describe-policies
```

### cloudfront (CloudFront)
```bash
# List distributions
raws --profile iostream cloudfront list-distributions

# Get distribution
raws --profile iostream cloudfront get-distribution --id E123456

# List invalidations
raws --profile iostream cloudfront list-invalidations --distribution-id E123456
```

### cognito_idp (Cognito Identity Provider)
```bash
# List user pools
raws --profile iostream cognito-idp list-user-pools --max-results 10

# Describe user pool
raws --profile iostream cognito-idp describe-user-pool --user-pool-id us-east-1_xxxxx

# List users
raws --profile iostream cognito-idp list-users --user-pool-id us-east-1_xxxxx
```

### cloudtrail (CloudTrail)
```bash
# Describe trails
raws --profile iostream cloudtrail describe-trails

# Get trail status
raws --profile iostream cloudtrail get-trail-status --name my-trail

# List trails
raws --profile iostream cloudtrail list-trails
```

### backup (AWS Backup)
```bash
# List backup plans
raws --profile iostream backup list-backup-plans

# List backup vaults
raws --profile iostream backup list-backup-vaults

# List recovery points
raws --profile iostream backup list-recovery-points-by-backup-vault --backup-vault-name Default
```

## Testing Checklist

For each service, verify:
- [ ] List operations work correctly
- [ ] Describe operations work correctly
- [ ] Output formats work (json, yaml, table)
- [ ] Error handling for invalid inputs
- [ ] Help text is clear and accurate
- [ ] Pagination works for large result sets (if applicable)
- [ ] Query filtering works correctly (if used)

## Notes

- All commands use `--profile iostream` for safe read-only access
- Replace placeholder values (like `i-xxxxx`, `my-bucket`, etc.) with actual resource IDs from your AWS account
- Some commands may return empty results if no resources exist
- Document any errors or unexpected behavior in the verification-results.md file
