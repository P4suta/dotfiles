---
status: proposed
date: 2026-12-08
---
# Keep dirty paths selected across local selections

## Context

An earlier release let a narrower local selection strand staged paths on an unborn branch.
The commit hook and [selection](import-unborn-artifacts-after-same-issue-selections.md) then refused them.
[Issue 703](https://github.com/P4suta/dotfiles/issues/703) asks to recover lost selections only from verified history.

## Decision

A dirty path also counts as registered when an earlier selection of the same open issue and branch holds it.
Recovery trusts only records that the accepted state reaches through SHA-256 links of record bytes, with consecutive revisions and one project identity to revision 1.
A recorded commit must remain an ancestor of the head, and an unborn source counts only until the checkout or the same or a later revision shows a commit on the branch.
Selection refuses a replacement that leaves a dirty path unselected.

## Alternatives

Merging earlier scopes into every selection prevents narrowing clean paths.
Trusting the signed import list covers only imported files.

## Consequences

The unsigned current state anchors the links, which show that the issue selected a path but not when it changed.

## Confirmation

The [CLI regressions](../../crates/pr-workflow/tests/pr_workflow.rs) cover recovery, refused narrowing, broken or unrelated history, other issues or branches and unborn sources after the first commit.
