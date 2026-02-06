#!/usr/bin/env python3
"""Generate Cargo dependency fragments from features.toml.

Reads the generated features.toml and produces three files:
  - workspace_deps.toml  : workspace dependency entries for all SDK crates
  - cli_deps.toml        : optional dependency entries for raws-cli
  - cli_features.toml    : feature flag entries for raws-cli

Non-optional SDK crates (used by hand-written services) are handled specially:
  - Their feature entries become empty (`[]`)
  - They are excluded from cli_deps.toml
  - They are excluded from workspace_deps.toml if already present there
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

# -- Configuration ----------------------------------------------------------

PROJECT_ROOT = Path(__file__).resolve().parent.parent
FEATURES_TOML = (
    PROJECT_ROOT / "crates" / "raws-cli" / "src" / "generated" / "features.toml"
)
WORKSPACE_CARGO = PROJECT_ROOT / "Cargo.toml"
OUTPUT_DIR = PROJECT_ROOT / "scripts"

# SDK crates that are always (non-optionally) included in raws-cli.
NON_OPTIONAL_CRATES: set[str] = {
    "aws-sdk-s3",
    "aws-sdk-ecr",
    "aws-sdk-eks",
    "aws-sdk-cloudwatchlogs",
    "aws-sdk-lambda",
    "aws-sdk-cloudformation",
    "aws-sdk-ssm",
    "aws-sdk-sts",
}


def parse_existing_workspace_deps(cargo_path: Path) -> set[str]:
    """Extract dependency names already declared under [workspace.dependencies]."""
    deps: set[str] = set()
    in_workspace_deps = False
    with open(cargo_path, encoding="utf-8") as fh:
        for line in fh:
            stripped = line.strip()
            # Detect section headers
            if stripped.startswith("["):
                in_workspace_deps = stripped == "[workspace.dependencies]"
                continue
            if in_workspace_deps:
                # Match lines like: aws-sdk-foo = "1" or aws-sdk-foo = { ... }
                m = re.match(r"^([\w-]+)\s*=", stripped)
                if m:
                    deps.add(m.group(1))
    return deps


def parse_features(features_path: Path) -> list[tuple[str, str, str]]:
    """Parse svc-* feature lines from features.toml.

    Returns a list of (feature_name, crate_name, dep_value) tuples,
    where dep_value is the original value like '["dep:aws-sdk-foo"]'.
    Only returns lines that map a single svc-* feature to a dep:aws-sdk-* crate.
    """
    entries: list[tuple[str, str, str]] = []
    dep_pattern = re.compile(r'^(svc-[\w-]+)\s*=\s*\["dep:(aws-sdk-[\w-]+)"\]\s*$')
    with open(features_path, encoding="utf-8") as fh:
        for line in fh:
            m = dep_pattern.match(line.strip())
            if m:
                feature_name = m.group(1)
                crate_name = m.group(2)
                entries.append((feature_name, crate_name, line.strip()))
    return entries


def parse_aggregate_features(features_path: Path) -> list[str]:
    """Return non-svc lines (core-services, all-services, default) verbatim."""
    lines: list[str] = []
    with open(features_path, encoding="utf-8") as fh:
        for line in fh:
            stripped = line.strip()
            if not stripped or stripped.startswith("#"):
                continue
            # Skip svc-* lines (already handled)
            if stripped.startswith("svc-"):
                continue
            lines.append(stripped)
    return lines


def main() -> None:
    if not FEATURES_TOML.exists():
        print(f"Error: features.toml not found at {FEATURES_TOML}", file=sys.stderr)
        sys.exit(1)
    if not WORKSPACE_CARGO.exists():
        print(f"Error: Cargo.toml not found at {WORKSPACE_CARGO}", file=sys.stderr)
        sys.exit(1)

    existing_ws_deps = parse_existing_workspace_deps(WORKSPACE_CARGO)
    svc_entries = parse_features(FEATURES_TOML)
    aggregate_features = parse_aggregate_features(FEATURES_TOML)

    workspace_lines: list[str] = []
    cli_dep_lines: list[str] = []
    cli_feature_lines: list[str] = []

    ws_count = 0
    cli_dep_count = 0
    cli_feature_count = 0

    for feature_name, crate_name, _raw in svc_entries:
        is_non_optional = crate_name in NON_OPTIONAL_CRATES

        # 1) workspace_deps.toml: add crate with version = "1" if not already
        #    present in workspace Cargo.toml
        if crate_name not in existing_ws_deps:
            workspace_lines.append(f'{crate_name} = "1"')
            ws_count += 1

        # 2) cli_deps.toml: optional dependency, skip non-optional crates
        if not is_non_optional:
            cli_dep_lines.append(
                f"{crate_name} = {{ workspace = true, optional = true }}"
            )
            cli_dep_count += 1

        # 3) cli_features.toml: feature flag entry
        if is_non_optional:
            cli_feature_lines.append(f"{feature_name} = []")
        else:
            cli_feature_lines.append(f'{feature_name} = ["dep:{crate_name}"]')
        cli_feature_count += 1

    # Append aggregate features (core-services, all-services, default)
    for agg_line in aggregate_features:
        cli_feature_lines.append(agg_line)
        cli_feature_count += 1

    # -- Write output files -------------------------------------------------

    ws_path = OUTPUT_DIR / "workspace_deps.toml"
    with open(ws_path, "w", encoding="utf-8") as fh:
        fh.write("# Auto-generated workspace dependency entries for AWS SDK crates.\n")
        fh.write(
            "# Paste these under [workspace.dependencies] in the root Cargo.toml.\n\n"
        )
        fh.write("\n".join(workspace_lines))
        fh.write("\n")

    cli_dep_path = OUTPUT_DIR / "cli_deps.toml"
    with open(cli_dep_path, "w", encoding="utf-8") as fh:
        fh.write("# Auto-generated optional dependency entries for raws-cli.\n")
        fh.write(
            "# Paste these under [dependencies] in crates/raws-cli/Cargo.toml.\n\n"
        )
        fh.write("\n".join(cli_dep_lines))
        fh.write("\n")

    cli_feat_path = OUTPUT_DIR / "cli_features.toml"
    with open(cli_feat_path, "w", encoding="utf-8") as fh:
        fh.write("# Auto-generated feature flag entries for raws-cli.\n")
        fh.write("# Paste these under [features] in crates/raws-cli/Cargo.toml.\n\n")
        fh.write("\n".join(cli_feature_lines))
        fh.write("\n")

    # -- Summary ------------------------------------------------------------

    print(f"workspace_deps.toml : {ws_count} entries")
    print(f"cli_deps.toml       : {cli_dep_count} entries")
    print(
        f"cli_features.toml   : {cli_feature_count} entries "
        f"({cli_feature_count - len(aggregate_features)} svc + "
        f"{len(aggregate_features)} aggregate)"
    )
    print(f"\nOutput written to {OUTPUT_DIR}/")


if __name__ == "__main__":
    main()
