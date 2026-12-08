---
date: 2026-12-08
status: accepted
---
# Run heavy verifiers only on explicit invocation

## Context

`just push-check` ran every native check and then the Mac proof campaign or the Linux benchmark budgets.
For [issue 773](https://github.com/P4suta/dotfiles/issues/773), the warm checks took about ten minutes on a Mac, and the campaign took hours.

## Decision

This amends [source-bound push validation](source-bound-push-validation.md), [local Mac proof campaigns](local-proof-campaigns-on-mac.md), and [native verification](native-verification-with-lightweight-ci.md), following [release-gate verification](run-heavy-verification-at-the-release-gate.md).
`just push-check` runs every gate with only the unit and binary tests and without profile rendering.
`just check` and `just campaign` run every test target and the rendering.
Kani, Miri, fuzz replay, mutation, the models, and the benchmark budgets run only through `just campaign`, `just proofs`, or `just benchmarks`, with each family's existing allocation.

## Alternatives

Running the campaign before each push kept continuous evidence but blocked pushes for hours.

## Consequences

An integration test, rendering, proof, mutation, or budget regression can reach the default branch until someone runs those commands.
[Issue 788](https://github.com/P4suta/dotfiles/issues/788) tracks a passing campaign.
Reconsider when a release workflow gates publication.

## Confirmation

Issue 773 records the explicit choice of this policy on 2026-12-08.
Tests refuse a push check that runs a campaign stage, an integration test, or the rendering.
