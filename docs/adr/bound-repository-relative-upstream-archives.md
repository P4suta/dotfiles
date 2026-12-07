---
status: proposed
date: 2026-11-16
---
# Bound repository-relative upstream archives

## Context

[Upstream registration](../../crates/platform/src/upstream.rs) couples an archive's location to its extracted source directory.
The reviewed str0m 0.25.0 archive also contains a 4,448,136-byte capture that exceeds the 4 MiB member limit.

## Decision

Accept normalized repository-relative archive paths independently of the source directory.
Keep extracted paths under the registered directory and package prefix.
Preserve SHA-256 verification and the existing member protections.
Allow archive members up to 8 MiB while retaining the 8 MiB compressed and 64 MiB expanded budgets.
Keep Git blobs bounded at 4 MiB.

[Snapshot-based checks](verify-preserved-upstream-before-reusing-findings.md) still require the archive in the surveyed Git snapshot.

## Alternatives

Keeping archives inside the source directory couples provenance storage to package contents.
Skipping binary fixtures would lower memory use but make the publisher baseline incomplete.

## Consequences

One archive member can use twice the previous memory, within the unchanged total budget.
Reconsider the limits when a reviewed package exceeds them.

## Confirmation

Tests must accept sibling archive locations and the reviewed capture while rejecting traversal, substitution, links, duplicates, and exceeded budgets.
Staged checks must preserve original comments and reject authored findings.
