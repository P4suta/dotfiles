---
date: 2026-12-08
status: accepted
---
# Run heavy verifiers only on explicit invocation

## Context

`just push-check` ran the Mac proof campaign or the Linux benchmark budgets after the native checks.
One campaign for [issue 773](https://github.com/P4suta/dotfiles/issues/773) ran for hours, and its warm check stage alone took about ten minutes on a Mac.

## Decision

This amends [source-bound push validation](source-bound-push-validation.md) and [local Mac proof campaigns](local-proof-campaigns-on-mac.md), following [release-gate verification](run-heavy-verification-at-the-release-gate.md).
`just push-check` runs only the native checks.
Kani, Miri, fuzz replay, mutation, the models, and the benchmark budgets run only through `just campaign`, `just proofs`, or `just benchmarks`.
`just campaign` keeps each family's existing allocation.

## Alternatives

Running the campaign before each push kept continuous proof evidence but blocked pushes for hours.

## Consequences

A proof failure, surviving mutant, or budget regression can reach the default branch until someone runs the campaign.
[Issue 788](https://github.com/P4suta/dotfiles/issues/788) tracks a passing campaign.
Reconsider when a release workflow gates publication.

## Confirmation

Issue 773 records the explicit choice of this policy on 2026-12-08.
A test refuses a push check that runs a campaign stage.
