---
status: proposed
date: 2026-12-08
---
# Keep dirty paths selected across local selections

## Context

A narrower local selection could strand staged paths on an unborn branch, and the commit hook then refused them.
[Issue 703](https://github.com/P4suta/dotfiles/issues/703) asks to preserve earlier scopes and to recover lost selections from verified history.

## Decision

An earlier selection of the same open issue and branch also registers a dirty path.
Recovery trusts only records that the accepted state reaches through SHA-256 links of record bytes, with consecutive revisions and one project identity to revision 1.
A recorded commit must remain an ancestor of the head.
An unborn source counts until the checkout or the same or a later revision shows a commit.
Selection refuses a replacement that leaves a dirty path unselected, so only clean scopes narrow.

## Alternatives

Merging earlier scopes prevents narrowing clean paths.
Trusting the signed [import](import-unborn-artifacts-after-same-issue-selections.md) list covers only imported files.

## Consequences

The unsigned current state anchors the links, which show that the issue selected a path but not when it changed.
Like current selections, recovery treats a branch recreated after an unrecorded commit as unborn.

## Confirmation

The [CLI regressions](../../crates/pr-workflow/tests/pr_workflow.rs) cover recovery, narrowing, broken history, other issues or branches, and unborn sources.
