# Top 20 Core AWS Services for Initial Verification

This document identifies the top 20 most commonly used AWS services that should be prioritized for CLI verification testing.

## Selection Criteria

Services were selected based on:
1. Industry usage statistics (most commonly used services in 2026)
2. Core AWS functionality categories (compute, storage, database, networking, security)
3. Availability in the raws codebase (must be generated)
4. Critical path services that other services depend on

## Top 20 Services List

### Compute & Containers
1. **ec2** - Elastic Compute Cloud (virtual servers)
2. **ecs** - Elastic Container Service
3. **autoscaling** - Auto Scaling for EC2 instances

### Storage
4. **s3** - Simple Storage Service (object storage) [hand-written]
5. **s3control** - S3 access point and bucket management
6. **backup** - AWS Backup service

### Database
7. **rds** - Relational Database Service
8. **dynamodb** - NoSQL database service
9. **elasticache** - In-memory caching service

### Networking & Content Delivery
10. **vpc_lattice** - VPC service networking
11. **elb** - Elastic Load Balancing (Classic)
12. **elbv2** - Elastic Load Balancing (Application/Network)
13. **route53** - DNS and domain management
14. **cloudfront** - Content Delivery Network

### Security & Identity
15. **iam** - Identity and Access Management
16. **kms** - Key Management Service
17. **cognito_idp** - Cognito Identity Provider (user pools)

### Monitoring & Management
18. **cloudwatch** - Monitoring and observability
19. **cloudtrail** - API activity tracking

### Application Integration
20. **sns** - Simple Notification Service
21. **sqs** - Simple Queue Service

**Note**: Listed 21 services as SNS and SQS are equally important messaging services.

## Service Categories Breakdown

- **Compute**: 3 services
- **Storage**: 3 services
- **Database**: 3 services
- **Networking**: 4 services
- **Security**: 3 services
- **Monitoring**: 2 services
- **Application Integration**: 2 services

## Verification Priority

**Tier 1 (Critical - verify first)**:
- ec2, s3, iam, dynamodb, cloudwatch

**Tier 2 (High priority)**:
- rds, ecs, elb, elbv2, route53, kms, sns, sqs

**Tier 3 (Standard priority)**:
- autoscaling, s3control, elasticache, vpc_lattice, cloudfront, cognito_idp, cloudtrail, backup

## References

Based on research from:
- [Top 10 Most Used AWS Services in 2026 - Edureka](https://www.edureka.co/blog/top-aws-services)
- [Top 45 AWS Service List - NetCom Learning](https://www.netcomlearning.com/blog/aws-service-list)
- [Top 25 AWS Services - AllCode](https://allcode.com/top-aws-services/)

## Notes

- **s3** is hand-written in raws-s3 crate, not generated
- Services like Lambda (serverless compute) are not yet available in the generated code
- VPC functionality is available through vpc_lattice
- All listed services have corresponding generated modules in `crates/raws-cli/src/generated/`
