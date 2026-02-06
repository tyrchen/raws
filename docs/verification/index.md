# Verification Documentation

This directory contains verification testing documentation for the raws CLI tool.

## Contents

- **[top-20-services.md](top-20-services.md)** - List of top 20 core AWS services prioritized for testing
- **[verification-results.md](verification-results.md)** - Test results and findings for each service
- **[test-commands.md](test-commands.md)** - Reference commands used for verification testing
- **[initial-findings.md](initial-findings.md)** - Critical issues discovered during initial verification setup

## Verification Approach

Verification testing focuses on:
1. **Read-only operations** - Using the `iostream` AWS profile for safe testing
2. **Core functionality** - Testing list, describe, and get operations
3. **Output formats** - Verifying JSON, YAML, and table output
4. **Error handling** - Testing graceful handling of invalid inputs

## Test Status

See [verification-results.md](verification-results.md) for current test status.

## Running Tests

All verification commands use the `iostream` profile:
```bash
raws --profile iostream <service> <operation> [options]
```

For detailed command examples, see [test-commands.md](test-commands.md).
